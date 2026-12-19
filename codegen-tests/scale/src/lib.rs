#![deny(warnings)]
#![forbid(unsafe_code)]

use midiserde::json;

include!(concat!(env!("OUT_DIR"), "/types.rs"));
include!(concat!(env!("OUT_DIR"), "/impls.rs"));

pub fn linked() -> midiserde::protocol::Result<()> {
    let wide: Wide = json::from_str(r#"{"tail":1}"#)?;
    let _ = json::to_string(&wide);
    let status: Status = json::from_str(r#""v3""#)?;
    let _ = json::to_string(&status);
    let node: Node = json::from_str(r#"{"value":1,"child":{"value":2}}"#)?;
    let _ = json::to_string(&node);
    let user: User = json::from_str(r#"{"id":1,"name":"a"}"#)?;
    let _ = json::to_string(&user);
    let open: Open = json::from_str(r#""later""#)?;
    let _ = json::to_string(&open);
    Ok(())
}

#[test]
fn omitted_run_then_tail() {
    let wide: Wide = json::from_str(r#"{"f000":1,"f199":2,"tail":9}"#).unwrap();
    assert_eq!(wide.f000, Some(1));
    assert_eq!(wide.f001, None);
    assert_eq!(wide.f199, Some(2));
    assert_eq!(wide.tail, 9);
    assert_eq!(json::to_string(&wide), r#"{"f000":1,"f199":2,"tail":9}"#);
}

#[test]
fn wide_enum_and_recursive_node() {
    assert!(matches!(
        json::from_str::<Status>(r#""v39""#).unwrap(),
        Status::V39
    ));
    assert!(json::from_str::<Status>(r#""nope""#).is_err());
    let node: Node = json::from_str(r#"{"value":1,"child":{"value":2}}"#).unwrap();
    assert_eq!(node.child.unwrap().value, 2);
    assert!(matches!(
        json::from_str::<Open>(r#""later""#).unwrap(),
        Open::Other(text) if text == "later"
    ));
}

#[test]
fn seeded_optional_runs() {
    let seed = 0x5eed_u64;
    let mut state = seed;
    let mut keys = Vec::new();
    for index in 0..200 {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        if state.is_multiple_of(7) {
            keys.push(index);
        }
    }
    let mut raw = String::from("{");
    for (n, index) in keys.iter().enumerate() {
        if n > 0 {
            raw.push(',');
        }
        raw.push_str(&format!(r#""f{index:03}":{index}"#));
    }
    if !keys.is_empty() {
        raw.push(',');
    }
    raw.push_str(r#""tail":4}"#);
    let wide: Wide = json::from_str(&raw).unwrap_or_else(|err| {
        panic!("seed {seed}: {err} input {raw}");
    });
    assert_eq!(wide.tail, 4, "seed {seed}");
    let encoded = json::to_string(&wide);
    let again: Wide = json::from_str(&encoded).unwrap_or_else(|err| {
        panic!("seed {seed}: {err} encoded {encoded}");
    });
    assert_eq!(json::to_string(&again), encoded, "seed {seed}");
    assert!(json::from_str::<Wide>(r#"{"tail":1,"f000":"bad"}"#).is_err());
}

#[test]
fn wide_object_on_a_small_stack() {
    let handle = std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(|| {
            let wide: Wide = json::from_str(r#"{"f199":2,"tail":9}"#).unwrap();
            assert_eq!(wide.f000, None);
            assert_eq!(wide.f199, Some(2));
            assert_eq!(wide.tail, 9);
            assert_eq!(json::to_string(&wide), r#"{"f199":2,"tail":9}"#);
            assert!(matches!(
                json::from_str::<Status>(r#""v39""#).unwrap(),
                Status::V39
            ));
        })
        .unwrap();
    handle.join().unwrap();
}
