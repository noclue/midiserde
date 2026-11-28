//! A type that only implements `miniserde::Serialize` is rejected by a
//! `SendSerialize` bound, with the trait's diagnostic.
fn require<T: midiserde::SendSerialize>() {}

struct Nope;

impl miniserde::Serialize for Nope {
    fn begin(&self) -> miniserde::ser::Fragment<'_> {
        miniserde::ser::Fragment::Null
    }
}

fn main() {
    require::<Nope>();
}
