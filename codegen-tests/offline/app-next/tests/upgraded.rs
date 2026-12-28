use job_app_next::{Job, State};
use midiserde::json;

const FRIDAY: &str = r#"{"jobId":42,"state":"paused","retry":{"afterSeconds":30}}"#;
const SATURDAY: &str = r#"{"jobId":9,"state":"cancelled","retry":{"afterSeconds":5},"later":true}"#;

#[test]
fn friday_is_typed() {
    let job: Job = json::from_str(FRIDAY).unwrap();
    assert_eq!(job.id, 42);
    assert!(matches!(job.state, State::Paused));
    assert_eq!(job.retry.unwrap().after_seconds, 30);
    assert_eq!(
        json::to_string(&json::from_str::<Job>(FRIDAY).unwrap()),
        FRIDAY
    );
}

#[test]
fn saturday_still_has_a_fallback() {
    let job: Job = json::from_str(SATURDAY).unwrap();
    assert!(matches!(job.state, State::Other(state) if state == "cancelled"));
    assert_eq!(job.retry.unwrap().after_seconds, 5);
    assert!(matches!(
        job.extra["later"],
        midiserde::json::Value::Bool(true)
    ));
    assert_eq!(
        json::to_string(&json::from_str::<Job>(SATURDAY).unwrap()),
        SATURDAY
    );
}

#[test]
fn monday_payload_still_parses() {
    let job: Job = json::from_str(r#"{"jobId":1,"state":"queued"}"#).unwrap();
    assert!(matches!(job.state, State::Queued));
    assert!(job.retry.is_none());
    assert_eq!(json::to_string(&job), r#"{"jobId":1,"state":"queued"}"#);
}
