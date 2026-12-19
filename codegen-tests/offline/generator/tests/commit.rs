//! A failed second-file replacement restores the first generated file.
use std::fs;
use std::path::PathBuf;

#[test]
fn failed_impl_replace_restores_types() {
    let offline = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let scratch = std::env::temp_dir().join(format!("midiserde-commit-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    copy(&offline.join("sdk"), &scratch.join("sdk"));
    copy(&offline.join("sdk-next"), &scratch.join("sdk-next"));
    let types = scratch.join("sdk/src/generated/types.rs");
    let impls = scratch.join("sdk/src/generated/impls.rs");
    let before = fs::read_to_string(&types).unwrap();
    fs::write(&types, format!("{before}// stale\n")).unwrap();
    fs::remove_file(&impls).unwrap();
    fs::create_dir(&impls).unwrap();
    fs::write(impls.join("block"), "not a file").unwrap();
    let backup = impls.with_extension("rs.bak");
    fs::create_dir(&backup).unwrap();
    fs::write(backup.join("block"), "keep backup occupied").unwrap();
    let failed = job_generator::sync_to(
        &scratch,
        job_generator::monday(),
        job_generator::friday(),
        false,
    );
    assert!(
        failed.is_err(),
        "directory destination unexpectedly committed"
    );
    let restored = fs::read_to_string(&types).unwrap();
    assert_eq!(restored, format!("{before}// stale\n"));
    let _ = fs::remove_dir_all(&scratch);
}

fn copy(from: &std::path::Path, to: &std::path::Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let dest = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &dest);
        } else {
            fs::copy(entry.path(), dest).unwrap();
        }
    }
}
