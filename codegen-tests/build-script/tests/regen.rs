//! Change the external model and rebuild without `cargo clean`.
use std::fs;
use std::path::Path;
use std::process::Command;

#[test]
fn model_change_regenerates_without_clean() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR"));
    let scratch = src.join("../../target/row-regen");
    let _ = fs::remove_dir_all(&scratch);
    copy_tree(src, &scratch);
    let runtime = src.join("../../midiserde").canonicalize().unwrap();
    let manifest = fs::read_to_string(scratch.join("Cargo.toml")).unwrap();
    let manifest = manifest.replace("../../midiserde", &toml_path(&runtime));
    fs::write(scratch.join("Cargo.toml"), manifest).unwrap();

    let target = scratch.join("target");
    assert!(run(&scratch, &target).success());
    fs::write(scratch.join("schema.txt"), "rowKey\n").unwrap();
    assert!(run(&scratch, &target).success());
    let generated = find_generated(&target);
    let source = fs::read_to_string(generated).unwrap();
    assert!(
        source.contains("\"rowKey\""),
        "schema change did not regenerate the wire key"
    );
    assert!(
        !source.contains("\"rowId\""),
        "regenerated output still uses the previous wire key"
    );
}

fn find_generated(target: &Path) -> std::path::PathBuf {
    let mut found = Vec::new();
    collect_generated(target, &mut found);
    found
        .into_iter()
        .max_by_key(|path| fs::metadata(path).and_then(|meta| meta.modified()).ok())
        .expect("generated row_json.rs")
}

fn collect_generated(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.is_dir() {
            collect_generated(&path, out);
        } else if path.file_name().unwrap() == "row_json.rs" {
            out.push(path);
        }
    }
}

fn run(dir: &Path, target: &Path) -> std::process::ExitStatus {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    Command::new(cargo)
        .args(["test", "--lib", "--", "--exact", "row"])
        .current_dir(dir)
        .env("CARGO_TARGET_DIR", target)
        .status()
        .unwrap()
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if name == "target" || name == "tests" {
            continue;
        }
        let dest = to.join(&name);
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &dest);
        } else {
            fs::copy(entry.path(), dest).unwrap();
        }
    }
}

fn toml_path(path: &Path) -> String {
    let text = path.display().to_string();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    text.replace('\\', "/")
}
