//! Synthetic local records and PDFs, with profile discovery disabled.
use super::*;
use std::fs;

#[test]
fn managed_source_check_refuses_replaced_bytes() {
    let (root, core) = fixture();
    let paper = record(&core, "one", "item");
    let original = pdf(root.path(), "original.pdf", "v1");
    let receipt = bind(&core, &paper, &original, false);
    let key = text(&receipt, "attachmentKey");
    let identity = json!({"paperId":paper,"attachmentKey":key});
    let managed = core.paths.vault_dir.join("library/pdfs")
        .join(text(&receipt, "sha256")).join("document.pdf");
    let original_bytes = fs::read(&original).unwrap();
    let replacement = b"%PDF-1.7\n% synthetic v2\n%%EOF\n";
    assert_eq!(original_bytes.len(), replacement.len());
    assert_ne!(receipt["sha256"], hash(replacement));

    for force in [true, false] {
        let checked = core.call("sources.check", identity.clone()).unwrap();
        assert_eq!(checked["usable"], true);
        assert_eq!(checked["snapshot"]["contentSha256"], receipt["sha256"]);
        let modified = fs::metadata(&managed).unwrap().modified().unwrap();
        fs::write(&managed, replacement).unwrap();
        // Keep the metadata cache eligible on the periodic Reader check.
        fs::File::options().write(true).open(&managed).unwrap().set_modified(modified).unwrap();
        let mut request = identity.clone();
        request["forceHash"] = json!(force);
        let error = core.call("sources.check", request).unwrap_err();
        assert!(error.contains("受管附件内容已变化"), "{error}");
        let state = core.attachment_state(&paper, key).unwrap();
        assert_eq!(state["sha256"], receipt["sha256"]);
        assert_eq!(state["sourceSnapshot"], checked["snapshot"]);
        assert_eq!(core.call("sources.status", identity.clone()).unwrap()["usable"], false);
        let history = core.call("sources.snapshot", identity.clone()).unwrap();
        assert_eq!(history["items"].as_array().unwrap().len(), 1);
        assert_eq!(history["items"][0]["snapshot"]["contentSha256"], receipt["sha256"]);
        assert!(core.call("reader.load", identity.clone()).unwrap_err().contains("受管附件内容已变化"));
        assert_eq!(fs::read(&original).unwrap(), original_bytes);
        fs::write(&managed, &original_bytes).unwrap();
    }
    assert_eq!(core.call("reader.load", identity).unwrap()["sha256"], receipt["sha256"]);
}

fn fixture()->(tempfile::TempDir,Core){crate::test_support::core()}
fn record(core:&Core,source:&str,key:&str)->String{let raw=r#"{"title":"Synthetic record","doi":"10.1234/synthetic"}"#;core.call("localLibrary.import",json!({"contractVersion":1,"sourceId":source,"libraryIdentity":source,"scope":"synthetic","records":[{"sourceItemKey":key,"sourceVersion":1,"rawJson":raw,"rawSha256":hash(raw.as_bytes()),"metadata":{"title":"Synthetic record","doi":"10.1234/synthetic"}}]})).unwrap()["items"][0]["paperId"].as_str().unwrap().to_string()}
fn pdf(root:&Path,name:&str,version:&str)->PathBuf{let path=root.join(name);fs::write(&path,format!("%PDF-1.7\n% synthetic {version}\n%%EOF\n")).unwrap();path}
fn bind(core:&Core,paper:&str,path:&Path,summary:bool)->Value{let stage=core.call("localLibrary.pdf.stage",json!({"paperId":paper,"path":path})).unwrap();core.call("localLibrary.pdf.confirm",json!({"token":stage["token"],"expectedSha256":stage["sha256"],"confirmed":true,"pageCount":1,"summaryRequested":summary})).unwrap()}
#[test]fn local_capture_original_unchanged_and_reader_reuses_exact_attachment(){let(root,core)=fixture();let paper=record(&core,"one","item");let path=pdf(root.path(),"original.pdf","v1");let original=fs::read(&path).unwrap();let receipt=bind(&core,&paper,&path,true);assert_eq!(fs::read(&path).unwrap(),original);let loaded=core.call("reader.load",json!({"paperId":paper,"attachmentKey":receipt["attachmentKey"]})).unwrap();assert_eq!(loaded["sha256"],receipt["sha256"]);assert_eq!(loaded["paperId"],paper);
    let backup=core.call("backup",json!({})).unwrap();
    assert_eq!(backup["pdfCopied"],true);
    let copy=PathBuf::from(backup["path"].as_str().unwrap()).join("managed/library/pdfs").join(receipt["sha256"].as_str().unwrap()).join("document.pdf");
    assert_eq!(fs::read(copy).unwrap(),original);
    assert_eq!(core.call("localLibrary.summary.pending",json!({})).unwrap()["items"][0]["approvedForEgress"],false);}
#[test]fn local_capture_repeat_hash_is_idempotent(){let(root,core)=fixture();let paper=record(&core,"one","item");let path=pdf(root.path(),"original.pdf","v1");let a=bind(&core,&paper,&path,false);let b=bind(&core,&paper,&path,false);assert_eq!(a["attachmentKey"],b["attachmentKey"]);assert_eq!(b["reused"],true);}
#[test]fn local_capture_other_source_same_doi_keeps_paper_identity(){let(root,core)=fixture();let a=record(&core,"source-a","item");let b=record(&core,"source-b","item");assert_ne!(a,b);let path=pdf(root.path(),"original.pdf","v1");let first=bind(&core,&a,&path,false);let second=bind(&core,&b,&path,false);assert_ne!(first["attachmentKey"],second["attachmentKey"]);assert_eq!(first["sha256"],second["sha256"]);}
#[test]fn local_capture_new_content_creates_version_not_rebind(){let(root,core)=fixture();let paper=record(&core,"one","item");let path=pdf(root.path(),"one.pdf","v1");let a=bind(&core,&paper,&path,false);let two=pdf(root.path(),"two.pdf","v2");let b=bind(&core,&paper,&two,false);assert_ne!(a["attachmentKey"],b["attachmentKey"]);assert_eq!(b["version"],2);}
#[test]fn local_capture_wrong_hash_and_unconfirmed_do_not_commit(){let(root,core)=fixture();let paper=record(&core,"one","item");let path=pdf(root.path(),"original.pdf","v1");let staged=core.call("localLibrary.pdf.stage",json!({"paperId":paper,"path":path})).unwrap();for confirmed in [false,true]{assert!(core.call("localLibrary.pdf.confirm",json!({"token":staged["token"],"expectedSha256":"0".repeat(64),"confirmed":confirmed,"pageCount":1,"summaryRequested":false})).is_err());}assert!(core.local_capture_attachments(&paper).unwrap().is_empty());}
#[test]fn local_capture_injected_sql_failure_rolls_back_versions_and_blob(){let(root,core)=fixture();let paper=record(&core,"one","item");let path=pdf(root.path(),"original.pdf","v1");core.db.lock().unwrap().execute_batch("CREATE TRIGGER synthetic_pdf_fail BEFORE INSERT ON local_capture_versions BEGIN SELECT RAISE(ABORT,'synthetic failure'); END;").unwrap();let staged=core.call("localLibrary.pdf.stage",json!({"paperId":paper,"path":path})).unwrap();assert!(core.call("localLibrary.pdf.confirm",json!({"token":staged["token"],"expectedSha256":staged["sha256"],"confirmed":true,"pageCount":1,"summaryRequested":true})).is_err());assert!(core.local_capture_attachments(&paper).unwrap().is_empty());let count:i64=core.db.lock().unwrap().query_row("SELECT COUNT(*) FROM local_capture_blobs",[],|r|r.get(0)).unwrap();assert_eq!(count,0);assert!(path.exists());}
#[test]fn local_capture_cancel_only_removes_staged_copy(){let(root,core)=fixture();let paper=record(&core,"one","item");let path=pdf(root.path(),"original.pdf","v1");let staged=core.call("localLibrary.pdf.stage",json!({"paperId":paper,"path":path})).unwrap();core.call("localLibrary.capture.cancel",json!({"token":staged["token"]})).unwrap();assert!(path.exists());assert!(core.local_capture_attachments(&paper).unwrap().is_empty());}

#[test]
fn capture_commit_failure_retries_with_same_stage_and_reuses_verified_destination() {
    let(root,core)=fixture();let paper=record(&core,"retry","x");
    let path=pdf(root.path(),"picked.pdf","retry");let original=fs::read(&path).unwrap();
    let st=core.call("localLibrary.pdf.stage",json!({"paperId":paper,"path":path})).unwrap();
    let confirm=json!({"token":st["token"],"expectedSha256":st["sha256"],"confirmed":true,"pageCount":1,"summaryRequested":true});
    let stage=files::stage_path(&core.paths.vault_dir,text(&st,"token"));
    let dest=core.paths.vault_dir.join("library/pdfs").join(text(&st,"sha256"));
    core.db.lock().unwrap().execute_batch("CREATE TABLE injected_deferred(id TEXT REFERENCES library_records(paper_id) DEFERRABLE INITIALLY DEFERRED);
        CREATE TRIGGER fail_at_commit AFTER INSERT ON local_capture_versions BEGIN INSERT INTO injected_deferred VALUES('absent'); END;").unwrap();
    assert!(core.call("localLibrary.pdf.confirm",confirm.clone()).is_err());
    assert_eq!(fs::read(stage.join("document.pdf")).unwrap(),original);
    assert_eq!(fs::read(dest.join("document.pdf")).unwrap(),original);
    assert!(core.local_capture_attachments(&paper).unwrap().is_empty());
    assert_eq!(core.call("localLibrary.summary.pending",json!({})).unwrap()["items"],json!([]));
    core.db.lock().unwrap().execute_batch("DROP TRIGGER fail_at_commit").unwrap();
    let receipt=core.call("localLibrary.pdf.confirm",confirm.clone()).unwrap();
    assert_eq!(receipt["sha256"],st["sha256"]);assert!(!stage.exists());
    assert!(core.call("localLibrary.pdf.confirm",confirm).is_err());
    assert_eq!(core.local_capture_attachments(&paper).unwrap().len(),1);
    assert_eq!(fs::read(path).unwrap(),original);
}
#[test]
fn capture_reused_blob_survives_failed_registration_and_mismatched_file() {
    let(root,core)=fixture();let a=record(&core,"first","x");let b=record(&core,"second","x");
    let path=pdf(root.path(),"picked.pdf","same");let first=bind(&core,&a,&path,false);
    let st=core.call("localLibrary.pdf.stage",json!({"paperId":b,"path":path})).unwrap();
    let confirm=json!({"token":st["token"],"expectedSha256":st["sha256"],"confirmed":true,"pageCount":1,"summaryRequested":true});
    let stage=files::stage_path(&core.paths.vault_dir,text(&st,"token"));
    let dest=core.paths.vault_dir.join("library/pdfs").join(text(&st,"sha256")).join("document.pdf");
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER reject_pending BEFORE INSERT ON local_capture_summary_pending BEGIN SELECT RAISE(ABORT,'test'); END;").unwrap();
    assert!(core.call("localLibrary.pdf.confirm",confirm.clone()).is_err());
    assert_eq!(fs::read(&dest).unwrap(),fs::read(stage.join("document.pdf")).unwrap());
    assert_eq!(core.call("reader.load",json!({"paperId":a,"attachmentKey":first["attachmentKey"]})).unwrap()["sha256"],st["sha256"]);
    core.db.lock().unwrap().execute_batch("DROP TRIGGER reject_pending").unwrap();
    fs::write(&dest,b"changed").unwrap();
    assert!(core.call("localLibrary.pdf.confirm",confirm.clone()).is_err());
    assert_eq!(fs::read(&dest).unwrap(),b"changed");assert!(stage.is_dir());
    fs::copy(&path,&dest).unwrap();
    assert_eq!(core.call("localLibrary.pdf.confirm",confirm).unwrap()["paperId"],b);
    assert_eq!(core.local_capture_attachments(&a).unwrap().len(),1);
    assert_eq!(core.local_capture_attachments(&b).unwrap().len(),1);
}
