//! Own default temporary fixtures; preserve explicitly requested synthetic evidence.
use crate::managed_files;
use std::{ffi::OsString, io, ops::Deref, path::{Path, PathBuf}};
use tempfile::TempDir;

pub(crate) struct TestFixture {
    path: PathBuf,
    _temporary: Option<TempDir>,
}

impl TestFixture {
    pub(crate) fn create(label: &str) -> Self {
        Self::from_root(label, std::env::var_os("RWB_LONGPATH_TEST_ROOT"))
            .expect("create an independent synthetic fixture")
    }

    fn from_root(label: &str, root: Option<OsString>) -> io::Result<Self> {
        if label.is_empty() || !label.chars().all(|character| character.is_ascii_alphanumeric() || character == '-') {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid synthetic fixture label"));
        }
        let preserve = root.is_some();
        let temporary = match root {
            Some(root) => {
                let base = PathBuf::from(root);
                if !base.is_absolute() || !base.is_dir() {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, "explicit synthetic root must be an existing absolute directory"));
                }
                managed_files::reject_reparse(&base).map_err(io::Error::other)?;
                tempfile::Builder::new().prefix(&format!("{label}-")).tempdir_in(&base)?
            }
            None => tempfile::Builder::new().prefix("rwb061-").tempdir()?,
        };
        managed_files::reject_reparse(temporary.path()).map_err(io::Error::other)?;
        // The explicit argument, rather than process environment, determines ownership.
        Self::finish(temporary, preserve)
    }

    fn finish(temporary: TempDir, preserve: bool) -> io::Result<Self> {
        if preserve {
            let path = temporary.keep();
            println!("preserved_synthetic_fixture={}", path.display());
            Ok(Self { path, _temporary: None })
        } else {
            let path = temporary.path().to_path_buf();
            println!("temporary_synthetic_fixture={}", path.display());
            Ok(Self { path, _temporary: Some(temporary) })
        }
    }
}

impl Deref for TestFixture {
    type Target = Path;
    fn deref(&self) -> &Path { &self.path }
}

impl AsRef<Path> for TestFixture {
    fn as_ref(&self) -> &Path { &self.path }
}

#[test]
fn default_fixture_is_owned_and_removed_on_success_and_unwind() {
    let first = TestFixture::from_root("default", None).unwrap();
    let first_path = first.to_path_buf();
    std::fs::write(first.join("owned-marker"), b"synthetic").unwrap();
    assert!(first_path.is_dir());
    drop(first);
    assert!(!first_path.exists());
    let mut failed_path = None;
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let fixture = TestFixture::from_root("unwind", None).unwrap();
        std::fs::write(fixture.join("owned-marker"), b"synthetic").unwrap();
        failed_path = Some(fixture.to_path_buf());
        panic!("synthetic failure after fixture creation");
    }));
    assert!(failure.is_err());
    assert!(!failed_path.unwrap().exists());
}

#[test]
fn explicit_root_preserves_unique_fixtures_and_preexisting_paths() {
    let owner = tempfile::tempdir().unwrap();
    let base = owner.path();
    std::fs::write(base.join("parent-marker"), b"parent").unwrap();
    std::fs::create_dir(base.join("same-label-existing")).unwrap();
    std::fs::write(base.join("same-label-existing/marker"), b"existing").unwrap();
    let first = TestFixture::from_root("same-label", Some(base.as_os_str().to_os_string())).unwrap();
    let second = TestFixture::from_root("same-label", Some(base.as_os_str().to_os_string())).unwrap();
    assert_ne!(first.to_path_buf(), second.to_path_buf());
    let first_path = first.to_path_buf();
    let second_path = second.to_path_buf();
    std::fs::write(first.join("owned-marker"), b"first").unwrap();
    std::fs::write(second.join("owned-marker"), b"second").unwrap();
    drop(first);
    drop(second);
    assert_eq!(std::fs::read(first_path.join("owned-marker")).unwrap(), b"first");
    assert_eq!(std::fs::read(second_path.join("owned-marker")).unwrap(), b"second");
    assert_eq!(std::fs::read(base.join("parent-marker")).unwrap(), b"parent");
    assert_eq!(std::fs::read(base.join("same-label-existing/marker")).unwrap(), b"existing");
}

#[test]
fn invalid_explicit_roots_and_labels_do_not_create_children() {
    let owner = tempfile::tempdir().unwrap();
    let base = owner.path();
    assert!(TestFixture::from_root("../escape", Some(base.as_os_str().to_os_string())).is_err());
    assert!(TestFixture::from_root("relative", Some(OsString::from("relative-synthetic-root"))).is_err());
    assert!(TestFixture::from_root("missing", Some(base.join("missing").into_os_string())).is_err());
    assert_eq!(std::fs::read_dir(base).unwrap().count(), 0);
}
