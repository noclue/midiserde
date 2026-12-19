#![deny(warnings)]
#![forbid(unsafe_code)]

pub struct Row {
    pub id: u64,
    pub note: Option<String>,
}

include!(concat!(env!("OUT_DIR"), "/row_json.rs"));

pub fn linked() -> midiserde::protocol::Result<()> {
    let wire = std::fs::read_to_string("schema.txt").unwrap();
    let raw = format!(r#"{{"{}":7}}"#, wire.trim());
    let row: Row = midiserde::json::from_str(&raw)?;
    assert_eq!(row.note, None);
    assert_eq!(midiserde::json::to_string(&row), raw);
    Ok(())
}

#[test]
fn row() -> midiserde::protocol::Result<()> {
    linked()
}
