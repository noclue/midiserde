use midiserde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
struct S {
    #[mini(skip_serializing, with = "midiserde::with::base64")]
    payload: Vec<u8>,
}

fn main() {}
