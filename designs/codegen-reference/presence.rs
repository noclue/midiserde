//! Strict object: reject unknown keys and keep field presence independent of null.
//! Semantic oracle only: module-level helpers replace per-type anonymous consts.
use super::{de, json, protocol, ser, Cow, Deserialize, Error, Result, Serialize};

type Nullable = Option<u64>;

struct Patch {
    change: Option<Nullable>, // optional("change", "Nullable").omit_none()
    limit: Nullable,          // required("limit", "Nullable")
    label: Option<String>,    // optional("label", "String"), no flags
}

protocol::make_place!(Place);

impl Deserialize for Patch {
    fn begin(out: &mut Option<Self>) -> &mut dyn de::Visitor {
        Place::new(out)
    }
}

impl de::Visitor for Place<Patch> {
    fn map(&mut self) -> Result<Box<dyn de::Map + '_>> {
        Ok(Box::new(Read {
            out: &mut self.out,
            change: None,
            limit: None,
            label: None,
        }))
    }
}

struct Read<'a> {
    out: &'a mut Option<Patch>,
    change: Option<Nullable>,
    limit: Option<Nullable>,
    label: Option<String>,
}

impl de::Map for Read<'_> {
    fn key(&mut self, key: &str) -> Result<&mut dyn de::Visitor> {
        match key {
            "change" if self.change.is_none() => Ok(Deserialize::begin(&mut self.change)),
            "limit" if self.limit.is_none() => Ok(Deserialize::begin(&mut self.limit)),
            "label" if self.label.is_none() => Ok(Deserialize::begin(&mut self.label)),
            _ => Err(Error),
        }
    }

    fn finish(&mut self) -> Result<()> {
        *self.out = Some(Patch {
            change: self.change.take(),
            limit: self.limit.take().ok_or(Error)?,
            label: self.label.take(),
        });
        Ok(())
    }
}

struct Write<'a>(&'a Patch, usize);

impl Serialize for Patch {
    fn begin(&self) -> ser::Fragment<'_> {
        ser::Fragment::Map(Box::new(Write(self, 0)))
    }
}

impl ser::Map for Write<'_> {
    fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
        while self.1 < 3 {
            self.1 += 1;
            match self.1 {
                1 => {
                    if let Some(change) = &self.0.change {
                        return Some((Cow::Borrowed("change"), change));
                    }
                }
                2 => return Some((Cow::Borrowed("limit"), &self.0.limit)),
                _ => return Some((Cow::Borrowed("label"), &self.0.label)),
            }
        }
        None
    }
}

#[test]
fn three_states_survive_and_omission_does_not_end_output() -> Result<()> {
    // Missing outer option, present null and present zero must all survive.
    for (wire, change) in [
        (r#"{"limit":5,"label":"ok"}"#, None),
        (r#"{"change":null,"limit":5,"label":"ok"}"#, Some(None)),
        (r#"{"change":0,"limit":5,"label":"ok"}"#, Some(Some(0))),
    ] {
        let patch: Patch = json::from_str(wire)?;
        assert_eq!(patch.change, change);
        assert_eq!(json::to_string(&patch), wire);
    }
    Ok(())
}

#[test]
fn required_nullable_and_default_optional_are_asymmetric() -> Result<()> {
    assert!(json::from_str::<Patch>("{}").is_err());
    let patch: Patch = json::from_str(r#"{"limit":null}"#)?;
    // Some(None) in the presence slot becomes None in the required field.
    assert_eq!(patch.limit, None);
    assert_eq!(patch.label, None);
    let wire = json::to_string(&patch);
    assert_eq!(wire, r#"{"limit":null,"label":null}"#);
    assert!(json::from_str::<Patch>(&wire).is_err());
    Ok(())
}

#[test]
fn reject_at_key_even_before_the_value() -> Result<()> {
    for key in ["unknown", "limit", "change"] {
        let mut out = None;
        let mut map = <Patch as Deserialize>::begin(&mut out).map()?;
        map.key("limit")?.null()?;
        map.key("change")?.null()?;
        assert!(map.key(key).is_err());
    }
    Ok(())
}

enum Closed {
    Queued,
    Done,
}

impl Deserialize for Closed {
    fn begin(out: &mut Option<Self>) -> &mut dyn de::Visitor {
        Place::new(out)
    }
}

impl de::Visitor for Place<Closed> {
    fn string(&mut self, s: &str) -> Result<()> {
        self.out = Some(match s {
            "queued" => Closed::Queued,
            "done" => Closed::Done,
            _ => return Err(Error),
        });
        Ok(())
    }
}

#[test]
fn closed_enum_has_no_implicit_fallback() -> Result<()> {
    assert!(matches!(
        json::from_str::<Closed>(r#""done""#)?,
        Closed::Done
    ));
    for bad in [r#""paused""#, r#""Done""#, "null", "7"] {
        assert!(json::from_str::<Closed>(bad).is_err());
    }
    Ok(())
}
