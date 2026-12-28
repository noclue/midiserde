//! Spec §6 coverage that the oracle does not already exercise.

use midiserde_codegen::{Direction, Field, Object, StringEnum};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

#[test]
fn deserialize_only_type_needs_no_serialize_impl() {
    let code = Object::new("ReadOnly")
        .direction(Direction::Deserialize)
        .field(Field::required("id", "u64"))
        .build()
        .unwrap();
    assert!(code.as_str().contains("Deserialize"));
    assert!(!code.as_str().contains("impl ::midiserde::Serialize"));
    compile_consumer(
        "readonly",
        false,
        &format!(
            "struct ReadOnly {{ id: u64 }}\n{}\n\
             pub fn linked() {{\n\
                 let value: ReadOnly = midiserde::json::from_str(\"{{\\\"id\\\":1}}\").unwrap();\n\
                 assert_eq!(value.id, 1);\n\
             }}\n\
             #[cfg(test)]\n\
             mod tests {{\n\
                 #[test]\n\
                 fn reads_without_serialize() {{ super::linked(); }}\n\
             }}\n",
            code.as_str()
        ),
    );
}

#[test]
fn optional_policy_matrix_round_trips_present_values() {
    let mut source = String::new();
    let mut linked = String::from("pub fn linked() {\n");
    let mut index = 0;
    for direction in [
        Direction::Both,
        Direction::Serialize,
        Direction::Deserialize,
    ] {
        for null_as_none in [false, true] {
            for omit_none in [false, true] {
                let name = format!("Row{index}");
                let mut field = Field::optional("note", "String");
                if null_as_none {
                    field = field.null_as_none();
                }
                if omit_none {
                    field = field.omit_none();
                }
                let mut object = Object::new(&name);
                object.direction(direction).field(field);
                let code = object.build().unwrap();
                source.push_str(&format!("struct {name} {{ note: Option<String> }}\n"));
                source.push_str(code.as_str());
                source.push('\n');
                if direction.deserialize() {
                    linked.push_str(&format!(
                        "    let value: {name} = midiserde::json::from_str(\"{{\\\"note\\\":\\\"n\\\"}}\").unwrap();\n\
                             assert_eq!(value.note.as_deref(), Some(\"n\"));\n"
                    ));
                } else {
                    linked.push_str(&format!(
                        "    let value = {name} {{ note: Some(\"n\".into()) }};\n"
                    ));
                }
                if direction.serialize() {
                    linked.push_str(
                        "    assert_eq!(midiserde::json::to_string(&value), \"{\\\"note\\\":\\\"n\\\"}\");\n",
                    );
                }
                index += 1;
            }
        }
    }
    source.push_str(&linked);
    source.push_str(
        "}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn matrix() { super::linked(); }\n}\n",
    );
    compile_consumer("policy", false, &source);
}

#[test]
fn adapter_direction_combinations_compile() {
    let mut source = String::from(
        "mod codec {\n\
             use midiserde::protocol::{de, ser};\n\
             pub fn begin(out: &mut Option<u64>) -> &mut dyn de::Visitor {\n\
                 <u64 as midiserde::Deserialize>::begin(out)\n\
             }\n\
             pub fn serialize(value: &u64) -> ser::Fragment<'_> {\n\
                 <u64 as midiserde::Serialize>::begin(value)\n\
             }\n\
         }\n",
    );
    let mut linked = String::from("pub fn linked() {\n");
    for (index, direction) in [
        Direction::Both,
        Direction::Serialize,
        Direction::Deserialize,
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("Packet{index}");
        let mut object = Object::new(&name);
        object
            .direction(direction)
            .field(Field::required("id", "u64").with("codec"))
            .field(
                Field::optional("raw", "u64")
                    .with("codec")
                    .null_as_none()
                    .omit_none(),
            );
        let code = object.build().unwrap();
        source.push_str(&format!(
            "struct {name} {{ id: u64, raw: Option<u64> }}\n{}\n",
            code.as_str()
        ));
        if direction.deserialize() {
            linked.push_str(&format!(
                "    let value: {name} = midiserde::json::from_str(\"{{\\\"id\\\":7,\\\"raw\\\":3}}\").unwrap();\n\
                     assert_eq!(value.id, 7);\n\
                     assert_eq!(value.raw, Some(3));\n"
            ));
        } else {
            linked.push_str(&format!(
                "    let value = {name} {{ id: 7, raw: Some(3) }};\n"
            ));
        }
        if direction.serialize() {
            linked.push_str(
                "    assert_eq!(midiserde::json::to_string(&value), \"{\\\"id\\\":7,\\\"raw\\\":3}\");\n",
            );
        }
    }
    source.push_str(&linked);
    source.push_str(
        "}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn matrix() { super::linked(); }\n}\n",
    );
    compile_consumer("adapters", false, &source);
}

#[test]
fn serde_drop_and_partial_deserialize_coverage() {
    let closed = StringEnum::new("Closed")
        .variant("Queued", "queued")
        .variant("Done", "done")
        .build()
        .unwrap();
    compile_consumer(
        "parity",
        true,
        &format!(
            r##"
use std::sync::atomic::{{AtomicUsize, Ordering}};

static DROPS: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize, midiserde::Deserialize, midiserde::Serialize)]
struct Agreed {{
    id: u64,
    name: String,
}}

#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum Closed {{
    Queued,
    Done,
}}
{closed}

struct CountDrop;

impl Drop for CountDrop {{
    fn drop(&mut self) {{
        DROPS.fetch_add(1, Ordering::SeqCst);
    }}
}}

struct CountVisitor<'a>(&'a mut Option<CountDrop>);

impl midiserde::Deserialize for CountDrop {{
    fn begin(out: &mut Option<Self>) -> &mut dyn midiserde::protocol::de::Visitor {{
        Box::leak(Box::new(CountVisitor(out)))
    }}
}}

impl midiserde::protocol::de::Visitor for CountVisitor<'_> {{
    fn nonnegative(&mut self, value: u64) -> midiserde::protocol::Result<()> {{
        if value == 0 {{
            return Err(midiserde::protocol::Error);
        }}
        *self.0 = Some(CountDrop);
        Ok(())
    }}
}}

#[derive(midiserde::Deserialize)]
struct Partial {{
    keep: CountDrop,
    fail: CountDrop,
}}

pub fn linked() {{
    let json = r#"{{"id":7,"name":"n"}}"#;
    let midi: Agreed = midiserde::json::from_str(json).unwrap();
    let serde: Agreed = serde_json::from_str(json).unwrap();
    assert_eq!(midi, serde);
    assert_eq!(
        midiserde::json::to_string(&midi),
        serde_json::to_string(&serde).unwrap()
    );

    let queued: Closed = midiserde::json::from_str("\"queued\"").unwrap();
    let serde_queued: Closed = serde_json::from_str("\"queued\"").unwrap();
    assert_eq!(format!("{{queued:?}}"), format!("{{serde_queued:?}}"));
    assert_eq!(midiserde::json::to_string(&queued), "\"queued\"");
    assert_eq!(serde_json::to_string(&serde_queued).unwrap(), "\"queued\"");

    DROPS.store(0, Ordering::SeqCst);
    let failed = midiserde::json::from_str::<Partial>(r#"{{"keep":1,"fail":0}}"#);
    assert!(failed.is_err());
    assert_eq!(DROPS.load(Ordering::SeqCst), 1);

    DROPS.store(0, Ordering::SeqCst);
    let ok = midiserde::json::from_str::<Partial>(r#"{{"keep":1,"fail":2}}"#).unwrap();
    let _ = (&ok.keep, &ok.fail);
    drop(ok);
    assert_eq!(DROPS.load(Ordering::SeqCst), 2);
}}

#[cfg(test)]
mod tests {{
    #[test]
    fn parity_and_drops() {{
        super::linked();
    }}
}}
"##,
            closed = closed.as_str()
        ),
    );
}

fn compile_consumer(name: &str, extras: bool, source: &str) {
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let scratch = repo.join("target/coverage").join(name);
    let src = scratch.join("src");
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir_all(&src).unwrap();
    let extra_deps = if extras {
        "serde = { version = \"1\", features = [\"derive\"] }\nserde_json = \"1\"\n"
    } else {
        ""
    };
    let features = if extras {
        ", features = [\"macros\"]"
    } else {
        ""
    };
    fs::write(
        scratch.join("Cargo.toml"),
        format!(
            r#"[workspace]

[package]
name = "midiserde_codegen_{name}"
version = "0.1.0"
edition = "2021"
publish = false

[dependencies]
midiserde = {{ path = "{}", default-features = false{features} }}
{extra_deps}
"#,
            toml_path(&repo.join("midiserde"))
        ),
    )
    .unwrap();
    fs::write(src.join("lib.rs"), format!("#![deny(warnings)]\n{source}")).unwrap();
    let output = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["test", "--offline", "--manifest-path"])
        .arg(scratch.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", scratch.join("target"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{name} consumer failed\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn toml_path(path: &std::path::Path) -> String {
    let text = path.display().to_string();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    text.replace('\\', "/")
}
