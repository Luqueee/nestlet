use nestlet_rig::config::{Node, Runner};
use nestlet_rig::history::History;
use nestlet_rig::scheduler::{Lost, MAX_RETRIES, Scheduler};

fn node(name: &str, cpus: u32, runners: &[Runner]) -> Node {
    Node {
        name: name.into(),
        ssh: None,
        cpus,
        memory_mb: 64_000,
        runners: runners.to_vec(),
        env_file: "e".into(),
        workdir: "w".into(),
    }
}

fn units(names: &[&str]) -> Vec<(Runner, String)> {
    names.iter().map(|n| (Runner::Go, n.to_string())).collect()
}

fn names(started: &[(usize, nestlet_rig::scheduler::Unit)]) -> Vec<&str> {
    started.iter().map(|(_, u)| u.scenario.as_str()).collect()
}

#[test]
fn unknown_first_then_longest_first() {
    let mut history = History::default();
    history.record("go", "short", 1_000);
    history.record("go", "long", 40_000);
    let mut s = Scheduler::new(
        units(&["short", "new", "long"]),
        &[node("a", 12, &[Runner::Go])],
        &history,
    );
    assert_eq!(names(&s.assign()), ["new", "long", "short"]);
}

#[test]
fn a_node_never_runs_more_than_its_slots() {
    let mut s = Scheduler::new(
        units(&["a", "b", "c", "d"]),
        &[node("n", 4, &[Runner::Go])],
        &History::default(),
    );
    assert_eq!(s.assign().len(), 2);
    assert_eq!(s.pending(), 2);
    assert!(s.assign().is_empty());
    s.finish(0);
    assert_eq!(names(&s.assign()), ["c"]);
}

#[test]
fn a_bigger_node_takes_proportionally_more() {
    let nodes = [
        node("big", 12, &[Runner::Go]),
        node("small", 4, &[Runner::Go]),
    ];
    let all: Vec<String> = (0..8).map(|i| format!("s{i}")).collect();
    let mut s = Scheduler::new(
        all.iter().map(|n| (Runner::Go, n.clone())),
        &nodes,
        &History::default(),
    );
    let started = s.assign();
    assert_eq!(started.len(), 8);
    assert_eq!(started.iter().filter(|(n, _)| *n == 0).count(), 6);
    assert_eq!(started.iter().filter(|(n, _)| *n == 1).count(), 2);
}

#[test]
fn units_only_go_to_nodes_with_their_runner() {
    let nodes = [
        node("go-only", 8, &[Runner::Go]),
        node("both", 4, &[Runner::Go, Runner::Ts]),
    ];
    let mut s = Scheduler::new(
        [
            (Runner::Ts, "t1".to_string()),
            (Runner::Ts, "t2".to_string()),
            (Runner::Ts, "t3".to_string()),
        ],
        &nodes,
        &History::default(),
    );
    let started = s.assign();
    assert!(started.iter().all(|(n, _)| *n == 1));
    assert_eq!(started.len(), 2);
    assert_eq!(s.pending(), 1);
    assert!(!s.stuck());
    let mut none = Scheduler::new(
        [(Runner::Ts, "t".to_string())],
        &[node("go-only", 8, &[Runner::Go])],
        &History::default(),
    );
    assert!(none.stuck());
    assert!(none.assign().is_empty());
}

#[test]
fn a_lost_unit_goes_to_another_node_at_most_twice() {
    let nodes = [
        node("a", 2, &[Runner::Go]),
        node("b", 2, &[Runner::Go]),
        node("c", 2, &[Runner::Go]),
        node("d", 2, &[Runner::Go]),
    ];
    let mut s = Scheduler::new(units(&["x"]), &nodes, &History::default());
    for round in 0..MAX_RETRIES {
        let (node, unit) = s.assign().remove(0);
        assert_eq!(unit.retries, round);
        assert_eq!(s.lost(node, unit), Lost::Requeued);
        assert_eq!(s.pending(), 1);
    }
    let (node, unit) = s.assign().remove(0);
    assert_eq!(unit.retries, MAX_RETRIES);
    assert!(matches!(s.lost(node, unit), Lost::GaveUp(_)));
    assert_eq!(s.pending(), 0);
}

#[test]
fn a_lost_node_gets_no_more_work() {
    let nodes = [node("a", 2, &[Runner::Go]), node("b", 2, &[Runner::Go])];
    let mut s = Scheduler::new(units(&["x", "y"]), &nodes, &History::default());
    let mut started = s.assign();
    let (lost_node, unit) = started.remove(0);
    s.lost(lost_node, unit);
    let next = s.assign();
    assert!(next.iter().all(|(n, _)| *n != lost_node));
}

#[test]
fn history_survives_a_save_and_ignores_garbage() {
    let dir = std::env::temp_dir().join(format!("rig-history.{}", std::process::id()));
    let path = dir.join("d.json");
    let mut h = History::default();
    h.record("ts", "a.b", 1234);
    h.save(&path).unwrap();
    assert_eq!(History::load(&path).get("ts", "a.b"), Some(1234));
    std::fs::write(&path, "not json").unwrap();
    assert_eq!(History::load(&path), History::default());
    std::fs::remove_dir_all(dir).unwrap();
}
