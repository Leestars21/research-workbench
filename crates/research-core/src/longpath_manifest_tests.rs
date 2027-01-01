//! Direct restore checks for incomplete locked snapshots without managed trees.
use crate::{text, Core, SCHEMA_VERSION};
use serde_json::{json, Value};
use std::{collections::{BTreeMap, BTreeSet}, fs, path::{Path, PathBuf}};

const NOTE_ID: &str = "note-manifest-061";
const SOURCE_CONTENT: &str = "SYNTHETIC source before restore";
const CURRENT_CONTENT: &str = "SYNTHETIC current data must survive rejected restore";

struct Fixture {
    core: Core,
    source: PathBuf,
    manifest: Value,
    _directory: tempfile::TempDir,
}

impl Fixture {
    fn create(relative: &str) -> Self {
        Self::create_with_workspace(relative, "workspace")
    }

    fn create_with_workspace(relative: &str, workspace: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let core = Core::open(directory.path().join(workspace)).unwrap();
        assert_eq!(core.secrets.backend(), "memory");
        core.put_setting("zoteroUrl", &json!("http://127.0.0.1:1")).unwrap();
        core.put_setting("zoteroProfileDiscovery", &json!(false)).unwrap();
        core.call("notes.save", json!({"id":NOTE_ID,"title":"Synthetic manifest test", "content":SOURCE_CONTENT,"createOnly":true})).unwrap();
        let backup = core.call("backup", json!({})).unwrap();
        assert!(backup["managedFiles"]["trees"].as_array().unwrap().is_empty());
        let original = PathBuf::from(text(&backup, "path"));
        let manifest = serde_json::from_slice(&fs::read(original.join("manifest.json")).unwrap()).unwrap();
        let source = core.paths.backups_dir.join(relative);
        fs::create_dir_all(&source).unwrap();
        // These are newly owned synthetic files; the first complete backup stays intact.
        fs::copy(original.join("workbench.sqlite"), source.join("workbench.sqlite")).unwrap();
        fs::write(source.join("manifest.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
        core.call("notes.save", json!({"id":NOTE_ID,"title":"Synthetic manifest test", "content":CURRENT_CONTENT})).unwrap();
        Self { core, source, manifest, _directory: directory }
    }

    fn write_manifest(&self, manifest: &Value) {
        fs::write(self.source.join("manifest.json"), serde_json::to_vec(manifest).unwrap()).unwrap();
    }

    fn locked_manifest(&self) -> Value {
        let mut manifest = self.manifest.clone();
        manifest["restoreDestinationLocked"] = json!(true);
        manifest
    }

    fn restore(&self, path: &Path) -> crate::CoreResult<Value> {
        self.core.call("backup.restore", json!({"path":path,"confirmed":true}))
    }

    fn assert_rejected_unchanged(&self, path: &Path) {
        let rows = crate::agent_data_compatibility_tests::legacy_rows(&self.core.db.lock().unwrap());
        let database = fs::read(self.core.paths.database()).unwrap();
        let backups = snapshot_directory(&self.core.paths.backups_dir);
        let notes = snapshot_directory(&self.core.paths.notes());
        let error = self.restore(path).unwrap_err();
        assert!(error.contains("清单"), "unexpected rejection: {error}");
        assert_eq!(crate::agent_data_compatibility_tests::legacy_rows(&self.core.db.lock().unwrap()), rows);
        assert_eq!(fs::read(self.core.paths.database()).unwrap(), database);
        assert_eq!(snapshot_directory(&self.core.paths.backups_dir), backups, "rejected restore created or changed a backup");
        assert_eq!(snapshot_directory(&self.core.paths.notes()), notes);
        assert!(!fs::read_dir(&self.core.paths.cache_dir).unwrap().any(|entry| entry.unwrap().file_name().to_string_lossy().starts_with("restore-stage-")));
        let current: String = self.core.db.lock().unwrap().query_row("SELECT content FROM notes WHERE id=?1", [NOTE_ID], |row| row.get(0)).unwrap();
        assert_eq!(current, CURRENT_CONTENT);
        println!("rejected_direct_restore={} error={error}", path.display());
    }

    fn assert_restored(&self) {
        self.assert_restored_from(&self.source);
    }

    fn assert_restored_from(&self, path: &Path) {
        let result = self.restore(path).unwrap();
        assert_eq!(result["databaseRestored"], true);
        assert_eq!(result["schemaVersion"], SCHEMA_VERSION);
        let database = self.core.db.lock().unwrap();
        let content: String = database.query_row("SELECT content FROM notes WHERE id=?1", [NOTE_ID], |row| row.get(0)).unwrap();
        assert_eq!(content, SOURCE_CONTENT);
        let integrity: String = database.query_row("PRAGMA integrity_check", [], |row| row.get(0)).unwrap();
        assert_eq!(integrity, "ok");
    }
}

fn snapshot_directory(root: &Path) -> (BTreeSet<PathBuf>, BTreeMap<PathBuf, Vec<u8>>) {
    fn collect(root: &Path, path: &Path, directories: &mut BTreeSet<PathBuf>, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let relative = path.strip_prefix(root).unwrap().to_path_buf();
            let kind = entry.file_type().unwrap();
            assert!(!kind.is_symlink(), "synthetic fixture must contain no links");
            if kind.is_dir() {
                directories.insert(relative);
                collect(root, &path, directories, files);
            } else {
                files.insert(relative, fs::read(path).unwrap());
            }
        }
    }
    let mut directories = BTreeSet::new();
    let mut files = BTreeMap::new();
    collect(root, root, &mut directories, &mut files);
    (directories, files)
}

#[test]
fn missing_locked_manifest_direct_restore_is_rejected_without_new_backups() {
    let fixture = Fixture::create("before-restore-locked-missing");
    fs::remove_file(fixture.source.join("manifest.json")).unwrap();
    fixture.assert_rejected_unchanged(&fixture.source);
}

#[test]
fn null_locked_manifest_direct_restore_is_rejected_without_new_backups() {
    let fixture = Fixture::create("before-restore-locked-null");
    fixture.write_manifest(&Value::Null);
    fixture.assert_rejected_unchanged(&fixture.source);
}

#[test]
fn invalid_locked_manifest_shape_version_integrity_and_flags_are_rejected() {
    let invalid = [
        ("array", json!([])), ("string", json!("manifest")), ("object", json!({})),
        ("version", json!({"version":2})), ("schema", json!({"schemaVersion":SCHEMA_VERSION+1})),
        ("integrity", json!({"integrity":"failed"})), ("flag-false", json!({"restoreDestinationLocked":false})),
        ("flag-string", json!({"restoreDestinationLocked":"true"})), ("flag-null", json!({"restoreDestinationLocked":null})),
        ("authority", json!({"notesAuthority":"unknown"})), ("workspace", json!({"workspaceId":"invalid id"})),
        ("managed", json!({"managedFiles":null})),
    ];
    for (label, mutation) in invalid {
        let fixture = Fixture::create(&format!("before-restore-locked-{label}"));
        let manifest = if let Some(fields) = mutation.as_object() {
            if fields.is_empty() { mutation } else {
                let mut manifest = fixture.locked_manifest();
                for (key, value) in fields { manifest[key] = value.clone(); }
                manifest
            }
        } else { mutation };
        fixture.write_manifest(&manifest);
        fixture.assert_rejected_unchanged(&fixture.source);
    }
    let fixture = Fixture::create("before-restore-locked-missing-flag");
    fixture.assert_rejected_unchanged(&fixture.source);
}

#[test]
fn reserved_case_nested_and_duplicate_names_cannot_bypass_manifest_gate() {
    for relative in ["BEFORE-RESTORE-LOCKED-case", "before-restore-locked-any-suffix/legacy-child",
        "before-restore-locked-outer/before-restore-locked-inner/legacy-child"] {
        let fixture = Fixture::create(relative);
        fs::remove_file(fixture.source.join("manifest.json")).unwrap();
        fixture.assert_rejected_unchanged(&fixture.source);
        let trailing = PathBuf::from(format!("{}{}", fixture.source.display(), std::path::MAIN_SEPARATOR));
        fixture.assert_rejected_unchanged(&trailing);
    }
}

#[test]
fn requested_reserved_component_is_checked_before_canonical_alias_removes_it() {
    let fixture = Fixture::create("legacy-alias-target");
    fs::remove_file(fixture.source.join("manifest.json")).unwrap();
    let reserved = fixture.core.paths.backups_dir.join("before-restore-locked-alias");
    fs::create_dir(&reserved).unwrap();
    let requested = reserved.join("..").join("legacy-alias-target");
    assert_eq!(requested.canonicalize().unwrap(), fixture.source.canonicalize().unwrap());
    fixture.assert_rejected_unchanged(&requested);
}

#[test]
fn valid_locked_manifest_direct_restore_succeeds_without_managed_trees() {
    let fixture = Fixture::create("before-restore-locked-valid");
    fixture.write_manifest(&fixture.locked_manifest());
    fixture.assert_restored();
}

#[test]
fn legacy_without_manifest_direct_restore_remains_supported() {
    let fixture = Fixture::create("legacy-without-manifest");
    fs::remove_file(fixture.source.join("manifest.json")).unwrap();
    fixture.assert_restored();
    assert!(!fixture.source.join("manifest.json").exists());
}

#[test]
fn reserved_workspace_root_alias_does_not_reclassify_a_legacy_backup() {
    let fixture = Fixture::create_with_workspace("legacy-without-manifest", "before-restore-locked-workspace");
    fs::remove_file(fixture.source.join("manifest.json")).unwrap();
    let alias = fixture._directory.path().join("synthetic-alias");
    fs::create_dir(&alias).unwrap();
    let requested = alias.join("..").join("before-restore-locked-workspace")
        .join(fixture.source.strip_prefix(&fixture.core.root).unwrap());
    assert!(requested.strip_prefix(&fixture.core.paths.backups_dir).is_err());
    assert_eq!(requested.canonicalize().unwrap(), fixture.source.canonicalize().unwrap());
    fixture.assert_restored_from(&requested);
    assert!(!fixture.source.join("manifest.json").exists());
}

#[test]
fn authentic_old_schema_without_manifest_migrates_and_restores_original_rows() {
    let (directory, core) = crate::test_support::core();
    assert_eq!(core.secrets.backend(), "memory");
    core.call("notes.save", json!({"id":NOTE_ID,"title":"Synthetic current", "content":CURRENT_CONTENT,"createOnly":true})).unwrap();
    let old_root = directory.path().join("old-schema-source");
    let old = crate::agent_data_compatibility_tests::old_workspace_at_schema(&old_root, 2);
    let expected = crate::agent_data_compatibility_tests::legacy_rows(&old);
    let source = core.paths.backups_dir.join("legacy-schema-2-without-manifest");
    fs::create_dir(&source).unwrap();
    let source_database = source.join("workbench.sqlite");
    let filename = crate::sqlite_snapshot_target::target(&source_database).unwrap();
    old.execute("VACUUM INTO ?1", [filename.as_str()]).unwrap();
    drop(old);
    let source_bytes = fs::read(&source_database).unwrap();
    assert!(!source.join("manifest.json").exists());
    let result = core.call("backup.restore", json!({"path":source,"confirmed":true})).unwrap();
    assert_eq!(result["databaseRestored"], true);
    assert_eq!(result["sourceSchemaVersion"], 2);
    assert_eq!(result["schemaVersion"], SCHEMA_VERSION);
    assert_eq!(crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap()), expected);
    assert_eq!(fs::read(&source_database).unwrap(), source_bytes);
    assert!(!source.join("manifest.json").exists());
}
