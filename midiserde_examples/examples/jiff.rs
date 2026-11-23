//! `#[mini(with = "midiserde::with::jiff::...")]` — jiff types for instants and durations.
//!
//! Requires the `jiff` feature. Supports:
//! - `rfc3339` — `Timestamp` ↔ RFC 3339 string (e.g. `"2024-02-21T14:30:00Z"`)
//! - `timestamp` — `Timestamp` ↔ Unix timestamp (seconds)
//! - `signed_duration` — `SignedDuration` ↔ ISO 8601 duration string (e.g. `"PT30S"`)
//!
//! Each adapter writes the same JSON as jiff's own serde support.
//!
//! Run with: `cargo run -p midiserde_examples --example jiff`

use jiff::{SignedDuration, Timestamp};
use midiserde::{json, Deserialize, Serialize};

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct EventRfc3339 {
    name: String,
    #[mini(with = "midiserde::with::jiff::rfc3339")]
    created_at: Timestamp,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct EventTimestamp {
    name: String,
    #[mini(with = "midiserde::with::jiff::timestamp")]
    created_at: Timestamp,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct Config {
    name: String,
    #[mini(with = "midiserde::with::jiff::signed_duration")]
    timeout: SignedDuration,
}

fn main() {
    let ts = Timestamp::from_second(1_708_525_800).unwrap();

    // ── RFC 3339: human-readable date string ─────────────────────────────
    let json_rfc3339 = r#"{"name": "event", "created_at": "2024-02-21T14:30:00Z"}"#;

    let event: EventRfc3339 = json::from_str(json_rfc3339).unwrap();
    assert_eq!(event.name, "event");
    assert_eq!(event.created_at, ts);

    let out = json::to_string(&event);
    assert!(out.contains("2024-02-21T14:30:00Z"));

    let roundtrip: EventRfc3339 = json::from_str(&out).unwrap();
    assert_eq!(event, roundtrip);

    // ── Timestamp: Unix seconds as JSON number ──────────────────────────────
    let json_timestamp = r#"{"name": "event", "created_at": 1708525800}"#;

    let event_ts: EventTimestamp = json::from_str(json_timestamp).unwrap();
    assert_eq!(event_ts.name, "event");
    assert_eq!(event_ts.created_at.as_second(), 1_708_525_800);

    let out_ts = json::to_string(&event_ts);
    assert!(out_ts.contains("1708525800"));

    let roundtrip_ts: EventTimestamp = json::from_str(&out_ts).unwrap();
    assert_eq!(event_ts, roundtrip_ts);

    // ── SignedDuration: ISO 8601 duration string ───────────────────────────
    let json_duration = r#"{"name": "config", "timeout": "PT30S"}"#;

    let config: Config = json::from_str(json_duration).unwrap();
    assert_eq!(config.name, "config");
    assert_eq!(config.timeout, SignedDuration::new(30, 0));

    let out_td = json::to_string(&config);
    assert!(out_td.contains(r#""timeout":"PT30S""#));

    // jiff also reads its "friendly" format.
    let friendly: Config = json::from_str(r#"{"name": "config", "timeout": "30s"}"#).unwrap();
    assert_eq!(friendly.timeout, SignedDuration::from_secs(30));

    let roundtrip_config: Config = json::from_str(&out_td).unwrap();
    assert_eq!(config, roundtrip_config);

    println!("Jiff OK: rfc3339, timestamp, signed_duration");
}
