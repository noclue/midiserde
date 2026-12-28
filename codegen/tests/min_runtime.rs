//! Build generated code against the runtime version its header names.
//!
//! Until that version is published this uses the sibling `midiserde` directory.

/// Must match `RUNTIME` in `src/render.rs`; the header assertion checks it.
const RUNTIME: &str = "0.2.0";

#[test]
fn generated_row_compiles_against_the_declared_minimum_runtime() {
    let code = midiserde_codegen::Object::new("Row")
        .field(midiserde_codegen::Field::required("id", "u64").rename("rowId"))
        .field(midiserde_codegen::Field::optional("note", "String").omit_none())
        .build()
        .unwrap();
    assert!(code
        .as_str()
        .contains(&format!("Minimum runtime: midiserde {RUNTIME}")));

    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let scratch = repo.join("target/min-runtime");
    let src = scratch.join("src");
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&src).unwrap();

    let (dependency, offline) = if env!("CARGO_PKG_VERSION") == RUNTIME {
        let runtime = repo.join("midiserde");
        let runtime = runtime.display().to_string();
        let runtime = runtime
            .strip_prefix(r"\\?\")
            .unwrap_or(&runtime)
            .replace('\\', "/");
        (
            format!("midiserde = {{ path = \"{runtime}\", default-features = false }}"),
            true,
        )
    } else {
        (
            format!("midiserde = {{ version = \"={RUNTIME}\", default-features = false }}"),
            false,
        )
    };
    std::fs::write(
        scratch.join("Cargo.toml"),
        format!(
            "[workspace]\n\n[package]\nname = \"midiserde_min_runtime\"\nversion = \"0.1.0\"\nedition = \"2021\"\npublish = false\n\n[dependencies]\n{dependency}\n"
        ),
    )
    .unwrap();
    std::fs::write(
        src.join("lib.rs"),
        format!(
            "struct Row {{ id: u64, note: Option<String> }}\n{}\n#[test]\nfn row_round_trip() {{\n    let row: Row = midiserde::json::from_str(\"{{\\\"rowId\\\":7}}\").unwrap();\n    assert_eq!(row.id, 7);\n    assert_eq!(row.note, None);\n    assert_eq!(midiserde::json::to_string(&row), \"{{\\\"rowId\\\":7}}\");\n}}\n",
            code.as_str()
        ),
    )
    .unwrap();
    let mut command =
        std::process::Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    command.args(["test", "--manifest-path"]);
    command.arg(scratch.join("Cargo.toml"));
    if offline {
        command.arg("--offline");
    }
    let output = command
        .env("CARGO_TARGET_DIR", scratch.join("target"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "minimum runtime consumer failed\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
