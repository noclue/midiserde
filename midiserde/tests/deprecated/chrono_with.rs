//! Each chrono adapter named in `#[mini(with)]` must raise a deprecation
//! warning at the attribute, even through the derive's `#[allow(deprecated)]`.
//! A struct deriving both traits gets one warning per field, and an allow on
//! one field does not cover another.
#![deny(deprecated)]

use midiserde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
pub struct Event {
    #[mini(with = "midiserde::with::rfc3339")]
    pub created_at: chrono::DateTime<chrono::Utc>,
    #[mini(with = "::midiserde::with::timestamp")]
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Deserialize)]
pub struct Config {
    #[mini(with = "midiserde::with::time_delta")]
    pub timeout: chrono::TimeDelta,
}

#[derive(Serialize)]
pub struct PartlyAllowed {
    #[allow(deprecated)]
    #[mini(with = "midiserde::with::rfc3339")]
    pub allowed: chrono::DateTime<chrono::Utc>,
    #[mini(with = "midiserde::with::timestamp")]
    pub not_allowed: chrono::DateTime<chrono::Utc>,
}

fn main() {}
