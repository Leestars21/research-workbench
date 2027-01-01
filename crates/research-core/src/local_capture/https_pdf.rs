//! Narrow bridge from a persisted web capture to the existing PDF preview and confirm flow.
use super::{capture, checked_hash, files, local_paper, net_pdf, preview, put_preview, sql, token};
use base64::Engine;
use crate::{hash, text, workspace_id, Core, CoreResult};
use rusqlite::{named_params, params, Connection, TransactionBehavior};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;
use url::Url;

#[derive(Deserialize)]
#[serde(rename_all="camelCase", deny_unknown_fields)]
struct List { paper_id: String }

#[derive(Deserialize)]
#[serde(rename_all="camelCase", deny_unknown_fields)]
struct Approval {
    token: String, paper_id: String, expected_sha256: String, source_url: String,
    approved: bool, legal_access_confirmed: bool, license_status: String,
}

fn origin(db: &Connection, workspace: &str, paper: &str) -> CoreResult<(String,String,Value)> {
    local_paper(db,paper)?;
    let (raw,sha,key): (String,String,String) = db.query_row(include_str!("https_origin.sql"),
        params![paper,format!("web-capture:{workspace}"),workspace], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)))
        .map_err(|_| "该文献没有当前工作区可核对的网页来源")?;
    let value = capture(&raw)?;
    if hash(raw.as_bytes()) != sha || text(&value,"captureId") != key ||
        value["collection"]["method"] != "activeTab-main-frame" {
        return Err("网页来源已变化，请重新核对".into());
    }
    Ok((raw,sha,value))
}

fn selection(value: &Value, source: &str) -> CoreResult<Url> {
    let input = &value["input"];
    let page = Url::parse(text(input,"pageUrl")).map_err(|_| "页面地址无效")?;
    if !page.username().is_empty() || page.password().is_some() || page.query().is_some() || page.fragment().is_some() {
        return Err("采集页面含凭据或额外参数".into());
    }
    let url = net_pdf::approved_url(source,&page)?;
    let listed = value["result"]["pdfCandidates"].as_array().into_iter().flatten()
        .any(|c| text(c,"url") == source && c["verification"] == "syntax-only");
    let in_input = input["meta"].as_array().into_iter().flatten().any(|entry| {
        let raw = text(entry,"content");
        matches!(text(entry,"name"),"citation_pdf_url" | "citation_pdflink") &&
            net_pdf::from_meta(&page,raw).is_ok_and(|candidate| candidate == url)
    });
    if !listed || !in_input { return Err("所选链接不属于这条题录的采集来源".into()); }
    Ok(url)
}

fn consume(db: &mut Connection, ws: &str, req: &Approval) -> CoreResult<(Url,i64)> {
    if !req.approved || !req.legal_access_confirmed || !matches!(req.license_status.as_str(),"open-access"|"authorized-copy") {
        return Err("须逐条批准并确认有权保存此 PDF".into());
    }
    checked_hash(&req.expected_sha256)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_| "无法核对单次批准")?;
    let saved = preview(&tx,&req.token,"capture",ws)?;
    if saved["purpose"] != "https-source" || text(&saved,"paperId") != req.paper_id ||
        text(&saved,"sha256") != req.expected_sha256 { return Err("批准与文献或来源不符".into()); }
    let expires = saved["expiresAt"].as_i64().ok_or("缺少批准期限")?;
    let (_,sha,value) = origin(&tx,ws,&req.paper_id)?;
    if sha != req.expected_sha256 { return Err("来源已更新，需重新批准".into()); }
    let url = selection(&value,&req.source_url)?;
    if expires <= super::millis() || tx.execute(sql("preview_delete"),named_params!{":token":req.token})
        .map_err(|_| "批准核销失败")? != 1 { return Err("批准已过期或已使用".into()); }
    tx.commit().map_err(|_| "单次批准未能核销")?;
    Ok((url,expires))
}

impl Core {
    pub(super) fn pdf_sources(&self,args: &Value) -> CoreResult<Value> {
        let req:List = serde_json::from_value(args.clone()).map_err(|_| "仅接受已选文献身份")?;
        self.capture_maintenance()?;
        let ws = workspace_id(&self.paths.root);
        let db = self.db.lock().map_err(|_| "工作区不可用")?;
        let (raw,sha,_) = origin(&db,&ws,&req.paper_id)?;
        let key = token();
        let expires = super::millis()+15*60*1000;
        // A metadata-only selection uses the existing expiring preview store and cancellation API.
        put_preview(&db,&key,"capture",&json!({"purpose":"https-source","workspaceId":ws,
            "paperId":req.paper_id,"sha256":sha,"expiresAt":expires}))?;
        Ok(json!({"token":key,"paperId":req.paper_id,"sha256":sha,"raw":raw,"expiresAt":expires}))
    }

    pub(super) fn pdf_stage_https(&self,args: &Value) -> CoreResult<Value> {
        let req:Approval = serde_json::from_value(args.clone()).map_err(|_| "来源批准参数无效")?;
        let ws = workspace_id(&self.paths.root);
        let (url,expires) = {
            let mut db = self.db.lock().map_err(|_| "工作区不可用")?;
            consume(&mut db,&ws,&req)?
        };
        // No database lock during DNS, TLS or the response stream. Never retry a spent grant.
        let key = token();
        let staging = files::stage_path(&self.paths.vault_dir,&key);
        let fetched = files::write_stage(&staging,|output| {
            let left = expires - super::millis();
            if left <= 0 { return Err("本次批准已过期".into()); }
            net_pdf::fetch(&url,output,Duration::from_millis(left as u64))
        })?;
        let result = (|| {
            let encoded = super::STANDARD.encode(files::verified_bytes(&staging,&fetched.sha,fetched.bytes)?);
            let db = self.db.lock().map_err(|_| "工作区不可用")?;
            let (_,current,_) = origin(&db,&ws,&req.paper_id)?;
            if current != req.expected_sha256 || workspace_id(&self.paths.root) != ws || super::millis() >= expires {
                return Err("工作区、来源或批准期限已变化".into());
            }
            let provenance = json!({"sourceKind":"https","requestedUrl":url.as_str(),"sourceUrl":fetched.final_url.as_str(),
                "redirects":fetched.redirects,"captureSha256":current,"licenseStatus":req.license_status,
                "approvedGrantId":req.token,"legalAccessConfirmed":true});
            let mut data = json!({"workspaceId":ws,"paperId":req.paper_id,"sha256":fetched.sha,"bytes":fetched.bytes,
                "originalName":"document.pdf","provenance":provenance});
            put_preview(&db,&key,"pdf",&data)?;
            data["token"]=json!(key);
            data["base64"]=Value::String(encoded);
            Ok(data)
        })();
        if result.is_err() { files::remove_owned_stage(&staging)?; }
        result
    }
}
