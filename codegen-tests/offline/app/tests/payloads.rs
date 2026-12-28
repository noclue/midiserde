use job_app::{Job, State};
use midiserde::{from_value, json};
use std::collections::BTreeMap;

const MONDAY: &str = r#"{"jobId":1,"state":"queued"}"#;
const FRIDAY: &str = r#"{"jobId":42,"state":"paused","retry":{"afterSeconds":30}}"#;

#[test]
fn monday_round_trip() {
    let job: Job = json::from_str(MONDAY).unwrap();
    assert_eq!(job.id, 1);
    assert!(matches!(job.state, State::Queued));
    assert!(job.note.is_none());
    assert!(job.extra.is_empty());
    assert_eq!(json::to_string(&job), MONDAY);
}

#[test]
fn friday_is_still_readable() {
    let mut job: Job = json::from_str(FRIDAY).unwrap();
    assert_eq!(job.id, 42);
    assert!(matches!(&job.state, State::Other(state) if state == "paused"));
    let retry: BTreeMap<String, u64> = from_value(&job.extra["retry"]).unwrap();
    assert_eq!(retry["afterSeconds"], 30);
    job.note = Some("waiting".into());
    assert_eq!(
        json::to_string(&job),
        r#"{"jobId":42,"state":"paused","note":"waiting","retry":{"afterSeconds":30}}"#
    );
}
