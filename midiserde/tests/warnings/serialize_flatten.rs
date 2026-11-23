//! The Serialize derive ignores `rename` and `with` on a flatten field, so it
//! warns about them. Deserialize already rejects both. The ignored adapter is
//! never referenced, so a path that does not exist still only warns.
#![deny(deprecated)]

use std::collections::BTreeMap;

use midiserde::Serialize;

#[derive(Serialize)]
pub struct FlattenRename {
    pub id: u32,
    #[mini(flatten, rename = "zzz")]
    pub extra: BTreeMap<String, u32>,
}

#[derive(Serialize)]
pub struct FlattenWith {
    #[mini(flatten, with = "no_such_module")]
    pub extra: BTreeMap<String, u32>,
}

#[derive(Serialize)]
pub struct FlattenWithMidiserdePath {
    #[mini(flatten, with = "midiserde::with::no_such_adapter")]
    pub extra: BTreeMap<String, u32>,
}

fn main() {}
