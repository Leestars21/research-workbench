//! Incremental adapter on A+C Schema 7: selected capture -> A import; selected PDF -> managed version.
use crate::{Core,CoreResult,err,hash,text,now,workspace_id,managed_files};
use rusqlite::{Connection,OptionalExtension,TransactionBehavior,named_params};
use serde::Deserialize;
use serde_json::{Value,json};
use base64::{engine::general_purpose::STANDARD,Engine};
use std::{path::{Path,PathBuf},sync::atomic::{AtomicU64,Ordering}};
mod files;
mod https_pdf;
mod net_pdf;
mod summary_proof;
#[cfg(test)]mod tests;
pub(crate) const SCHEMA:&str=include_str!("local_capture/schema.sql");
static TOKEN_SEQUENCE:AtomicU64=AtomicU64::new(0);
fn token()->String{format!("{}-{}",crate::id("capture"),TOKEN_SEQUENCE.fetch_add(1,Ordering::Relaxed))}
fn sql(name:&str)->&'static str{include_str!("local_capture/queries.sql").split("-- name: ").skip(1).filter_map(|p|p.split_once('\n')).find(|(n,_)|n.trim()==name).map(|(_,q)|q.trim()).expect("checked SQL name")}
fn millis()->i64{chrono::Utc::now().timestamp_millis()}
fn checked_hash(value:&str)->CoreResult<()>{if value.len()!=64||!value.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)){return Err("完整小写SHA256缺失".into());}Ok(())}
fn local_paper(db:&Connection,paper:&str)->CoreResult<()>{let yes:bool=db.query_row(sql("paper_exists"),named_params!{":paper_id":paper},|r|r.get(0)).map_err(|e|err("本地文献身份",e))?;if !yes{return Err("请先在当前工作区导入题录，未按DOI或旧Zotero身份回退".into());}Ok(())}
fn put_preview(db:&Connection,key:&str,kind:&str,data:&Value)->CoreResult<()>{db.execute(sql("preview_put"),named_params!{":token":key,":kind":kind,":data":data.to_string(),":expires_at":millis()+15*60*1000}).map_err(|e|err("暂存预览",e))?;Ok(())}
fn preview(db:&Connection,key:&str,kind:&str,workspace:&str)->CoreResult<Value>{
    let row:Option<(String,String,i64)>=db.query_row(sql("preview_get"),named_params!{":token":key},|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(|e|err("读取预览",e))?;
    let (actual,data,expires)=row.ok_or("预览已取消或不存在")?;let data:Value=serde_json::from_str(&data).map_err(|e|err("预览JSON",e))?;
    if actual!=kind||expires<=millis()||text(&data,"workspaceId")!=workspace{return Err("预览已过期或工作区不匹配".into());}Ok(data)
}
#[derive(Deserialize)]#[serde(rename_all="camelCase",deny_unknown_fields)]struct CaptureConfirm{token:String,expected_sha256:String,confirmed:bool,metadata:Value}
#[derive(Deserialize)]#[serde(rename_all="camelCase",deny_unknown_fields)]struct PdfConfirm{token:String,expected_sha256:String,confirmed:bool,page_count:u32,summary_requested:bool}
fn capture(raw:&str)->CoreResult<Value>{
    if raw.len()>256*1024{return Err("采集原文超过A的256KiB上限".into());}
    let v:Value=serde_json::from_str(raw).map_err(|e|err("采集JSON",e))?;
    if v.as_object().is_none_or(|o|o.len()!=9)||text(&v,"format")!="research-workbench.capture"||v["schemaVersion"]!=1||v["requiresReview"]!=true||text(&v["producer"],"normalizerSha256")!="AC10049418138A4F4CE256A8AEE7AD34A208AFAC348140CC395D7A2941C75089"{return Err("不支持的采集合同".into());}
    let id=text(&v,"captureId");if id.len()!=36||!id.bytes().all(|b|b.is_ascii_hexdigit()||b==b'-'){return Err("采集ID无效".into());}
    Ok(v)
}
pub(crate) fn schema_complete(db:&Connection)->CoreResult<bool>{
    for statement in SCHEMA.lines().map(str::trim).filter(|s| !s.is_empty()) {
        let name = statement.strip_prefix("CREATE TABLE IF NOT EXISTS ")
            .and_then(|ddl| ddl.split_once('(')).map(|(name,_)| name.trim())
            .ok_or("采集表定义无效")?;
        let actual: Option<String> = db.query_row(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name=?1", [name], |r|r.get(0)
        ).optional().map_err(|e|err("采集表核验",e))?;
        let expected = statement.replacen(" IF NOT EXISTS", "", 1);
        if actual.as_deref() != Some(expected.trim_end_matches(';')) { return Ok(false); }
    }
    Ok(true)
}
pub(crate) fn retained_trees(db:&Connection)->CoreResult<Vec<managed_files::ManagedTreeRef>>{
    // Pre-migration backups inspect the old snapshot before any Schema 8 DDL runs.
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|e| err("PDF备份版本",e))?;
    if version < 8 {
        let present: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name GLOB 'local_capture_*')",
            [], |r| r.get(0),
        ).map_err(|e| err("PDF备份结构",e))?;
        if !present { return Ok(Vec::new()); }
    }
    if !schema_complete(db)? { return Err("采集表缺失或定义不符，无法确认受管PDF备份范围".into()); }
    let mut stmt=db.prepare("SELECT sha256,relative_root,manifest FROM local_capture_blobs ORDER BY sha256").map_err(|e|err("PDF备份引用",e))?;
    let result=stmt.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))).map_err(|e|err("PDF引用",e))?.map(|r|{let(sha,root,manifest)=r.map_err(|e|err("PDF引用行",e))?;Ok(managed_files::ManagedTreeRef{domain:"library".into(),owner_id:sha.clone(),version:sha,relative_root:root,manifest:serde_json::from_str(&manifest).map_err(|e|err("PDF备份清单",e))?})}).collect();result
}
impl Core{
    pub(crate) fn local_capture_ops(&self,op:&str,args:&Value)->Option<CoreResult<Value>>{
        if !op.starts_with("localLibrary.capture.")&&!op.starts_with("localLibrary.pdf.")&&!op.starts_with("localLibrary.summary."){return None;}
        Some((||{match op{
            "localLibrary.capture.preview"=>self.capture_preview(args),
            "localLibrary.capture.confirm"=>self.capture_confirm(args),
            "localLibrary.capture.cancel"=>self.capture_cancel(args),
            "localLibrary.pdf.stage"=>self.capture_pdf_stage(args),
            "localLibrary.pdf.httpsSources"=>self.pdf_sources(args),
            "localLibrary.pdf.stageHttps"=>self.pdf_stage_https(args),
            "localLibrary.pdf.confirm"=>self.capture_pdf_confirm(args),
            "localLibrary.summary.pending"=>self.capture_summary_pending(args),
            "localLibrary.summary.proof"=>self.capture_summary_proof(args),
            "localLibrary.summary.refresh"=>self.capture_summary_refresh(args),
            _=>Err("未知采集操作".into())
        }})())
    }
    fn capture_maintenance(&self)->CoreResult<()> {
        let db=self.db.lock().map_err(|_|"DB锁失效".to_string())?;
        let mut statement=db.prepare("SELECT token,kind FROM local_capture_previews WHERE expires_at<=?1 LIMIT 32").map_err(|e|err("过期预览",e))?;
        let rows=statement.query_map([millis()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).map_err(|e|err("过期预览行",e))?.collect::<Result<Vec<_>,_>>().map_err(|e|err("过期预览读取",e))?;drop(statement);
        for(key,kind)in rows{if !key.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'){return Err("预览token异常，保留文件".into());}if kind=="pdf"{files::remove_owned_stage(&files::stage_path(&self.paths.vault_dir,&key))?;}db.execute(sql("preview_delete"),named_params!{":token":key}).map_err(|e|err("清理过期预览记录",e))?;}
        let count:i64=db.query_row("SELECT COUNT(*) FROM local_capture_previews",[],|r|r.get(0)).map_err(|e|err("预览配额",e))?;
        if count>=4{return Err("最多4份预览，请先关闭或取消既有预览".into());}Ok(())
    }
    fn capture_preview(&self,args:&Value)->CoreResult<Value>{
        self.capture_maintenance()?;
        let path=PathBuf::from(text(args,"path"));if !path.is_absolute()||!path.to_string_lossy().ends_with(".rwb-capture.json"){return Err("请选择.rwb-capture.json文件".into());}
        let bytes=files::read_bounded(&path,256*1024)?;let raw=String::from_utf8(bytes).map_err(|e|err("采集UTF8",e))?;capture(&raw)?;
        let key=token();let sha=hash(raw.as_bytes());let data=json!({"workspaceId":workspace_id(&self.paths.root),"path":path,"raw":raw,"sha256":sha});
        let db=self.db.lock().map_err(|_|"DB锁失效".to_string())?;put_preview(&db,&key,"capture",&data)?;
        Ok(json!({"token":key,"sha256":sha,"raw":raw,"expiresInSeconds":900}))
    }
    fn capture_confirm(&self,args:&Value)->CoreResult<Value>{
        let req:CaptureConfirm=serde_json::from_value(args.clone()).map_err(|e|err("采集确认参数",e))?;if !req.confirmed{return Err("必须先预览并明确确认".into());}checked_hash(&req.expected_sha256)?;
        let mut db=self.db.lock().map_err(|_|"DB锁失效".to_string())?;let data=preview(&db,&req.token,"capture",&workspace_id(&self.paths.root))?;
        if data.get("purpose").is_some(){return Err("该预览不能导入题录".into());}
        let bytes=files::read_bounded(Path::new(text(&data,"path")),256*1024)?;
        if hash(&bytes)!=req.expected_sha256||text(&data,"sha256")!=req.expected_sha256{return Err("采集文件变化，请重新预览".into());}
        let raw=text(&data,"raw");let v=capture(raw)?;
        let metadata=req.metadata.as_object().ok_or("题录必须是对象")?;
        if metadata.keys().any(|k|!matches!(k.as_str(),"title"|"doi"|"authors"|"issued")){return Err("确认题录含未预览字段".into());}
        let selected=text(&req.metadata,"title");let csl=&v["result"]["csl"];
        let title_matches=if let Some(title)=csl["title"].as_str(){selected==title}else{v["result"]["conflicts"].as_array().into_iter().flatten().filter(|c|c["field"]=="title").flat_map(|c|c["candidates"].as_array().into_iter().flatten()).any(|c|c["value"]==selected)};
        if !title_matches{return Err("标题不属于预览候选".into());}
        if let Some(doi)=metadata.get("doi"){if doi!=&csl["DOI"]{return Err("DOI不属于无冲突候选".into());}}
        if let Some(issued)=metadata.get("issued"){if issued!=&csl["issued"]{return Err("日期不属于无冲突候选".into());}}
        if let Some(authors)=metadata.get("authors"){
            let expected=csl["author"].as_array().into_iter().flatten().map(|a|a["literal"].as_str().map(str::to_string).unwrap_or_else(||[text(a,"given"),text(a,"family")].into_iter().filter(|s|!s.is_empty()).collect::<Vec<_>>().join(" "))).collect::<Vec<_>>();
            if authors!=&json!(expected){return Err("作者不属于无冲突候选".into());}
        }
        // Values are untrusted metadata; A's strict validator protects reserved fields and sizes.
        // The actual UI recomputes the fixed normalizer contract before enabling confirmation.
        let source=format!("web-capture:{}",workspace_id(&self.paths.root));
        let input=json!({"contractVersion":1,"sourceId":source,"libraryIdentity":workspace_id(&self.paths.root),"scope":"web-capture","records":[{"sourceItemKey":v["captureId"],"sourceVersion":1,"rawSha256":req.expected_sha256,"rawJson":raw,"metadata":req.metadata}]});
        crate::local_library::import_capture(&mut db,input)
    }
    fn capture_pdf_stage(&self,args:&Value)->CoreResult<Value>{
        self.capture_maintenance()?;
        let paper=text(args,"paperId");{let db=self.db.lock().map_err(|_|"DB锁失效".to_string())?;local_paper(&db,paper)?;}
        let path=Path::new(text(args,"path"));if !path.is_absolute()||path.extension().and_then(|s|s.to_str()).is_none_or(|s|!s.eq_ignore_ascii_case("pdf")){return Err("请选择本地PDF文件".into());}
        let key=token();let staging=files::stage_path(&self.paths.vault_dir,&key);let(sha,bytes)=files::stage_pdf(path,&staging)?;
        let data=json!({"workspaceId":workspace_id(&self.paths.root),"paperId":paper,"sha256":sha,"bytes":bytes,"originalName":path.file_name().unwrap_or_default().to_string_lossy()});
        let result=(||{let db=self.db.lock().map_err(|_|"DB锁失效".to_string())?;local_paper(&db,paper)?;put_preview(&db,&key,"pdf",&data)?;Ok(json!({"token":key,"sha256":sha,"bytes":bytes,"paperId":paper,"base64":STANDARD.encode(files::verified_bytes(&staging,&sha,bytes)?),"originalName":data["originalName"]}))})();
        if result.is_err(){let _=files::remove_owned_stage(&staging);}result
    }
    fn capture_cancel(&self,args:&Value)->CoreResult<Value>{
        let key=text(args,"token");let db=self.db.lock().map_err(|_|"DB锁失效".to_string())?;
        let row:Option<(String,String)>=db.query_row("SELECT kind,data FROM local_capture_previews WHERE token=?1",[key],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(|e|err("取消预览",e))?;
        if let Some((kind,raw))=row{let data:Value=serde_json::from_str(&raw).map_err(|e|err("取消数据",e))?;if text(&data,"workspaceId")!=workspace_id(&self.paths.root){return Err("工作区不符".into());}if kind=="pdf"{files::remove_owned_stage(&files::stage_path(&self.paths.vault_dir,key))?;}db.execute(sql("preview_delete"),named_params!{":token":key}).map_err(|e|err("清除预览",e))?;}
        Ok(json!({"state":"cancelled"}))
    }
    fn capture_pdf_confirm(&self,args:&Value)->CoreResult<Value>{
        let req:PdfConfirm=serde_json::from_value(args.clone()).map_err(|e|err("PDF确认参数",e))?;checked_hash(&req.expected_sha256)?;
        if !req.confirmed||req.page_count==0||req.page_count>200{return Err("必须完成本地PDF解析预览后确认，最多200页".into());}
        let mut db=self.db.lock().map_err(|_|"DB锁失效".to_string())?;let data=preview(&db,&req.token,"pdf",&workspace_id(&self.paths.root))?;
        let paper=text(&data,"paperId");local_paper(&db,paper)?;let sha=text(&data,"sha256");if sha!=req.expected_sha256{return Err("PDF确认版本不同".into());}
        let staging=files::stage_path(&self.paths.vault_dir,&req.token);let size=data["bytes"].as_u64().ok_or("PDF大小丢失")?;files::verified_bytes(&staging,sha,size)?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e|err("PDF事务",e))?;
        let existing:Option<(String,i64)>=tx.query_row(sql("version_get"),named_params!{":paper_id":paper,":sha256":sha},|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(|e|err("PDF去重",e))?;
        let blob:Option<(String,i64,String)>=tx.query_row(sql("blob_get"),named_params!{":sha256":sha},|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(|e|err("内容存储",e))?;
        let relative=format!("library/pdfs/{sha}");let destination=self.paths.vault_dir.join(&relative);
        let manifest=managed_files::scan_tree(&staging,&managed_files::TreeLimits{max_entries:2,max_depth:1,max_total_bytes:files::MAX_PDF,max_file_bytes:files::MAX_PDF})?;
        let blob_missing=blob.is_none();
        if manifest.entries.len()!=2 || !manifest.entries.iter().any(|e|e.relative_path=="document.pdf" && e.bytes==size && e.sha256.as_deref()==Some(sha)) {
            return Err("暂存内容与已预览的 PDF 不一致".into());
        }
        if let Some((root,bytes,old_manifest))=blob {
            if root!=relative || bytes!=size as i64 || serde_json::from_str::<managed_files::TreeManifest>(&old_manifest).map_err(|e|err("旧PDF清单",e))?!=manifest {
                return Err("既有内容引用冲突".into());
            }
            managed_files::verify_tree(&destination,&manifest)?;
        }
        if let Some((key,version))=&existing {
            if blob_missing {return Err("已有附件缺少受管内容记录".into());}
            summary_proof::verify_attachment(&tx,paper,key,sha,*version)?;
        }
        let result:CoreResult<Value>=(||{
            if blob_missing{tx.execute(sql("blob_put"),named_params!{":sha256":sha,":relative_root":relative,":bytes":size as i64,":manifest":serde_json::to_string(&manifest).map_err(|e|err("清单编码",e))?}).map_err(|e|err("PDF内容记录",e))?;}
            let(key,version,reused)=if let Some((key,version))=existing{(key,version,true)}else{
                let version:i64=tx.query_row(sql("version_next"),named_params!{":paper_id":paper},|r|r.get(0)).map_err(|e|err("PDF版本",e))?;
                let key=format!("rwb-local-{}",hash(format!("{paper}:{sha}").as_bytes()));
                let mut attachment=json!({"key":key,"paperId":paper,"itemType":"attachment","contentType":"application/pdf","isPdf":true,"title":data["originalName"],"filename":"document.pdf","path":destination.join("document.pdf"),"sha256":sha,"version":version,"source":"workbench-managed","linkMode":"local-file","bytes":size});
                if let Some(source)=data.get("provenance"){attachment["provenance"]=source.clone();}
                tx.execute(sql("attachment_put"),named_params!{":attachment_key":key,":paper_id":paper,":data":attachment.to_string(),":now":now()}).map_err(|e|err("PDF附件",e))?;
                tx.execute(sql("version_put"),named_params!{":attachment_key":key,":paper_id":paper,":sha256":sha,":version":version,":now":now()}).map_err(|e|err("PDF版本绑定",e))?;
                tx.execute(sql("state_put"),named_params!{":attachment_key":key,":paper_id":paper,":data":json!({"sha256":sha,"bytes":size,"pageCount":req.page_count,"pageCountSource":"pdfjs-local-preview","role":"original"}).to_string(),":now":now()}).map_err(|e|err("PDF状态",e))?;(key,version,false)
            };
            if req.summary_requested{tx.execute(sql("pending_put"),named_params!{":id":format!("summary-pending-{key}"),":paper_id":paper,":attachment_key":key,":sha256":sha,":data":json!({"approvedForEgress":false,"reason":"user-requested-review-only","route":null}).to_string(),":now":now()}).map_err(|e|err("总结待批准",e))?;}
            if tx.execute(sql("preview_delete"),named_params!{":token":req.token}).map_err(|e|err("提交预览状态",e))?!=1 {
                return Err("预览已过期或已被处理".into());
            }
            // Publish only a verified, private copy. Failed COMMIT retains the original for the same token.
            if blob_missing {
                if destination.exists() {
                    managed_files::verify_tree(&destination,&manifest)?;
                } else {
                    let publishing=files::stage_path(&self.paths.vault_dir,&token());
                    let bytes=files::verified_bytes(&staging,sha,size)?;
                    files::write_stage(&publishing,|output| {
                        std::io::Write::write_all(output,&bytes).map_err(|e|err("写入发布副本",e))
                    })?;
                    if let Err(error)=managed_files::publish_immutable(&publishing,&destination,&manifest) {
                        if managed_files::verify_tree(&publishing,&manifest).is_ok(){files::remove_owned_stage(&publishing)?;}
                        return Err(error);
                    }
                }
            }
            managed_files::verify_tree(&destination,&manifest)?;
            tx.commit().map_err(|e|err("提交PDF事务，原预览保留，请重试",e))?;
            Ok(json!({"state":"committed","paperId":paper,"attachmentKey":key,"sha256":sha,"version":version,"reused":reused,"summaryState":if req.summary_requested{"awaiting_text"}else{"not_requested"}}))
        })();
        let mut receipt:Value=result?;
        // Cleanup failure after commit is not a failed import. Never remove a content-addressed destination.
        if managed_files::verify_tree(&staging,&manifest).is_err() || files::remove_owned_stage(&staging).is_err(){
            receipt["cleanupPending"]=json!(true);
        }
        Ok(receipt)
    }
    pub(crate) fn local_capture_owns_paper(&self,paper:&str)->CoreResult<bool>{let db=self.db.lock().map_err(|_|"DB锁失效".to_string())?;db.query_row(sql("paper_exists"),named_params!{":paper_id":paper},|r|r.get(0)).map_err(|e|err("本地文献身份",e))}
    pub(crate) fn local_capture_attachments(&self,paper:&str)->CoreResult<Vec<Value>>{
        let db=self.db.lock().map_err(|_|"DB锁失效".to_string())?;
        let mut statement=db.prepare("SELECT a.data,b.relative_root,v.pdf_sha256 FROM local_capture_versions v JOIN local_capture_blobs b ON b.sha256=v.pdf_sha256 JOIN attachments a ON a.key=v.attachment_key WHERE v.paper_id=?1 ORDER BY v.version DESC").map_err(|e|err("受管附件列表",e))?;
        let result=statement.query_map([paper],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))).map_err(|e|err("附件行",e))?.map(|r|{let(raw,root,sha)=r.map_err(|e|err("附件数据",e))?;let mut value:Value=serde_json::from_str(&raw).map_err(|e|err("附件JSON",e))?;let path=self.paths.vault_dir.join(managed_files::safe_relative_path(&root)?).join("document.pdf");value["path"]=json!(path);value["available"]=json!(path.is_file());value["sha256"]=json!(sha);Ok(value)}).collect();result
    }
    fn capture_summary_pending(&self,args:&Value)->CoreResult<Value>{
        let db=self.db.lock().map_err(|_|"DB锁失效".to_string())?;let mut s=db.prepare(sql("pending_list")).map_err(|e|err("待批准队列",e))?;
        let items=s.query_map([text(args,"paperId")],|r|Ok(json!({"version":r.get::<_,i64>(6)?,"id":r.get::<_,String>(0)?,"paperId":r.get::<_,String>(1)?,"attachmentKey":r.get::<_,String>(2)?,"sha256":r.get::<_,String>(3)?,"state":r.get::<_,String>(4)?,"approvedForEgress":false}))).map_err(|e|err("队列行",e))?.collect::<Result<Vec<_>,_>>().map_err(|e|err("队列读取",e))?;Ok(json!({"items":items}))
    }
    fn capture_summary_refresh(&self,args:&Value)->CoreResult<Value>{
        let key=text(args,"id");let row={let db=self.db.lock().map_err(|_|"DB锁失效".to_string())?;db.query_row("SELECT paper_id,attachment_key,pdf_sha256 FROM local_capture_summary_pending WHERE id=?1",[key],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))).map_err(|e|err("待批准记录",e))?};
        let index=self.text_index_state(&row.0,&row.1);let state=match (index["current"]==true && text(&index,"sha256")==row.2, text(&index,"textLayer"), index["indexed"]==true) {
            (true, "absent", _) => "awaiting_ocr",
            (true, "present", true) => "awaiting_approval",
            _ => "awaiting_text",
        };
        let db=self.db.lock().map_err(|_|"DB锁失效".to_string())?;db.execute(sql("pending_update"),named_params!{":state":state,":id":key,":paper_id":row.0,":sha256":row.2}).map_err(|e|err("更新待批准状态",e))?;Ok(json!({"id":key,"state":state,"approvedForEgress":false}))
    }
}
