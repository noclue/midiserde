//! A type parameter used only by a skipped field does not have to be
//! `SendSerialize`.
#![deny(warnings)]

use std::marker::PhantomData;

struct NotSendSerialize(u8);

impl miniserde::Serialize for NotSendSerialize {
    fn begin(&self) -> miniserde::ser::Fragment<'_> {
        miniserde::ser::Fragment::Null
    }
}

#[derive(midiserde::Serialize)]
#[mini(stream)]
struct SkipParam<T> {
    #[mini(skip_serializing)]
    _skip: PhantomData<T>,
    n: u32,
}

fn require<T: midiserde::SendSerialize>() {}

fn main() {
    require::<SkipParam<NotSendSerialize>>();
    let value = SkipParam::<NotSendSerialize> {
        _skip: PhantomData,
        n: 3,
    };
    assert_eq!(midiserde::json::to_string(&value), r#"{"n":3}"#);
}
