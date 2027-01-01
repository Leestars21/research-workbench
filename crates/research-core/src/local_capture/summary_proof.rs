//! Only the indexed text of this committed local PDF may be reviewed for sending.
use super::{checked_hash, files, local_paper};
use crate::{hash, text, workspace_id, Core, CoreResult};
use rusqlite::{params, Connection};
use serde_json::{json, Value};

// Also used when reusing a previously committed version in the import transaction.
pub(super) fn verify_attachment(db: &Connection, paper: &str, key: &str, sha: &str, version: i64) -> CoreResult<()> {
    if key != format!("rwb-local-{}",hash(format!("{paper}:{sha}").as_bytes())) {
        return Err("附件键与文献或 PDF 版本不符".into());
    }
    let (a,s):(String,String) = db.query_row(
        "SELECT a.data,s.data FROM attachments a JOIN attachment_state s ON s.paper_id=a.paper_id AND s.attachment_key=a.key
         WHERE a.paper_id=?1 AND a.key=?2",params![paper,key],|r|Ok((r.get(0)?,r.get(1)?)))
        .map_err(|_| "附件注册或状态缺失")?;
    let data:Value=serde_json::from_str(&a).map_err(|_|"附件记录损坏")?;
    let state:Value=serde_json::from_str(&s).map_err(|_|"附件状态损坏")?;
    if data["key"]!=key || data["paperId"]!=paper || data["sha256"]!=sha || data["version"]!=version
        || data["source"]!="workbench-managed" || state["sha256"]!=sha {
        return Err("附件记录与受管版本不一致".into());
    }
    Ok(())
}

fn verify_text(db:&Connection,paper:&str,key:&str,sha:&str) -> CoreResult<Value> {
    let (raw,at):(String,String)=db.query_row(
        "SELECT data,indexed_at FROM attachment_index WHERE paper_id=?1 AND attachment_key=?2 AND parser='pdf-text' AND fingerprint=?3",
        params![paper,key,sha],|r|Ok((r.get(0)?,r.get(1)?))).map_err(|_|"当前 PDF 没有对应的文字索引")?;
    let index:Value=serde_json::from_str(&raw).map_err(|_|"文字索引损坏")?;
    let revision=text(&index,"revision");
    let fingerprint=text(&index,"textFingerprint");
    checked_hash(fingerprint)?;
    if revision.is_empty() || at.is_empty() || index["sha256"]!=sha || index["textLayer"]!="present" {
        return Err("请先为当前附件准备文字层".into());
    }
    // Keep the page order and JSON representation used by fulltext.rs when indexing.
    let expected=hash(format!("{revision}\n{sha}").as_bytes());
    let mut stmt=db.prepare("SELECT page,text,fingerprint,block_index FROM chunks WHERE paper_id=?1 AND attachment_key=?2 AND parser_version='pdfjs-text' ORDER BY block_index")
        .map_err(|_|"无法读取正文")?;
    let rows=stmt.query_map(params![paper,key],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,i64>(3)?)))
        .map_err(|_|"无法核对文字层")?;
    let mut chunks=Vec::new();
    for row in rows {
        let (page,body,stamp,i)=row.map_err(|_|"文字段落损坏")?;
        if stamp!=expected || i!=chunks.len() as i64 || body.trim().is_empty() {return Err("文字段落版本不符".into());}
        chunks.push((page,body));
    }
    if chunks.is_empty() || index["chunks"]!=chunks.len() || hash(json!(chunks).to_string().as_bytes())!=fingerprint {
        return Err("PDF 正文已变化，请重新建立索引".into());
    }
    Ok(json!({"textFingerprint":fingerprint,"revision":revision,"indexedAt":at}))
}

impl Core {
    pub(super) fn capture_summary_proof(&self,args:&Value)->CoreResult<Value>{
        let paper=text(args,"paperId");let key=text(args,"attachmentKey");let sha=text(args,"sha256");
        checked_hash(sha)?;
        let workspace=workspace_id(&self.paths.root);
        if args["workspaceId"]!=workspace {return Err("工作区已变化".into());}
        let mut db=self.db.lock().map_err(|_|"工作区不可用")?;
        let tx=db.transaction().map_err(|_|"无法核验附件")?;
        local_paper(&tx,paper)?;
        let (version,root,size):(i64,String,u64)=tx.query_row(include_str!("summary_source.sql"),params![paper,key,sha],
            |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(|_|"没有匹配当前附件版本的总结意向")?;
        verify_attachment(&tx,paper,key,sha,version)?;
        if root!=format!("library/pdfs/{sha}") {return Err("受管内容引用不符".into());}
        files::verified_bytes(&self.paths.vault_dir.join(root),sha,size)?;
        let mut proof=verify_text(&tx,paper,key,sha)?;
        proof["workspaceId"]=json!(workspace);proof["paperId"]=json!(paper);
        proof["attachmentKey"]=json!(key);proof["sha256"]=json!(sha);proof["version"]=json!(version);
        if let Some(saved)=args.get("saved") {
            if saved["proof"]!=proof {return Err("已保存结果对应的文字版本已变化，请复核".into());}
            let raw:String=tx.query_row("SELECT data FROM summaries WHERE id=?1 AND paper_id=?2 AND attachment_key=?3 AND status='complete'",
                params![text(saved,"id"),paper,key],|r|r.get(0)).map_err(|_|"未查到完整总结")?;
            let result:Value=serde_json::from_str(&raw).map_err(|_|"总结记录损坏")?;
            if result["source"]["attachmentSha256"]!=sha || result["source"]["attachmentKey"]!=key || result["source"]["level"]!="fulltext-pdf-text"
                || result["runId"]!=saved["runId"] || result["readingPlan"]["fingerprint"]!=saved["plan"] || result["template"]["id"]!="builtin-quick" {
                return Err("总结来源与本次授权不一致".into());
            }
            if tx.execute("DELETE FROM local_capture_summary_pending WHERE paper_id=?1 AND attachment_key=?2 AND pdf_sha256=?3 AND state='awaiting_approval'",
                params![paper,key,sha]).map_err(|_|"无法完成总结意向")?!=1 {return Err("总结意向已变化".into());}
        }
        tx.commit().map_err(|_|"总结核对未提交")?;
        Ok(proof)
    }
}
