use nestlet_rig::config::{Runner, load};
use std::collections::HashMap;

fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let map: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    move |key| map.get(key).cloned()
}

const PX: &[(&str, &str)] = &[
    ("NESTLET_RIG_NODES", "local,px"),
    ("NESTLET_RIG_NODE_LOCAL_CPUS", "12"),
    ("NESTLET_RIG_NODE_LOCAL_MEMORY_MB", "16000"),
    ("NESTLET_RIG_NODE_LOCAL_RUNNERS", "go,ts"),
    ("NESTLET_RIG_NODE_LOCAL_ENV_FILE", "/lab/env"),
    ("NESTLET_RIG_NODE_LOCAL_WORKDIR", "/tmp/rig"),
    ("NESTLET_RIG_NODE_PX_SSH", "root@px"),
    ("NESTLET_RIG_NODE_PX_CPUS", "4"),
    ("NESTLET_RIG_NODE_PX_MEMORY_MB", "8192"),
    ("NESTLET_RIG_NODE_PX_RUNNERS", "go"),
    ("NESTLET_RIG_NODE_PX_ENV_FILE", "/opt/rig/env"),
    ("NESTLET_RIG_NODE_PX_WORKDIR", "/opt/rig"),
];

fn without(key: &str) -> Vec<(&'static str, &'static str)> {
    PX.iter().copied().filter(|(k, _)| *k != key).collect()
}

fn message(pairs: &[(&str, &str)]) -> String {
    load(env(pairs)).unwrap_err().to_string()
}

#[test]
fn two_nodes_load_with_their_slots() {
    let nodes = load(env(PX)).unwrap();
    assert_eq!(nodes[0].ssh, None);
    assert_eq!(nodes[0].slots(), 6);
    assert_eq!(nodes[1].ssh.as_deref(), Some("root@px"));
    assert_eq!(nodes[1].runners, [Runner::Go]);
    assert_eq!(nodes[1].slots(), 2);
}

#[test]
fn every_missing_variable_is_named() {
    for field in ["CPUS", "MEMORY_MB", "RUNNERS", "ENV_FILE", "WORKDIR"] {
        let key = format!("NESTLET_RIG_NODE_PX_{field}");
        assert!(message(&without(&key)).contains(&key), "{key}");
    }
    assert!(message(&without("NESTLET_RIG_NODES")).contains("NESTLET_RIG_NODES"));
}

#[test]
fn bad_values_are_refused() {
    let with = |key: &str, value: &'static str| -> Vec<(&str, &str)> {
        let mut pairs: Vec<(&str, &str)> = PX.iter().copied().filter(|(k, _)| *k != key).collect();
        pairs.push((Box::leak(key.to_owned().into_boxed_str()), value));
        pairs
    };
    assert!(message(&with("NESTLET_RIG_NODE_PX_CPUS", "0")).contains("NESTLET_RIG_NODE_PX_CPUS"));
    assert!(
        message(&with("NESTLET_RIG_NODE_PX_MEMORY_MB", "lots"))
            .contains("NESTLET_RIG_NODE_PX_MEMORY_MB")
    );
    assert!(
        message(&with("NESTLET_RIG_NODE_PX_RUNNERS", "rust"))
            .contains("NESTLET_RIG_NODE_PX_RUNNERS")
    );
    assert!(
        message(&with("NESTLET_RIG_NODE_PX_SSH", "-oProxyCommand=x"))
            .contains("NESTLET_RIG_NODE_PX_SSH")
    );
    // sync installs no ts runner on an SSH node
    assert!(
        message(&with("NESTLET_RIG_NODE_PX_RUNNERS", "go,ts"))
            .contains("NESTLET_RIG_NODE_PX_RUNNERS")
    );
    assert!(message(&with("NESTLET_RIG_NODES", "local,local")).contains("twice"));
    assert!(message(&with("NESTLET_RIG_NODES", "a b")).contains("node name"));
    // 1 vCPU is below the 2 vCPU of one scenario
    assert!(message(&with("NESTLET_RIG_NODE_PX_CPUS", "1")).contains("below one scenario"));
}
