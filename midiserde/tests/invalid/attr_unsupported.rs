use midiserde::MidiSerialize;

#[derive(MidiSerialize)]
struct S {
    #[mini(skip_serializing_if = "Option::is_none")]
    x: Option<i32>,
}

fn main() {}
