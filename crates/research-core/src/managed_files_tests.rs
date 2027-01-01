use crate::managed_files::*;
use rusqlite::{backup::{Backup, StepResult}, Connection};
use serde_json::json;
use std::{fs, path::Path, time::Duration};

fn limits() -> TreeLimits { TreeLimits { max_entries: 100, max_depth: 8, max_total_bytes: 1024 * 1024, max_file_bytes: 1024 * 1024 } }
fn source(root: &Path) -> TreeManifest {
    fs::create_dir_all(root.join("empty")).unwrap();
    fs::create_dir_all(root.join("assets")).unwrap();
    fs::write(root.join("SKILL.md"), b"---\r\nname: example\r\ndescription: Example\r\n---\r\nUse it.\r\n").unwrap();
    fs::write(root.join("assets/image.bin"), [0, 255, 7, 0]).unwrap();
    scan_tree(root, &limits()).unwrap()
}

#[test]
fn complete_tree_copy_preserves_binary_empty_directories_and_crlf() {
    let temp = tempfile::tempdir().unwrap();
    let original = temp.path().join("original");
    let manifest = source(&original);
    let staging = temp.path().join("staging");
    copy_tree_verified(&original, &staging, &manifest).unwrap();
    assert_eq!(scan_tree(&staging, &limits()).unwrap(), manifest);
    assert!(staging.join("empty").is_dir());
    assert_eq!(fs::read(staging.join("assets/image.bin")).unwrap(), [0, 255, 7, 0]);
    assert_eq!(fs::read(staging.join("SKILL.md")).unwrap(), fs::read(original.join("SKILL.md")).unwrap());
    let destination = temp.path().join("versions/v1/example");
    assert_eq!(publish_immutable(&staging, &destination, &manifest).unwrap()["reused"], false);
    let staging2 = temp.path().join("staging2");
    copy_tree_verified(&original, &staging2, &manifest).unwrap();
    assert_eq!(publish_immutable(&staging2, &destination, &manifest).unwrap()["reused"], true);
    assert!(!staging2.exists());
    assert_eq!(scan_tree(&original, &limits()).unwrap(), manifest);
    assert_eq!(scan_tree(&destination, &limits()).unwrap(), manifest);
    let staging3 = temp.path().join("staging3");
    copy_tree_verified(&original, &staging3, &manifest).unwrap();
    fs::write(destination.join("assets/image.bin"), [1]).unwrap();
    assert!(publish_immutable(&staging3, &destination, &manifest).is_err());
    assert_eq!(scan_tree(&staging3, &limits()).unwrap(), manifest);
    assert_eq!(fs::read(destination.join("assets/image.bin")).unwrap(), [1]);
}

#[test]
fn overlapping_copy_and_publish_paths_preserve_every_source_entry_before_creating_anything() {
    let temp = tempfile::tempdir().unwrap();
    let original = temp.path().join("original");
    let manifest = source(&original);
    let original_text = fs::read(original.join("SKILL.md")).unwrap();
    let original_binary = fs::read(original.join("assets/image.bin")).unwrap();
    let targets = [original.clone(), original.join("child/staging"), temp.path().to_path_buf(), original.join("missing/../child/staging")];
    for target in targets {
        assert!(copy_tree_verified(&original, &target, &manifest).is_err(), "{}", target.display());
        assert!(publish_immutable(&original, &target, &manifest).is_err(), "{}", target.display());
        assert_eq!(scan_tree(&original, &limits()).unwrap(), manifest);
        assert_eq!(fs::read(original.join("SKILL.md")).unwrap(), original_text);
        assert_eq!(fs::read(original.join("assets/image.bin")).unwrap(), original_binary);
        assert!(!original.join("child").exists());
        assert!(!original.join("missing").exists());
    }
    #[cfg(windows)] {
        let uppercase = std::path::PathBuf::from(original.to_string_lossy().to_uppercase());
        assert!(copy_tree_verified(&original, &uppercase.join("child/staging"), &manifest).is_err());
        assert_eq!(scan_tree(&original, &limits()).unwrap(), manifest);
    }
    let unrelated = temp.path().join("preserved.txt");
    fs::write(&unrelated, b"unrelated sibling").unwrap();
    let staging = temp.path().join("new-staging");
    let destination = temp.path().join("retained");
    copy_tree_verified(&original, &staging, &manifest).unwrap();
    publish_immutable(&staging, &destination, &manifest).unwrap();
    copy_tree_verified(&original, &staging, &manifest).unwrap();
    publish_immutable(&staging, &destination, &manifest).unwrap();
    assert!(!staging.exists());
    assert_eq!(fs::read(&unrelated).unwrap(), b"unrelated sibling");
    assert_eq!(scan_tree(&original, &limits()).unwrap(), manifest);
    assert_eq!(scan_tree(&destination, &limits()).unwrap(), manifest);
}

#[test]
fn tree_checks_source_changes_invalid_paths_and_limits() {
    let temp = tempfile::tempdir().unwrap();
    let original = temp.path().join("original");
    let manifest = source(&original);
    fs::write(original.join("SKILL.md"), "changed").unwrap();
    assert!(copy_tree_verified(&original, &temp.path().join("staging"), &manifest).is_err());
    assert!(!temp.path().join("staging").exists());
    for path in ["../x", "a/../b", "C:/x", "a\\b", "a/x:stream", "CON.txt", "LPT1", "a/", "x."] {
        assert!(safe_relative_path(path).is_err(), "{path}");
    }
    let mut small = limits(); small.max_entries = 2;
    assert!(scan_tree(&original, &small).is_err());
    let mut invalid = manifest.clone(); invalid.entries.push(invalid.entries[0].clone());
    assert!(invalid.validate().is_err());
}

#[test]
fn single_source_file_keeps_filename_and_original_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("study.pdf");
    fs::write(&file, [0, 255, 3]).unwrap();
    let manifest = scan_tree(&file, &limits()).unwrap();
    assert_eq!(manifest.entries.len(), 2);
    copy_tree_verified(&file, &temp.path().join("copy"), &manifest).unwrap();
    assert_eq!(fs::read(temp.path().join("copy/study.pdf")).unwrap(), [0, 255, 3]);
}

#[test]
fn managed_backup_restore_checks_all_sources_before_install_and_keeps_conflicts() {
    let temp = tempfile::tempdir().unwrap();
    let vault = temp.path().join("vault");
    let relative = "skills/example/versions/v1/example";
    let manifest = source(&vault.join(relative));
    let retained = ManagedTreeRef { domain: "skills".into(), owner_id: "example".into(), version: "1".into(), relative_root: relative.into(), manifest };
    let refs = vec![retained.clone(), retained];
    let backup = temp.path().join("backup");
    let receipt = backup_trees(&vault, &backup, &refs).unwrap();
    assert_eq!(receipt["uniqueTreeCount"], 1);
    let target = temp.path().join("restored");
    let result = restore_trees_verified(&target, &backup, &refs, &receipt).unwrap();
    assert_eq!(result["installed"], 1);
    assert_eq!(restore_trees_verified(&target, &backup, &refs, &receipt).unwrap()["reused"], 1);
    fs::write(target.join(relative).join("SKILL.md"), "preserve current conflict").unwrap();
    assert!(restore_trees_verified(&target, &backup, &refs, &receipt).is_err());
    assert_eq!(fs::read_to_string(target.join(relative).join("SKILL.md")).unwrap(), "preserve current conflict");
    assert!(restore_trees_verified(&temp.path().join("no-install"), &backup, &refs, &json!(null)).is_err());
    assert_eq!(restore_trees_verified(&temp.path().join("legacy"), &backup, &[], &json!(null)).unwrap()["legacy"], true);
    assert!(restore_trees_verified(&target, &backup, &refs, &json!({"formatVersion":99,"trees":refs})).is_err());
}

fn blocked_writer(path: &Path) {
    let connection = Connection::open(path).unwrap();
    connection.busy_timeout(Duration::from_millis(1)).unwrap();
    assert!(connection.execute_batch("BEGIN IMMEDIATE; UPDATE state SET value=100; COMMIT;").is_err());
}
fn release_exclusive(connection: &Connection) {
    connection.pragma_update(None, "locking_mode", "NORMAL").unwrap();
    connection.query_row("SELECT COUNT(*) FROM main.sqlite_master", [], |row| row.get::<_,i64>(0)).unwrap();
}

#[test]
fn bundled_sqlite_exclusive_autocommit_holds_lock_across_backup_and_releases_writer() {
    for journal in ["DELETE", "WAL"] {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("current.sqlite");
        let mut current = Connection::open(&path).unwrap();
        current.pragma_update(None, "journal_mode", journal).unwrap();
        current.execute_batch("CREATE TABLE state(value); INSERT INTO state VALUES(1);").unwrap();
        let prepared = Connection::open_in_memory().unwrap();
        prepared.execute_batch("CREATE TABLE state(value); INSERT INTO state VALUES(2);").unwrap();
        current.pragma_update(None, "locking_mode", "EXCLUSIVE").unwrap();
        current.execute_batch("BEGIN EXCLUSIVE; COMMIT;").unwrap();
        assert!(current.is_autocommit());
        blocked_writer(&path);
        {
            let backup = Backup::new(&prepared, &mut current).unwrap();
            loop {
                blocked_writer(&path);
                match backup.step(1).unwrap() { StepResult::Done => break, StepResult::More => {}, other => panic!("unexpected {other:?}") }
            }
        }
        blocked_writer(&path);
        release_exclusive(&current);
        let writer = Connection::open(&path).unwrap();
        writer.busy_timeout(Duration::from_millis(10)).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE; UPDATE state SET value=3; COMMIT;").unwrap();
        assert_eq!(current.query_row("SELECT value FROM state", [], |row| row.get::<_,i64>(0)).unwrap(), 3);
    }
}

#[test]
fn bundled_sqlite_backup_rejects_active_target_transaction_and_failed_guard_releases_lock() {
    for journal in ["DELETE", "WAL"] {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("current.sqlite");
        let mut current = Connection::open(&path).unwrap();
        current.pragma_update(None, "journal_mode", journal).unwrap();
        current.execute_batch("CREATE TABLE state(value); INSERT INTO state VALUES(1);").unwrap();
        let prepared = Connection::open_in_memory().unwrap();
        prepared.execute_batch("CREATE TABLE state(value); INSERT INTO state VALUES(2);").unwrap();
        current.execute_batch("BEGIN IMMEDIATE;").unwrap();
        assert!(Backup::new(&prepared, &mut current).is_err());
        current.execute_batch("ROLLBACK;").unwrap();
        current.pragma_update(None, "locking_mode", "EXCLUSIVE").unwrap();
        current.execute_batch("BEGIN EXCLUSIVE; COMMIT;").unwrap();
        blocked_writer(&path);
        let failed_install: Result<(),String> = Err("fixture managed tree failed before DB installation".into());
        assert!(failed_install.is_err());
        release_exclusive(&current);
        let writer = Connection::open(&path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE; UPDATE state SET value=4; COMMIT;").unwrap();
        assert_eq!(current.query_row("SELECT value FROM state", [], |row| row.get::<_,i64>(0)).unwrap(), 4);
    }
}

#[test]
fn bundled_sqlite_busy_exclusive_acquisition_preserves_current_and_can_release_mode() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("current.sqlite");
    let current = Connection::open(&path).unwrap();
    current.execute_batch("CREATE TABLE state(value); INSERT INTO state VALUES(1);").unwrap();
    let reader = Connection::open(&path).unwrap();
    reader.execute_batch("BEGIN; SELECT * FROM state;").unwrap();
    current.busy_timeout(Duration::from_millis(1)).unwrap();
    current.pragma_update(None, "locking_mode", "EXCLUSIVE").unwrap();
    assert!(current.execute_batch("BEGIN EXCLUSIVE; COMMIT;").is_err());
    release_exclusive(&current);
    reader.execute_batch("COMMIT;").unwrap();
    let writer = Connection::open(&path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE; UPDATE state SET value=5; COMMIT;").unwrap();
    assert_eq!(current.query_row("SELECT value FROM state", [], |row| row.get::<_,i64>(0)).unwrap(), 5);
}

#[test]
fn bundled_sqlite_aborted_partial_backup_rolls_back_and_guard_releases_writer() {
    for journal in ["DELETE", "WAL"] {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("current.sqlite");
        let mut current = Connection::open(&path).unwrap();
        current.pragma_update(None, "journal_mode", journal).unwrap();
        current.execute_batch("CREATE TABLE state(value); INSERT INTO state VALUES(1);").unwrap();
        let prepared = Connection::open_in_memory().unwrap();
        prepared.execute_batch("CREATE TABLE state(value); INSERT INTO state VALUES(2); CREATE TABLE padding(content);").unwrap();
        prepared.execute("INSERT INTO padding VALUES(?1)", [vec![7u8; 100_000]]).unwrap();
        current.pragma_update(None, "locking_mode", "EXCLUSIVE").unwrap();
        current.execute_batch("BEGIN EXCLUSIVE; COMMIT;").unwrap();
        {
            let backup = Backup::new(&prepared, &mut current).unwrap();
            assert!(matches!(backup.step(1).unwrap(), StepResult::More));
            blocked_writer(&path);
            // Dropping an unfinished SQLite backup finishes it and rolls back its partial copy.
        }
        assert_eq!(current.query_row("SELECT value FROM state", [], |row|row.get::<_,i64>(0)).unwrap(), 1);
        blocked_writer(&path);
        release_exclusive(&current);
        let writer = Connection::open(&path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE; UPDATE state SET value=6; COMMIT;").unwrap();
        assert_eq!(current.query_row("SELECT value FROM state", [], |row|row.get::<_,i64>(0)).unwrap(), 6);
    }
}
