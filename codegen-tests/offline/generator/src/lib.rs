//! One resolved model writes declarations and JSON impls for two SDK revisions.
use midiserde::codegen::{Field, Generated, Object, StringEnum, Unknown, UnknownFields};
use std::fs;
use std::path::{Path, PathBuf};

pub struct SdkFiles {
    pub types: String,
    pub impls: String,
}

pub fn monday() -> SdkFiles {
    sdk_files(&monday_model())
}

pub fn friday() -> SdkFiles {
    sdk_files(&friday_model())
}

struct EnumModel {
    name: &'static str,
    variants: &'static [&'static str],
    wires: &'static [&'static str],
    fallback: Option<&'static str>,
}

struct FieldModel {
    name: &'static str,
    ty: &'static str,
    wire: Option<&'static str>,
    optional: bool,
    null_as_none: bool,
    omit_none: bool,
}

struct StructModel {
    name: &'static str,
    fields: Vec<FieldModel>,
    capture: Option<&'static str>,
}

struct SdkModel {
    states: EnumModel,
    structs: Vec<StructModel>,
}

fn monday_model() -> SdkModel {
    SdkModel {
        states: EnumModel {
            name: "State",
            variants: &["Queued", "Done"],
            wires: &["queued", "done"],
            fallback: Some("Other"),
        },
        structs: vec![StructModel {
            name: "Job",
            fields: vec![
                FieldModel {
                    name: "id",
                    ty: "u64",
                    wire: Some("jobId"),
                    optional: false,
                    null_as_none: false,
                    omit_none: false,
                },
                FieldModel {
                    name: "state",
                    ty: "State",
                    wire: None,
                    optional: false,
                    null_as_none: false,
                    omit_none: false,
                },
                FieldModel {
                    name: "note",
                    ty: "String",
                    wire: None,
                    optional: true,
                    null_as_none: true,
                    omit_none: true,
                },
            ],
            capture: Some("extra"),
        }],
    }
}

fn friday_model() -> SdkModel {
    SdkModel {
        states: EnumModel {
            name: "State",
            variants: &["Queued", "Done", "Paused"],
            wires: &["queued", "done", "paused"],
            fallback: Some("Other"),
        },
        structs: vec![
            StructModel {
                name: "Retry",
                fields: vec![FieldModel {
                    name: "after_seconds",
                    ty: "u64",
                    wire: Some("afterSeconds"),
                    optional: false,
                    null_as_none: false,
                    omit_none: false,
                }],
                capture: None,
            },
            StructModel {
                name: "Job",
                fields: vec![
                    FieldModel {
                        name: "id",
                        ty: "u64",
                        wire: Some("jobId"),
                        optional: false,
                        null_as_none: false,
                        omit_none: false,
                    },
                    FieldModel {
                        name: "state",
                        ty: "State",
                        wire: None,
                        optional: false,
                        null_as_none: false,
                        omit_none: false,
                    },
                    FieldModel {
                        name: "note",
                        ty: "String",
                        wire: None,
                        optional: true,
                        null_as_none: true,
                        omit_none: true,
                    },
                    FieldModel {
                        name: "retry",
                        ty: "Retry",
                        wire: None,
                        optional: true,
                        null_as_none: false,
                        omit_none: true,
                    },
                ],
                capture: Some("extra"),
            },
        ],
    }
}

fn sdk_files(model: &SdkModel) -> SdkFiles {
    let mut states = StringEnum::new(model.states.name);
    for (name, wire) in model.states.variants.iter().zip(model.states.wires) {
        states.variant(*name, *wire);
    }
    if let Some(fallback) = model.states.fallback {
        states.unknown(Unknown::StringVariant(fallback.into()));
    }
    let mut blocks = vec![states.build().expect("state")];
    for item in &model.structs {
        let mut object = Object::new(item.name);
        for field in &item.fields {
            let mut built = if field.optional {
                Field::optional(field.name, field.ty)
            } else {
                Field::required(field.name, field.ty)
            };
            if let Some(wire) = field.wire {
                built = built.rename(wire);
            }
            if field.null_as_none {
                built = built.null_as_none();
            }
            if field.omit_none {
                built = built.omit_none();
            }
            object.field(built);
        }
        if let Some(capture) = item.capture {
            object.unknown_fields(UnknownFields::Capture(capture.into()));
        }
        blocks.push(object.build().expect(item.name));
    }
    SdkFiles {
        types: emit_types(model),
        impls: join(blocks),
    }
}

fn emit_types(model: &SdkModel) -> String {
    let mut out = String::new();
    out.push_str("#[derive(Clone, Debug)]\npub enum ");
    out.push_str(model.states.name);
    out.push_str(" {\n");
    for variant in model.states.variants {
        out.push_str("    ");
        out.push_str(variant);
        out.push_str(",\n");
    }
    if let Some(fallback) = model.states.fallback {
        out.push_str("    ");
        out.push_str(fallback);
        out.push_str("(String),\n");
    }
    out.push_str("}\n");
    for item in &model.structs {
        out.push_str("\n#[derive(Clone, Debug)]\npub struct ");
        out.push_str(item.name);
        out.push_str(" {\n");
        for field in &item.fields {
            out.push_str("    pub ");
            out.push_str(field.name);
            out.push_str(": ");
            if field.optional {
                out.push_str("Option<");
                out.push_str(field.ty);
                out.push('>');
            } else {
                out.push_str(field.ty);
            }
            out.push_str(",\n");
        }
        if let Some(capture) = item.capture {
            out.push_str("    pub ");
            out.push_str(capture);
            out.push_str(": std::collections::BTreeMap<String, midiserde::json::Value>,\n");
        }
        out.push_str("}\n");
    }
    out
}

fn join(blocks: impl IntoIterator<Item = Generated>) -> String {
    let mut out = Vec::new();
    for block in blocks {
        if !out.is_empty() {
            out.push(b'\n');
        }
        block.write_to(&mut out).expect("write block");
    }
    String::from_utf8(out).expect("utf-8")
}

pub fn sdk_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// Write both SDKs, or compare them when `check` is set.
/// Both models are built before any file is replaced.
pub fn sync(check: bool) -> Result<(), String> {
    sync_to(&sdk_root(), monday(), friday(), check)
}

pub fn sync_to(root: &Path, monday: SdkFiles, friday: SdkFiles, check: bool) -> Result<(), String> {
    // Public so tests can inject a destination that cannot be replaced.
    let pending = [(root.join("sdk"), monday), (root.join("sdk-next"), friday)];
    if check {
        for (dir, files) in &pending {
            compare_dir(dir, files)?;
        }
        return Ok(());
    }
    let mut staged = Vec::new();
    for (dir, files) in &pending {
        staged.push(stage_dir(dir, files)?);
    }
    for item in staged {
        commit_dir(item)?;
    }
    Ok(())
}

struct Staged {
    dir: PathBuf,
    types: String,
    impls: String,
}

fn stage_dir(dir: &Path, files: &SdkFiles) -> Result<Staged, String> {
    let gen = dir.join("src/generated");
    fs::create_dir_all(&gen).map_err(|err| err.to_string())?;
    write_temp(&gen.join("types.rs.tmp"), &files.types)?;
    write_temp(&gen.join("impls.rs.tmp"), &files.impls)?;
    Ok(Staged {
        dir: dir.to_path_buf(),
        types: files.types.clone(),
        impls: files.impls.clone(),
    })
}

fn write_temp(path: &Path, contents: &str) -> Result<(), String> {
    fs::write(path, contents).map_err(|err| err.to_string())
}

fn commit_dir(staged: Staged) -> Result<(), String> {
    let gen = staged.dir.join("src/generated");
    let types = gen.join("types.rs");
    let impls = gen.join("impls.rs");
    let previous_types = fs::read_to_string(&types).ok();
    commit_file(&gen.join("types.rs.tmp"), &types, &staged.types)?;
    if let Err(err) = commit_file(&gen.join("impls.rs.tmp"), &impls, &staged.impls) {
        if let Some(previous) = previous_types {
            fs::write(&types, previous).map_err(|restore| {
                format!("{err}; failed to restore {}: {restore}", types.display())
            })?;
        }
        return Err(err);
    }
    Ok(())
}

fn commit_file(tmp: &Path, dest: &Path, next: &str) -> Result<(), String> {
    if dest.exists() {
        let current = fs::read_to_string(dest).unwrap_or_default();
        if current == next {
            let _ = fs::remove_file(tmp);
            return Ok(());
        }
    }
    rename_into_place(tmp, dest)
}

fn rename_into_place(tmp: &Path, dest: &Path) -> Result<(), String> {
    match fs::rename(tmp, dest) {
        Ok(()) => Ok(()),
        Err(_) if dest.exists() => {
            // Some platforms, including Windows, refuse to rename over an existing file.
            let backup = dest.with_extension("rs.bak");
            let _ = fs::remove_file(&backup);
            fs::rename(dest, &backup).map_err(|err| err.to_string())?;
            match fs::rename(tmp, dest) {
                Ok(()) => {
                    let _ = fs::remove_file(&backup);
                    Ok(())
                }
                Err(err) => {
                    fs::rename(&backup, dest).map_err(|restore| {
                        format!("{err}; failed to restore {}: {restore}", dest.display())
                    })?;
                    Err(err.to_string())
                }
            }
        }
        Err(err) => Err(err.to_string()),
    }
}

fn compare_dir(dir: &Path, files: &SdkFiles) -> Result<(), String> {
    let gen = dir.join("src/generated");
    compare_file(&gen.join("types.rs"), &files.types)?;
    compare_file(&gen.join("impls.rs"), &files.impls)?;
    if gen.is_dir() {
        for entry in fs::read_dir(&gen).map_err(|err| err.to_string())? {
            let entry = entry.map_err(|err| err.to_string())?;
            let name = entry.file_name();
            if name != "types.rs" && name != "impls.rs" {
                return Err(format!(
                    "{} is not one of the generated SDK files",
                    entry.path().display()
                ));
            }
        }
    }
    Ok(())
}

fn compare_file(path: &Path, next: &str) -> Result<(), String> {
    let current = fs::read_to_string(path).unwrap_or_default();
    if current == next {
        Ok(())
    } else {
        Err(format!(
            "{} differs from the generator output",
            path.display()
        ))
    }
}

/// A duplicate wire key must fail before any previously good file is replaced.
pub fn duplicate_leaves_files_alone(root: &Path) -> Result<(), String> {
    let before = snapshot(root);
    let failed = sync_models(root, || Ok(monday()), duplicate_friday, false);
    let err = failed.expect_err("duplicate model unexpectedly synchronized");
    if !err.contains("MCG001") {
        return Err(format!("expected MCG001, got {err}"));
    }
    let after = snapshot(root);
    if before != after {
        return Err("duplicate-key failure replaced a previously good file".into());
    }
    Ok(())
}

fn sync_models(
    root: &Path,
    monday: impl FnOnce() -> Result<SdkFiles, String>,
    friday: impl FnOnce() -> Result<SdkFiles, String>,
    check: bool,
) -> Result<(), String> {
    let monday = monday()?;
    let friday = friday()?;
    sync_to(root, monday, friday, check)
}

fn duplicate_friday() -> Result<SdkFiles, String> {
    let err = Object::new("Job")
        .origin(midiserde::codegen::Origin::new("jobs.model", "1"))
        .field(
            Field::required("id", "u64")
                .rename("jobId")
                .origin(midiserde::codegen::Origin::new("jobs.model", "8")),
        )
        .field(
            Field::required("legacy_id", "u64")
                .rename("jobId")
                .origin(midiserde::codegen::Origin::new("jobs.model", "11")),
        )
        .build()
        .expect_err("duplicate jobId");
    Err(err.to_string())
}

fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files = Vec::new();
    if dir.is_dir() {
        collect(dir, &mut files);
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

fn collect(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
    for entry in fs::read_dir(dir).expect("read dir") {
        let entry = entry.expect("entry");
        let path = entry.path();
        if path.is_dir() {
            collect(&path, out);
        } else {
            out.push((path.clone(), fs::read(&path).expect("read file")));
        }
    }
}
