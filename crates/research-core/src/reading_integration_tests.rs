use crate::{attachment_tests::fixture, hash, text, Core};
use serde_json::json;
use std::fs;
const A: &str = "ATTACHA1";
const PARENT: &str = "PAPER001";

#[test]
fn reading_a_zotero_attachment_rejects_another_path_and_records_the_loaded_bytes() {
    let f = fixture();
    let paper_id = text(&f.paper, "id");
    let data = f.temp.path().join("zotero-data");
    let original = data.join("storage").join(A).join("original.pdf");
    let other = data.join("storage/ATTACHB1/translation.pdf");
    let loaded = f.core.call("reader.load", json!({"paperId":paper_id,"attachmentKey":A,"path":original})).unwrap();
    let actual = hash(&fs::read(&original).unwrap());
    assert_eq!(loaded["sourceSnapshot"]["contentSha256"], actual);
    assert_eq!(loaded["sourceSnapshot"]["attachmentKey"], A);
    assert_eq!(loaded["sourceSnapshot"]["paperId"], paper_id);
    assert!(f.core.call("reader.load", json!({"paperId":paper_id,"attachmentKey":A,"path":other})).unwrap_err().contains("不一致"));
    assert!(f.core.call("reader.load", json!({"paperId":paper_id,"path":original})).unwrap_err().contains("附件身份"));
}

#[test]
fn a_pdf_annotation_keeps_its_version_and_a_replaced_source_cannot_receive_the_old_selection() {
    let f = fixture();
    let paper_id = format!("zotero-{PARENT}");
    let loaded = f.core.call("reader.load", json!({"paperId":paper_id,"attachmentKey":A})).unwrap();
    let snapshot = &loaded["sourceSnapshot"];
    let saved = f.core.call("reader.annotation.save", json!({"paperId":paper_id,"attachmentKey":A,"page":1,"text":"English original","sourceSnapshot":snapshot})).unwrap();
    assert_eq!(saved["sourceSnapshot"]["contentSha256"], loaded["sha256"]);
    assert_eq!(saved["anchorVerification"], "user-selected");
    let mut wrong_library = snapshot.clone();
    wrong_library["libraryIdentity"] = json!("another-library");
    assert!(f.core.call("reader.annotation.save", json!({"paperId":paper_id,"attachmentKey":A,"page":1,"text":"Wrong library","sourceSnapshot":wrong_library})).unwrap_err().contains("文献库身份"));
    fs::write(f.temp.path().join("zotero-data/storage").join(A).join("original.pdf"), crate::attachment_tests::pdf("Replaced content", 3)).unwrap();
    assert!(f.core.call("reader.load", json!({"paperId":paper_id,"attachmentKey":A,"sourceSnapshot":snapshot})).unwrap_err().contains("在打开前已变化"));
    assert!(f.core.call("reader.annotation.save", json!({"paperId":paper_id,"attachmentKey":A,"page":1,"text":"Old selection","sourceSnapshot":snapshot})).unwrap_err().contains("已变化"));
    let history = f.core.call("reader.annotation.list", json!({"paperId":paper_id,"attachmentKey":A})).unwrap();
    assert_eq!(history["items"].as_array().unwrap().len(), 1);
    assert_eq!(history["items"][0]["id"], saved["id"]);
    assert_eq!(history["items"][0]["attachmentStatus"], "attachment-content-changed");
}

#[test]
fn development_builds_reject_the_formal_default_data_directory_before_opening_it() {
    let isolated = crate::development_default_root().expect("Continuous-reading candidates must keep an isolated default");
    assert_eq!(isolated, dirs::data_local_dir().unwrap().join("ResearchWorkbenchDev"));
    assert_eq!(crate::default_workspace_root(&isolated), isolated.join("workspaces/default"));
    let formal = dirs::data_local_dir().unwrap().join("ResearchWorkbench");
    let result = Core::open(formal);
    assert!(result.err().unwrap().contains("未打开或迁移正式应用数据"));
}

#[test]
fn note_backup_preserves_user_files_and_snapshot_bytes_but_excludes_reserved_projection_temps() {
    let temp = tempfile::tempdir().unwrap();
    let notes = temp.path().join("notes");
    let backup = temp.path().join("backup");
    fs::create_dir_all(&notes).unwrap();
    let user_files = [
        ("note-one.md", "Independent human Markdown edit"),
        ("draft.tmp", "Human temporary file"),
        ("note-one.md.tmp", "Human Markdown draft"),
        ("note-one.md.projection-user.tmp", "Human nonnumeric suffix"),
        ("note-one.md.projection-17.tmp.bak", "Human backup suffix"),
        ("note_one.md.projection-17.tmp", "Human name outside the reserved note ID namespace"),
    ];
    for (filename, content) in &user_files { fs::write(notes.join(filename), content).unwrap(); }
    let reserved = notes.join("note-one.md.projection-17.tmp");
    fs::write(&reserved, "Partial internal projection; not saved authority").unwrap();
    #[cfg(windows)]
    let _locked_temporary = {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new().read(true).write(true).share_mode(0).open(&reserved).unwrap()
    };
    let snapshot = rusqlite::Connection::open_in_memory().unwrap();
    snapshot.execute_batch("CREATE TABLE notes(id TEXT PRIMARY KEY,content TEXT NOT NULL)").unwrap();
    snapshot.execute("INSERT INTO notes(id,content) VALUES('note-one','Committed SQLite body')", []).unwrap();
    crate::note_projection::backup_files(&notes, &snapshot, &backup).unwrap();
    for (filename, content) in &user_files {
        assert_eq!(fs::read(backup.join("original-markdown").join(filename)).unwrap(), content.as_bytes());
    }
    assert!(!backup.join("original-markdown/note-one.md.projection-17.tmp").exists());
    assert_eq!(fs::read_to_string(backup.join("notes/note-one.md")).unwrap(), "Committed SQLite body");
}
