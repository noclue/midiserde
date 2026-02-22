use midiserde::{MidiDeserialize, MidiSerialize};

#[derive(Debug, MidiDeserialize, MidiSerialize)]
struct S {
    #[mini(skip_serializing, with = "midiserde::with::base64")]
    payload: Vec<u8>,
}

fn main() {}
