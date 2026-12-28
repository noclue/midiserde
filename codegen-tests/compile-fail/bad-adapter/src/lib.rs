use midiserde::protocol::{de, Result};

pub struct Row {
    pub id: u64,
}

mod bad {
    use super::{de, Result};

    pub fn begin(out: &mut Option<String>) -> &mut dyn de::Visitor {
        let _ = out;
        <dyn de::Visitor>::ignore()
    }
}

include!("impl.rs");

pub fn link() -> Result<()> {
    let row: Row = midiserde::json::from_str(r#"{"id":1}"#)?;
    let _ = midiserde::json::to_string(&row);
    Ok(())
}
