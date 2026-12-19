#[derive(Clone, Debug)]
pub enum State {
    Queued,
    Done,
    Other(String),
}

#[derive(Clone, Debug)]
pub struct Job {
    pub id: u64,
    pub state: State,
    pub note: Option<String>,
    pub extra: std::collections::BTreeMap<String, midiserde::json::Value>,
}
