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
    let path = root().join("tests/golden/typescript").join(name);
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
        .arg("--include_source_info")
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
    let out = nestlet_codegen::check(
        &dir.path().join("set.pb"),
        &root().join("tests/golden/typescript"),
        "",
    )
    .unwrap();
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
    for name in ["widgets.ts", "widgets_wire.ts", "widgets_requests.ts"] {
        golden(
            name,
            &std::fs::read_to_string(dir.path().join(name)).unwrap(),
        );
    }
}

#[test]
fn parameter_selects_what_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let plugin = env!("CARGO_BIN_EXE_nestlet-codegen");
    run(protoc()
        .arg(format!("--plugin=protoc-gen-nestlet={plugin}"))
        .arg(format!(
            "--nestlet_out=models,wire=../bindings:{}",
            dir.path().display()
        ))
        .arg("widgets.proto"));
    let mut written: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    written.sort();
    assert_eq!(written, ["widgets.ts", "widgets_wire.ts"]);
    let wire = std::fs::read_to_string(dir.path().join("widgets_wire.ts")).unwrap();
    assert!(wire.contains("from \"../bindings/widgets_pb\""), "{wire}");

    let set = descriptor_set(dir.path());
    let check = |parameter: &str| {
        Command::new(env!("CARGO_BIN_EXE_nestlet-codegen"))
            .args(["--check"])
            .arg(&set)
            .arg(dir.path())
            .arg(parameter)
            .output()
            .unwrap()
    };
    assert!(check("models,wire=../bindings").status.success());
    assert!(!check("models").status.success());
}

/// Every `ErrorReason` of the API has an SDK kind: the table has one row per enum value.
#[test]
fn every_error_reason_has_a_kind_in_the_table() {
    let dir = tempfile::tempdir().unwrap();
    let plugin = env!("CARGO_BIN_EXE_nestlet-codegen");
    run(protoc()
        .arg(format!("--plugin=protoc-gen-nestlet={plugin}"))
        .arg(format!("--nestlet_out=reasons:{}", dir.path().display()))
        .arg("nestlet/v1/errors.proto"));
    let table = std::fs::read_to_string(dir.path().join("nestlet/v1/errors_reasons.ts")).unwrap();
    let source = std::fs::read_to_string(root().join("../../api/nestlet/v1/errors.proto")).unwrap();
    let values = source
        .lines()
        .filter(|line| line.trim_start().starts_with("ERROR_REASON_"))
        .count();
    let rows = table.lines().filter(|line| line.contains(": \"")).count();
    assert_eq!(rows, values, "{table}");
    assert!(
        table.contains("  volume_in_use: \"volume-in-use\","),
        "{table}"
    );
}

/// The files `npm run generate` commits for the TypeScript SDK are what the generator writes now.
#[test]
fn committed_sdk_output_is_current() {
    let dir = tempfile::tempdir().unwrap();
    let set = dir.path().join("api.pb");
    run(
        Command::new(std::env::var("PROTOC").unwrap_or_else(|_| "protoc".into()))
            .arg("-I")
            .arg(root().join("../../api/nestlet/v1"))
            .arg("-I")
            .arg(root().join("../../api"))
            .arg("--include_imports")
            .arg("--include_source_info")
            .arg(format!("--descriptor_set_out={}", set.display()))
            .args(sdk_sources()),
    );
    let stale = nestlet_codegen::check(
        &set,
        &root().join("../../sdks/typescript/src/facade"),
        "models,client,plans,wire=../generated",
    )
    .unwrap();
    assert!(
        stale.is_empty(),
        "run `npm run generate` in sdks/typescript: {stale:?}"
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

    assert!(
        check(&root().join("tests/golden/typescript"))
            .status
            .success()
    );

    let stale = dir.path().join("stale");
    std::fs::create_dir(&stale).unwrap();
    let missing = check(&stale);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("widgets.ts"));

    let golden =
        std::fs::read_to_string(root().join("tests/golden/typescript/widgets_requests.ts"))
            .unwrap();
    std::fs::write(
        stale.join("widgets_requests.ts"),
        golden.replace("at least 64", "at least 65"),
    )
    .unwrap();
    assert!(!check(&stale).status.success());
}

/// The API files of the machines SDK: every file of the package except the lease service.
fn sdk_sources() -> Vec<String> {
    let mut files: Vec<String> = std::fs::read_dir(root().join("../../api/nestlet/v1"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|f| f.ends_with(".proto") && f != "workspaces.proto")
        .collect();
    files.sort();
    files
}

/// Plans, builders and forks are checked against a fixture that exercises every rule.
#[test]
fn plans_builder_and_fork_match_golden() {
    let dir = tempfile::tempdir().unwrap();
    let plugin = env!("CARGO_BIN_EXE_nestlet-codegen");
    run(protoc()
        .arg(format!("--plugin=protoc-gen-nestlet={plugin}"))
        .arg(format!(
            "--nestlet_out=models,client,plans,wire=../bindings:{}",
            dir.path().display()
        ))
        .arg("rigs.proto"));
    let mut names: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "rigs.ts",
            "rigs_api.ts",
            "rigs_builder.ts",
            "rigs_ops.ts",
            "rigs_plan.ts",
            "rigs_plan_wire.ts",
            "rigs_planner.ts",
            "rigs_size.ts",
            "rigs_wire.ts"
        ]
    );
    for name in names {
        golden(
            &format!("rigs/{name}"),
            &std::fs::read_to_string(dir.path().join(&name)).unwrap(),
        );
    }
}

fn golden_go(name: &str, actual: &str) {
    let path = root().join("tests/golden/go").join(name);
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, actual).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        actual,
        "{name} differs from the Go golden; UPDATE_GOLDEN=1 rewrites it"
    );
}

/// The Go target over the fixture that exercises every rule; the files are named per input.
#[test]
fn go_output_matches_golden() {
    let dir = tempfile::tempdir().unwrap();
    let plugin = env!("CARGO_BIN_EXE_nestlet-codegen");
    run(protoc()
        .arg(format!("--plugin=protoc-gen-nestlet={plugin}"))
        .arg(format!(
            "--nestlet_out=lang=go,models,reasons,client,plans,package=rigs,wire=example.com/rigs/wire:{}",
            dir.path().display()
        ))
        .arg("rigs.proto"));
    let mut names: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert!(names.contains(&"support_gen.go".to_owned()), "{names:?}");
    for name in names {
        golden_go(
            &format!("rigs/{name}"),
            &std::fs::read_to_string(dir.path().join(&name)).unwrap(),
        );
    }
}

/// The files `make generate` commits for the Go SDK are what the generator writes now.
#[test]
fn committed_go_output_is_current() {
    let dir = tempfile::tempdir().unwrap();
    let set = dir.path().join("api.pb");
    run(
        Command::new(std::env::var("PROTOC").unwrap_or_else(|_| "protoc".into()))
            .arg("-I")
            .arg(root().join("../../api/nestlet/v1"))
            .arg("-I")
            .arg(root().join("../../api"))
            .arg("--include_imports")
            .arg("--include_source_info")
            .arg(format!("--descriptor_set_out={}", set.display()))
            .args(sdk_sources()),
    );
    let stale = nestlet_codegen::check(
        &set,
        &root().join("../../sdks/go/src"),
        "lang=go,models,reasons,client,plans,wire=github.com/Luqueee/nestlet/sdks/go/internal/wire",
    )
    .unwrap();
    assert!(
        stale.is_empty(),
        "run `make generate` in sdks/go: {stale:?}"
    );
}
