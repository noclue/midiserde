use midiserde::{MidiDeserialize, MidiSerialize};
use std::collections::HashMap;

#[derive(Debug, MidiDeserialize, MidiSerialize)]
struct Pagination {
    limit: u64,
    offset: u64,
    total: u64,
}

#[derive(Debug, MidiDeserialize, MidiSerialize)]
struct UsersWithExtra {
    users: Vec<String>,
    #[mini(flatten)]
    pagination: Pagination,
    #[mini(flatten)]
    extra: HashMap<String, miniserde::json::Value>,
}

fn main() {}
