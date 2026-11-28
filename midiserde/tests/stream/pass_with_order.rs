//! A `with` adapter that yields map keys out of alphabetical order keeps that
//! order, because the adapter is collected without sorting.
#![deny(warnings)]

mod order {
    use std::borrow::Cow;

    use miniserde::ser::{Fragment, Map, Serialize};

    static ONE: u32 = 1;
    static TWO: u32 = 2;

    pub fn serialize<T>(_: &T) -> Fragment<'static> {
        struct Keys {
            i: u8,
        }
        impl Map for Keys {
            fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
                let i = self.i;
                self.i += 1;
                match i {
                    0 => Some((Cow::Borrowed("z"), &ONE)),
                    1 => Some((Cow::Borrowed("a"), &TWO)),
                    _ => None,
                }
            }
        }
        Fragment::Map(Box::new(Keys { i: 0 }))
    }
}

#[derive(midiserde::Serialize)]
struct Doc {
    #[mini(with = "order")]
    field: u8,
}

fn main() {
    let json = midiserde::json::to_string(&Doc { field: 0 });
    assert_eq!(json, r#"{"field":{"z":1,"a":2}}"#);
}
