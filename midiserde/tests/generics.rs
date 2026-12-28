//! Generic structs derive both traits, with and without flatten.
//!
//! Run: `cargo test -p midiserde --test generics`

use std::collections::BTreeMap;

use midiserde::{from_value, json, to_value, Deserialize, Serialize};

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct Wrap<T> {
    v: T,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct Pair<A, B>
where
    B: Clone,
{
    #[mini(rename = "first")]
    a: A,
    #[mini(default)]
    b: Option<B>,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct Page<T> {
    items: Vec<T>,
    total: u32,
}

/// A generic struct flattened into another generic struct.
#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct Response<T> {
    id: String,
    #[mini(flatten = "items, total")]
    page: Page<T>,
    #[mini(flatten)]
    extra: BTreeMap<String, T>,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct WithConst<const N: usize> {
    v: [u8; N],
}

#[test]
fn single_parameter() {
    let v = Wrap { v: 5u32 };
    let j = json::to_string(&v);
    assert_eq!(j, r#"{"v":5}"#);
    assert_eq!(json::from_str::<Wrap<u32>>(&j).unwrap(), v);
    assert_eq!(from_value::<Wrap<u32>>(&to_value(&v).unwrap()).unwrap(), v);

    let nested = Wrap {
        v: Wrap { v: "x".to_owned() },
    };
    let j = json::to_string(&nested);
    assert_eq!(j, r#"{"v":{"v":"x"}}"#);
    assert_eq!(json::from_str::<Wrap<Wrap<String>>>(&j).unwrap(), nested);
}

#[test]
fn several_parameters_and_where_clause() {
    let v: Pair<String, u8> = json::from_str(r#"{"first":"a"}"#).unwrap();
    assert_eq!(
        v,
        Pair {
            a: "a".to_owned(),
            b: None
        }
    );
    let j = json::to_string(&Pair {
        a: 1u8,
        b: Some(2u8),
    });
    assert_eq!(j, r#"{"first":1,"b":2}"#);
}

#[test]
fn generic_flatten() {
    let j = r#"{"id":"r1","items":[1,2],"total":2,"debug":7}"#;
    let v: Response<u32> = json::from_str(j).unwrap();
    assert_eq!(
        v,
        Response {
            id: "r1".to_owned(),
            page: Page {
                items: vec![1, 2],
                total: 2,
            },
            extra: [("debug".to_owned(), 7)].into_iter().collect(),
        }
    );
    assert_eq!(json::to_string(&v), j);
}

#[test]
fn const_parameter() {
    let v = WithConst { v: [1u8, 2, 3] };
    let j = json::to_string(&v);
    assert_eq!(j, r#"{"v":[1,2,3]}"#);
    assert_eq!(json::from_str::<WithConst<3>>(&j).unwrap(), v);
}

/// A type that is not `'static`, so `Wrap<Borrowed<'a>>` checks that the
/// derived `Deserialize` impl does not require `T: 'static`.
///
/// It is invariant in `'a`. A covariant type would let the compiler parse a
/// `Borrowed<'static>` and shorten it to `Borrowed<'a>`, so a `'static`
/// bound would go unnoticed.
#[derive(Debug, PartialEq)]
struct Borrowed<'a>(u32, Invariant<'a>);

type Invariant<'a> = std::marker::PhantomData<fn(&'a ()) -> &'a ()>;

impl<'a> Deserialize for Borrowed<'a> {
    fn begin(out: &mut Option<Self>) -> &mut dyn miniserde::de::Visitor {
        #[repr(transparent)]
        struct Place<'a>(Option<Borrowed<'a>>);
        impl miniserde::de::Visitor for Place<'_> {
            fn nonnegative(&mut self, n: u64) -> miniserde::Result<()> {
                let n = u32::try_from(n).map_err(|_| miniserde::Error)?;
                self.0 = Some(Borrowed(n, Invariant::default()));
                Ok(())
            }
        }
        // SAFETY: `Place` is `#[repr(transparent)]` over `Option<Borrowed<'a>>`.
        unsafe { &mut *(out as *mut Option<Self>).cast::<Place<'a>>() }
    }
}

/// A struct with its own lifetime parameter.
#[derive(Debug, PartialEq, Deserialize)]
struct WithLifetime<'a> {
    v: Borrowed<'a>,
}

/// `'a` is a caller-chosen lifetime, so nothing here may require `'static`.
fn parse_non_static<'a>(text: &str) -> (Wrap<Borrowed<'a>>, WithLifetime<'a>) {
    (json::from_str(text).unwrap(), json::from_str(text).unwrap())
}

#[test]
fn non_static_arguments_and_lifetimes() {
    let (wrap, with_lifetime) = parse_non_static(r#"{"v":7}"#);
    assert_eq!(wrap.v.0, 7);
    assert_eq!(with_lifetime.v.0, 7);
}

/// A `with` module that is itself generic: any `FromStr + Display` as a string.
mod as_string {
    use std::fmt::Display;
    use std::str::FromStr;

    use miniserde::de::Visitor;
    use miniserde::ser::Fragment;

    #[repr(transparent)]
    struct Place<T>(Option<T>);

    impl<T: FromStr> Visitor for Place<T> {
        fn string(&mut self, s: &str) -> miniserde::Result<()> {
            self.0 = Some(s.parse().map_err(|_| miniserde::Error)?);
            Ok(())
        }
    }

    pub fn begin<T: FromStr>(out: &mut Option<T>) -> &mut dyn Visitor {
        // SAFETY: `Place` is `#[repr(transparent)]` over `Option<T>`.
        unsafe { &mut *(out as *mut Option<T>).cast::<Place<T>>() }
    }

    pub fn serialize<T: Display>(value: &T) -> Fragment<'static> {
        Fragment::Str(value.to_string().into())
    }
}

/// A `with` module whose `serialize` takes `&[u8]`, used on a `Vec<u8>`
/// field, so the field reference must still deref-coerce.
mod byte_count {
    use miniserde::de::Visitor;
    use miniserde::ser::Fragment;

    pub fn begin(out: &mut Option<Vec<u8>>) -> &mut dyn Visitor {
        miniserde::Deserialize::begin(out)
    }

    pub fn serialize(value: &[u8]) -> Fragment<'_> {
        Fragment::U64(value.len() as u64)
    }
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct WithGeneric<T>
where
    T: std::str::FromStr + std::fmt::Display,
{
    #[mini(with = "as_string")]
    v: T,
    #[mini(with = "byte_count", default)]
    bytes: Vec<u8>,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct WithGenericFlatten<T>
where
    T: std::str::FromStr + std::fmt::Display,
{
    #[mini(with = "as_string")]
    v: T,
    #[mini(flatten)]
    extra: BTreeMap<String, u32>,
}

#[test]
fn with_on_generic_fields() {
    let v = WithGeneric {
        v: 42u16,
        bytes: vec![1, 2, 3],
    };
    assert_eq!(json::to_string(&v), r#"{"v":"42","bytes":3}"#);
    let back: WithGeneric<u16> = json::from_str(r#"{"v":"42"}"#).unwrap();
    assert_eq!(back.v, 42);

    let v = WithGenericFlatten {
        v: 1.5f64,
        extra: [("n".to_owned(), 1)].into_iter().collect(),
    };
    let j = json::to_string(&v);
    assert_eq!(j, r#"{"v":"1.5","n":1}"#);
    assert_eq!(json::from_str::<WithGenericFlatten<f64>>(&j).unwrap(), v);
}
