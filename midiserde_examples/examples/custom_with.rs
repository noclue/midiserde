//! Custom `#[mini(with = "...")]` implementation — serialize f64 as string.
//!
//! When you need a type to map to/from JSON in a non-standard way, implement
//! a `with` module with `begin(out)` and `serialize(value)`.
//!
//! Run with: `cargo run -p midiserde_examples --example custom_with`

use midiserde::{json, MidiDeserialize, MidiSerialize};

mod string_as_f64 {
    use miniserde::de::Visitor;
    use miniserde::ser::Fragment;

    pub fn begin(out: &mut Option<f64>) -> &mut dyn Visitor {
        Place::new(out)
    }

    pub fn serialize(value: &f64) -> Fragment<'_> {
        Fragment::Str(std::borrow::Cow::Owned(value.to_string()))
    }

    #[repr(C)]
    struct Place {
        out: Option<f64>,
    }

    impl Place {
        fn new(out: &mut Option<f64>) -> &mut Self {
            unsafe { &mut *std::ptr::addr_of_mut!(*out).cast::<Place>() }
        }
    }

    impl Visitor for Place {
        fn string(&mut self, s: &str) -> miniserde::Result<()> {
            let val: f64 = s.parse().map_err(|_| miniserde::Error)?;
            self.out = Some(val);
            Ok(())
        }
    }
}

#[derive(Debug, PartialEq, MidiDeserialize, MidiSerialize)]
struct Quote {
    symbol: String,
    #[mini(with = "string_as_f64")]
    price: f64,
}

fn main() {
    // Deserialize: price comes as string "182.63"
    let j = r#"{"symbol": "AAPL", "price": "182.63"}"#;
    let v: Quote = json::from_str(j).unwrap();
    assert_eq!(v.symbol, "AAPL");
    assert!((v.price - 182.63).abs() < f64::EPSILON);

    // Serialize: price goes out as string
    let quote = Quote {
        symbol: "GOOG".into(),
        price: 2800.5,
    };
    let j2 = json::to_string(&quote);
    assert!(j2.contains(r#""price":"2800.5"#));

    // Round-trip
    let round = Quote {
        symbol: "MSFT".into(),
        price: 420.69,
    };
    let j3 = json::to_string(&round);
    let parsed: Quote = json::from_str(&j3).unwrap();
    assert_eq!(round, parsed);

    println!("Custom with OK: f64 as string");
}
