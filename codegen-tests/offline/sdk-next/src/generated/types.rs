#[derive(Clone, Debug)]
pub enum State {
    Queued,
    Done,
    Paused,
    Other(String),
}

#[derive(Clone, Debug)]
pub struct Retry {
    pub after_seconds: u64,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub id: u64,
    pub state: State,
    pub note: Option<String>,
    pub retry: Option<Retry>,
    pub extra: std::collections::BTreeMap<String, midiserde::json::Value>,
}
