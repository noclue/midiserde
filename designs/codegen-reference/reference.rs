//! Hand-written semantic reference, not generated output or an emitter template.
//! Imports are shortened here; the real emitter must fully qualify its paths.
#![deny(warnings)]
#![forbid(unsafe_code)]

// Remove this shim and import midiserde::protocol when the facade lands.
mod protocol {
    pub use miniserde::{de, make_place, ser, Error, Result};
}

use midiserde::{from_value, json, json::Value, to_value, Deserialize, Serialize};
use protocol::{de, ser, Error, Result};
use std::borrow::Cow;
use std::collections::{btree_map, BTreeMap};

mod adapters;
mod presence;

struct Row {
    id: u64,
    note: Option<String>,
}

enum State {
    Queued,
    Done,
    Other(String),
}

struct Job {
    id: u64,
    state: State,
    note: Option<String>,
    extra: BTreeMap<String, Value>,
}

const _: () = {
    protocol::make_place!(Place);
    impl Deserialize for Row {
        fn begin(out: &mut Option<Self>) -> &mut dyn de::Visitor {
            Place::new(out)
        }
    }
    impl de::Visitor for Place<Row> {
        fn map(&mut self) -> Result<Box<dyn de::Map + '_>> {
            Ok(Box::new(Read {
                out: &mut self.out,
                id: None,
                note: None,
            }))
        }
    }
    struct Read<'a> {
        out: &'a mut Option<Row>,
        id: Option<u64>,
        note: Option<String>,
    }
    impl de::Map for Read<'_> {
        fn key(&mut self, key: &str) -> Result<&mut dyn de::Visitor> {
            match key {
                "rowId" if self.id.is_none() => Ok(Deserialize::begin(&mut self.id)),
                "note" if self.note.is_none() => Ok(Deserialize::begin(&mut self.note)),
                "rowId" | "note" => Err(Error),
                _ => Ok(<dyn de::Visitor>::ignore()),
            }
        }
        fn finish(&mut self) -> Result<()> {
            *self.out = Some(Row {
                id: self.id.take().ok_or(Error)?,
                note: self.note.take(),
            });
            Ok(())
        }
    }
    struct Write<'a>(&'a Row, usize);
    impl Serialize for Row {
        fn begin(&self) -> ser::Fragment<'_> {
            ser::Fragment::Map(Box::new(Write(self, 0)))
        }
    }
    impl ser::Map for Write<'_> {
        fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
            while self.1 < 2 {
                self.1 += 1;
                if self.1 == 1 {
                    return Some((Cow::Borrowed("rowId"), &self.0.id));
                }
                if let Some(note) = &self.0.note {
                    return Some((Cow::Borrowed("note"), note));
                }
            }
            None
        }
    }
};

const _: () = {
    protocol::make_place!(Place);
    impl Deserialize for State {
        fn begin(out: &mut Option<Self>) -> &mut dyn de::Visitor {
            Place::new(out)
        }
    }
    impl de::Visitor for Place<State> {
        fn string(&mut self, s: &str) -> Result<()> {
            self.out = Some(match s {
                "queued" => State::Queued,
                "done" => State::Done,
                _ => State::Other(s.to_owned()),
            });
            Ok(())
        }
    }
    impl Serialize for State {
        fn begin(&self) -> ser::Fragment<'_> {
            ser::Fragment::Str(Cow::Borrowed(match self {
                Self::Queued => "queued",
                Self::Done => "done",
                Self::Other(s) => s,
            }))
        }
    }
};

const _: () = {
    protocol::make_place!(Place);
    impl Deserialize for Job {
        fn begin(out: &mut Option<Self>) -> &mut dyn de::Visitor {
            Place::new(out)
        }
    }
    impl de::Visitor for Place<Job> {
        fn map(&mut self) -> Result<Box<dyn de::Map + '_>> {
            Ok(Box::new(Read {
                out: &mut self.out,
                id: None,
                state: None,
                note: None,
                extra: BTreeMap::new(),
                pending: None,
            }))
        }
    }
    struct Read<'a> {
        out: &'a mut Option<Job>,
        id: Option<u64>,
        state: Option<State>,
        // The outer slot records presence, even for an explicit null.
        note: Option<Option<String>>,
        extra: BTreeMap<String, Value>,
        pending: Option<(String, Option<Value>)>,
    }
    impl Read<'_> {
        fn flush(&mut self) -> Result<()> {
            if let Some((k, slot)) = self.pending.take() {
                self.extra.insert(k, slot.ok_or(Error)?);
            }
            Ok(())
        }
    }
    impl de::Map for Read<'_> {
        fn key(&mut self, key: &str) -> Result<&mut dyn de::Visitor> {
            self.flush()?;
            match key {
                "jobId" if self.id.is_none() => Ok(Deserialize::begin(&mut self.id)),
                "state" if self.state.is_none() => Ok(Deserialize::begin(&mut self.state)),
                "note" if self.note.is_none() => Ok(Deserialize::begin(&mut self.note)),
                "jobId" | "state" | "note" => Err(Error),
                _ => {
                    let (_, slot) = self.pending.insert((key.to_owned(), None));
                    Ok(Deserialize::begin(slot))
                }
            }
        }
        fn finish(&mut self) -> Result<()> {
            self.flush()?;
            *self.out = Some(Job {
                id: self.id.take().ok_or(Error)?,
                state: self.state.take().ok_or(Error)?,
                note: self.note.take().flatten(),
                extra: std::mem::take(&mut self.extra),
            });
            Ok(())
        }
    }
    struct Write<'a> {
        job: &'a Job,
        step: usize,
        extra: btree_map::Iter<'a, String, Value>,
    }
    impl Serialize for Job {
        fn begin(&self) -> ser::Fragment<'_> {
            ser::Fragment::Map(Box::new(Write {
                job: self,
                step: 0,
                extra: self.extra.iter(),
            }))
        }
    }
    impl ser::Map for Write<'_> {
        fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
            while self.step < 3 {
                self.step += 1;
                match self.step {
                    1 => return Some((Cow::Borrowed("jobId"), &self.job.id)),
                    2 => return Some((Cow::Borrowed("state"), &self.job.state)),
                    _ => {
                        if let Some(note) = &self.job.note {
                            return Some((Cow::Borrowed("note"), note));
                        }
                    }
                }
            }
            for (k, v) in self.extra.by_ref() {
                if !matches!(k.as_str(), "jobId" | "state" | "note") {
                    return Some((Cow::Borrowed(k), v));
                }
            }
            None
        }
    }
};

#[test]
fn row_distinguishes_missing_and_null() -> Result<()> {
    let row: Row = json::from_str(r#"{"ignored":[{}],"rowId":7}"#)?;
    assert_eq!(json::to_string(&row), r#"{"rowId":7}"#);
    let row: Row = json::from_str(r#"{"note":"x","rowId":0}"#)?;
    assert_eq!(json::to_string(&row), r#"{"rowId":0,"note":"x"}"#);
    for bad in [
        r#"{}"#,
        r#"{"rowId":7,"note":null}"#,
        r#"{"rowId":"bad","rowId":7}"#,
        r#"{"rowId":7,"rowId":8}"#,
    ] {
        assert!(json::from_str::<Row>(bad).is_err(), "{bad}");
    }
    Ok(())
}

#[test]
fn friday_response_and_replay() -> Result<()> {
    let mut job: Job =
        json::from_str(r#"{"jobId":42,"state":"paused","retry":{"afterSeconds":30}}"#)?;
    assert!(matches!(&job.state, State::Other(s) if s == "paused"));
    let retry: BTreeMap<String, u64> = from_value(&job.extra["retry"])?;
    assert_eq!(retry["afterSeconds"], 30);
    job.note = Some("waiting".into());
    let expected = r#"{"jobId":42,"state":"paused","note":"waiting","retry":{"afterSeconds":30}}"#;
    assert_eq!(json::to_string(&job), expected);
    let replay: Job = from_value(&to_value(&job))?;
    assert_eq!(json::to_string(&replay), expected);
    Ok(())
}

#[test]
fn capture_order_and_collisions() -> Result<()> {
    let mut job: Job = json::from_str(
        r#"{"z":0,"jobId":1,"extra":true,"z":2,"state":"done","note":null,"a":[]}"#,
    )?;
    for key in ["note", "jobId", "state"] {
        job.extra.insert(key.to_owned(), Value::Null);
    }
    assert_eq!(
        json::to_string(&job),
        r#"{"jobId":1,"state":"done","a":[],"extra":true,"z":2}"#
    );
    assert_eq!(job.extra.len(), 6);
    Ok(())
}

#[test]
fn duplicate_rejected_at_key_even_after_null() -> Result<()> {
    let mut out = None;
    let mut map = <Job as Deserialize>::begin(&mut out).map()?;
    map.key("note")?.null()?;
    assert!(map.key("note").is_err());
    drop(map);
    assert!(out.is_none());
    Ok(())
}

#[test]
fn fallback_can_normalize_to_known_variant() -> Result<()> {
    let s = json::to_string(&State::Other("queued".into()));
    assert_eq!(s, r#""queued""#);
    assert!(matches!(json::from_str::<State>(&s)?, State::Queued));
    assert!(json::from_str::<State>("true").is_err());
    Ok(())
}

// These are the existing derive contracts, NOT the proposed builder policies.
#[cfg(feature = "derive-baseline")]
mod derived {
    use midiserde::{json, Deserialize, Serialize};

    type Maybe = Option<u64>;

    #[derive(Deserialize)]
    struct Envelope<T> {
        alias: Maybe,
        generic: T,
    }

    #[test]
    fn missing_option_is_a_type_property() {
        let e: Envelope<Maybe> = json::from_str("{}").unwrap();
        assert_eq!((e.alias, e.generic), (None, None));
        assert!(json::from_str::<Envelope<u64>>("{}").is_err());
    }

    #[test]
    fn duplicate_valid_values_replace_but_errors_abort() {
        let e: Envelope<u64> =
            json::from_str(r#"{"generic":1,"alias":null,"generic":2,"alias":3}"#).unwrap();
        assert_eq!((e.alias, e.generic), (Some(3), 2));
        assert!(json::from_str::<Envelope<u64>>(r#"{"generic":"x","generic":2}"#).is_err());
    }

    #[test]
    fn ordinary_child_can_be_flattened_by_its_parent() {
        #[derive(Serialize, Deserialize)]
        struct Child {
            id: u64,
        }
        #[derive(Serialize, Deserialize)]
        struct Parent {
            #[mini(flatten)]
            child: Child,
        }
        let parent: Parent = json::from_str(r#"{"id":7}"#).unwrap();
        assert_eq!(parent.child.id, 7);
        assert_eq!(json::to_string(&parent), r#"{"id":7}"#);
    }
}
