use super::*;

fn fail(text: &str) -> String {
    parse(text).unwrap_err().to_string()
}

#[test]
fn multi_stage_plan() {
    let plan = parse(
        "ARG V=1\nfrom alpine:3.20 AS build\nrun echo hi\nFROM build\nCOPY --from=BUILD --chown=1:1 /a /b\nFROM scratch\nCOPY --from=0 /a /b\nFROM alpine:3.20\nFROM busybox\n",
    )
    .unwrap();
    assert_eq!(
        plan.stages,
        vec![
            Stage {
                name: Some("build".into()),
                base: Base::Image("alpine:3.20".into())
            },
            Stage {
                name: None,
                base: Base::Stage(0)
            },
            Stage {
                name: None,
                base: Base::Scratch
            },
            Stage {
                name: None,
                base: Base::Image("alpine:3.20".into())
            },
            Stage {
                name: None,
                base: Base::Image("busybox".into())
            },
        ]
    );
    assert_eq!(plan.bases, vec!["alpine:3.20", "busybox"]);
}

#[test]
fn continuation_and_error_lines() {
    let text = "FROM a\n# c\n\nRUN echo \\\n  # inner\n  one \\\n  two\nENV\n";
    assert_eq!(fail(text), "line 8: ENV requires arguments");
    assert!(parse("FROM a\nRUN echo \\\n# x\n  ok\n").is_ok());
    assert_eq!(
        fail("FROM a\nRUN x \\\n  y\nCOPY \\\n  --link a b\n"),
        "line 4: COPY flag --link is not supported"
    );
    assert_eq!(
        fail("FROM a\nRUN echo \\\n  <<EOF\n"),
        "line 2: here-documents are not supported"
    );
}

#[test]
fn rejections() {
    for (text, msg) in [
        (
            "FROM a\nADD x y\n",
            "line 2: ADD is not supported, use COPY",
        ),
        (
            "FROM a\nonbuild RUN x\n",
            "line 2: instruction ONBUILD is not supported",
        ),
        (
            "FROM a\nHEALTHCHECK NONE\n",
            "line 2: instruction HEALTHCHECK is not supported",
        ),
        (
            "FROM a\nFOO x\n",
            "line 2: instruction FOO is not supported",
        ),
        (
            "# syntax=docker/dockerfile:1\nFROM a\n",
            "line 1: parser directive # syntax= is not supported",
        ),
        (
            "#escape=`\nFROM a\n",
            "line 1: parser directive # escape= is not supported",
        ),
        (
            "FROM --platform=linux/arm64 a\n",
            "line 1: FROM flag --platform is not supported",
        ),
        ("FROM $IMG\n", "line 1: variables in FROM are not supported"),
        ("FROM a AS 1x\n", "line 1: invalid stage name 1x"),
        (
            "FROM a AS x\nFROM b AS X\n",
            "line 2: duplicate stage name X",
        ),
        (
            "RUN x\nFROM a\n",
            "line 1: the first instruction must be FROM",
        ),
        ("ARG x\n", "line 1: no FROM instruction found"),
        ("", "line 1: no FROM instruction found"),
        (
            "FROM a\nCOPY --from=alpine:3 /a /b\n",
            "line 2: COPY --from an image is not supported",
        ),
        (
            "FROM a\nCOPY --from=0 /a /b\n",
            "line 2: COPY --from an image is not supported",
        ),
        (
            "FROM a\nCOPY --link x y\n",
            "line 2: COPY flag --link is not supported",
        ),
        (
            "FROM a\nCOPY --parents x y\n",
            "line 2: COPY flag --parents is not supported",
        ),
        (
            "FROM a\nCOPY <<EOF /x\n",
            "line 2: here-documents are not supported",
        ),
        (
            "FROM a\nCOPY https://x/y /y\n",
            "line 2: remote sources are not supported",
        ),
        (
            "FROM a\nCOPY git@h:r /y\n",
            "line 2: remote sources are not supported",
        ),
        (
            "FROM a\nCOPY r.git /y\n",
            "line 2: remote sources are not supported",
        ),
        (
            "FROM a\nRUN --mount=type=cache x\n",
            "line 2: RUN flag --mount is not supported",
        ),
        (
            "FROM a\nRUN --network=host x\n",
            "line 2: RUN flag --network is not supported",
        ),
        (
            "FROM a\nRUN cat <<'EOF'\n",
            "line 2: here-documents are not supported",
        ),
        ("FROM a\nRUN\n", "line 2: RUN requires a command"),
        ("FROM a\nCOPY\n", "line 2: COPY requires arguments"),
        ("FROM a\nCMD\n", "line 2: CMD requires arguments"),
    ] {
        assert_eq!(fail(text), msg, "{text:?}");
    }
}

#[test]
fn accepts_exec_forms_and_shifts() {
    assert!(parse("FROM a\nRUN [\"sh\", \"-c\", \"echo $((1<<2))\"]\nCMD [\"x\"]\n").is_ok());
}

#[test]
fn rewrite_touches_only_the_ref() {
    let aliases = BTreeMap::from([("alpine:3.20".to_string(), "base0".to_string())]);
    let text = "# c\nARG x\nFROM alpine:3.20 AS build\r\nRUN a \\\n  alpine:3.20\nFROM  \\\n  alpine:3.20\nFROM busybox\nFROM build\n";
    assert_eq!(
        rewrite_bases(text, &aliases),
        "# c\nARG x\nFROM base0 AS build\r\nRUN a \\\n  alpine:3.20\nFROM  \\\n  base0\nFROM busybox\nFROM build\n"
    );
    assert_eq!(rewrite_bases(text, &BTreeMap::new()), text);
}
