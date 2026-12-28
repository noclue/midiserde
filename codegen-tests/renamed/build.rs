use midi::codegen::{Field, Object};
use std::env;
use std::fs;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    let code = Object::new("Row")
        .crate_path("::midi")
        .field(Field::required("id", "u64").rename("rowId"))
        .field(
            Field::optional("blob", "Vec<u8>")
                .with("::midi::with::base64")
                .omit_none(),
        )
        .build()?;
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("row_json.rs"), code.to_string())?;
    Ok(())
}
