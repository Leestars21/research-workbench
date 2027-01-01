//! Synthetic integration tests for local records, migrations, previews and managed PDFs.
use crate::{hash, local_library, text, Core, SCHEMA_VERSION};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::{Path, PathBuf}};

fn batch(source: &str, version: i64, title: &str, doi: &str) -> Value {
    let metadata = json!({
        "title":title, "doi":doi, "itemType":"journalArticle",
        "authors":[{"lastName":"合成","firstName":"作者"}], "year":2026,
        "abstract":"PRIVATE_ABSTRACT_SENTINEL", "privateMarker":"PRIVATE_VALUE_SENTINEL"
    });
    let raw = json!({"data":metadata,"version":version}).to_string();
    json!({"contractVersion":1,"sourceId":source,"libraryIdentity":format!("synthetic-{source}"),"scope":"users/0",
        "records":[{"sourceItemKey":"ITEM1","sourceVersion":version,"rawSha256":hash(raw.as_bytes()),"rawJson":raw,"metadata":metadata}]})
}

fn import(core: &Core, source: &str, version: i64, title: &str, doi: &str) -> String {
    core.call("localLibrary.import", batch(source,version,title,doi)).unwrap()["items"][0]["paperId"].as_str().unwrap().into()
}

fn detail(core: &Core, paper_id: &str) -> Value {
    core.call("localLibrary.record.get", json!({"paperId":paper_id})).unwrap()
}

fn files(root: &Path) -> BTreeMap<PathBuf, String> {
    fn visit(base: &Path, path: &Path, result: &mut BTreeMap<PathBuf, String>) {
        for entry in fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {visit(base,&path,result);} else {
                let relative = path.strip_prefix(base).unwrap();
                // SQLite read transactions update SHM reader slots. Keep the file inventory,
                // but compare durable database/WAL and export bytes rather than volatile locks.
                let fingerprint = if relative == Path::new("workbench.sqlite-shm") {
                    "sqlite-shared-memory-reader-state".into()
                } else {hash(&fs::read(&path).unwrap())};
                result.insert(relative.into(),fingerprint);
            }
        }
    }
    let mut result = BTreeMap::new();
    visit(root,root,&mut result);
    result
}

fn schema_six(root: &Path) {
    fs::create_dir_all(root).unwrap();
    let db = Connection::open(root.join("workbench.sqlite")).unwrap();
    db.execute_batch(include_str!("../tests/fixtures/schema-6-before-local-library.sql")).unwrap();
    db.execute("INSERT INTO papers(id,title,normalized_title,metadata,cached_at) VALUES('legacy-sentinel','Synthetic legacy','syntheticlegacy','{\"id\":\"legacy-sentinel\",\"title\":\"Synthetic legacy\"}','old')",[]).unwrap();
}

#[test]
fn local_library_core_dispatch_preserves_source_identity_and_reimport() {
    let (_temporary,core) = crate::test_support::core();
    let a = import(&core,"source-A",1,"Same title","10.5555/synthetic");
    let b = import(&core,"source-B",1,"Same title","10.5555/synthetic");
    assert_ne!(a,b);
    let again = core.call("localLibrary.import",batch("source-A",1,"Same title","10.5555/synthetic")).unwrap();
    assert_eq!(again["items"][0]["state"],"unchanged");
    assert_eq!(again["items"][0]["paperId"],a);
    assert_eq!(core.call("localLibrary.records.list",json!({})).unwrap()["total"],2);
    assert!(core.call("localLibrary.unknown",json!({})).is_err());
}

#[test]
fn local_library_zotero_inspect_is_scoped_read_only_and_tracks_cas() {
    let (_temporary, core) = crate::test_support::core();
    let a = import(&core, "source-A", 7, "A", "10.5555/joint");
    let other = import(&core, "source-B", 9, "PRIVATE_OTHER", "10.5555/joint");
    let args = json!({"sourceId":"source-A","keys":["ITEM1","ITEM2"],"dois":["10.5555/joint","10.5555/none"]});
    let inspect = || core.call("localLibrary.import.inspect", args.clone()).unwrap();
    let first = inspect();
    assert_eq!(first["binding"]["libraryIdentity"],"synthetic-source-A");
    assert_eq!(first["matches"].as_array().unwrap().len(),1);
    assert_eq!(first["matches"][0]["paperId"],a);
    assert_eq!(first["matches"][0]["sourceVersion"],7);
    assert_eq!(first["matches"][0]["revision"],1);
    assert_eq!(first["otherDois"],json!(["10.5555/joint"]));
    for private in [other.as_str(),"PRIVATE_","rawJson","abstract"] {assert!(!first.to_string().contains(private));}
    core.call("localLibrary.tags.set",json!({"paperId":a,"expectedRevision":1,"tags":["A"]})).unwrap();
    core.db.lock().unwrap().pragma_update(None,"query_only",true).unwrap();
    assert_eq!(inspect()["matches"][0]["revision"],2);
    assert!(core.call("localLibrary.import.inspect",json!({"sourceId":"source-A","keys":["ITEM1","ITEM1"],"dois":[]})).is_err());
    assert!(core.call("localLibrary.import.inspect",json!({"sourceId":"source-A","keys":["ITEM1"],"dois":[],"workspaceId":"wrong"})).is_err());
}

#[test]
fn local_library_tag_catalog_is_read_only_and_uses_live_ids() {
    let (_temporary, core) = crate::test_support::core();
    let list = || core.call("localLibrary.tags.list", json!({})).unwrap()["items"].clone();
    assert_eq!(list(), json!([]));
    let a = import(&core, "source-A", 1, "Same title", "");
    let b = import(&core, "source-B", 1, "Same title", "");
    core.call("localLibrary.tags.set", json!({"paperId":a,"expectedRevision":1,"tags":["BNN","unused"]})).unwrap();
    core.call("localLibrary.tags.set", json!({"paperId":b,"expectedRevision":1,"tags":["bnn","参数可辨识"]})).unwrap();
    let bnn = detail(&core, &a)["userTags"][0].clone();
    assert_eq!(list().as_array().unwrap().len(), 3);
    core.call("localLibrary.tags.set", json!({"paperId":a,"expectedRevision":2,"tags":[]})).unwrap();
    core.db.lock().unwrap().pragma_update(None, "query_only", true).unwrap();
    let before = core.db.lock().unwrap().total_changes();
    assert_eq!(list(), detail(&core, &b)["userTags"]);
    assert_eq!(list()[0], bnn);
    let page = core.call("localLibrary.records.list", json!({"tagId":bnn["id"]})).unwrap();
    assert_eq!(page["total"], 1);
    assert_eq!(page["items"][0]["id"], b);
    assert!(core.call("localLibrary.tags.list", json!({"workspaceId":"other"})).is_err());
    assert_eq!(core.db.lock().unwrap().total_changes(), before);
}

#[test]
fn local_library_core_organization_cas_and_refresh_keep_user_data() {
    let (_temporary,core) = crate::test_support::core();
    let pid = import(&core,"source-A",1,"Before","");
    let parent = core.call("localLibrary.groups.create",json!({"name":"Parent"})).unwrap();
    let child = core.call("localLibrary.groups.create",json!({"name":"Child","parentId":parent["id"]})).unwrap();
    core.call("localLibrary.tags.set",json!({"paperId":pid,"expectedRevision":1,"tags":["组会","BNN"]})).unwrap();
    core.call("localLibrary.memberships.set",json!({"paperId":pid,"expectedRevision":2,"groupIds":[child["id"]]})).unwrap();
    assert!(core.call("localLibrary.tags.set",json!({"paperId":pid,"expectedRevision":1,"tags":[]})).is_err());
    assert!(core.call("localLibrary.groups.move",json!({"groupId":parent["id"],"parentId":child["id"],"expectedRevision":1})).is_err());
    core.call("localLibrary.groups.move",json!({"groupId":child["id"],"parentId":null,"expectedRevision":1})).unwrap();
    core.call("localLibrary.groups.move",json!({"groupId":child["id"],"parentId":parent["id"],"expectedRevision":2})).unwrap();
    core.db.lock().unwrap().execute("UPDATE papers SET triage='Read' WHERE id=?1",[&pid]).unwrap();
    assert_eq!(import(&core,"source-A",2,"After",""),pid);
    let saved = detail(&core,&pid);
    assert_eq!(saved["metadata"]["title"],"After");
    assert_eq!(saved["status"],"Read");
    assert_eq!(saved["userTags"].as_array().unwrap().len(),2);
    assert_eq!(saved["groupIds"][0],child["id"]);
    assert_eq!(core.call("localLibrary.groups.list",json!({})).unwrap()["items"].as_array().unwrap().len(),2);
    assert_eq!(core.call("localLibrary.records.list",json!({"groupId":parent["id"],"includeDescendants":true,"query":"组会"})).unwrap()["total"],1);
}

#[test]
fn local_library_core_previews_three_formats_without_writes_or_private_fields() {
    let (temporary,core) = crate::test_support::core();
    let a = import(&core,"source-A",1,"Synthetic A","10.5555/synthetic");
    let b = import(&core,"source-B",1,"Synthetic B","10.5555/synthetic");
    // Enforce read-only SQL while exercising the real registered preview operations.
    core.db.lock().unwrap().pragma_update(None,"query_only",true).unwrap();
    let before_files = files(temporary.path());
    let before_changes = core.db.lock().unwrap().total_changes();
    for format in ["ris","bibtex","csl-json"] {
        let request = json!({"contractVersion":1,"format":format,"selectedIds":[b,a,b]});
        let output = core.call("localLibrary.export.preview",request.clone()).unwrap();
        assert_eq!(output["selectedIds"],json!([b,a]));
        assert_eq!(output["duplicateSelectedIds"],json!([b]));
        assert_eq!(output["contentSha256"],hash(text(&output,"content").as_bytes()));
        assert_eq!(output,core.call("localLibrary.export.preview",request).unwrap());
        assert!(!output.to_string().contains("PRIVATE_"));
        assert!(!output.to_string().contains("privateMarker"));
        assert!(!output["losses"].as_array().unwrap().is_empty());
        if format=="csl-json" {
            let items: Value = serde_json::from_str(text(&output,"content")).unwrap();
            assert_eq!(items[0]["id"],b);
            assert_eq!(items[1]["id"],a);
        }
    }
    assert_eq!(core.db.lock().unwrap().total_changes(),before_changes);
    assert_eq!(files(temporary.path()),before_files);
}

#[test]
fn local_library_core_export_rejects_nonlocal_unknown_and_path_inputs() {
    let (temporary,core) = crate::test_support::core();
    let legacy = core.save_paper(json!({"title":"Legacy","doi":"10.5555/legacy"})).unwrap();
    let before = files(temporary.path());
    let changes = core.db.lock().unwrap().total_changes();
    for selected in [json!([legacy["id"]]),json!(["missing"]),json!(["../private"]),json!([])] {
        assert!(core.call("localLibrary.export.preview",json!({"contractVersion":1,"format":"ris","selectedIds":selected})).is_err());
    }
    assert!(core.call("localLibrary.export.preview",json!({"contractVersion":1,"format":"ris","selectedIds":["missing"],"path":"private"})).is_err());
    assert_eq!(core.db.lock().unwrap().total_changes(),changes);
    assert_eq!(files(temporary.path()),before);
}

#[test]
fn local_library_core_legacy_save_skips_owned_doi_and_title_rows() {
    let (_temporary,core) = crate::test_support::core();
    for doi in ["10.5555/owned",""] {
        let title = format!("Synthetic owned {doi}");
        let pid = import(&core,&format!("source-{}",hash(title.as_bytes())),1,&title,doi);
        let before = detail(&core,&pid);
        let legacy = core.save_paper(json!({"title":title,"doi":doi})).unwrap();
        assert_ne!(legacy["id"],pid);
        assert_eq!(detail(&core,&pid),before);
    }
}

#[test]
fn local_library_core_zotero_save_skips_owned_doi_and_title_rows() {
    let (_temporary,core) = crate::test_support::core();
    for (doi,key) in [("10.5555/owned","SYNTH001"),("","SYNTH002")] {
        let title = format!("Synthetic Zotero {key}");
        let pid = import(&core,key,1,&title,doi);
        let before = detail(&core,&pid);
        let saved = {
            let mut db = core.db.lock().unwrap();
            let tx = db.transaction().unwrap();
            let saved = crate::zotero::save_zotero_paper_in(&tx,json!({"key":key,"title":title,"doi":doi,"version":1})).unwrap();
            tx.commit().unwrap();
            saved
        };
        assert_ne!(saved["id"],pid);
        assert_eq!(detail(&core,&pid),before);
    }
}

#[test]
fn local_library_core_old_doi_upgrade_and_stale_zotero_version_stay_compatible() {
    let (_temporary,core) = crate::test_support::core();
    let legacy = core.save_paper(json!({"title":"Legacy","doi":"10.5555/legacy"})).unwrap();
    let pid = text(&legacy,"id");
    let db = core.db.lock().unwrap();
    let saved = crate::zotero::save_zotero_paper_in(&db,json!({"key":"SYNTH003","title":"New title","doi":"10.5555/legacy","version":5})).unwrap();
    assert_eq!(text(&saved,"id"),pid);
    let stale = crate::zotero::save_zotero_paper_in(&db,json!({"key":"SYNTH003","title":"Stale title","doi":"10.5555/legacy","version":4})).unwrap();
    assert_eq!(stale["title"],"New title");
}

#[test]
fn local_library_core_import_conflict_rolls_back_the_whole_batch() {
    let (_temporary,core) = crate::test_support::core();
    let pid = import(&core,"source-A",5,"Existing","");
    let before = detail(&core,&pid);
    let mut mixed = batch("source-A",1,"New item","");
    mixed["records"][0]["sourceItemKey"] = json!("ITEM2");
    mixed["records"].as_array_mut().unwrap().push(batch("source-A",4,"Stale","")["records"][0].clone());
    assert!(core.call("localLibrary.import",mixed).unwrap_err().contains("SOURCE_VERSION_DOWNGRADE"));
    assert_eq!(core.call("localLibrary.records.list",json!({})).unwrap()["total"],1);
    assert_eq!(detail(&core,&pid),before);
}

#[test]
fn local_library_core_schema_six_upgrade_keeps_verified_backup_and_reopens_once() {
    let temporary = tempfile::tempdir().unwrap();
    schema_six(temporary.path());
    let core = Core::open(temporary.path()).unwrap();
    assert_eq!(SCHEMA_VERSION,8);
    assert_eq!(core.call("status",json!({})).unwrap()["schemaVersion"],SCHEMA_VERSION);
    assert_eq!(core.call("paper.get",json!({"paperId":"legacy-sentinel"})).unwrap()["title"],"Synthetic legacy");
    let backups = core.call("backup.list",json!({})).unwrap();
    assert_eq!(backups["items"].as_array().unwrap().len(),1);
    let path = PathBuf::from(backups["items"][0]["path"].as_str().unwrap());
    let snapshot = Connection::open_with_flags(path.join("workbench.sqlite"),rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(snapshot.query_row("PRAGMA user_version",[],|r|r.get::<_,i64>(0)).unwrap(),6);
    assert_eq!(snapshot.query_row("PRAGMA integrity_check",[],|r|r.get::<_,String>(0)).unwrap(),"ok");
    assert_eq!(snapshot.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name='library_records'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    drop(snapshot);
    drop(core);
    let reopened = Core::open(temporary.path()).unwrap();
    assert_eq!(reopened.call("backup.list",json!({})).unwrap()["items"].as_array().unwrap().len(),1);
    assert!(local_library::schema_complete(&reopened.db.lock().unwrap()).unwrap());
}

#[test]
fn joint_schema_seven_backup_precedes_capture_tables_and_keeps_owned_paper() {
    let (temporary, core) = crate::test_support::core();
    let id = import(&core, "joint-source", 1, "Owned before upgrade", "10.1234/joint");
    core.db.lock().unwrap().execute_batch("
        DROP TABLE local_capture_summary_pending;
        DROP TABLE local_capture_versions;
        DROP TABLE local_capture_blobs;
        DROP TABLE local_capture_previews;
        PRAGMA user_version=7;
    ").unwrap();
    drop(core);
    let reopened = Core::open(temporary.path()).unwrap();
    let backups = reopened.call("backup.list", json!({})).unwrap();
    assert_eq!(backups["items"].as_array().unwrap().len(), 1);
    let path = PathBuf::from(backups["items"][0]["path"].as_str().unwrap());
    let snapshot = Connection::open_with_flags(path.join("workbench.sqlite"), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(snapshot.query_row("PRAGMA user_version", [], |r| r.get::<_,i64>(0)).unwrap(), 7);
    assert!(!crate::local_capture::schema_complete(&snapshot).unwrap());
    assert!(crate::retained_managed_trees(&snapshot).unwrap().is_empty());
    assert!(crate::local_capture::schema_complete(&reopened.db.lock().unwrap()).unwrap());
    assert_eq!(reopened.call("paper.get", json!({"paperId":id})).unwrap()["title"], "Owned before upgrade");
    assert_eq!(reopened.call("status", json!({})).unwrap()["schemaVersion"], 8);
}

#[test]
fn joint_capture_export_and_restored_reader_keep_exact_identity() {
    let (temporary, core) = crate::test_support::core();
    let source = temporary.path().join("private-synthetic.rwb-capture.json");
    let raw = json!({
        "format":"research-workbench.capture", "schemaVersion":1, "requiresReview":true,
        "captureId":"924e3137-d344-4674-8c55-c2f111111111", "capturedAt":"2026-12-30T04:00:00.000Z",
        "producer":{"normalizerSha256":"AC10049418138A4F4CE256A8AEE7AD34A208AFAC348140CC395D7A2941C75089"},
        "collection":{"method":"activeTab-main-frame","warnings":[]},
        "input":{"documentTitle":"PRIVATE_RAW_MARKER"},
        "result":{"csl":{"title":"Joint synthetic record", "DOI":"10.1234/joint"}}
    }).to_string();
    fs::write(&source, &raw).unwrap();
    let preview = core.call("localLibrary.capture.preview", json!({"path":source})).unwrap();
    let saved = core.call("localLibrary.capture.confirm", json!({
        "token":preview["token"],"expectedSha256":preview["sha256"],"confirmed":true,
        "metadata":{"title":"Joint synthetic record","doi":"10.1234/joint"}
    })).unwrap();
    let id = text(&saved["items"][0], "paperId");
    assert!(!id.is_empty());
    core.call("localLibrary.capture.cancel", json!({"token":preview["token"]})).unwrap();
    let pdf = temporary.path().join("private-synthetic.pdf");
    fs::write(&pdf, b"%PDF-1.7\n% synthetic\n%%EOF\n").unwrap();
    let staged = core.call("localLibrary.pdf.stage", json!({"paperId":id,"path":pdf})).unwrap();
    let bound = core.call("localLibrary.pdf.confirm", json!({
        "token":staged["token"],"expectedSha256":staged["sha256"],"confirmed":true,
        "pageCount":1,"summaryRequested":true
    })).unwrap();
    let attachment = text(&bound, "attachmentKey");
    let pending = core.call("localLibrary.summary.refresh", json!({"id":format!("summary-pending-{attachment}")})).unwrap();
    assert_eq!(pending["approvedForEgress"], false);
    assert_eq!(pending["state"], "awaiting_text");
    for format in ["ris", "bibtex", "csl-json"] {
        let output = core.call("localLibrary.export.preview", json!({"contractVersion":1,"format":format,"selectedIds":[id]})).unwrap();
        assert!(text(&output,"content").contains("Joint synthetic record"));
        for private in ["PRIVATE_RAW_MARKER", "private-synthetic", attachment, text(&staged,"sha256")] {
            assert!(!output.to_string().contains(private));
        }
    }
    assert!(core.call("reader.load",json!({"paperId":id,"path":pdf})).is_err());
    let backup = core.call("backup",json!({})).unwrap();
    let restored = core.call("backup.restore",json!({"path":backup["path"],"confirmed":true})).unwrap();
    let before = PathBuf::from(text(&restored,"beforeRestoreBackup"));
    let manifest:Value = serde_json::from_slice(&fs::read(before.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["pdfCopied"],true);
    let opened = core.call("reader.load", json!({"paperId":id,"attachmentKey":attachment})).unwrap();
    assert_eq!(opened["sha256"], staged["sha256"]);
    assert_eq!(opened["paperId"],id);
}

#[test]
fn joint_current_snapshot_refuses_missing_capture_storage() {
    let (_temporary, core) = crate::test_support::core();
    let db = core.db.lock().unwrap();
    db.execute_batch("DROP TABLE local_capture_blobs").unwrap();
    assert!(crate::retained_managed_trees(&db).is_err());
}

#[test]
fn local_library_core_schema_upgrade_failure_rolls_back_ddl_and_version() {
    let temporary = tempfile::tempdir().unwrap();
    schema_six(temporary.path());
    {
        let db = Connection::open(temporary.path().join("workbench.sqlite")).unwrap();
        db.execute_batch("CREATE VIEW library_tags AS SELECT id FROM papers;").unwrap();
    }
    assert!(Core::open(temporary.path()).is_err());
    let db = Connection::open(temporary.path().join("workbench.sqlite")).unwrap();
    assert_eq!(db.query_row("PRAGMA user_version",[],|r|r.get::<_,i64>(0)).unwrap(),6);
    assert_eq!(db.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name='library_sources'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    assert_eq!(db.query_row("SELECT title FROM papers WHERE id='legacy-sentinel'",[],|r|r.get::<_,String>(0)).unwrap(),"Synthetic legacy");
}

#[test]
fn local_library_core_missing_protection_trigger_is_backed_up_and_repaired() {
    let (temporary,core) = crate::test_support::core();
    core.db.lock().unwrap().execute_batch("DROP TRIGGER library_origin_version;").unwrap();
    assert!(!local_library::schema_complete(&core.db.lock().unwrap()).unwrap());
    drop(core);
    let reopened = Core::open(temporary.path()).unwrap();
    assert!(local_library::schema_complete(&reopened.db.lock().unwrap()).unwrap());
    assert_eq!(reopened.call("backup.list",json!({})).unwrap()["items"].as_array().unwrap().len(),1);
}

#[test]
fn local_library_core_changed_trigger_definition_is_refused() {
    let (temporary,core) = crate::test_support::core();
    core.db.lock().unwrap().execute_batch("DROP TRIGGER library_origin_version; CREATE TRIGGER library_origin_version BEFORE UPDATE ON library_origins BEGIN SELECT 1; END;").unwrap();
    drop(core);
    assert!(Core::open(temporary.path()).is_err());
    let db = Connection::open(temporary.path().join("workbench.sqlite")).unwrap();
    assert_eq!(db.query_row("PRAGMA user_version",[],|r|r.get::<_,i64>(0)).unwrap(),SCHEMA_VERSION);
    assert!(!local_library::schema_complete(&db).unwrap());
}

#[test]
fn local_library_core_future_schema_is_refused_before_migration() {
    let temporary = tempfile::tempdir().unwrap();
    schema_six(temporary.path());
    {
        let db = Connection::open(temporary.path().join("workbench.sqlite")).unwrap();
        db.pragma_update(None,"user_version",SCHEMA_VERSION + 1).unwrap();
    }
    assert!(Core::open(temporary.path()).is_err());
    let db = Connection::open(temporary.path().join("workbench.sqlite")).unwrap();
    assert_eq!(db.query_row("PRAGMA user_version",[],|r|r.get::<_,i64>(0)).unwrap(),SCHEMA_VERSION + 1);
}

#[test]
fn local_library_core_sql_triggers_protect_source_origin_version_and_cycles() {
    let (_temporary,core) = crate::test_support::core();
    let pid = import(&core,"source-A",2,"Title","");
    let db = core.db.lock().unwrap();
    assert!(db.execute("UPDATE library_sources SET scope='groups/1' WHERE source_id='source-A'",[]).is_err());
    assert!(db.execute("UPDATE library_origins SET source_item_key='OTHER' WHERE paper_id=?1",[&pid]).is_err());
    assert!(db.execute("UPDATE library_origins SET source_version=1 WHERE paper_id=?1",[&pid]).is_err());
    assert!(db.execute("UPDATE library_origins SET raw_sha256=?1 WHERE paper_id=?2",params!["0".repeat(64),pid]).is_err());
    assert!(db.execute("UPDATE library_origins SET metadata_sha256=?1 WHERE paper_id=?2",params!["0".repeat(64),pid]).is_err());
    db.execute_batch("INSERT INTO library_groups(id,name) VALUES('parent','Parent'); INSERT INTO library_groups(id,name,parent_id) VALUES('child','Child','parent');").unwrap();
    assert!(db.execute("UPDATE library_groups SET parent_id='child' WHERE id='parent'",[]).is_err());
}

#[test]
fn local_library_tag_query_and_group_intersection_is_read_only() {
    let (temporary, core) = crate::test_support::core();
    let parent = core.call("localLibrary.groups.create", json!({"name":"组会"})).unwrap();
    let child = core.call("localLibrary.groups.create", json!({"name":"方法讨论","parentId":parent["id"]})).unwrap();
    let outside = core.call("localLibrary.groups.create", json!({"name":"其他组"})).unwrap();
    let create = |source: &str, title: &str, tags: Value, group: &Value| {
        let paper_id = import(&core, source, 1, title, "");
        core.call("localLibrary.tags.set", json!({"paperId":paper_id,"expectedRevision":1,"tags":tags})).unwrap();
        core.call("localLibrary.memberships.set", json!({"paperId":paper_id,"expectedRevision":2,"groupIds":[group]})).unwrap();
        paper_id
    };
    let hit = create("combo-hit", "可辨识性 目标", json!(["BNN","组会"]), &child["id"]);
    let wrong_query = create("combo-query", "普通网络训练", json!(["bnn","组会"]), &child["id"]);
    let wrong_tag = create("combo-tag", "可辨识性 无BNN", json!(["可辨识性","组会"]), &child["id"]);
    let wrong_group = create("combo-group", "可辨识性 组外", json!(["BNN","组会"]), &outside["id"]);
    let parent_hit = create("combo-parent", "可辨识性 父组直连", json!(["BNN","组会"]), &parent["id"]);
    let tag_id = detail(&core, &hit)["userTags"].as_array().unwrap().iter()
        .find(|tag| text(tag, "name") == "BNN").unwrap()["id"].clone();
    let before_tags = core.call("localLibrary.tags.list", json!({})).unwrap();
    core.db.lock().unwrap().pragma_update(None, "query_only", true).unwrap();
    let before_files = files(temporary.path());
    let before_changes = core.db.lock().unwrap().total_changes();
    let assert_page = |args: Value, expected: &[&str]| {
        let page = core.call("localLibrary.records.list", args).unwrap();
        let actual = page["items"].as_array().unwrap().iter()
            .map(|item| text(item, "id").to_string())
            .collect::<std::collections::BTreeSet<_>>();
        let expected_ids = expected.iter().map(|id| (*id).to_string())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(page["total"], json!(expected.len()));
        assert_eq!(page["items"].as_array().unwrap().len(), expected.len());
        assert_eq!(actual, expected_ids);
    };
    assert_page(json!({"query":"可辨识性","tagId":tag_id,"groupId":child["id"]}), &[hit.as_str()]);
    assert_page(json!({"query":"","tagId":tag_id,"groupId":child["id"]}), &[hit.as_str(), wrong_query.as_str()]);
    assert_page(json!({"query":"可辨识性","tagId":"","groupId":child["id"]}), &[hit.as_str(), wrong_tag.as_str()]);
    assert_page(json!({"query":"可辨识性","tagId":tag_id,"groupId":""}), &[hit.as_str(), wrong_group.as_str(), parent_hit.as_str()]);
    assert_page(json!({"query":"可辨识性","tagId":tag_id,"groupId":parent["id"],"includeDescendants":false}), &[parent_hit.as_str()]);
    assert_page(json!({"query":"可辨识性","tagId":tag_id,"groupId":parent["id"],"includeDescendants":true}), &[hit.as_str(), parent_hit.as_str()]);
    assert_page(json!({"query":"不存在的合成词","tagId":tag_id,"groupId":child["id"]}), &[]);
    assert_eq!(core.call("localLibrary.tags.list", json!({})).unwrap(), before_tags);
    assert!(detail(&core, &hit)["userTags"].as_array().unwrap().iter().any(|tag| tag["id"] == tag_id));
    assert_eq!(core.db.lock().unwrap().total_changes(), before_changes);
    assert_eq!(files(temporary.path()), before_files);
}

#[test]
fn local_library_same_named_tags_and_records_stay_in_their_workspace() {
    let (temporary_a, core_a) = crate::test_support::core();
    let (temporary_b, core_b) = crate::test_support::core();
    assert_ne!(temporary_a.path(), temporary_b.path());
    let title = "可辨识性 同名合成文献";
    let paper_a = import(&core_a, "same-source", 1, title, "10.5555/isolated-synthetic");
    let paper_b = import(&core_b, "same-source", 1, title, "10.5555/isolated-synthetic");
    assert_ne!(paper_a, paper_b);
    for (core, paper_id) in [(&core_a, &paper_a), (&core_b, &paper_b)] {
        core.call("localLibrary.tags.set", json!({"paperId":paper_id,"expectedRevision":1,"tags":["BNN","可辨识性","组会"]})).unwrap();
    }
    assert_eq!(import(&core_a, "same-source", 1, title, "10.5555/isolated-synthetic"), paper_a);
    assert_eq!(import(&core_b, "same-source", 1, title, "10.5555/isolated-synthetic"), paper_b);
    let catalog_a = core_a.call("localLibrary.tags.list", json!({})).unwrap();
    let catalog_b = core_b.call("localLibrary.tags.list", json!({})).unwrap();
    let tag_a = catalog_a["items"].as_array().unwrap().iter()
        .find(|tag| text(tag, "name") == "BNN").unwrap()["id"].clone();
    let tag_b = catalog_b["items"].as_array().unwrap().iter()
        .find(|tag| text(tag, "name") == "BNN").unwrap()["id"].clone();
    assert_ne!(tag_a, tag_b);
    for core in [&core_a, &core_b] {
        core.db.lock().unwrap().pragma_update(None, "query_only", true).unwrap();
    }
    let before_a = files(temporary_a.path());
    let before_b = files(temporary_b.path());
    let changes_a = core_a.db.lock().unwrap().total_changes();
    let changes_b = core_b.db.lock().unwrap().total_changes();
    for (core, own, foreign, tag, foreign_tag, catalog) in [
        (&core_a, &paper_a, &paper_b, &tag_a, &tag_b, &catalog_a),
        (&core_b, &paper_b, &paper_a, &tag_b, &tag_a, &catalog_b),
    ] {
        let page = core.call("localLibrary.records.list", json!({"query":"可辨识性","tagId":tag})).unwrap();
        assert_eq!(page["total"], 1);
        assert_eq!(page["items"].as_array().unwrap().len(), 1);
        assert_eq!(page["items"][0]["id"], json!(own));
        let other = core.call("localLibrary.records.list", json!({"query":"可辨识性","tagId":foreign_tag})).unwrap();
        assert_eq!(other["total"], 0);
        assert_eq!(other["items"], json!([]));
        assert!(core.call("localLibrary.record.get", json!({"paperId":foreign})).is_err());
        let record = detail(core, own);
        assert_eq!(record["metadata"]["id"], json!(own));
        assert_eq!(record["metadata"]["title"], title);
        assert_eq!(core.call("localLibrary.tags.list", json!({})).unwrap(), *catalog);
    }
    assert_eq!(core_a.db.lock().unwrap().total_changes(), changes_a);
    assert_eq!(core_b.db.lock().unwrap().total_changes(), changes_b);
    assert_eq!(files(temporary_a.path()), before_a);
    assert_eq!(files(temporary_b.path()), before_b);
}
