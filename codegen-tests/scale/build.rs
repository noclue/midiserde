use midiserde_codegen::{Field, Generated, Object, StringEnum, Unknown};
use std::env;
use std::fs;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    let mut types = String::new();
    let mut blocks: Vec<Generated> = Vec::new();

    let mut wide = Object::new("Wide");
    types.push_str("pub struct Wide {\n");
    for index in 0..200 {
        let name = format!("f{index:03}");
        wide.field(Field::optional(&name, "u64").omit_none());
        types.push_str(&format!("    pub {name}: Option<u64>,\n"));
    }
    wide.field(Field::required("tail", "u64"));
    types.push_str("    pub tail: u64,\n}\n\n");
    blocks.push(wide.build()?);

    let mut status = StringEnum::new("Status");
    types.push_str("pub enum Status {\n");
    for index in 0..40 {
        let name = format!("V{index}");
        status.variant(&name, format!("v{index}"));
        types.push_str(&format!("    {name},\n"));
    }
    types.push_str("}\n\n");
    blocks.push(status.build()?);

    types.push_str(
        "\
pub struct Node {
    pub value: u64,
    pub child: Option<Box<Node>>,
}

pub struct User {
    pub id: u64,
    pub name: String,
}

pub enum Open {
    Yes,
    No,
    Other(String),
}
",
    );
    blocks.push(
        Object::new("Node")
            .field(Field::required("value", "u64"))
            .field(Field::optional("child", "Box<Node>").omit_none())
            .build()?,
    );
    blocks.push(
        Object::new("User")
            .field(Field::required("id", "u64"))
            .field(Field::required("name", "String"))
            .build()?,
    );
    blocks.push(
        StringEnum::new("Open")
            .variant("Yes", "yes")
            .variant("No", "no")
            .unknown(Unknown::StringVariant("Other".into()))
            .build()?,
    );

    let mut impls = Vec::new();
    for block in blocks {
        if !impls.is_empty() {
            impls.push(b'\n');
        }
        block.write_to(&mut impls)?;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("types.rs"), types)?;
    fs::write(out.join("impls.rs"), impls)?;
    Ok(())
}
