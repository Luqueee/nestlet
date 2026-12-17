use nestlet_rig::config::{Node, Runner};
use nestlet_rig::doctor::evaluate;
use std::collections::HashMap;

fn node() -> Node {
    Node {
        name: "px".into(),
        ssh: None,
        cpus: 4,
        memory_mb: 8192,
        runners: vec![Runner::Go],
        env_file: "/e".into(),
        workdir: "/w".into(),
    }
}

fn facts(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

const GOOD: &[(&str, &str)] = &[
    ("cpus", "12"),
    ("mem_available_mb", "9000"),
    ("kvm", "yes"),
    ("tool_qemu-system-x86_64", "yes"),
    ("tool_qemu-img", "yes"),
    ("tool_mkfs.ext4", "yes"),
    ("tool_debugfs", "yes"),
    ("userns", "yes"),
    ("overlay", "yes"),
    ("env_file", "yes"),
    ("workdir", "yes"),
    ("qemu_running", "0"),
];

#[test]
fn a_healthy_node_passes_every_check() {
    assert!(evaluate(&node(), &facts(GOOD)).iter().all(|c| c.ok));
}

#[test]
fn budget_above_what_the_node_has_fails() {
    let mut pairs = GOOD.to_vec();
    pairs.retain(|(k, _)| *k != "mem_available_mb");
    pairs.push(("mem_available_mb", "4000"));
    let failed: Vec<_> = evaluate(&node(), &facts(&pairs))
        .into_iter()
        .filter(|c| !c.ok)
        .map(|c| c.name)
        .collect();
    assert_eq!(failed, ["memory-budget"]);
}

#[test]
fn missing_facts_fail_instead_of_passing() {
    assert!(
        evaluate(&node(), &facts(&[]))
            .iter()
            .filter(|c| !c.ok)
            .count()
            >= 9
    );
}

#[test]
fn a_synced_fault_host_must_resolve_its_libraries_and_its_absence_is_fine() {
    let mut remote = node();
    remote.ssh = Some("lab".into());
    let mut pairs = GOOD.to_vec();
    pairs.extend([("host_bin", "yes"), ("host_libs_missing", "0")]);
    assert!(evaluate(&remote, &facts(&pairs)).iter().all(|c| c.ok));
    pairs.push(("fault_host_libs_missing", "2"));
    let failed: Vec<_> = evaluate(&remote, &facts(&pairs))
        .into_iter()
        .filter(|c| !c.ok)
        .map(|c| c.name)
        .collect();
    assert_eq!(failed, ["fault-host-libraries"]);
}
