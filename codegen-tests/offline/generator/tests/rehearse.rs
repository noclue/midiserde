//! Copy an SDK and its app out of the repo and build them with only the runtime.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[test]
fn monday_and_friday_copies_build_alone() {
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let runtime = repo.join("midiserde").canonicalize().unwrap();
    for (sdks, app, allowed) in [
        (
            &["sdk"][..],
            "app",
            &["job-app", "job-sdk", "midiserde"][..],
        ),
        (
            &["sdk-next", "sdk"][..],
            "app-next",
            &["job-app-next", "job-sdk-next", "job-sdk", "midiserde"][..],
        ),
    ] {
        let scratch =
            std::env::temp_dir().join(format!("midiserde-rehearse-{app}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&scratch);
        for sdk in sdks {
            copy_sdk(
                &repo.join("codegen-tests/offline").join(sdk),
                &scratch.join(sdk),
            );
            rewrite_runtime_path(&scratch.join(sdk).join("Cargo.toml"), &runtime);
        }
        copy_app(
            &repo.join("codegen-tests/offline").join(app),
            &scratch.join(app),
        );
        let app_manifest = scratch.join(app).join("Cargo.toml");
        rewrite_runtime_path(&app_manifest, &runtime);

        let target = scratch.join("target");
        let status = cargo(&app_manifest, &target, &["test", "--offline"]);
        assert!(
            status.status.success(),
            "{app} copy failed\n{}{}",
            String::from_utf8_lossy(&status.stdout),
            String::from_utf8_lossy(&status.stderr)
        );
        let tree = cargo(
            &app_manifest,
            &target,
            &["tree", "-e", "normal,build", "--offline"],
        );
        assert!(
            tree.status.success(),
            "{app} tree failed\n{}",
            String::from_utf8_lossy(&tree.stderr)
        );
        let tree_text = String::from_utf8(tree.stdout).unwrap();
        for banned in [
            "midiserde_codegen",
            "midi-codegen-core",
            "midi-internal",
            "prettyplease",
        ] {
            assert!(
                !tree_text.contains(banned),
                "{app} tree contains {banned}:\n{tree_text}"
            );
        }
        assert!(tree_text.contains("midiserde "), "{tree_text}");

        let metadata = cargo(
            &app_manifest,
            &target,
            &["metadata", "--format-version", "1", "--offline"],
        );
        assert!(
            metadata.status.success(),
            "{app} metadata failed\n{}",
            String::from_utf8_lossy(&metadata.stderr)
        );
        let meta = String::from_utf8(metadata.stdout).unwrap();
        let packages = metadata_packages(&meta);
        for banned in [
            "midiserde_codegen",
            "midi-codegen-core",
            "midi-internal",
            "prettyplease",
        ] {
            assert!(
                !packages.iter().any(|pkg| pkg.name == banned),
                "{app} metadata contains {banned}"
            );
        }
        for pkg in packages.iter().filter(|pkg| pkg.local) {
            assert!(
                allowed.contains(&pkg.name.as_str()),
                "{app} resolved unexpected local package {}",
                pkg.name
            );
        }
        for required in allowed {
            assert!(
                packages
                    .iter()
                    .any(|pkg| pkg.local && pkg.name == *required),
                "{app} metadata is missing local package {required}"
            );
        }
        let _ = fs::remove_dir_all(&scratch);
    }
}

fn rewrite_runtime_path(manifest: &Path, runtime: &Path) {
    let text = fs::read_to_string(manifest).unwrap();
    let text = text.replace("../../../midiserde", &toml_path(runtime));
    fs::write(manifest, text).unwrap();
}

fn cargo(manifest: &Path, target: &Path, args: &[&str]) -> std::process::Output {
    let program = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mut command = Command::new(program);
    command
        .arg(args[0])
        .arg("--manifest-path")
        .arg(manifest)
        .args(&args[1..])
        .env("CARGO_TARGET_DIR", target);
    command.output().unwrap()
}

fn copy_sdk(from: &Path, to: &Path) {
    fs::create_dir_all(to.join("src/generated")).unwrap();
    for rel in [
        "Cargo.toml",
        "Cargo.lock",
        "README.md",
        "src/lib.rs",
        "src/generated/types.rs",
        "src/generated/impls.rs",
    ] {
        copy_file(&from.join(rel), &to.join(rel));
    }
}

fn copy_app(from: &Path, to: &Path) {
    fs::create_dir_all(to.join("src")).unwrap();
    fs::create_dir_all(to.join("tests")).unwrap();
    for rel in ["Cargo.toml", "Cargo.lock", "README.md", "src/lib.rs"] {
        copy_file(&from.join(rel), &to.join(rel));
    }
    for entry in fs::read_dir(from.join("tests")).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            copy_file(&entry.path(), &to.join("tests").join(entry.file_name()));
        }
    }
}

fn copy_file(from: &Path, to: &Path) {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::copy(from, to).unwrap();
}

fn toml_path(path: &Path) -> String {
    let text = path.display().to_string();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    text.replace('\\', "/")
}

struct MetaPackage {
    name: String,
    local: bool,
}

fn metadata_packages(metadata: &str) -> Vec<MetaPackage> {
    let value: midiserde::json::Value =
        midiserde::json::from_str(metadata).expect("parse cargo metadata");
    let midiserde::json::Value::Object(root) = value else {
        panic!("cargo metadata is not an object");
    };
    let Some(midiserde::json::Value::Array(packages)) = root.get("packages") else {
        panic!("cargo metadata is missing packages");
    };
    packages
        .iter()
        .map(|pkg| {
            let midiserde::json::Value::Object(pkg) = pkg else {
                panic!("cargo metadata package is not an object");
            };
            let Some(midiserde::json::Value::String(name)) = pkg.get("name") else {
                panic!("cargo metadata package is missing a name");
            };
            MetaPackage {
                name: name.clone(),
                local: matches!(pkg.get("source"), None | Some(midiserde::json::Value::Null)),
            }
        })
        .collect()
}
