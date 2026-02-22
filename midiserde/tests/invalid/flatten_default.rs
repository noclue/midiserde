use midiserde::{MidiDeserialize, MidiSerialize};

#[derive(Debug, Default, MidiDeserialize, MidiSerialize)]
struct Inner {
    x: i32,
}

#[derive(Debug, MidiDeserialize, MidiSerialize)]
struct Outer {
    #[mini(flatten, default)]
    inner: Inner,
}

fn main() {}
