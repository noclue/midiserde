//! Field names that collide with prelude variants or local constants.
#![deny(warnings)]
#![allow(non_snake_case)]

use midiserde::{Deserialize, Serialize};

#[allow(non_upper_case_globals)]
const id: u32 = 0;

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct Keywords {
    None: u32,
    Some: u32,
    Ok: u32,
    Err: u32,
    id: u32,
}

#[derive(Deserialize, Serialize)]
struct Api {
    rowId: u64,
}

#[allow(non_camel_case_types)]
#[derive(Deserialize, Serialize)]
struct Generic<value_t: 'static> {
    value: value_t,
}

fn main() {
    let value: Keywords =
        midiserde::json::from_str(r#"{"None":1,"Some":2,"Ok":3,"Err":4,"id":5}"#).unwrap();
    assert_eq!(
        value,
        Keywords {
            None: 1,
            Some: 2,
            Ok: 3,
            Err: 4,
            id: 5,
        }
    );
    let _ = id;
    let api: Api = midiserde::json::from_str(r#"{"rowId":9}"#).unwrap();
    assert_eq!(api.rowId, 9);
    let generic: Generic<u8> = midiserde::json::from_str(r#"{"value":4}"#).unwrap();
    assert_eq!(generic.value, 4);
}
