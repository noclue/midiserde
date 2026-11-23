//! Two fields with the same JSON key warn once per field, even when the
//! struct derives both traits. Skipped fields do not count.
#![deny(deprecated)]

use midiserde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
pub struct Renamed {
    #[mini(rename = "x")]
    pub a: u32,
    #[mini(rename = "x")]
    pub b: u32,
}

#[derive(Serialize)]
pub struct RenameMatchesField {
    pub id: u32,
    #[mini(rename = "id")]
    pub other: u32,
}

#[derive(Deserialize, Serialize)]
pub struct SkippedDoesNotCount {
    #[mini(rename = "y")]
    pub a: u32,
    #[mini(rename = "y", skip)]
    pub b: u32,
}

fn main() {}
