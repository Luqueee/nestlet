//! The CLI is a client of the machines API: its machine-facing modules use the generated wire types
//! and client and the socket or pipe, not host internals (`architecture-governance`). `setup` and
//! `assets` install the local host and are exempt.
const MACHINE_FACING: [(&str, &str); 6] = [
    ("cli.rs", include_str!("../cli.rs")),
    ("cli/args.rs", include_str!("args.rs")),
    ("cli/client.rs", include_str!("client.rs")),
    ("cli/copy.rs", include_str!("copy.rs")),
    ("cli/foreground.rs", include_str!("foreground.rs")),
    ("cli/terminal.rs", include_str!("terminal.rs")),
];
const ALLOWED: [&str; 3] = ["host_grpc::machines::wire", "install", "pipe"];

/// The `crate::` paths of `source`, each relative to the crate root; a brace group after
/// `crate::` yields one path per item (one level of nesting is all the CLI needs).
fn crate_paths(source: &str) -> Vec<String> {
    let path_end = |text: &str| {
        text.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':'))
            .unwrap_or(text.len())
    };
    let mut paths = Vec::new();
    for line in source.lines().filter(|l| !l.trim_start().starts_with("//")) {
        for (at, _) in line.match_indices("crate::") {
            let rest = &line[at + "crate::".len()..];
            match rest.strip_prefix('{') {
                Some(group) => {
                    let group =
                        &group[..group.find('}').expect("a brace group closes on its line")];
                    paths.extend(
                        group
                            .split(',')
                            .map(|item| item.trim()[..path_end(item.trim())].to_owned()),
                    );
                }
                None => paths.push(rest[..path_end(rest)].to_owned()),
            }
        }
    }
    paths
}

fn allowed(path: &str) -> bool {
    ALLOWED.iter().any(|ok| {
        path == *ok
            || path
                .strip_prefix(ok)
                .is_some_and(|rest| rest.starts_with("::"))
    })
}

#[test]
fn machine_facing_modules_use_only_the_wire_and_install() {
    let violations: Vec<_> = MACHINE_FACING
        .iter()
        .flat_map(|(file, source)| {
            crate_paths(source)
                .into_iter()
                .filter(|path| !path.is_empty() && !allowed(path))
                .map(move |path| format!("{file}: crate::{path}"))
        })
        .collect();
    assert!(
        violations.is_empty(),
        "the CLI's machine-facing modules may use only {ALLOWED:?}; ask the host through the machines API instead: {violations:?}"
    );
}

#[test]
fn the_scan_sees_plain_and_grouped_paths() {
    let paths = crate_paths(
        "use crate::{host_grpc::machines::wire, install};\nlet _ = crate::host::default_argv;\n// crate::lifecycle\nuse crate::host;",
    );
    assert_eq!(
        paths,
        [
            "host_grpc::machines::wire",
            "install",
            "host::default_argv",
            "host"
        ]
    );
    assert!(
        allowed("host_grpc::machines::wire::Machine")
            && !allowed("host_grpc::machines::wirex")
            && !allowed("host_grpc")
    );
}
