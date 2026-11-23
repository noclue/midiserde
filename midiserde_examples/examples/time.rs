//! `#[mini(with = "midiserde::with::time::...")]` — time crate types for instants and durations.
//!
//! Requires the `time` feature. Supports:
//! - `rfc3339` — `OffsetDateTime` ↔ RFC 3339 string (e.g. `"2024-02-21T14:30:00Z"`)
//! - `timestamp` — `OffsetDateTime` ↔ Unix timestamp (seconds)
//! - `duration` — `Duration` ↔ `[seconds, nanoseconds]` array
//!
//! Each adapter writes the same JSON as `time`'s own serde support.
//!
//! Run with: `cargo run -p midiserde_examples --example time`

use midiserde::{json, Deserialize, Serialize};
use time::{Duration, OffsetDateTime};

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct EventRfc3339 {
    name: String,
    #[mini(with = "midiserde::with::time::rfc3339")]
    created_at: OffsetDateTime,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct EventTimestamp {
    name: String,
    #[mini(with = "midiserde::with::time::timestamp")]
    created_at: OffsetDateTime,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct Config {
    name: String,
    #[mini(with = "midiserde::with::time::duration")]
    timeout: Duration,
}

fn main() {
    let dt = OffsetDateTime::from_unix_timestamp(1_708_525_800).unwrap();

    // ── RFC 3339: human-readable date string ─────────────────────────────
    let json_rfc3339 = r#"{"name": "event", "created_at": "2024-02-21T14:30:00Z"}"#;

    let event: EventRfc3339 = json::from_str(json_rfc3339).unwrap();
    assert_eq!(event.name, "event");
    assert_eq!(event.created_at, dt);

    let out = json::to_string(&event);
    assert!(out.contains("2024-02-21T14:30:00Z"));

    let roundtrip: EventRfc3339 = json::from_str(&out).unwrap();
    assert_eq!(event, roundtrip);

    // The offset is kept as written.
    let offset: EventRfc3339 =
        json::from_str(r#"{"name": "event", "created_at": "2024-02-21T09:30:00-05:00"}"#).unwrap();
    assert_eq!(offset.created_at, dt);
    assert!(json::to_string(&offset).contains("2024-02-21T09:30:00-05:00"));

    // ── Timestamp: Unix seconds as JSON number ──────────────────────────────
    let json_timestamp = r#"{"name": "event", "created_at": 1708525800}"#;

    let event_ts: EventTimestamp = json::from_str(json_timestamp).unwrap();
    assert_eq!(event_ts.name, "event");
    assert_eq!(event_ts.created_at.unix_timestamp(), 1_708_525_800);

    let out_ts = json::to_string(&event_ts);
    assert!(out_ts.contains("1708525800"));

    let roundtrip_ts: EventTimestamp = json::from_str(&out_ts).unwrap();
    assert_eq!(event_ts, roundtrip_ts);

    // ── Duration: [secs, nanos] array ──────────────────────────────────────
    let json_duration = r#"{"name": "config", "timeout": [30, 0]}"#;

    let config: Config = json::from_str(json_duration).unwrap();
    assert_eq!(config.name, "config");
    assert_eq!(config.timeout, Duration::new(30, 0));

    let out_td = json::to_string(&config);
    assert!(out_td.contains(r#""timeout":[30,0]"#));

    let roundtrip_config: Config = json::from_str(&out_td).unwrap();
    assert_eq!(config, roundtrip_config);

    println!("time OK: rfc3339, timestamp, duration");
}
