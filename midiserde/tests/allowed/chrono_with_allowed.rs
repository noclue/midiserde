//! `#[allow(deprecated)]` on the struct, on the field, or on the enclosing
//! module silences the chrono deprecation warning, like for any other item.
#![deny(warnings)]

use midiserde::{json, Deserialize, Serialize};

#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[allow(deprecated)]
struct StructAllow {
    #[mini(with = "midiserde::with::rfc3339")]
    at: chrono::DateTime<chrono::Utc>,
    #[mini(with = "midiserde::with::time_delta")]
    timeout: chrono::TimeDelta,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct FieldAllow {
    #[allow(deprecated, reason = "migrating to jiff")]
    #[mini(with = "midiserde::with::timestamp")]
    at: chrono::DateTime<chrono::Utc>,
    #[mini(with = "midiserde::with::jiff::timestamp")]
    new_at: jiff::Timestamp,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[allow(warnings)]
struct WarningsAllow {
    #[mini(with = "midiserde::with::rfc3339")]
    at: chrono::DateTime<chrono::Utc>,
}

#[allow(deprecated)]
mod legacy {
    use midiserde::{Deserialize, Serialize};

    #[derive(Debug, PartialEq, Deserialize, Serialize)]
    pub struct ModuleAllow {
        #[mini(with = "midiserde::with::rfc3339")]
        pub at: chrono::DateTime<chrono::Utc>,
    }
}

fn round_trip<T>(value: T)
where
    T: std::fmt::Debug + PartialEq + Serialize + Deserialize,
{
    let back: T = json::from_str(&json::to_string(&value)).unwrap();
    assert_eq!(back, value);
}

fn main() {
    let at = chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    round_trip(StructAllow {
        at,
        timeout: chrono::TimeDelta::milliseconds(-1500),
    });
    round_trip(FieldAllow {
        at,
        new_at: jiff::Timestamp::UNIX_EPOCH,
    });
    round_trip(WarningsAllow { at });
    round_trip(legacy::ModuleAllow { at });
}
