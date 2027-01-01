use super::{model::{bounded, normalized_name}, new_id, sql};
use crate::{err, now, CoreResult};
use rusqlite::{named_params, Connection, OptionalExtension, TransactionBehavior};
use serde::Deserialize;
use serde_json::{json, Value};

fn decode<T: serde::de::DeserializeOwned>(args: Value) -> CoreResult<T> {
    serde_json::from_value(args).map_err(|e|err("INVALID_INPUT",e))
}
#[derive(Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
struct ListArgs {
    #[serde(default)] query: String,
    #[serde(default)] tag_id: String,
    #[serde(default)] group_id: String,
    #[serde(default)] include_descendants: bool,
    #[serde(default)] offset: u32,
    #[serde(default="page_size")] limit: u32,
}
fn page_size() -> u32 {50}

pub(super) fn list(db: &mut Connection, args: Value) -> CoreResult<Value> {
    let args: ListArgs = decode(args)?;
    if args.query.chars().count()>256 || args.tag_id.len()>256 || args.group_id.len()>256 || args.limit==0 || args.limit>200 || args.offset>1_000_000 {return Err("INVALID_PAGE".into());}
    let query = args.query.trim().to_lowercase();
    // Count and page use one read snapshot, even when another connection commits.
    let tx = db.transaction().map_err(|e|err("LIST_BEGIN",e))?;
    let params = named_params!{":query":query,":tag_id":args.tag_id,":group_id":args.group_id,":include_descendants":args.include_descendants};
    let total: i64 = tx.query_row(sql("records_count"),params,|r|r.get(0)).map_err(|e|err("LIST_COUNT",e))?;
    let mut stmt = tx.prepare(sql("records_list")).map_err(|e|err("LIST_PREPARE",e))?;
    let rows = stmt.query_map(named_params!{":query":query,":tag_id":args.tag_id,":group_id":args.group_id,":include_descendants":args.include_descendants,":limit":args.limit,":offset":args.offset},|r|Ok((r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,i64>(3)?))).map_err(|e|err("LIST_QUERY",e))?;
    let mut items = Vec::new();
    for row in rows {
        let (raw,status,revision) = row.map_err(|e|err("LIST_ROW",e))?;
        let mut paper: Value = serde_json::from_str(&raw).map_err(|e|err("METADATA_JSON",e))?;
        paper["status"] = json!(status); paper["revision"] = json!(revision); items.push(paper);
    }
    drop(stmt);
    tx.commit().map_err(|e|err("LIST_COMMIT",e))?;
    Ok(json!({"items":items,"total":total,"offset":args.offset,"limit":args.limit}))
}

pub(super) fn get(db: &mut Connection, args: &Value) -> CoreResult<Value> {
    let tx=db.transaction().map_err(|e|err("DETAIL_BEGIN",e))?;
    let result=get_in(&tx,args)?;
    tx.commit().map_err(|e|err("DETAIL_COMMIT",e))?;
    Ok(result)
}

fn get_in(db: &Connection, args: &Value) -> CoreResult<Value> {
    #[derive(Deserialize)]
    #[serde(rename_all="camelCase",deny_unknown_fields)]
    struct Args {paper_id: String}
    let args: Args = decode(args.clone())?;
    bounded(&args.paper_id,256,"paperId")?;
    let mut paper: Value = db.query_row(sql("record_get"),named_params!{":paper_id":args.paper_id},|r|{
        Ok(json!({"metadata":r.get::<_,String>(0)?,"status":r.get::<_,String>(1)?,"revision":r.get::<_,i64>(2)?,"origin":{"sourceId":r.get::<_,String>(3)?,"libraryIdentity":r.get::<_,String>(4)?,"scope":r.get::<_,String>(5)?,"sourceItemKey":r.get::<_,String>(6)?,"sourceVersion":r.get::<_,i64>(7)?,"rawSha256":r.get::<_,String>(8)?}}))
    }).optional().map_err(|e|err("RECORD_GET",e))?.ok_or("RECORD_NOT_FOUND")?;
    paper["metadata"] = serde_json::from_str(paper["metadata"].as_str().unwrap_or("")).map_err(|e|err("METADATA_JSON",e))?;
    let mut stmt = db.prepare(sql("tags_get")).map_err(|e|err("TAGS_GET",e))?;
    let tags = stmt.query_map(named_params!{":paper_id":args.paper_id},|r|Ok(json!({"id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?}))).map_err(|e|err("TAGS_GET",e))?.collect::<Result<Vec<_>,_>>().map_err(|e|err("TAGS_GET",e))?;
    paper["userTags"] = json!(tags);
    let mut stmt = db.prepare(sql("memberships_get")).map_err(|e|err("GROUPS_GET",e))?;
    let groups = stmt.query_map(named_params!{":paper_id":args.paper_id},|r|r.get::<_,String>(0)).map_err(|e|err("GROUPS_GET",e))?.collect::<Result<Vec<_>,_>>().map_err(|e|err("GROUPS_GET",e))?;
    paper["groupIds"] = json!(groups);
    Ok(paper)
}

fn cas(db: &Connection, paper_id: &str, expected: i64) -> CoreResult<i64> {
    bounded(paper_id,256,"paperId")?;
    if expected<1 {return Err("INVALID_REVISION".into());}
    db.query_row(sql("record_cas"),named_params!{":paper_id":paper_id,":expected_revision":expected,":timestamp":now()},|r|r.get(0)).optional().map_err(|e|err("RECORD_CAS",e))?.ok_or("REVISION_CONFLICT".into())
}

// Compare only selected origins. No raw snapshots or unrelated paper IDs leave the database.
pub(super) fn inspect_import(db: &mut Connection, args: Value) -> CoreResult<Value> {
    #[derive(Deserialize)]
    #[serde(rename_all="camelCase", deny_unknown_fields)]
    struct Selection { source_id: String, keys: Vec<String>, dois: Vec<String> }
    let selection: Selection = decode(args)?;
    bounded(&selection.source_id, 128, "sourceId")?;
    if !(1..=100).contains(&selection.keys.len()) || selection.dois.len() > 100 {
        return Err("INVALID_SELECTION".into());
    }
    let mut seen = std::collections::HashSet::new();
    for key in &selection.keys {
        bounded(key, 256, "sourceItemKey")?;
        if !seen.insert(key) { return Err("DUPLICATE_INPUT_KEY".into()); }
    }
    for doi in &selection.dois { bounded(doi, 2048, "doi")?; }
    let tx = db.transaction().map_err(|e| err("INSPECT_BEGIN", e))?;
    let source = &selection.source_id;
    let binding = tx.query_row(sql("import_binding"), named_params!{":source_id":source}, |r| {
        Ok(json!({"libraryIdentity":r.get::<_,String>(0)?,"scope":r.get::<_,String>(1)?}))
    }).optional().map_err(|e| err("INSPECT_BINDING", e))?;
    let mut matches = Vec::new();
    let mut other_dois = Vec::new();
    {
        let mut query = tx.prepare(sql("import_match")).map_err(|e| err("INSPECT_MATCH",e))?;
        for key in &selection.keys {
            let item = query.query_row(named_params!{":source_id":source,":item_key":key}, |r| {
                Ok(json!({"sourceItemKey":key,"paperId":r.get::<_,String>(0)?,"sourceVersion":r.get::<_,i64>(1)?,
                    "rawSha256":r.get::<_,String>(2)?,"metadataSha256":r.get::<_,String>(3)?,"revision":r.get::<_,i64>(4)?}))
            }).optional().map_err(|e| err("INSPECT_MATCH",e))?;
            if let Some(item) = item { matches.push(item); }
        }
        let keys = json!(selection.keys).to_string();
        let mut query = tx.prepare(sql("import_other_doi")).map_err(|e| err("INSPECT_DOI",e))?;
        for doi in &selection.dois {
            let found: bool = query.query_row(named_params!{":source_id":source,":keys":keys,":doi":doi}, |r| r.get(0))
                .map_err(|e| err("INSPECT_DOI",e))?;
            if found { other_dois.push(doi); }
        }
    }
    tx.commit().map_err(|e| err("INSPECT_COMMIT",e))?;
    Ok(json!({"sourceId":source,"binding":binding,"matches":matches,"otherDois":other_dois}))
}

pub(super) fn tags(db: &Connection, args: &Value) -> CoreResult<Value> {
    if !args.as_object().is_some_and(|fields| fields.is_empty()) {
        return Err("INVALID_INPUT: tags.list expects {}".into());
    }
    let mut stmt = db.prepare(sql("tags_list")).map_err(|e| err("TAGS_LIST", e))?;
    let items = stmt.query_map([], |row| {
        Ok(json!({"id":row.get::<_, String>(0)?, "name":row.get::<_, String>(1)?}))
    }).map_err(|e| err("TAGS_LIST", e))?
        .collect::<Result<Vec<_>, _>>().map_err(|e| err("TAGS_LIST", e))?;
    Ok(json!({"items":items}))
}

pub(super) fn set_tags(db: &mut Connection, args: Value) -> CoreResult<Value> {
    #[derive(Deserialize)]
    #[serde(rename_all="camelCase",deny_unknown_fields)]
    struct Args {paper_id: String,expected_revision: i64,tags: Vec<String>}
    let args: Args = decode(args)?;
    if args.tags.len()>100 {return Err("TOO_MANY_TAGS".into());}
    for name in &args.tags {bounded(name,128,"tag")?;}
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e|err("TAGS_BEGIN",e))?;
    let revision = cas(&tx,&args.paper_id,args.expected_revision)?;
    tx.execute(sql("tags_clear"),named_params!{":paper_id":args.paper_id}).map_err(|e|err("TAGS_CLEAR",e))?;
    for name in &args.tags {
        let tag_id: String = tx.query_row(sql("tag_upsert"),named_params!{":tag_id":new_id("lib-tag"),":name":name.trim(),":normalized_name":normalized_name(name)},|r|r.get(0)).map_err(|e|err("TAG_SAVE",e))?;
        tx.execute(sql("tag_assign"),named_params!{":paper_id":args.paper_id,":tag_id":tag_id}).map_err(|e|err("TAG_ASSIGN",e))?;
    }
    tx.commit().map_err(|e|err("TAGS_COMMIT",e))?;
    Ok(json!({"paperId":args.paper_id,"revision":revision}))
}

pub(super) fn set_memberships(db: &mut Connection, args: Value) -> CoreResult<Value> {
    #[derive(Deserialize)]
    #[serde(rename_all="camelCase",deny_unknown_fields)]
    struct Args {paper_id: String,expected_revision: i64,group_ids: Vec<String>}
    let args: Args = decode(args)?;
    if args.group_ids.len()>100 {return Err("TOO_MANY_GROUPS".into());}
    for group in &args.group_ids {bounded(group,256,"groupId")?;}
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e|err("GROUPS_BEGIN",e))?;
    let revision = cas(&tx,&args.paper_id,args.expected_revision)?;
    tx.execute(sql("memberships_clear"),named_params!{":paper_id":args.paper_id}).map_err(|e|err("GROUPS_CLEAR",e))?;
    for group in &args.group_ids {
        tx.execute(sql("membership_add"),named_params!{":paper_id":args.paper_id,":group_id":group}).map_err(|e|err("GROUP_ASSIGN",e))?;
    }
    tx.commit().map_err(|e|err("GROUPS_COMMIT",e))?;
    Ok(json!({"paperId":args.paper_id,"revision":revision}))
}

pub(super) fn create_group(db: &Connection, args: Value) -> CoreResult<Value> {
    #[derive(Deserialize)]
    #[serde(rename_all="camelCase",deny_unknown_fields)]
    struct Args {name: String,#[serde(default)] parent_id: Option<String>}
    let args: Args = decode(args)?;
    bounded(&args.name,128,"name")?;
    if let Some(parent) = &args.parent_id {bounded(parent,256,"parentId")?;}
    let group_id = new_id("lib-group");
    db.execute(sql("group_create"),named_params!{":group_id":group_id,":name":args.name.trim(),":parent_id":args.parent_id}).map_err(|e|err("GROUP_CREATE",e))?;
    Ok(json!({"id":group_id,"name":args.name.trim(),"parentId":args.parent_id,"revision":1}))
}

pub(super) fn move_group(db: &Connection, args: Value) -> CoreResult<Value> {
    #[derive(Deserialize)]
    #[serde(rename_all="camelCase",deny_unknown_fields)]
    struct Args {group_id: String,parent_id: Option<String>,expected_revision: i64}
    let args: Args = decode(args)?;
    bounded(&args.group_id,256,"groupId")?;
    if args.expected_revision<1 {return Err("INVALID_REVISION".into());}
    if let Some(parent) = &args.parent_id {bounded(parent,256,"parentId")?;}
    let revision: i64 = db.query_row(sql("group_move"),named_params!{":group_id":args.group_id,":parent_id":args.parent_id,":expected_revision":args.expected_revision},|r|r.get(0)).optional().map_err(|e|err("GROUP_MOVE",e))?.ok_or("REVISION_CONFLICT")?;
    Ok(json!({"id":args.group_id,"revision":revision}))
}

pub(super) fn groups(db: &Connection) -> CoreResult<Value> {
    let mut stmt = db.prepare(sql("groups_list")).map_err(|e|err("GROUPS_LIST",e))?;
    let items = stmt.query_map([],|r|Ok(json!({"id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,"parentId":r.get::<_,Option<String>>(2)?,"revision":r.get::<_,i64>(3)?}))).map_err(|e|err("GROUPS_LIST",e))?.collect::<Result<Vec<_>,_>>().map_err(|e|err("GROUPS_LIST",e))?;
    Ok(json!({"items":items}))
}
