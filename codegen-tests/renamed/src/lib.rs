#![deny(warnings)]
#![forbid(unsafe_code)]

pub struct Row {
    pub id: u64,
    pub blob: Option<Vec<u8>>,
}

include!(concat!(env!("OUT_DIR"), "/row_json.rs"));

pub fn linked() -> midi::protocol::Result<()> {
    let row: Row = midi::json::from_str(r#"{"rowId":7,"blob":"YWI="}"#)?;
    assert_eq!(row.blob.as_deref(), Some(&b"ab"[..]));
    assert_eq!(midi::json::to_string(&row), r#"{"rowId":7,"blob":"YWI="}"#);
    let bare: Row = midi::json::from_str(r#"{"rowId":1}"#)?;
    assert_eq!(midi::json::to_string(&bare), r#"{"rowId":1}"#);
    Ok(())
}

#[test]
fn renamed_runtime_and_adapter() -> midi::protocol::Result<()> {
    linked()
}
