use midiserde_codegen::{Field, Generated, Object, UnknownFields};
use std::env;
use std::fs;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    let plain = Object::new("PlainGen")
        .field(Field::required("users", "Vec<String>"))
        .field(Field::required("limit", "u64"))
        .field(Field::required("offset", "u64"))
        .field(Field::required("total", "u64"))
        .build()?;
    let mut sparse = Object::new("SparseGen");
    for name in ["a", "b", "c", "d", "e", "f", "g", "h"] {
        sparse.field(Field::optional(name, "String").omit_none());
    }
    sparse.field(Field::required("id", "u64"));
    let sparse = sparse.build()?;
    let job = Object::new("JobGen")
        .field(Field::required("id", "u64").rename("jobId"))
        .field(Field::required("state", "String"))
        .field(Field::optional("note", "String").null_as_none().omit_none())
        .unknown_fields(UnknownFields::Capture("extra".into()))
        .build()?;
    let mut out = Vec::new();
    for block in [plain, sparse, job] {
        if !out.is_empty() {
            out.push(b'\n');
        }
        Generated::write_to(&block, &mut out)?;
    }
    let dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(dir.join("impls.rs"), out)?;
    let rustc = env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let version = std::process::Command::new(&rustc)
        .arg("-vV")
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .and_then(|text| text.lines().next().map(str::to_string))
        .unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=RUSTC_VERSION={version}");
    if let Ok(target) = env::var("TARGET") {
        println!("cargo:rustc-env=ALLOC_TARGET={target}");
    }
    Ok(())
}
