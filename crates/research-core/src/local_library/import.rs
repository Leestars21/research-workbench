use super::{model::{ImportBatch, canonical}, new_id, sql};
use crate::{err, hash, normalized_doi, normalized_title, now, text, CoreResult};
use rusqlite::{named_params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};

// Caller owns the connection; all records commit together, never through save_paper.
pub(super) fn import_batch(db: &mut Connection, input: Value) -> CoreResult<Value> {
    if input.to_string().len()>1024*1024 { return Err("BATCH_TOO_LARGE".into()); }
    let batch: ImportBatch = serde_json::from_value(input).map_err(|e|err("INVALID_CONTRACT",e))?;
    batch.validate()?;
    let timestamp = now();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e|err("IMPORT_BEGIN",e))?;
    tx.execute(sql("source_bind"), named_params!{":source_id":batch.source_id,":library_identity":batch.library_identity,":scope":batch.scope}).map_err(|e|err("SOURCE_BIND",e))?;
    let mut items = Vec::new();
    for record in batch.records {
        let metadata_sha = hash(canonical(&record.metadata).to_string().as_bytes());
        let candidate_id = new_id("lib-paper");
        let changed: Option<(String,i64)> = tx.query_row(sql("origin_import"), named_params!{
            ":source_id":batch.source_id,":source_item_key":record.source_item_key,":paper_id":candidate_id,
            ":source_version":record.source_version,":raw_sha256":record.raw_sha256,
            ":metadata_sha256":metadata_sha,":raw_json":record.raw_json
        }, |r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(|e|err("ORIGIN_IMPORT",e))?;
        let Some((paper_id, origin_revision)) = changed else {
            let paper_id: String = tx.query_row(sql("origin_get"),named_params!{":source_id":batch.source_id,":source_item_key":record.source_item_key},|r|r.get(0)).map_err(|e|err("ORIGIN_READ",e))?;
            items.push(json!({"paperId":paper_id,"state":"unchanged"}));
            continue;
        };
        let doi = normalized_doi(text(&record.metadata,"doi"));
        let title = text(&record.metadata,"title").to_string();
        let search = format!("{} {} {} {}",title,doi,record.metadata["authors"],text(&record.metadata,"abstract")).to_lowercase();
        let mut paper = record.metadata;
        paper["id"] = json!(paper_id);
        paper["key"] = json!("");
        paper["doi"] = json!(doi);
        paper["source"] = json!("workbench-local-library");
        let metadata = paper.to_string();
        tx.execute(sql("paper_save"),named_params!{":paper_id":paper_id,":doi":doi,":title":title,":normalized_title":normalized_title(&title),":metadata":metadata,":timestamp":timestamp}).map_err(|e|err("PAPER_SAVE",e))?;
        tx.execute(sql("record_save"),named_params!{":paper_id":paper_id,":search_text":search,":timestamp":timestamp}).map_err(|e|err("RECORD_SAVE",e))?;
        tx.execute(sql("origin_archive"),named_params!{":source_id":batch.source_id,":source_item_key":record.source_item_key,":source_version":record.source_version,":raw_sha256":record.raw_sha256,":metadata_sha256":metadata_sha,":raw_json":record.raw_json,":metadata":metadata}).map_err(|e|err("ORIGIN_ARCHIVE",e))?;
        items.push(json!({"paperId":paper_id,"sourceItemKey":record.source_item_key,"state":if origin_revision==1{"created"}else{"updated"}}));
    }
    tx.commit().map_err(|e|err("IMPORT_COMMIT",e))?;
    Ok(json!({"contractVersion":1,"state":"committed","items":items}))
}
