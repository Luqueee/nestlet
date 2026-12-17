use super::*;

fn config(value: serde_json::Value) -> serde_json::Result<Config> {
    serde_json::from_value(value)
}

fn accepted(value: serde_json::Value) -> bool {
    config(value).is_ok_and(|config| config.validate().is_ok())
}

#[test]
fn the_section_accepts_only_known_keys_modes_and_steps() {
    assert!(accepted(serde_json::json!({
        "shutdown_timeout_ms": 1500,
        "qemu_terminate": {"mode": "delay", "delay_ms": 5000, "times": 1, "machine_name": "a"},
        "guest_stop": {"mode": "unconfirmed", "times": 2},
        "cleanup": {"step": "instance_stop", "mode": "fail"},
    })));
    assert!(accepted(serde_json::json!({})));
    for bad in [
        serde_json::json!({"extra": 1}),
        serde_json::json!({"qemu_terminate": {"mode": "explode"}}),
        serde_json::json!({"qemu_terminate": {"mode": "ignore", "extra": 1}}),
        serde_json::json!({"guest_stop": {"mode": "ignore"}}),
        serde_json::json!({"cleanup": {"step": "boot", "mode": "fail"}}),
        serde_json::json!({"cleanup": {"step": "processes", "mode": "explode"}}),
        serde_json::json!({"cleanup": {"mode": "fail"}}),
    ] {
        assert!(config(bad.clone()).is_err(), "{bad}");
    }
}

#[test]
fn delays_times_names_and_the_shutdown_timeout_are_bounded() {
    for bad in [
        serde_json::json!({"qemu_terminate": {"mode": "delay"}}),
        serde_json::json!({"qemu_terminate": {"mode": "delay", "delay_ms": 0}}),
        serde_json::json!({"qemu_terminate": {"mode": "delay", "delay_ms": 600001}}),
        serde_json::json!({"qemu_terminate": {"mode": "ignore", "delay_ms": 10}}),
        serde_json::json!({"cleanup": {"step": "processes", "mode": "fail", "delay_ms": 10}}),
        serde_json::json!({"cleanup": {"step": "processes", "mode": "delay"}}),
        serde_json::json!({"guest_stop": {"mode": "unconfirmed", "times": 0}}),
        serde_json::json!({"guest_stop": {"mode": "unconfirmed", "machine_name": ""}}),
        serde_json::json!({"shutdown_timeout_ms": 0}),
        serde_json::json!({"shutdown_timeout_ms": 30001}),
    ] {
        assert!(!accepted(bad.clone()), "{bad}");
    }
}

fn machine(faults: serde_json::Value, name: &str) -> Machine {
    Machine::with(Some(Arc::new(config(faults).unwrap())), name)
}

#[test]
fn times_are_counted_per_machine_and_per_point() {
    let faults = serde_json::json!({
        "qemu_terminate": {"mode": "ignore", "times": 2},
        "cleanup": {"step": "processes", "mode": "fail", "times": 1},
    });
    let (a, b) = (machine(faults.clone(), "a"), machine(faults, "b"));
    let terminates = |machine: &Machine| {
        (0..4)
            .map(|_| machine.terminate().is_some())
            .collect::<Vec<_>>()
    };
    assert_eq!(terminates(&a), [true, true, false, false]);
    // Another machine has its own count, and another point its own.
    assert_eq!(terminates(&b), [true, true, false, false]);
    assert!(a.cleanup(Step::Processes).is_err());
    assert!(a.cleanup(Step::Processes).is_ok());
    // A step the fault does not name never fires, and does not use up the count.
    assert!(b.cleanup(Step::InstanceStop).is_ok());
    assert!(b.cleanup(Step::Processes).is_err());
}

#[test]
fn a_fault_without_times_fires_every_time() {
    let a = machine(
        serde_json::json!({"guest_stop": {"mode": "unconfirmed"}}),
        "a",
    );
    assert!((0..100).all(|_| a.withhold_stop()));
}

#[test]
fn a_name_filter_matches_only_that_machine_and_never_an_unnamed_one() {
    let faults =
        serde_json::json!({"qemu_terminate": {"mode": "ignore", "machine_name": "a", "times": 1}});
    assert!(machine(faults.clone(), "a").terminate().is_some());
    assert!(machine(faults.clone(), "b").terminate().is_none());
    assert!(machine(faults.clone(), "").terminate().is_none());
    // Without a filter an unnamed machine is affected too.
    let all = serde_json::json!({"qemu_terminate": {"mode": "ignore"}});
    assert!(machine(all, "").terminate().is_some());
}

#[test]
fn a_host_without_a_section_has_no_fault() {
    let plain = Machine::with(None, "a");
    assert!(plain.terminate().is_none() && !plain.withhold_stop());
    assert!(plain.cleanup(Step::Processes).is_ok());
}
