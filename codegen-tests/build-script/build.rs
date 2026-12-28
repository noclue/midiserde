use midiserde::codegen::{Field, Object};
use std::env;
use std::fs;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=schema.txt");
    let wire = fs::read_to_string("schema.txt")?;
    let wire = wire.trim();
    if wire.is_empty() {
        return Err("schema.txt needs the JSON key for id".into());
    }
    if wire.chars().any(char::is_control) {
        return Err("schema.txt wire key must not contain control characters".into());
    }
    let code = Object::new("Row")
        .field(Field::required("id", "u64").rename(wire))
        .field(Field::optional("note", "String").omit_none())
        .build()?;
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("row_json.rs"), code.to_string())?;
    println!("cargo:rustc-env=ROW_WIRE={wire}");
    Ok(())
}
