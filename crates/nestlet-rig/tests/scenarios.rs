use nestlet_rig::scenarios::real;
use std::path::Path;

#[test]
fn only_scenarios_that_list_real_are_returned() {
    let dir = std::env::temp_dir().join(format!("rig-scn.{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("a.json"),
        r#"{"scenarios":[{"id":"a.both","host":["fake","real"]},{"id":"a.fake","host":["fake"]},{"id":"a.real","host":["real"]}]}"#,
    )
    .unwrap();
    assert_eq!(real(&dir).unwrap(), ["a.both", "a.real"]);
    std::fs::write(dir.join("b.json"), "{").unwrap();
    assert!(real(&dir).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_repositorys_scenarios_load_with_unique_ids() {
    let ids = real(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api/conformance/scenarios"))
        .unwrap();
    let mut sorted = ids.clone();
    sorted.sort();
    sorted.dedup();
    assert!(!ids.is_empty() && sorted.len() == ids.len());
}

#[test]
fn fault_scenarios_are_needed_only_when_selected() {
    use nestlet_rig::fault_host::needed;
    let ids = ["machines.a".to_owned(), "faults.b".to_owned()];
    assert!(needed(&ids, ""));
    assert!(needed(&ids, "faults."));
    assert!(!needed(&ids, "machines"));
    assert!(!needed(&ids[..1], ""));
}
