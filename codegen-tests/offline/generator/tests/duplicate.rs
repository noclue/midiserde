use midiserde::codegen::{Field, Object};
use std::fs;
use std::path::PathBuf;

#[test]
fn duplicate_key_does_not_overwrite_a_good_sdk() {
    let offline = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let scratch = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../target/sdk-duplicate");
    let _ = fs::remove_dir_all(&scratch);
    copy(&offline.join("sdk"), &scratch.join("sdk"));
    copy(&offline.join("sdk-next"), &scratch.join("sdk-next"));
    job_generator::duplicate_leaves_files_alone(&scratch).unwrap();
}

#[test]
fn wrapped_impl_matches_the_checked_in_file() {
    let code = Object::new("Wrapped")
        .field(Field::required("retry", "Retry"))
        .field(Field::required("flag", "bool"))
        .build()
        .unwrap();
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../interop/src/wrapped_json.rs");
    let checked = fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(checked, code.to_string(), "regenerate {}", path.display());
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
