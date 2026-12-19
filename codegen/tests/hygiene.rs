//! Generated helpers must compile beside consumer constants and denied warnings.

use midiserde_codegen::{Field, Object};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

#[test]
fn generated_helpers_survive_module_constants_and_denied_warnings() {
    let mut wide = Object::new("Wide");
    for index in 0..9 {
        wide.field(Field::required(format!("f{index}"), "u64"));
    }
    let wide = wide.build().unwrap();
    let paren = Object::new("Paren")
        .field(Field::required("id", "(u64)"))
        .build()
        .unwrap();

    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let scratch = repo.join("target/hygiene-consumer");
    let src = scratch.join("src");
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir_all(&src).unwrap();
    fs::write(
        scratch.join("Cargo.toml"),
        format!(
            r#"[workspace]

[package]
name = "midiserde_codegen_hygiene"
version = "0.1.0"
edition = "2021"
publish = false

[dependencies]
midiserde = {{ path = "{}", default-features = false }}
"#,
            toml_path(&repo.join("midiserde"))
        ),
    )
    .unwrap();
    fs::write(
        src.join("lib.rs"),
        format!(
            "#![deny(warnings)]\n#![forbid(unsafe_code)]\n\
             #[allow(non_upper_case_globals)]\n\
             const probe: usize = 0;\n\
             struct Unit;\n\
             struct Wide {{ f0: u64, f1: u64, f2: u64, f3: u64, f4: u64, f5: u64, f6: u64, f7: u64, f8: u64 }}\n\
             struct Paren {{ id: u64 }}\n\
             {}\n{}\n\
             pub fn linked() {{\n\
                 assert_eq!(probe, 0);\n\
                 let _ = Unit;\n\
                 let wide: Wide = midiserde::json::from_str(\"{{\\\"f0\\\":0,\\\"f1\\\":1,\\\"f2\\\":2,\\\"f3\\\":3,\\\"f4\\\":4,\\\"f5\\\":5,\\\"f6\\\":6,\\\"f7\\\":7,\\\"f8\\\":8}}\").unwrap();\n\
                 assert_eq!(wide.f8, 8);\n\
                 let paren: Paren = midiserde::json::from_str(\"{{\\\"id\\\":7}}\").unwrap();\n\
                 assert_eq!(midiserde::json::to_string(&paren), \"{{\\\"id\\\":7}}\");\n\
             }}\n\
             #[cfg(test)]\n\
             mod tests {{\n\
                 #[test]\n\
                 fn helpers_run() {{ super::linked(); }}\n\
             }}\n",
            wide.as_str(),
            paren.as_str()
        ),
    )
    .unwrap();

    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let output = Command::new(cargo)
        .args(["test", "--offline", "--manifest-path"])
        .arg(scratch.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", scratch.join("target"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "hygiene consumer failed\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn toml_path(path: &std::path::Path) -> String {
    let text = path.display().to_string();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    text.replace('\\', "/")
}
