//! Directed SQLite tests own default fixtures and preserve explicitly requested evidence.
#![cfg(windows)]

use crate::{longpath_test_fixture::TestFixture, sqlite_snapshot_target};
use rusqlite::{backup::Backup, Connection, ErrorCode, OpenFlags};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    time::Duration,
};

const SCHEMA: &str = "CREATE TABLE synthetic_records(id INTEGER PRIMARY KEY,tag TEXT NOT NULL,payload BLOB NOT NULL)";

fn fixture_directory(label: &str) -> TestFixture {
    TestFixture::create(&format!("s061-{label}"))
}

fn utf16_length(path: &Path) -> usize {
    path.as_os_str().encode_wide().count()
}

fn path_evidence(path: &Path) -> Value {
    json!({
        "path": path.to_str(),
        "utf16Units": utf16_length(path),
        "utf8Bytes": path.to_str().map(str::len),
        "nativeUtf16": if path.to_str().is_none() {
            Some(path.as_os_str().encode_wide().collect::<Vec<_>>())
        } else { None },
    })
}

fn write_receipt(directory: &Path, evidence: Value) {
    let file = fs::OpenOptions::new().write(true).create_new(true)
        .open(directory.join("sqlite-receipt.json")).unwrap();
    serde_json::to_writer_pretty(&file, &evidence).unwrap();
    file.sync_all().unwrap();
}

fn file_sha256(path: &Path) -> String {
    format!("{:x}", Sha256::digest(fs::read(path).unwrap()))
}

fn source_hashes(path: &Path) -> Value {
    let mut wal_name = path.as_os_str().to_os_string();
    wal_name.push("-wal");
    let wal = PathBuf::from(wal_name);
    assert!(wal.is_file() && fs::metadata(&wal).unwrap().len() > 0,
        "the source must retain its committed marker in a nonempty WAL");
    json!({"databaseSha256":file_sha256(path),"walSha256":file_sha256(&wal)})
}

fn sqlite_identity(db: &Connection) -> Value {
    let version: String = db.query_row("SELECT sqlite_version()", [], |row| row.get(0)).unwrap();
    let source_id: String = db.query_row("SELECT sqlite_source_id()", [], |row| row.get(0)).unwrap();
    assert_eq!(version, "3.46.0", "directed tests must use the locked SQLite version");
    json!({"version":version,"sourceId":source_id})
}

fn logical_database(db: &Connection) -> Value {
    let integrity: String = db.query_row("PRAGMA integrity_check", [], |row| row.get(0)).unwrap();
    let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0)).unwrap();
    let schema: Vec<(String, String, String, String)> = db.prepare(
        "SELECT type,name,tbl_name,coalesce(sql,'') FROM sqlite_schema ORDER BY type,name"
    ).unwrap().query_map([], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?)))
        .unwrap().collect::<rusqlite::Result<_>>().unwrap();
    let rows: Vec<(i64, String, String)> = db.prepare(
        "SELECT id,tag,hex(payload) FROM synthetic_records ORDER BY id"
    ).unwrap().query_map([], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?)))
        .unwrap().collect::<rusqlite::Result<_>>().unwrap();
    assert_eq!(integrity, "ok");
    assert_eq!(version, 7);
    assert_eq!(schema, vec![("table".into(),"synthetic_records".into(),
        "synthetic_records".into(),SCHEMA.into())]);
    assert_eq!(rows, vec![(1,"synthetic-baseline".into(),"0001FF".into()),
        (2,"已提交-WAL-标记".into(),"102000FF".into())]);
    json!({"integrity":integrity,"userVersion":version,"schema":schema,"rows":rows})
}

fn source_database(directory: &Path) -> (Connection, PathBuf, Value) {
    let path = directory.join("source.sqlite");
    assert!(utf16_length(&path) < 240, "source must use a short synthetic path: {}", path.display());
    let db = Connection::open_with_flags(&path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE).unwrap();
    db.execute_batch(&format!("{SCHEMA}; PRAGMA user_version=7;
        INSERT INTO synthetic_records VALUES(1,'synthetic-baseline',X'0001FF');
        PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
        PRAGMA wal_checkpoint(TRUNCATE);
        INSERT INTO synthetic_records VALUES(2,'已提交-WAL-标记',X'102000FF');")).unwrap();
    sqlite_identity(&db);
    logical_database(&db);
    let hashes = source_hashes(&path);
    (db, path, hashes)
}

fn exact_length_target(directory: &Path, units: usize, filename: &str) -> PathBuf {
    let mut parent = directory.join("targets");
    assert!(utf16_length(&parent.join(filename)) + 2 <= units,
        "synthetic root is too long for the requested target length");
    loop {
        let remaining = units - utf16_length(&parent.join(filename));
        if remaining == 0 { break; }
        assert!(remaining >= 2);
        let length = if remaining > 81 {
            if remaining == 82 { 79 } else { 80 }
        } else { remaining - 1 };
        parent.push("x".repeat(length));
    }
    fs::create_dir_all(&parent).unwrap();
    let path = parent.join(filename);
    assert_eq!(utf16_length(&path), units);
    assert!(!path.exists());
    path
}

fn error_evidence(error: &rusqlite::Error) -> Value {
    match error {
        rusqlite::Error::SqliteFailure(code, message) => json!({
            "primary":code.extended_code & 0xff,"extended":code.extended_code,
            "message":message,"display":error.to_string(),
        }),
        _ => json!({"display":error.to_string()}),
    }
}

fn assert_vacuum_readonly(units: usize, filename: &str, label: &str) {
    let directory = fixture_directory(label);
    let (source, source_path, before) = source_database(&directory);
    let expected = logical_database(&source);
    let path = exact_length_target(&directory, units, filename);
    let uri = sqlite_snapshot_target::target(&path).unwrap();
    assert!(uri.starts_with("file:%5C%5C%3F%5C") && uri.ends_with("?vfs=win32-longpath"));
    source.execute("VACUUM INTO ?1", [uri.as_str()]).unwrap();
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
    let snapshot = Connection::open_with_flags(&uri, flags).unwrap();
    assert_eq!(logical_database(&snapshot), expected);
    let readonly_error = snapshot.execute(
        "INSERT INTO synthetic_records VALUES(3,'must-not-write',X'FF')", []
    ).unwrap_err();
    assert_eq!(readonly_error.sqlite_error_code(), Some(ErrorCode::ReadOnly));
    assert_eq!(logical_database(&snapshot), expected);
    let after = source_hashes(&source_path);
    assert_eq!(before, after, "VACUUM and read-only verification must not change source DB/WAL bytes");
    write_receipt(&directory, json!({
        "status":"PASS","case":label,"sqlite":sqlite_identity(&source),
        "source":path_evidence(&source_path),"target":path_evidence(&path),
        "uri":uri,"openFlags":"READ_ONLY|URI","openFlagsBits":flags.bits(),
        "targetSha256":file_sha256(&path),"logical":expected,
        "readonlyInsertRefusal":error_evidence(&readonly_error),
        "sourceBefore":before,"sourceAfter":after,"sourceDatabaseAndWalUnchanged":true,
    }));
}

#[test]
fn vacuum_273_preserves_wal_and_opens_readonly() {
    assert_vacuum_readonly(273, "workbench.sqlite", "vac273");
}

#[test]
fn vacuum_1100_preserves_wal_and_opens_readonly() {
    assert_vacuum_readonly(1100, "workbench.sqlite", "vac1100");
}

#[test]
fn vacuum_unicode_and_uri_delimiters_preserve_native_filename() {
    assert_vacuum_readonly(400, "测 试#%'快照.sqlite", "unicode");
}

fn assert_missing_database_refused(flags: OpenFlags, label: &str, flags_name: &str) {
    let directory = fixture_directory(label);
    let path = directory.join("missing.sqlite");
    let uri = sqlite_snapshot_target::target(&path).unwrap();
    let error = Connection::open_with_flags(&uri, flags).unwrap_err();
    assert_eq!(error.sqlite_error_code(), Some(ErrorCode::CannotOpen));
    assert!(!path.exists());
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 0,
        "read-only/read-write opening must not create a database or sidecar");
    write_receipt(&directory, json!({
        "status":"PASS","case":label,"sqlite":sqlite_identity(&Connection::open_in_memory().unwrap()),
        "target":path_evidence(&path),"uri":uri,"openFlags":flags_name,
        "openFlagsBits":flags.bits(),"refusal":error_evidence(&error),"databaseCreated":false,
    }));
}

#[test]
fn read_only_uri_missing_database_refuses_creation() {
    assert_missing_database_refused(OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
        "missing-ro", "READ_ONLY|URI");
}

#[test]
fn read_write_uri_missing_database_refuses_creation() {
    assert_missing_database_refused(OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_URI,
        "missing-rw", "READ_WRITE|URI");
}

#[test]
fn read_write_create_uri_backup_and_existing_snapshot_refresh_preserve_wal() {
    let directory = fixture_directory("create-rw");
    let (source, source_path, before) = source_database(&directory);
    let expected = logical_database(&source);
    let path = exact_length_target(&directory, 400, "migration.sqlite");
    let uri = sqlite_snapshot_target::target(&path).unwrap();
    let create_flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_URI;
    let mut snapshot = Connection::open_with_flags(&uri, create_flags).unwrap();
    assert_eq!(snapshot.query_row("PRAGMA journal_mode=WAL", [], |row| row.get::<_, String>(0)).unwrap(), "wal");
    {
        let backup = Backup::new(&source, &mut snapshot).unwrap();
        backup.run_to_completion(100, Duration::from_millis(1), None).unwrap();
    }
    assert_eq!(logical_database(&snapshot), expected);
    let first_checkpoint: (i64, i64, i64) = snapshot.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [],
        |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?))).unwrap();
    assert_eq!(first_checkpoint.0, 0);
    drop(snapshot);
    let refresh_flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_URI;
    let mut snapshot = Connection::open_with_flags(&uri, refresh_flags).unwrap();
    snapshot.execute("INSERT INTO synthetic_records VALUES(3,'stale-snapshot',X'FF')", []).unwrap();
    {
        let backup = Backup::new(&source, &mut snapshot).unwrap();
        backup.run_to_completion(100, Duration::from_millis(1), None).unwrap();
    }
    assert_eq!(logical_database(&snapshot), expected);
    let refresh_checkpoint: (i64, i64, i64) = snapshot.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [],
        |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?))).unwrap();
    assert_eq!(refresh_checkpoint.0, 0);
    drop(snapshot);
    let readonly = Connection::open_with_flags(&uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI).unwrap();
    assert_eq!(logical_database(&readonly), expected);
    let after = source_hashes(&source_path);
    assert_eq!(before, after);
    write_receipt(&directory, json!({
        "status":"PASS","case":"create-rw","sqlite":sqlite_identity(&source),
        "source":path_evidence(&source_path),"target":path_evidence(&path),"uri":uri,
        "createFlags":"READ_WRITE|CREATE|URI","createFlagsBits":create_flags.bits(),
        "refreshFlags":"READ_WRITE|URI","refreshFlagsBits":refresh_flags.bits(),
        "firstCheckpoint":first_checkpoint,"refreshCheckpoint":refresh_checkpoint,
        "targetSha256":file_sha256(&path),"logical":expected,
        "sourceBefore":before,"sourceAfter":after,"sourceDatabaseAndWalUnchanged":true,
    }));
}

#[test]
fn missing_parent_is_refused_without_creating_directories() {
    let directory = fixture_directory("missing-parent");
    let parent = directory.join("absent-parent");
    let path = parent.join("workbench.sqlite");
    let error = sqlite_snapshot_target::target(&path).unwrap_err();
    assert!(error.contains("父目录"), "{error}");
    assert!(!parent.exists() && !path.exists());
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);
    write_receipt(&directory, json!({
        "status":"PASS","case":"missing-parent","sqlite":sqlite_identity(&Connection::open_in_memory().unwrap()),
        "target":path_evidence(&path),"helperRefusal":error,"parentCreated":false,"databaseCreated":false,
    }));
}

#[test]
fn invalid_utf16_and_nul_are_refused_before_filesystem_creation() {
    let directory = fixture_directory("invalid");
    let invalid_filename = OsString::from_wide(&[b'b' as u16,b'a' as u16,b'd' as u16,0xd800]);
    let invalid = directory.join(invalid_filename);
    let invalid_error = sqlite_snapshot_target::target(&invalid).unwrap_err();
    assert!(invalid_error.contains("UTF-8"), "{invalid_error}");
    let nul = directory.join(OsString::from_wide(&[b'b' as u16,b'a' as u16,b'd' as u16,0,b'x' as u16]));
    let nul_error = sqlite_snapshot_target::target(&nul).unwrap_err();
    assert!(nul_error.contains("NUL"), "{nul_error}");
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 0,
        "invalid filenames must be rejected before any child is created");
    write_receipt(&directory, json!({
        "status":"PASS","case":"invalid","sqlite":sqlite_identity(&Connection::open_in_memory().unwrap()),
        "invalidUtf16Target":path_evidence(&invalid),"invalidUtf16Refusal":invalid_error,
        "nulTarget":path_evidence(&nul),"nulRefusal":nul_error,"childrenCreated":false,
    }));
}
