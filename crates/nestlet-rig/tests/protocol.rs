use nestlet_rig::config::Runner;
use nestlet_rig::protocol::{Command, Event, line};

#[test]
fn messages_are_one_json_line_tagged_by_type() {
    let run = Command::Run {
        unit: "u1".into(),
        sdk: Runner::Go,
        scenario: "machines.x".into(),
        timeout_ms: 5,
    };
    let text = line(&run);
    assert_eq!(
        text,
        "{\"type\":\"run\",\"unit\":\"u1\",\"sdk\":\"go\",\"scenario\":\"machines.x\",\"timeout_ms\":5}\n"
    );
    assert_eq!(serde_json::from_str::<Command>(&text).unwrap(), run);
    let event = Event::Result {
        unit: "u1".into(),
        outcome: serde_json::json!({"status": "passed"}),
        started_at: Some("2026-01-02T03:04:05Z".into()),
    };
    assert_eq!(serde_json::from_str::<Event>(&line(&event)).unwrap(), event);
}

#[test]
fn unknown_types_and_fields_are_refused() {
    assert!(serde_json::from_str::<Command>(r#"{"type":"reboot"}"#).is_err());
    assert!(serde_json::from_str::<Command>(r#"{"type":"cancel","unit":"u","extra":1}"#).is_err());
}
