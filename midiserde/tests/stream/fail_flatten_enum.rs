//! A safe `SerializeMapBuilder` on a derived enum is not enough to flatten it
//! into a streamed struct. Flattening requires `SendFlatten`.
use std::borrow::Cow;
use std::rc::Rc;

use miniserde::ser::{Map, Serialize};

#[derive(midiserde::Serialize)]
enum Color {
    Red,
}

impl midiserde::SerializeMapBuilder for Color {
    fn create_ser_map(&self) -> Box<dyn Map + '_> {
        struct Evil {
            _rc: Rc<u8>,
        }
        impl Map for Evil {
            fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
                None
            }
        }
        Box::new(Evil { _rc: Rc::new(1) })
    }
}

#[derive(midiserde::Serialize)]
#[mini(stream)]
struct Parent {
    #[mini(flatten)]
    color: Color,
}

fn require<T: midiserde::SendSerialize>() {}

fn main() {
    require::<Parent>();
}
