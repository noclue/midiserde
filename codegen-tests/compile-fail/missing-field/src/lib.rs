pub struct Row {
    pub note: Option<String>,
}

include!("impl.rs");

pub fn link() -> midiserde::protocol::Result<()> {
    let row: Row = midiserde::json::from_str("{}")?;
    let _ = midiserde::json::to_string(&row);
    Ok(())
}
