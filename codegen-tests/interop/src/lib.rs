//! Monday's SDK, plus application types that derive or adapt on their own.
#![deny(warnings)]
#![forbid(unsafe_code)]

use job_sdk::{Job, State};
use midiserde::protocol::{de, ser, Error, Result};
use midiserde::{from_value, json, to_value, Deserialize, Serialize};
use std::io::Read;

const FRIDAY: &str = r#"{"jobId":42,"state":"paused","retry":{"afterSeconds":30}}"#;
const WITH_NOTE: &str =
    r#"{"jobId":42,"state":"paused","note":"waiting","retry":{"afterSeconds":30}}"#;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Retry {
    #[mini(rename = "afterSeconds")]
    pub after_seconds: u64,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct PausedJob {
    #[mini(rename = "jobId")]
    pub id: u64,
    pub state: String,
    pub note: Option<String>,
    pub retry: Retry,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Envelope {
    pub label: String,
    pub job: Job,
}

pub struct Cents(pub u64);

mod cents {
    use super::{de, ser, Cents, Error, Result};
    use midiserde::protocol;
    use std::borrow::Cow;

    protocol::make_place!(Place);

    pub fn begin(out: &mut Option<Cents>) -> &mut dyn de::Visitor {
        Place::new(out)
    }

    impl de::Visitor for Place<Cents> {
        fn string(&mut self, text: &str) -> Result<()> {
            self.out = Some(Cents(text.parse().map_err(|_| Error)?));
            Ok(())
        }
    }

    pub fn serialize(cents: &Cents) -> ser::Fragment<'_> {
        ser::Fragment::Str(Cow::Owned(cents.0.to_string()))
    }
}

#[derive(Deserialize, Serialize)]
pub struct Bill {
    #[mini(with = "cents")]
    pub amount: Cents,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Attachment {
    #[mini(with = "midiserde::with::base64")]
    pub data: Vec<u8>,
}

pub struct Wrapped {
    pub retry: Retry,
    pub flag: bool,
}

include!("wrapped_json.rs");

pub fn linked() -> Result<()> {
    let mut job = friday();
    assert!(matches!(job.state, State::Other(ref state) if state == "paused"));
    let retry: Retry = from_value(&job.extra["retry"])?;
    assert_eq!(retry.after_seconds, 30);
    job.note = Some("waiting".into());
    assert_eq!(json::to_string(&job), WITH_NOTE);
    let paused: PausedJob = from_value(&to_value(&job)?)?;
    assert_eq!(paused.retry.after_seconds, 30);
    let _ = json::to_string(&Envelope {
        label: "n".into(),
        job: job.clone(),
    });
    let _ = json::to_string(&Bill { amount: Cents(1) });
    let _ = json::to_string(&Attachment { data: vec![1] });
    let _ = json::to_string(&Wrapped {
        retry: Retry { after_seconds: 1 },
        flag: true,
    });
    let mut reader = midiserde::blocking::to_reader(&job);
    let mut buf = [0u8; 1];
    reader.read_exact(&mut buf).unwrap();
    drop(reader);
    let _ = collect(midiserde::stream::to_body(job));
    Ok(())
}

fn friday() -> Job {
    json::from_str(FRIDAY).unwrap()
}

#[test]
fn key_order_does_not_change_the_typed_value() {
    for raw in [
        FRIDAY,
        r#"{"state":"paused","retry":{"afterSeconds":30},"jobId":42}"#,
    ] {
        let job: Job = json::from_str(raw).unwrap();
        assert_eq!(job.id, 42);
        assert!(matches!(job.state, State::Other(ref state) if state == "paused"));
        let retry: Retry = from_value(&job.extra["retry"]).unwrap();
        assert_eq!(retry.after_seconds, 30);
    }
}

#[test]
fn replay_member_and_whole_object() {
    let mut job = friday();
    job.note = Some("waiting".into());
    assert_eq!(json::to_string(&job), WITH_NOTE);
    let retry: Retry = from_value(&job.extra["retry"]).unwrap();
    assert_eq!(retry.after_seconds, 30);
    let paused: PausedJob = from_value(&to_value(&job).unwrap()).unwrap();
    assert_eq!(paused.id, 42);
    assert_eq!(paused.state, "paused");
    assert_eq!(paused.note.as_deref(), Some("waiting"));
    assert_eq!(paused.retry.after_seconds, 30);
}

#[test]
fn bad_retry_and_missing_retry_fail() {
    let bad = r#"{"jobId":42,"state":"paused","retry":{"afterSeconds":"bad"}}"#;
    let job = json::from_str::<Job>(bad).unwrap();
    assert!(from_value::<Retry>(&job.extra["retry"]).is_err());
    assert!(from_value::<PausedJob>(&to_value(&job).unwrap()).is_err());

    let mut job = friday();
    job.extra.remove("retry");
    assert!(from_value::<PausedJob>(&to_value(&job).unwrap()).is_err());
}

#[test]
fn generated_and_derived_nest_both_ways() {
    let job = friday();
    let envelope = Envelope {
        label: "queue".into(),
        job: job.clone(),
    };
    let wire = json::to_string(&envelope);
    let back: Envelope = json::from_str(&wire).unwrap();
    assert_eq!(back.label, "queue");
    assert_eq!(json::to_string(&back.job), json::to_string(&job));

    let wrapped = Wrapped {
        retry: Retry { after_seconds: 30 },
        flag: true,
    };
    let wire = json::to_string(&wrapped);
    assert_eq!(wire, r#"{"retry":{"afterSeconds":30},"flag":true}"#);
    let back: Wrapped = json::from_str(&wire).unwrap();
    assert!(back.flag);
    assert_eq!(back.retry.after_seconds, 30);
}

#[test]
fn user_adapter_and_base64() {
    let bill = Bill { amount: Cents(40) };
    assert_eq!(json::to_string(&bill), r#"{"amount":"40"}"#);
    let back: Bill = json::from_str(r#"{"amount":"40"}"#).unwrap();
    assert_eq!(back.amount.0, 40);
    let file = Attachment {
        data: b"ab".to_vec(),
    };
    assert_eq!(json::to_string(&file), r#"{"data":"YWI="}"#);
}

#[test]
fn transcode_job_to_paused_and_back() {
    let job = friday();
    assert!(matches!(job.state, State::Other(ref state) if state == "paused"));
    let paused: PausedJob = midiserde::transcode(&job).unwrap();
    assert_eq!(paused.id, 42);
    assert_eq!(paused.state, "paused");
    assert_eq!(paused.retry.after_seconds, 30);
    assert_eq!(job.id, 42);

    let back: Job = midiserde::transcode(&paused).unwrap();
    assert_eq!(back.id, 42);
    let retry: Retry = from_value(&back.extra["retry"]).unwrap();
    assert_eq!(retry.after_seconds, 30);
}

#[test]
fn transcode_rejects_missing_and_wrong_retry() {
    let mut job = friday();
    job.extra.remove("retry");
    assert!(midiserde::transcode::<PausedJob>(&job).is_err());

    let bad = r#"{"jobId":42,"state":"paused","retry":{"afterSeconds":"bad"}}"#;
    let job = json::from_str::<Job>(bad).unwrap();
    assert!(midiserde::transcode::<PausedJob>(&job).is_err());
}

#[cfg(test)]
#[derive(Serialize)]
struct FlattenRepeatJobId {
    #[mini(rename = "jobId")]
    id: u64,
    state: String,
    #[mini(flatten)]
    extra: std::collections::BTreeMap<String, json::Value>,
}

#[test]
fn flattened_duplicate_job_id_fails_direct_and_text_but_tree_succeeds() {
    let mut extra = std::collections::BTreeMap::new();
    extra.insert("jobId".into(), json::from_str("7").unwrap());
    extra.insert(
        "retry".into(),
        json::from_str(r#"{"afterSeconds":30}"#).unwrap(),
    );
    let source = FlattenRepeatJobId {
        id: 42,
        state: "paused".into(),
        extra,
    };
    assert!(midiserde::transcode::<Job>(&source).is_err());
    assert!(json::from_str::<Job>(&json::to_string(&source)).is_err());
    let tree: Job = from_value(&to_value(&source).unwrap()).unwrap();
    assert_eq!(tree.id, 7);
}

#[test]
fn blocking_and_async_match_to_string() {
    let job = friday();
    let text = json::to_string(&job);

    let mut reader = midiserde::blocking::to_reader(&job);
    let mut small = Vec::new();
    let mut buf = [0u8; 1];
    loop {
        match reader.read(&mut buf).unwrap() {
            0 => break,
            n => small.extend_from_slice(&buf[..n]),
        }
    }
    assert_eq!(small, text.as_bytes());

    let mut sized = midiserde::blocking::to_sized_reader(&job);
    let mut sized_text = String::new();
    sized.read_to_string(&mut sized_text).unwrap();
    assert_eq!(sized_text, text);
    drop(reader);
    drop(sized);

    let chunked = collect(midiserde::stream::to_body(job.clone()));
    let exact = collect(midiserde::stream::to_sized_body(job));
    assert_eq!(chunked, text.as_bytes());
    assert_eq!(exact, text.as_bytes());
}

fn collect(body: midiserde::stream::JsonBody) -> Vec<u8> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        use http_body_util::BodyExt;
        body.collect().await.unwrap().to_bytes().to_vec()
    })
}
