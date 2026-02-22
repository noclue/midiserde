use midiserde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Deserialize, Serialize)]
struct Pagination {
    limit: u64,
    offset: u64,
    total: u64,
}

#[derive(Debug, Deserialize, Serialize)]
struct UsersWithExtra {
    users: Vec<String>,
    #[mini(flatten)]
    pagination: Pagination,
    #[mini(flatten)]
    extra: HashMap<String, miniserde::json::Value>,
}

fn main() {}
