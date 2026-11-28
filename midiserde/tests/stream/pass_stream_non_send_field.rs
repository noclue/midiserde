//! `#[mini(stream)]` does not reject a field that is not `SendSerialize`.
//! The struct still compiles and serializes; it simply does not implement
//! the marker.
#![deny(warnings)]

struct Secret(u8);

impl miniserde::Serialize for Secret {
    fn begin(&self) -> miniserde::ser::Fragment<'_> {
        miniserde::ser::Fragment::U64(u64::from(self.0))
    }
}

#[derive(midiserde::Serialize)]
#[mini(stream)]
struct Wrap {
    secret: Secret,
    n: u32,
}

fn main() {
    let value = Wrap {
        secret: Secret(1),
        n: 2,
    };
    assert_eq!(midiserde::json::to_string(&value), r#"{"secret":1,"n":2}"#);
}
