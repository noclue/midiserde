use job_sdk::Job as MondayJob;
use job_sdk_next::{Job as FridayJob, State};
use midiserde::{json, transcode};

const FRIDAY: &str = r#"{"jobId":42,"state":"paused","retry":{"afterSeconds":30}}"#;

fn nested_value(containers: usize) -> json::Value {
    // `containers` nested arrays around a null. Built as JSON text so the
    // captured extra is an ordinary Value.
    let mut text = String::from("null");
    for _ in 0..containers {
        text = format!("[{text}]");
    }
    json::from_str(&text).unwrap()
}

#[test]
fn monday_and_friday_convert_both_ways() {
    let monday: MondayJob = json::from_str(FRIDAY).unwrap();
    assert!(monday.extra.contains_key("retry"));
    let friday: FridayJob = transcode(&monday).unwrap();
    assert_eq!(friday.id, 42);
    assert!(matches!(friday.state, State::Paused));
    assert_eq!(friday.retry.as_ref().unwrap().after_seconds, 30);
    assert_eq!(monday.id, 42);

    let back: MondayJob = transcode(&friday).unwrap();
    assert_eq!(back.id, 42);
    assert!(matches!(back.state, job_sdk::State::Other(ref s) if s == "paused"));
    let retry: job_sdk_next::Retry = midiserde::from_value(&back.extra["retry"]).unwrap();
    assert_eq!(retry.after_seconds, 30);

    let again: FridayJob = transcode(&back).unwrap();
    assert_eq!(again.retry.unwrap().after_seconds, 30);
}

#[test]
fn captured_extras_at_depth_128_and_129() {
    // Root Job map is depth 1, so 127 nested arrays in an extra make 128.
    let mut monday: MondayJob = json::from_str(FRIDAY).unwrap();
    monday.extra.insert("later".into(), nested_value(127));
    let friday: FridayJob = transcode(&monday).unwrap();
    assert!(friday.extra.contains_key("later"));

    monday.extra.insert("later".into(), nested_value(128));
    assert!(transcode::<FridayJob>(&monday).is_err());
}

#[test]
fn missing_and_wrong_retry() {
    let mut monday: MondayJob = json::from_str(FRIDAY).unwrap();
    monday.extra.remove("retry");
    let friday: FridayJob = transcode(&monday).unwrap();
    assert!(friday.retry.is_none());

    let mut monday: MondayJob = json::from_str(FRIDAY).unwrap();
    monday.extra.insert(
        "retry".into(),
        json::from_str(r#"{"afterSeconds":"bad"}"#).unwrap(),
    );
    assert!(transcode::<FridayJob>(&monday).is_err());
}

#[test]
fn original_monday_job_stays_usable() {
    let monday: MondayJob = json::from_str(FRIDAY).unwrap();
    let _friday: FridayJob = transcode(&monday).unwrap();
    assert_eq!(json::to_string(&monday), FRIDAY);
}
