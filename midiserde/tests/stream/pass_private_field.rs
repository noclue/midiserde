//! A private field type that implements only `miniserde::Serialize` must not
//! stop the struct from compiling, and must not warn.
#![deny(warnings)]

mod hidden {
    pub struct Secret(pub u8);

    impl miniserde::Serialize for Secret {
        fn begin(&self) -> miniserde::ser::Fragment<'_> {
            miniserde::ser::Fragment::U64(u64::from(self.0))
        }
    }
}

#[derive(midiserde::Serialize)]
struct Wrap {
    secret: hidden::Secret,
    n: u32,
}

fn main() {
    let value = Wrap {
        secret: hidden::Secret(1),
        n: 2,
    };
    assert_eq!(midiserde::json::to_string(&value), r#"{"secret":1,"n":2}"#);
}
