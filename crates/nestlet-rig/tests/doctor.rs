use nestlet_rig::config::{Node, Runner};
use nestlet_rig::doctor::{Coordinator, evaluate, evaluate_coordinator};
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
    ("tool_rsync", "yes"),
    ("tool_cpio", "yes"),
    ("tool_gzip", "yes"),
    ("tool_tar", "yes"),
    ("tool_jq", "yes"),
    ("tool_sha256sum", "yes"),
    ("tool_timeout", "yes"),
    ("tool_flock", "yes"),
    ("tool_passt", "yes"),
    ("tool_virtiofsd", "yes"),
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

fn failed_without(missing: &[&str], remote: bool) -> Vec<&'static str> {
    let mut node = node();
    if remote {
        node.ssh = Some("lab".into());
    }
    let mut pairs = GOOD.to_vec();
    pairs.extend([("host_bin", "yes"), ("host_libs_missing", "0")]);
    pairs.retain(|(k, _)| !missing.contains(&k.trim_start_matches("tool_")));
    evaluate(&node, &facts(&pairs))
        .into_iter()
        .filter(|c| !c.ok)
        .map(|c| c.name)
        .collect()
}

#[test]
fn each_missing_node_tool_is_a_named_diagnostic() {
    let tools = [
        "rsync",
        "cpio",
        "gzip",
        "tar",
        "jq",
        "sha256sum",
        "timeout",
        "flock",
        "passt",
        "virtiofsd",
    ];
    for tool in tools {
        assert_eq!(failed_without(&[tool], true), [format!("tool-{tool}")]);
    }
    // flock only guards the remote cache.
    assert!(failed_without(&["flock"], false).is_empty());
    assert_eq!(
        failed_without(&["cpio", "jq"], false),
        ["tool-cpio", "tool-jq"]
    );
}

#[test]
fn the_coordinator_needs_cargo_the_musl_target_a_linker_or_zig_and_a_workload_compiler() {
    let all = Coordinator {
        cargo: true,
        musl_target: true,
        musl_linker: false,
        zigbuild: true,
        zig: true,
        musl_cc: false,
    };
    let failed = |c: &Coordinator| -> Vec<&'static str> {
        evaluate_coordinator(c)
            .into_iter()
            .filter(|c| !c.ok)
            .map(|c| c.name)
            .collect()
    };
    assert!(failed(&all).is_empty());
    assert_eq!(
        failed(&Coordinator {
            cargo: false,
            ..all
        }),
        ["cargo"]
    );
    assert_eq!(
        failed(&Coordinator {
            musl_target: false,
            ..all
        }),
        ["musl-target"]
    );
    // zig without cargo-zigbuild builds nothing; a linker alone builds but cannot compile the workload.
    assert_eq!(
        failed(&Coordinator {
            zigbuild: false,
            ..all
        }),
        ["musl-toolchain"]
    );
    assert_eq!(
        failed(&Coordinator {
            zig: false,
            musl_linker: true,
            ..all
        }),
        ["workload-compiler"]
    );
}
