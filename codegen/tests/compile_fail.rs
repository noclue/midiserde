use midiserde_codegen::{Field, Object};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[test]
fn generated_consumers_fail_for_the_expected_reasons() {
    check_fixture(
        "missing-field",
        Object::new("Row")
            .field(Field::required("id", "u64"))
            .field(Field::optional("note", "String").omit_none())
            .build()
            .unwrap()
            .to_string(),
        &["no field `id`", "Row"],
    );
    check_fixture(
        "bad-adapter",
        Object::new("Row")
            .field(Field::required("id", "u64").with("bad"))
            .build()
            .unwrap()
            .to_string(),
        &["bad::begin", "mismatched types"],
    );
    check_fixture(
        "missing-feature",
        Object::new("Blob")
            .field(
                Field::optional("bytes", "Vec<u8>")
                    .with("::midiserde::with::base64")
                    .omit_none(),
            )
            .build()
            .unwrap()
            .to_string(),
        &["base64", "midiserde::with"],
    );
}

fn check_fixture(dir: &str, generated: String, needles: &[&str]) {
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let fixture = repo.join("codegen-tests/compile-fail").join(dir);
    let checked = fs::read_to_string(fixture.join("src/impl.rs")).unwrap();
    assert_eq!(
        checked, generated,
        "regenerate codegen-tests/compile-fail/{dir}/src/impl.rs"
    );

    let scratch = repo.join("target/compile-fail").join(dir);
    let _ = fs::remove_dir_all(&scratch);
    copy_tree(&fixture, &scratch);
    fs::write(scratch.join("src/impl.rs"), generated).unwrap();
    let output = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["check", "--offline", "--manifest-path"])
        .arg(scratch.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", scratch.join("target"))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{dir} compiled\n{stderr}");
    for needle in needles {
        assert!(
            stderr.contains(needle),
            "{dir} stderr did not mention {needle}:\n{stderr}"
        );
    }
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name() == "target" {
            continue;
        }
        let dest = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &dest);
        } else {
            fs::copy(entry.path(), dest).unwrap();
        }
    }
}
