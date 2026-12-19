pub struct Blob {
    pub bytes: Option<Vec<u8>>,
}

include!("impl.rs");

pub fn link() -> midiserde::protocol::Result<()> {
    let blob: Blob = midiserde::json::from_str("{}")?;
    let _ = midiserde::json::to_string(&blob);
    Ok(())
}
