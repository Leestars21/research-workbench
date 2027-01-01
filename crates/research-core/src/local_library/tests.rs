//! Pending: compile/run in the integrator's isolated research-core tree.
use super::{import::import_batch, store, SCHEMA};
use crate::hash;
use rusqlite::Connection;
use serde_json::{json, Value};

fn db() -> Connection {
    let db=Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON; CREATE TABLE papers(id TEXT PRIMARY KEY,zotero_key TEXT NOT NULL DEFAULT '',doi TEXT NOT NULL DEFAULT '',title TEXT NOT NULL,normalized_title TEXT NOT NULL,metadata TEXT NOT NULL,triage TEXT NOT NULL DEFAULT 'Inbox',cached_at TEXT NOT NULL);").unwrap();
    db.execute_batch(SCHEMA).unwrap();
    db
}
fn input(source: &str,version: i64,title: &str) -> Value {
    let metadata=json!({"title":title,"doi":"10.5555/synthetic","authors":[{"literal":"Synthetic lab"}]});
    let raw=json!({"key":"ITEM1","version":version,"data":metadata}).to_string();
    json!({"contractVersion":1,"sourceId":source,"libraryIdentity":format!("synthetic-{source}"),"scope":"users/0","records":[{"sourceItemKey":"ITEM1","sourceVersion":version,"rawSha256":hash(raw.as_bytes()),"rawJson":raw,"metadata":metadata}]})
}
#[test]
fn source_identity_and_reimport_are_stable() {
    let mut db=db();
    let a=import_batch(&mut db,input("A",1,"Title")).unwrap();
    let b=import_batch(&mut db,input("B",1,"Title")).unwrap();
    assert_ne!(a["items"][0]["paperId"],b["items"][0]["paperId"]);
    let again=import_batch(&mut db,input("A",1,"Title")).unwrap();
    assert_eq!(again["items"][0]["state"],"unchanged");
    assert_eq!(again["items"][0]["paperId"],a["items"][0]["paperId"]);
    assert_eq!(store::list(&mut db,json!({})).unwrap()["total"],2);
}
#[test]
fn version_conflicts_and_hash_validation_are_enforced() {
    let mut db=db(); import_batch(&mut db,input("A",2,"Title")).unwrap();
    assert!(import_batch(&mut db,input("A",1,"Title")).unwrap_err().contains("SOURCE_VERSION_DOWNGRADE"));
    assert!(import_batch(&mut db,input("A",2,"Changed")).unwrap_err().contains("SOURCE_VERSION_CONFLICT"));
    let mut bad=input("A",3,"Title"); bad["records"][0]["rawSha256"]=json!("0".repeat(64));
    assert!(import_batch(&mut db,bad).unwrap_err().contains("RAW_HASH_MISMATCH"));
}
#[test]
fn metadata_refresh_preserves_user_organization() {
    let mut db=db(); let imported=import_batch(&mut db,input("A",1,"Title")).unwrap();
    let pid=imported["items"][0]["paperId"].as_str().unwrap();
    store::set_tags(&mut db,json!({"paperId":pid,"expectedRevision":1,"tags":["BNN","组会"]})).unwrap();
    let group=store::create_group(&db,json!({"name":"Group"})).unwrap();
    store::set_memberships(&mut db,json!({"paperId":pid,"expectedRevision":2,"groupIds":[group["id"]]})).unwrap();
    import_batch(&mut db,input("A",2,"New title")).unwrap();
    let detail=store::get(&mut db,&json!({"paperId":pid})).unwrap();
    assert_eq!(detail["userTags"].as_array().unwrap().len(),2);
    assert_eq!(detail["groupIds"][0],group["id"]);
    assert_eq!(store::list(&mut db,json!({"query":"组会"})).unwrap()["total"],1);
}
#[test]
fn stale_mutation_and_unknown_group_do_not_change_state() {
    let mut db=db(); let result=import_batch(&mut db,input("A",1,"Title")).unwrap();
    let pid=result["items"][0]["paperId"].as_str().unwrap();
    assert!(store::set_tags(&mut db,json!({"paperId":pid,"expectedRevision":9,"tags":["BNN"]})).is_err());
    assert!(store::set_memberships(&mut db,json!({"paperId":pid,"expectedRevision":1,"groupIds":["missing"]})).is_err());
    assert_eq!(store::get(&mut db,&json!({"paperId":pid})).unwrap()["revision"],1);
}
#[test]
fn contract_unknown_fields_and_page_bounds_are_rejected() {
    let mut db=db(); let mut bad=input("A",1,"Title"); bad["contractVersion"]=json!(2);
    assert!(import_batch(&mut db,bad).is_err());
    let mut bad=input("A",1,"Title"); bad["cookies"]=json!("no");
    assert!(import_batch(&mut db,bad).is_err());
    assert!(store::list(&mut db,json!({"limit":201})).is_err());
    assert!(store::list(&mut db,json!({"offset":-1})).is_err());
}
#[test]
fn transaction_rolls_back_new_row_when_later_origin_conflicts() {
    let mut db=db(); import_batch(&mut db,input("A",5,"Title")).unwrap();
    let mut mixed=input("A",1,"New");
    mixed["records"][0]["sourceItemKey"]=json!("ITEM2");
    mixed["records"].as_array_mut().unwrap().push(input("A",4,"Title")["records"][0].clone());
    assert!(import_batch(&mut db,mixed).is_err());
    assert_eq!(store::list(&mut db,json!({})).unwrap()["total"],1);
}
