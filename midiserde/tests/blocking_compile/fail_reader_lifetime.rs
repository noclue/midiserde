//! `to_reader` borrows its value, so the reader cannot outlive it.
fn main() {
    let reader = {
        let value = String::from("hi");
        midiserde::blocking::to_reader(&value)
    };
    let _ = reader;
}
