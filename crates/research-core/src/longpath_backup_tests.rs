//! Isolated Core regressions with owned defaults and optionally preserved synthetic fixtures.
use crate::{backup_restore, longpath_test_fixture::TestFixture, managed_files, sqlite_snapshot_target, Core, SCHEMA_VERSION};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

const NOTE_ID: &str = "note-synthetic-061";
const SOURCE_CONTENT: &str = "OLD061 synthetic restore source";
const CURRENT_CONTENT: &str = "CURRENT061 before the first restore backup";
const LATE_CONTENT: &str = "LATE061 committed before the destination lock";
const MARKER: &[u8] = b"MANAGED_SYNTHETIC_061\n";

struct HookReset;
impl HookReset {
    fn new() -> Self {
        backup_restore::set_test_hook(|_| {});
        Self
    }
}
impl Drop for HookReset {
    fn drop(&mut self) {
        backup_restore::set_test_hook(|_| {});
    }
}

fn fixture_directory(label: &str) -> TestFixture {
    TestFixture::create(label)
}

fn open_database(path: &Path, writable: bool) -> Connection {
    let filename = sqlite_snapshot_target::target(path).unwrap();
    let mode = if writable { OpenFlags::SQLITE_OPEN_READ_WRITE } else { OpenFlags::SQLITE_OPEN_READ_ONLY };
    let db = Connection::open_with_flags(&filename, mode | OpenFlags::SQLITE_OPEN_URI).unwrap();
    db.busy_timeout(Duration::from_secs(2)).unwrap();
    db
}

fn note_content(db: &Connection) -> String {
    db.query_row("SELECT content FROM notes WHERE id=?1", [NOTE_ID], |row| row.get(0)).unwrap()
}

fn assert_database(db: &Connection, expected: &str) {
    assert_eq!(note_content(db), expected);
    let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0)).unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    let integrity: String = db.query_row("PRAGMA integrity_check", [], |row| row.get(0)).unwrap();
    assert_eq!(integrity, "ok");
    assert!(crate::schema_complete(db).unwrap());
}

#[derive(Clone)]
struct ArchiveEvidence {
    path: PathBuf,
    original_files: BTreeMap<PathBuf, Vec<u8>>,
}
impl ArchiveEvidence {
    fn capture(path: &Path) -> Self {
        fn collect(root: &Path, directory: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for item in fs::read_dir(directory).unwrap() {
                let item = item.unwrap();
                let kind = item.file_type().unwrap();
                assert!(!kind.is_symlink());
                if kind.is_dir() {
                    collect(root, &item.path(), files);
                } else {
                    assert!(kind.is_file());
                    files.insert(item.path().strip_prefix(root).unwrap().to_path_buf(), fs::read(item.path()).unwrap());
                }
            }
        }
        assert!(path.join("workbench.sqlite").is_file());
        assert!(path.join("manifest.json").is_file());
        let mut original_files = BTreeMap::new();
        collect(path, path, &mut original_files);
        Self { path: path.to_path_buf(), original_files }
    }

    fn assert_original_bytes_unchanged(&self) {
        // Check every originally present file, including SQLite/manifest and the complete managed tree.
        for (relative, expected) in &self.original_files {
            assert_eq!(&fs::read(self.path.join(relative)).unwrap(), expected,
                "original archive file changed: {}", relative.display());
        }
    }
}

struct Fixture {
    core: Core,
    source: ArchiveEvidence,
    skill_id: String,
    tree_hash: String,
    // Drop the open Core before its owned temporary directory.
    _directory: TestFixture,
}
impl Fixture {
    fn create(label: &str) -> Self {
        let directory = fixture_directory(label);
        let source_dir = directory.join("skill-source");
        fs::create_dir(&source_dir).unwrap();
        fs::create_dir(source_dir.join("assets")).unwrap();
        fs::write(source_dir.join("SKILL.md"),
            b"---\nname: synthetic-backup-tree\ndescription: Synthetic backup regression fixture\n---\nSynthetic content only.\n").unwrap();
        fs::write(source_dir.join("assets/marker.txt"), MARKER).unwrap();
        let core = Core::open(directory.join("workspace")).unwrap();
        assert_eq!(core.secrets.backend(), "memory");
        let preview = core.call("skills.import.preview", json!({"sourceDir":source_dir})).unwrap();
        assert_eq!(preview["validation"]["ok"], true);
        let imported = core.call("skills.import.confirm", json!({
            "confirmed":true,
            "preview":preview["preview"],
            "previewFingerprint":preview["previewFingerprint"],
            "resolution":{"kind":"create-copy"}
        })).unwrap();
        assert_eq!(imported["localSaved"], true);
        let skill_id = imported["skill"]["id"].as_str().unwrap().to_string();
        let tree_hash = imported["skill"]["treeHash"].as_str().unwrap().to_string();
        let saved = core.call("notes.save", json!({
            "id":NOTE_ID,"title":"Synthetic 061","content":SOURCE_CONTENT,"createOnly":true
        })).unwrap();
        assert_eq!(saved["localSaved"], true);
        let backup = core.call("backup", json!({})).unwrap();
        assert!(!backup["managedFiles"]["trees"].as_array().unwrap().is_empty());
        let source_path = PathBuf::from(backup["path"].as_str().unwrap());
        let source = ArchiveEvidence::capture(&source_path);
        core.call("notes.save", json!({"id":NOTE_ID,"title":"Synthetic 061","content":CURRENT_CONTENT})).unwrap();
        Self { _directory: directory, core, source, skill_id, tree_hash }
    }

    fn verify_archive(&self, directory: &Path, expected_note: &str, locked: bool) {
        let db = open_database(&directory.join("workbench.sqlite"), false);
        assert_database(&db, expected_note);
        let retained_hash: String = db.query_row(
            "SELECT tree_hash FROM skill_versions WHERE skill_id=?1 AND revision=1",
            [&self.skill_id], |row| row.get(0),
        ).unwrap();
        assert_eq!(retained_hash, self.tree_hash);
        let manifest: Value = serde_json::from_slice(&fs::read(directory.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["version"], 1);
        assert_eq!(manifest["schemaVersion"], SCHEMA_VERSION);
        assert_eq!(manifest["integrity"], "ok");
        assert_eq!(manifest["notesAuthority"], "sqlite-snapshot");
        assert_eq!(manifest["managedFiles"]["verified"], true);
        assert_eq!(manifest["restoreDestinationLocked"] == true, locked);
        let trees: Vec<managed_files::ManagedTreeRef> = serde_json::from_value(manifest["managedFiles"]["trees"].clone()).unwrap();
        assert_eq!(trees.len(), 1);
        assert_eq!(trees[0].owner_id, self.skill_id);
        assert_eq!(trees[0].manifest.tree_hash, self.tree_hash);
        let tree_path = directory.join("managed").join(managed_files::safe_relative_path(&trees[0].relative_root).unwrap());
        managed_files::verify_tree(&tree_path, &trees[0].manifest).unwrap();
        let marker = tree_path.join("assets/marker.txt");
        assert_eq!(fs::read(&marker).unwrap(), MARKER);
        assert_eq!(managed_files::file_hash(&marker).unwrap(), crate::hash(MARKER));
        assert_eq!(fs::read_to_string(directory.join("notes").join(format!("{NOTE_ID}.md"))).unwrap(), expected_note);
    }
}

fn unique_backup(backups: &Path, prefix: &str, excluded: Option<&Path>) -> PathBuf {
    let paths: Vec<PathBuf> = fs::read_dir(backups).unwrap().map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir() && path.file_name().unwrap().to_string_lossy().starts_with(prefix))
        .filter(|path| excluded.is_none_or(|excluded| !crate::same_workspace_path(path, excluded)))
        .collect();
    assert_eq!(paths.len(), 1, "expected exactly one caller-owned {prefix} directory");
    paths.into_iter().next().unwrap()
}

fn commit_late_note(database: &Path) {
    let db = open_database(database, true);
    assert_eq!(db.execute("UPDATE notes SET content=?1,updated_at='2026-12-30T00:00:00Z' WHERE id=?2",
        rusqlite::params![LATE_CONTENT, NOTE_ID]).unwrap(), 1);
    assert_eq!(note_content(&db), LATE_CONTENT);
}

#[test]
fn managed_restore_preserves_first_backup_and_captures_commit_before_lock() {
    let _hooks = HookReset::new();
    let fixture = Fixture::create("managed-restore-success");
    let initial: Rc<RefCell<Option<ArchiveEvidence>>> = Rc::new(RefCell::new(None));
    let observed = initial.clone();
    let backups = fixture.core.paths.backups_dir.clone();
    let source = fixture.source.path.clone();
    let database = fixture.core.paths.database();
    backup_restore::set_test_hook(move |phase| {
        if phase == "before_destination_lock" {
            assert!(observed.borrow().is_none());
            let path = unique_backup(&backups, "backup-", Some(&source));
            *observed.borrow_mut() = Some(ArchiveEvidence::capture(&path));
            commit_late_note(&database);
        }
    });
    let result = fixture.core.call("backup.restore", json!({"confirmed":true,"path":fixture.source.path})).unwrap();
    backup_restore::set_test_hook(|_| {});
    let initial = initial.borrow().as_ref().unwrap().clone();
    let initial_returned = PathBuf::from(result["initialBeforeRestoreBackup"].as_str().unwrap());
    let locked = PathBuf::from(result["beforeRestoreBackup"].as_str().unwrap());
    assert!(crate::same_workspace_path(&initial.path, &initial_returned));
    assert!(!crate::same_workspace_path(&initial.path, &locked));
    assert!(locked.file_name().unwrap().to_string_lossy().starts_with("before-restore-locked-"));
    assert_eq!(result["databaseRestored"], true);
    fixture.verify_archive(&fixture.source.path, SOURCE_CONTENT, false);
    fixture.verify_archive(&initial.path, CURRENT_CONTENT, false);
    fixture.verify_archive(&locked, LATE_CONTENT, true);
    assert_database(&fixture.core.db.lock().unwrap(), SOURCE_CONTENT);
    fixture.source.assert_original_bytes_unchanged();
    initial.assert_original_bytes_unchanged();
}

#[derive(Clone, Copy)]
enum Failure {
    ManagedParent,
    ManifestPublication,
}

fn assert_locked_snapshot_failure(label: &str, failure: Failure) {
    let _hooks = HookReset::new();
    let fixture = Fixture::create(label);
    let initial: Rc<RefCell<Option<ArchiveEvidence>>> = Rc::new(RefCell::new(None));
    let incomplete: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));
    let observed_initial = initial.clone();
    let observed_incomplete = incomplete.clone();
    let backups = fixture.core.paths.backups_dir.clone();
    let source = fixture.source.path.clone();
    let database = fixture.core.paths.database();
    backup_restore::set_test_hook(move |phase| {
        if phase == "before_destination_lock" {
            assert!(observed_initial.borrow().is_none());
            let path = unique_backup(&backups, "backup-", Some(&source));
            *observed_initial.borrow_mut() = Some(ArchiveEvidence::capture(&path));
            commit_late_note(&database);
        } else if phase == "locked_snapshot_directory_created" {
            assert!(observed_incomplete.borrow().is_none());
            let path = unique_backup(&backups, "before-restore-locked-", None);
            match failure {
                Failure::ManagedParent => fs::write(path.join("managed"), b"SYNTHETIC_BLOCKED_MANAGED_PARENT").unwrap(),
                Failure::ManifestPublication => fs::create_dir(path.join("manifest.json")).unwrap(),
            }
            *observed_incomplete.borrow_mut() = Some(path);
        }
    });
    let error = fixture.core.call("backup.restore", json!({"confirmed":true,"path":fixture.source.path})).unwrap_err();
    backup_restore::set_test_hook(|_| {});
    let initial = initial.borrow().as_ref().unwrap().clone();
    let incomplete = incomplete.borrow().as_ref().unwrap().clone();
    match failure {
        Failure::ManagedParent => assert!(error.contains("创建包父目录"), "{error}"),
        Failure::ManifestPublication => assert!(error.contains("恢复前锁定快照清单"), "{error}"),
    }
    assert!(!incomplete.join("manifest.json").is_file());
    assert_database(&fixture.core.db.lock().unwrap(), LATE_CONTENT);
    assert_database(&open_database(&incomplete.join("workbench.sqlite"), false), LATE_CONTENT);
    fixture.verify_archive(&fixture.source.path, SOURCE_CONTENT, false);
    fixture.verify_archive(&initial.path, CURRENT_CONTENT, false);
    let listed = fixture.core.call("backup.list", json!({})).unwrap();
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "only the source and first complete backup should be listed");
    assert!(items.iter().any(|item| crate::same_workspace_path(Path::new(item["path"].as_str().unwrap()), &initial.path)));
    assert!(!items.iter().any(|item| crate::same_workspace_path(Path::new(item["path"].as_str().unwrap()), &incomplete)));
    // The destination write transaction must have rolled back and released its lock.
    open_database(&fixture.core.paths.database(), true).execute_batch("BEGIN IMMEDIATE; ROLLBACK;").unwrap();
    fixture.source.assert_original_bytes_unchanged();
    initial.assert_original_bytes_unchanged();
    println!("expected_synthetic_failure={error}");
}

#[test]
fn managed_copy_failure_keeps_complete_backups_and_does_not_publish_partial_snapshot() {
    assert_locked_snapshot_failure("managed-copy-failure", Failure::ManagedParent);
}

#[test]
fn manifest_publish_failure_keeps_complete_backups_and_does_not_publish_partial_snapshot() {
    assert_locked_snapshot_failure("manifest-publish-failure", Failure::ManifestPublication);
}

#[test]
fn missing_read_only_restore_source_is_not_created() {
    let _hooks = HookReset::new();
    let directory = fixture_directory("missing-readonly-source");
    let core = Core::open(directory.join("workspace")).unwrap();
    assert_eq!(core.secrets.backend(), "memory");
    let absent = core.paths.backups_dir.join("missing-source");
    fs::create_dir(&absent).unwrap();
    let error = core.call("backup.restore", json!({"confirmed":true,"path":absent})).unwrap_err();
    assert!(error.contains("恢复来源"), "{error}");
    assert!(!absent.join("workbench.sqlite").exists());
    assert_eq!(fs::read_dir(&absent).unwrap().count(), 0);
    assert!(core.call("backup.list", json!({})).unwrap()["items"].as_array().unwrap().is_empty());
    let notes: i64 = core.db.lock().unwrap().query_row("SELECT COUNT(*) FROM notes", [], |row| row.get(0)).unwrap();
    assert_eq!(notes, 0);
    open_database(&core.paths.database(), true).execute_batch("BEGIN IMMEDIATE; ROLLBACK;").unwrap();
}

#[cfg(windows)]
fn native_path_units(path: &Path) -> usize {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().count()
}

#[cfg(windows)]
fn long_backup_directory(base: &Path) -> PathBuf {
    let mut directory = base.join("long-backups");
    while native_path_units(&directory) < 1100 {
        let remaining = 1100 - native_path_units(&directory);
        assert!(remaining >= 2, "leave room for a separator and a nonempty component");
        let mut component = (remaining - 1).min(60);
        if remaining - component - 1 == 1 { component -= 1; }
        assert!(component > 0);
        directory.push("x".repeat(component));
    }
    assert_eq!(native_path_units(&directory), 1100);
    fs::create_dir_all(&directory).unwrap();
    managed_files::reject_reparse(&directory).unwrap();
    directory
}

#[cfg(windows)]
fn publish_test_paths(paths: &crate::CorePaths, name: &str) -> Vec<u8> {
    let value = json!({
        "schemaVersion":1,
        "id":crate::workspace_id(&paths.root),
        "name":name,
        "paths":paths.describe(),
        "defaultResearchTopic":null,
    });
    crate::workspaces::atomic_json(&paths.root.join(".research-workbench.json"), &value).unwrap();
    fs::read(paths.root.join(".research-workbench.json")).unwrap()
}

#[cfg(windows)]
#[test]
fn product_longpath_core_open_migrates_old_wal_database_with_actual_prebackup() {
    let _hooks = HookReset::new();
    let directory = fixture_directory("product-old-schema-open");
    let main = directory.join("short-main");
    fs::create_dir(&main).unwrap();
    let mut paths = crate::CorePaths::defaults(&main);
    assert!(native_path_units(&paths.database()) < 240, "main DB remains short in this targeted test");
    paths.backups_dir = long_backup_directory(&directory);
    let workspace_manifest = publish_test_paths(&paths, "Synthetic old schema 061");
    let seed = Connection::open_with_flags(paths.database(),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE).unwrap();
    seed.execute_batch(
        "CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL,updated_at TEXT NOT NULL);
         CREATE TABLE notes(id TEXT PRIMARY KEY,paper_id TEXT NOT NULL DEFAULT '',title TEXT NOT NULL,content TEXT NOT NULL,updated_at TEXT NOT NULL);
         PRAGMA user_version=0;",
    ).unwrap();
    for (key, value) in [
        ("zoteroProfileDiscovery", json!(false)),
        ("zoteroUrl", json!("http://127.0.0.1:18761/zotero/")),
        ("restoreWorkspace", json!(false)),
    ] {
        seed.execute("INSERT INTO settings(key,value,updated_at) VALUES(?1,?2,'synthetic')",
            rusqlite::params![key, value.to_string()]).unwrap();
    }
    seed.execute("INSERT INTO notes(id,paper_id,title,content,updated_at) VALUES(?1,'','Synthetic old schema',?2,'synthetic')",
        rusqlite::params![NOTE_ID, "BASELINE061 before WAL"]).unwrap();
    seed.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
    let marker = "OLD_SCHEMA_WAL061 committed before Core::open";
    seed.execute("UPDATE notes SET content=?1 WHERE id=?2", rusqlite::params![marker, NOTE_ID]).unwrap();
    assert_eq!(note_content(&seed), marker);
    assert_eq!(seed.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    let mut wal_name = paths.database().into_os_string();
    wal_name.push("-wal");
    let wal = PathBuf::from(wal_name);
    assert!(wal.is_file() && fs::metadata(&wal).unwrap().len() > 0);
    let before_database_sha = crate::hash(&fs::read(paths.database()).unwrap());
    let before_wal_sha = crate::hash(&fs::read(&wal).unwrap());

    // Keep the seed handle alive: the last-close checkpoint cannot erase the WAL premise.
    let core = Core::open(&main).unwrap();
    assert_eq!(core.secrets.backend(), "memory");
    assert_database(&core.db.lock().unwrap(), marker);
    let archived = unique_backup(&paths.backups_dir, "pre-migration-", None);
    let snapshot_path = archived.join("workbench.sqlite");
    assert!(native_path_units(&snapshot_path) > 1100);
    let snapshot = open_database(&snapshot_path, false);
    assert_eq!(note_content(&snapshot), marker);
    assert_eq!(snapshot.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    assert_eq!(snapshot.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0)).unwrap(), "ok");
    let tables: Vec<String> = snapshot.prepare(
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    ).unwrap().query_map([], |row| row.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
    assert_eq!(tables, vec!["notes", "settings"]);
    assert_eq!(snapshot.query_row("SELECT COUNT(*) FROM settings", [], |row| row.get::<_, i64>(0)).unwrap(), 3);
    assert_eq!(snapshot.query_row("SELECT value FROM settings WHERE key='zoteroProfileDiscovery'", [], |row| row.get::<_, String>(0)).unwrap(), "false");
    let manifest: Value = serde_json::from_slice(&fs::read(archived.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["schemaVersion"], 0);
    assert_eq!(manifest["observedSchemaVersionAtOpen"], 0);
    assert_eq!(manifest["reason"], "pre-migration");
    assert_eq!(manifest["integrity"], "ok");
    assert_eq!(manifest["originalMarkdownPreserved"], true);
    assert_eq!(fs::read_to_string(archived.join("notes").join(format!("{NOTE_ID}.md"))).unwrap(), marker);
    assert_eq!(fs::read(main.join(".research-workbench.json")).unwrap(), workspace_manifest);
    assert_eq!(note_content(&seed), marker);
    assert_eq!(seed.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0)).unwrap(), SCHEMA_VERSION);
    crate::workspaces::atomic_json(&directory.join("product-entry-receipt.json"), &json!({
        "status":"PASS","entry":"Core::open","sourceSchemaVersion":0,"currentSchemaVersion":SCHEMA_VERSION,
        "sourceDatabase":paths.database(),"sourceDatabaseShaBeforeMigration":before_database_sha,
        "sourceWalShaBeforeMigration":before_wal_sha,"committedWalMarker":marker,
        "preMigrationSnapshot":snapshot_path,"snapshotUtf16Units":native_path_units(&snapshot_path),
        "snapshotSha256":crate::hash(&fs::read(&snapshot_path).unwrap()),"manifest":manifest,
        "sourceBytesMayChangeBecauseMigrationIsAuthorized":true,
    })).unwrap();
}

#[cfg(windows)]
#[test]
fn product_longpath_workspace_migration_creates_real_snapshot_and_holds_guard() {
    let _hooks = HookReset::new();
    let mut fixture = Fixture::create("product-workspace-migration");
    assert!(native_path_units(&fixture.core.paths.database()) < 240, "source main DB remains short");
    fixture.core.paths.backups_dir = long_backup_directory(&fixture._directory);
    let source_manifest = publish_test_paths(&fixture.core.paths, "Synthetic managed migration 061");
    let source_identity = crate::workspace_id(&fixture.core.root);
    let source_trees = crate::retained_managed_trees(&fixture.core.db.lock().unwrap()).unwrap();
    assert_eq!(source_trees.len(), 1);
    crate::verify_managed_trees(&fixture.core.paths.vault_dir, &source_trees).unwrap();
    let target = fixture._directory.join("short-target");
    assert!(!target.exists());
    let preview = fixture.core.call("workspaces.migration.preview", json!({"path":target})).unwrap();
    let (result, guard) = fixture.core.prepare_workspace_migration(&json!({
        "path":target,"confirmed":true,"previewToken":preview["token"],"sourceWorkspaceId":source_identity,
    })).unwrap();
    assert_eq!(result["sourceRetained"], true);
    assert_eq!(result["integrity"], "ok");
    let receipt_path = PathBuf::from(result["receiptPath"].as_str().unwrap());
    let receipt: Value = serde_json::from_slice(&fs::read(&receipt_path).unwrap()).unwrap();
    assert_eq!(receipt["status"], "verified-copy-awaiting-switch");
    assert_eq!(receipt["integrity"], "ok");
    assert_eq!(receipt["sourceWorkspaceId"], source_identity);
    assert_eq!(receipt["sourceManifestSha256"], crate::hash(&source_manifest));
    assert_eq!(receipt["managedFiles"]["verified"], true);
    let snapshot_path = receipt_path.parent().unwrap().join("workbench.sqlite");
    assert!(native_path_units(&snapshot_path) > 1100);
    let snapshot = open_database(&snapshot_path, false);
    assert_database(&snapshot, CURRENT_CONTENT);
    let receipt_trees: Vec<managed_files::ManagedTreeRef> = serde_json::from_value(receipt["managedFiles"]["trees"].clone()).unwrap();
    assert_eq!(receipt_trees, source_trees);
    assert_eq!(crate::retained_managed_trees(&snapshot).unwrap(), source_trees);
    for file in receipt["fileManifest"].as_array().unwrap() {
        let backup = PathBuf::from(file["backup"].as_str().unwrap());
        let destination = PathBuf::from(file["target"].as_str().unwrap());
        assert_eq!(managed_files::file_hash(&backup).unwrap(), file["sha256"].as_str().unwrap());
        assert_eq!(managed_files::file_hash(&destination).unwrap(), file["sha256"].as_str().unwrap());
    }
    let writer = open_database(&fixture.core.paths.database(), true);
    writer.busy_timeout(Duration::ZERO).unwrap();
    let lock_error = writer.execute_batch("BEGIN IMMEDIATE").unwrap_err();
    assert!(matches!(lock_error.sqlite_error_code(), Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)));
    assert_database(&fixture.core.db.lock().unwrap(), CURRENT_CONTENT);
    assert_eq!(fs::read(fixture.core.root.join(".research-workbench.json")).unwrap(), source_manifest);
    fixture.source.assert_original_bytes_unchanged();
    drop(guard);
    writer.execute_batch("BEGIN IMMEDIATE; ROLLBACK;").unwrap();

    let destination = Core::open(&target).unwrap();
    assert_eq!(destination.secrets.backend(), "memory");
    assert_database(&destination.db.lock().unwrap(), CURRENT_CONTENT);
    assert_eq!(crate::workspace_id(&destination.root), source_identity);
    let destination_trees = crate::retained_managed_trees(&destination.db.lock().unwrap()).unwrap();
    assert_eq!(destination_trees, source_trees);
    crate::verify_managed_trees(&destination.paths.vault_dir, &destination_trees).unwrap();
    let target_tree = destination.paths.vault_dir.join(managed_files::safe_relative_path(&destination_trees[0].relative_root).unwrap());
    assert_eq!(managed_files::file_hash(&target_tree.join("assets/marker.txt")).unwrap(), crate::hash(MARKER));
    assert_database(&fixture.core.db.lock().unwrap(), CURRENT_CONTENT);
    crate::workspaces::atomic_json(&fixture._directory.join("product-entry-receipt.json"), &json!({
        "status":"PASS","entry":"Core::prepare_workspace_migration","source":fixture.core.paths.describe(),
        "target":destination.paths.describe(),"snapshot":snapshot_path,
        "snapshotUtf16Units":native_path_units(&snapshot_path),"snapshotSha256":crate::hash(&fs::read(&snapshot_path).unwrap()),
        "migrationReceipt":receipt_path,"receipt":receipt,"sourceLogicalDataUnchanged":true,
        "guardBlockedOtherWriter":true,"guardReleaseAllowsWriteTransaction":true,
        "targetOpenedThroughCore":true,
    })).unwrap();
}

#[cfg(windows)]
#[test]
fn product_longpath_restore_reads_source_and_creates_private_stage_and_locked_snapshot() {
    let _hooks = HookReset::new();
    let mut fixture = Fixture::create("product-long-restore");
    assert!(native_path_units(&fixture.core.paths.database()) < 240);
    let original = fixture.source.clone();
    let backups = long_backup_directory(&fixture._directory.join("restore-backup-base"));
    let source = backups.join("retained-source");
    let limits = managed_files::TreeLimits { max_entries:100_000, max_depth:64,
        max_total_bytes:1024*1024*1024, max_file_bytes:256*1024*1024 };
    let tree = managed_files::scan_tree(&original.path, &limits).unwrap();
    managed_files::copy_tree_verified(&original.path, &source, &tree).unwrap();
    fixture.source = ArchiveEvidence::capture(&source);
    fixture.core.paths.backups_dir = backups.clone();
    fixture.core.paths.cache_dir = long_backup_directory(&fixture._directory.join("restore-cache-base"));
    publish_test_paths(&fixture.core.paths, "Synthetic long restore 061");
    assert!(native_path_units(&source.join("workbench.sqlite")) > 1100);
    let initial: Rc<RefCell<Option<ArchiveEvidence>>> = Rc::new(RefCell::new(None));
    let observed = initial.clone();
    let database = fixture.core.paths.database();
    backup_restore::set_test_hook(move |phase| {
        if phase == "before_destination_lock" {
            *observed.borrow_mut() = Some(ArchiveEvidence::capture(
                &unique_backup(&backups, "backup-", None)));
            commit_late_note(&database);
        }
    });
    let result = fixture.core.call("backup.restore", json!({"confirmed":true,"path":source})).unwrap();
    backup_restore::set_test_hook(|_| {});
    let initial = initial.borrow().as_ref().unwrap().clone();
    let locked = PathBuf::from(result["beforeRestoreBackup"].as_str().unwrap());
    assert_eq!(result["databaseRestored"], true);
    assert!(native_path_units(&locked.join("workbench.sqlite")) > 1100);
    fixture.verify_archive(&source, SOURCE_CONTENT, false);
    fixture.verify_archive(&initial.path, CURRENT_CONTENT, false);
    fixture.verify_archive(&locked, LATE_CONTENT, true);
    assert_database(&fixture.core.db.lock().unwrap(), SOURCE_CONTENT);
    fixture.source.assert_original_bytes_unchanged();
    original.assert_original_bytes_unchanged();
    initial.assert_original_bytes_unchanged();
    assert_eq!(fs::read_dir(&fixture.core.paths.cache_dir).unwrap().count(), 0,
        "private stage was used successfully and cleaned by the existing restore lifecycle");
    crate::workspaces::atomic_json(&fixture._directory.join("product-entry-receipt.json"), &json!({
        "status":"PASS","entry":"Core::backup_restore","source":source,
        "sourceUtf16Units":native_path_units(&source.join("workbench.sqlite")),
        "cacheDirectoryUtf16Units":native_path_units(&fixture.core.paths.cache_dir),
        "lockedSnapshotUtf16Units":native_path_units(&locked.join("workbench.sqlite")),
        "result":result,"committedBeforeLock":LATE_CONTENT,"sourceBackupBytesUnchanged":true,
        "initialBackupBytesUnchanged":true,"managedAttachmentSha256":crate::hash(MARKER),
    })).unwrap();
}
