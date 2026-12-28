//! Derived impls must compile without the standard prelude.
#![no_implicit_prelude]
#![deny(warnings)]

extern crate midiserde;
extern crate std;

#[derive(midiserde::Deserialize, midiserde::Serialize)]
struct Row {
    id: ::core::primitive::u64,
    tags: std::vec::Vec<std::string::String>,
}

fn main() {
    let row: Row = midiserde::json::from_str(r#"{"id":1,"tags":["a"]}"#).unwrap();
    if row.id != 1 {
        ::core::panic!("id");
    }
    if midiserde::json::to_string(&row).as_str() != r#"{"id":1,"tags":["a"]}"# {
        ::core::panic!("json");
    }
}
