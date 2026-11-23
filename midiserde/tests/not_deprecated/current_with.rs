//! The jiff, time, and base64 adapters, and user modules (including generic
//! ones), must not warn.
#![deny(warnings)]

use midiserde::{json, Deserialize, Serialize};

mod my_with {
    use miniserde::de::Visitor;
    use miniserde::ser::Fragment;
    use miniserde::{Deserialize, Serialize};

    pub fn begin<T: Deserialize>(out: &mut Option<T>) -> &mut dyn Visitor {
        T::begin(out)
    }

    pub fn serialize<T: Serialize>(value: &T) -> Fragment<'_> {
        value.begin()
    }
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct Event {
    #[mini(with = "midiserde::with::jiff::rfc3339")]
    a: jiff::Timestamp,
    #[mini(with = "midiserde::with::jiff::timestamp")]
    b: jiff::Timestamp,
    #[mini(with = "midiserde::with::jiff::signed_duration")]
    c: jiff::SignedDuration,
    #[mini(with = "midiserde::with::time::rfc3339")]
    d: time::OffsetDateTime,
    #[mini(with = "midiserde::with::time::timestamp")]
    e: time::OffsetDateTime,
    #[mini(with = "midiserde::with::time::duration")]
    f: time::Duration,
    #[mini(with = "midiserde::with::base64")]
    g: Vec<u8>,
    #[mini(with = "my_with")]
    h: u32,
}

fn main() {
    let event = Event {
        a: jiff::Timestamp::UNIX_EPOCH,
        b: jiff::Timestamp::UNIX_EPOCH,
        c: jiff::SignedDuration::ZERO,
        d: time::OffsetDateTime::UNIX_EPOCH,
        e: time::OffsetDateTime::UNIX_EPOCH,
        f: time::Duration::ZERO,
        g: vec![1, 2, 3],
        h: 7,
    };
    let text = json::to_string(&event);
    let back: Event = json::from_str(&text).unwrap();
    assert_eq!(back, event);
}
