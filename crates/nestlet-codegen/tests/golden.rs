use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

fn protoc() -> Command {
    let mut cmd = Command::new(std::env::var("PROTOC").unwrap_or_else(|_| "protoc".into()));
    cmd.arg("-I")
        .arg(root().join("../../api"))
        .arg("-I")
        .arg(root().join("tests/fixtures"));
    cmd
}

fn run(cmd: &mut Command) {
    let out = cmd.output().expect("run");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn golden(name: &str, actual: &str) {
    let path = root().join("tests/golden").join(name);
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, actual).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        actual,
        "{name} differs from golden; UPDATE_GOLDEN=1 rewrites it"
    );
}

fn descriptor_set(dir: &Path) -> PathBuf {
    let set = dir.join("set.pb");
    run(protoc()
        .arg("--include_imports")
        .arg(format!("--descriptor_set_out={}", set.display()))
        .arg("widgets.proto"));
    set
}

#[test]
fn descriptor_set_matches_golden() {
    let dir = tempfile::tempdir().unwrap();
    let set = descriptor_set(dir.path());
    let pool =
        prost_reflect::DescriptorPool::decode(std::fs::read(set).unwrap().as_slice()).unwrap();
    let out =
        nestlet_codegen::check(&dir.path().join("set.pb"), &root().join("tests/golden")).unwrap();
    assert!(out.is_empty(), "stale: {out:?}");
    assert!(pool.get_file_by_name("widgets.proto").is_some());
}

#[test]
fn protoc_plugin_matches_golden() {
    let dir = tempfile::tempdir().unwrap();
    let plugin = env!("CARGO_BIN_EXE_nestlet-codegen");
    run(protoc()
        .arg(format!("--plugin=protoc-gen-nestlet={plugin}"))
        .arg(format!("--nestlet_out={}", dir.path().display()))
        .arg("widgets.proto"));
    golden(
        "widgets.ts",
        &std::fs::read_to_string(dir.path().join("widgets.ts")).unwrap(),
    );
}

#[test]
fn check_fails_when_output_drifts() {
    let dir = tempfile::tempdir().unwrap();
    let set = descriptor_set(dir.path());
    let bin = env!("CARGO_BIN_EXE_nestlet-codegen");
    let check = |out: &Path| {
        Command::new(bin)
            .arg("--check")
            .arg(&set)
            .arg(out)
            .output()
            .unwrap()
    };

    assert!(check(&root().join("tests/golden")).status.success());

    let stale = dir.path().join("stale");
    std::fs::create_dir(&stale).unwrap();
    let missing = check(&stale);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("widgets.ts"));

    let golden = std::fs::read_to_string(root().join("tests/golden/widgets.ts")).unwrap();
    std::fs::write(
        stale.join("widgets.ts"),
        golden.replace("at least 64", "at least 65"),
    )
    .unwrap();
    assert!(!check(&stale).status.success());
}
