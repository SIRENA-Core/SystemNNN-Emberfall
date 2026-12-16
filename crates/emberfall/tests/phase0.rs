//! Phase 0 native-facade smoke tests. These must not depend on the current
//! working directory: the runtime root is created under `std::env::temp_dir()`.

use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_root(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock before epoch")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "emberfall-rs-test-{}-{}-{}",
        tag,
        std::process::id(),
        nanos
    ))
}

#[test]
fn abi_version_is_two() {
    assert_eq!(emberfall::abi_version(), 2);
    assert!(
        emberfall::version_string().contains("emberfall-c/2"),
        "unexpected facade version banner: {}",
        emberfall::version_string()
    );
}

#[test]
fn runtime_create_fork_drop() {
    let root = temp_root("runtime");
    fs::create_dir_all(&root).expect("create temp runtime root");

    let outcome = (|| -> Result<(), emberfall::Error> {
        let runtime = emberfall::Runtime::create(&root)?;
        let forked = runtime.fork()?;
        drop(forked);
        drop(runtime);
        Ok(())
    })();

    let _ = fs::remove_dir_all(&root);
    outcome.expect("runtime create/fork/drop should succeed");
}

#[test]
fn runtime_can_be_created_twice_and_forked_from_fork() {
    let root = temp_root("nested");
    fs::create_dir_all(&root).expect("create temp runtime root");

    let outcome = (|| -> Result<(), emberfall::Error> {
        let first = emberfall::Runtime::create(&root)?;
        let child = first.fork()?;
        let grandchild = child.fork()?;
        drop(grandchild);
        drop(child);
        drop(first);
        Ok(())
    })();

    let _ = fs::remove_dir_all(&root);
    outcome.expect("nested fork chain should succeed");
}

#[cfg(unix)]
#[test]
fn rejects_non_utf8_path() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    let bad = Path::new(OsStr::from_bytes(b"emberfall-\xff-bad-path"));
    let error = emberfall::Runtime::create(bad).expect_err("non-UTF-8 path must be rejected");
    assert_eq!(error.code(), 1, "EF_STATUS_INVALID_ARGUMENT");
    assert!(
        error.message().contains("UTF-8"),
        "unexpected message: {}",
        error.message()
    );
}
