use super::*;
use crate::host_grpc::machines::wire::{
    BuildCopy, BuildExec, BuildPlan, BuildRun, BuildStep, BuildVar, BuildVars,
};

fn step(step: build_step::Step) -> BuildStep {
    BuildStep { step: Some(step) }
}

fn shell(command: &str) -> BuildStep {
    step(build_step::Step::Run(BuildRun {
        form: Some(build_run::Form::Shell(command.into())),
    }))
}

fn argv(parts: &[&str]) -> BuildExec {
    BuildExec {
        argv: parts.iter().map(|part| (*part).to_owned()).collect(),
    }
}

fn exec(parts: &[&str]) -> BuildStep {
    step(build_step::Step::Run(BuildRun {
        form: Some(build_run::Form::Exec(argv(parts))),
    }))
}

fn vars(pairs: &[(&str, &str)]) -> BuildVars {
    BuildVars {
        vars: pairs.iter().map(|(n, v)| var(n, v)).collect(),
    }
}

fn var(name: &str, value: &str) -> BuildVar {
    BuildVar {
        name: name.into(),
        value: value.into(),
    }
}

fn env(pairs: &[(&str, &str)]) -> BuildStep {
    step(build_step::Step::Env(vars(pairs)))
}

fn workdir(path: &str) -> BuildStep {
    step(build_step::Step::Workdir(path.into()))
}

fn copy_step(source: &str, destination: &str) -> BuildStep {
    step(build_step::Step::Copy(BuildCopy {
        source: source.into(),
        destination: destination.into(),
    }))
}

fn plan(base: &str, steps: Vec<BuildStep>) -> BuildPlan {
    BuildPlan {
        base: base.into(),
        steps,
        args: Vec::new(),
    }
}

// The Dockerfile an SDK rendered for these steps before the host did; the text is unchanged.
#[test]
fn a_plan_becomes_a_dockerfile_in_declaration_order() {
    let text = dockerfile(&plan(
        "debian:12",
        vec![
            shell("apt-get update && apt-get install -y curl"),
            env(&[("A", "say \"hi\" $HOME \\ done"), ("B", "")]),
            workdir("/srv/app"),
            copy_step("my app/main.js", "/srv/app/"),
            exec(&["node", "-e", "console.log(\"a b\")"]),
            shell("echo after"),
        ],
    ))
    .unwrap();
    assert_eq!(
        text,
        [
            "FROM debian:12",
            "RUN apt-get update && apt-get install -y curl",
            "ENV A=\"say \\\"hi\\\" \\$HOME \\\\ done\"",
            "ENV B=\"\"",
            "WORKDIR /srv/app",
            "COPY [\"my app/main.js\",\"/srv/app/\"]",
            "RUN [\"node\",\"-e\",\"console.log(\\\"a b\\\")\"]",
            "RUN echo after",
            "",
        ]
        .join("\n")
    );
    assert_eq!(dockerfile(&plan("x", vec![])).unwrap(), "FROM x\n");
}

#[test]
fn the_instructions_a_plan_added_follow_the_same_rules() {
    let mut p = plan(
        "scratch",
        vec![
            step(build_step::Step::User("app:app".into())),
            step(build_step::Step::Labels(vars(&[
                ("org.x", "a \"b\""),
                ("v", "$1"),
            ]))),
            step(build_step::Step::Entrypoint(argv(&["/app", "--serve"]))),
            step(build_step::Step::Command(argv(&["--port", "80"]))),
        ],
    );
    p.args = vec![var("VERSION", "1.0"), var("EMPTY", "")];
    assert_eq!(
        dockerfile(&p).unwrap(),
        [
            "FROM scratch",
            "ARG VERSION=\"1.0\"",
            "ARG EMPTY=\"\"",
            "USER app:app",
            "LABEL org.x=\"a \\\"b\\\"\"",
            "LABEL v=\"\\$1\"",
            "ENTRYPOINT [\"/app\",\"--serve\"]",
            "CMD [\"--port\",\"80\"]",
            "",
        ]
        .join("\n")
    );
}

#[test]
fn every_rendering_passes_the_dockerfile_validator() {
    let mut p = plan(
        "debian:12",
        vec![
            shell("make"),
            exec(&["a b", "c\nd"]),
            env(&[("A", "x\ty")]),
            workdir("/w"),
            copy_step(".", "/w/"),
            step(build_step::Step::User("1000".into())),
            step(build_step::Step::Labels(vars(&[("k", "v")]))),
            step(build_step::Step::Entrypoint(argv(&["/e"]))),
            step(build_step::Step::Command(argv(&["c"]))),
        ],
    );
    p.args = vec![var("N", "1")];
    let parsed = crate::build::dockerfile::parse(&dockerfile(&p).unwrap()).unwrap();
    assert_eq!(parsed.bases, ["debian:12"]);
}

fn refused(p: &BuildPlan) -> String {
    dockerfile(p).unwrap_err()
}

#[test]
fn a_step_that_cannot_be_valid_is_refused() {
    let nul = "A\0";
    let steps = [
        ("run", "empty string", shell("")),
        ("run", "blank string", shell("  ")),
        ("run", "line break", shell("a\nRUN b")),
        ("run", "carriage return", shell("a\rRUN b")),
        ("run", "NUL", shell("a\0b")),
        ("run", "empty array", exec(&[])),
        ("run", "empty program", exec(&["", "a"])),
        (
            "run",
            "no form",
            step(build_step::Step::Run(BuildRun { form: None })),
        ),
        ("workdir", "relative", workdir("srv")),
        ("workdir", "empty", workdir("")),
        ("workdir", "line break", workdir("/a\nRUN x")),
        ("env", "empty key", env(&[("", "x")])),
        ("env", "key with =", env(&[("A=B", "x")])),
        ("env", "key with NUL", env(&[(nul, "x")])),
        ("env", "key with newline", env(&[("A\nB", "x")])),
        ("env", "key with space", env(&[("A B", "x")])),
        ("env", "value with NUL", env(&[("A", "x\0")])),
        ("env", "value with newline", env(&[("A", "x\ny")])),
        ("copy", "absolute source", copy_step("/etc/passwd", "/x")),
        ("copy", "dotdot source", copy_step("../x", "/x")),
        ("copy", "inner dotdot source", copy_step("a/../../x", "/x")),
        ("copy", "empty source", copy_step("", "/x")),
        ("copy", "NUL source", copy_step("a\0", "/x")),
        ("copy", "empty destination", copy_step("a", "")),
        ("user", "empty", step(build_step::Step::User(String::new()))),
        (
            "user",
            "with a space",
            step(build_step::Step::User("a b".into())),
        ),
        (
            "entrypoint",
            "empty",
            step(build_step::Step::Entrypoint(argv(&[]))),
        ),
        (
            "command",
            "empty program",
            step(build_step::Step::Command(argv(&[""]))),
        ),
        (
            "label",
            "key with =",
            step(build_step::Step::Labels(vars(&[("a=b", "x")]))),
        ),
        ("step 1", "nothing in it", BuildStep { step: None }),
    ];
    for (what, why, bad) in steps {
        let message = refused(&plan("base", vec![shell("ok"), bad]));
        assert!(message.starts_with("step 2: "), "{why}: {message}");
        assert!(
            message.contains(what.trim_start_matches("step 1")),
            "{why}: {message}"
        );
    }
}

#[test]
fn a_base_is_a_reference_without_whitespace() {
    for base in ["", "a b", "a\nRUN x", "a\0", "a\u{feff}"] {
        assert!(refused(&plan(base, vec![])).starts_with("base"), "{base:?}");
    }
    let digest = format!("sha256:{}", "ab".repeat(32));
    assert!(dockerfile(&plan(&digest, vec![])).is_ok());
    let mut p = plan("x", vec![]);
    p.args = vec![var("A B", "1")];
    assert!(refused(&p).starts_with("arg names"));
    p.args = vec![var("A", "1\n2")];
    assert!(refused(&p).contains("value of A"));
}

#[test]
fn copy_sources_are_listed_in_order() {
    let p = plan(
        "x",
        vec![copy_step("a", "/a"), shell("true"), copy_step("b/c", "/b")],
    );
    assert_eq!(copy_sources(&p), ["a", "b/c"]);
}
