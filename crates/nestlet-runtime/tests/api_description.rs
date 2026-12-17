//! Checks the API description (`api/nestlet`) at the descriptor level: handles name fields that
//! exist and every API file is compiled, so the checks below cannot miss one.

use std::collections::BTreeSet;

use prost_reflect::{DescriptorPool, DynamicMessage, ExtensionDescriptor};

const DESCRIPTORS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/nestlet.host.v1.bin"));
struct Description {
    pool: DescriptorPool,
    handle: ExtensionDescriptor,
}

fn description() -> Description {
    let pool = DescriptorPool::decode(DESCRIPTORS).expect("descriptor set decodes");
    let ext = |name: &str| {
        pool.get_extension_by_name(name)
            .unwrap_or_else(|| panic!("{name}"))
    };
    Description {
        handle: ext("nestlet.handle"),
        pool,
    }
}

fn text(message: &DynamicMessage, name: &str) -> String {
    message
        .get_field_by_name(name)
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn options(message: &DynamicMessage, extension: &ExtensionDescriptor) -> Option<DynamicMessage> {
    message.has_extension(extension).then(|| {
        message
            .get_extension(extension)
            .as_message()
            .expect("annotation is a message")
            .clone()
    })
}

#[test]
fn handles_name_existing_fields() {
    let description = description();
    let mut kinds = BTreeSet::new();
    let mut problems = Vec::new();
    for message in description.pool.all_messages() {
        let Some(handle) = options(&message.options(), &description.handle) else {
            continue;
        };
        kinds.insert(text(&handle, "kind"));
        let owner = message.full_name().to_owned();
        if text(&handle, "kind").is_empty() {
            problems.push(format!("{owner}: handle without a kind"));
        }
        let id = text(&handle, "id_field");
        if message.get_field_by_name(&id).is_none() {
            problems.push(format!("{owner}: id_field {id:?} does not exist"));
        }
        let name = text(&handle, "name_field");
        if !name.is_empty() && message.get_field_by_name(&name).is_none() {
            problems.push(format!("{owner}: name_field {name:?} does not exist"));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    let expected: BTreeSet<String> = ["image", "machine", "snapshot", "volume"]
        .map(str::to_owned)
        .into();
    assert_eq!(kinds, expected);
}

/// The checks above walk the compiled pool, so a file left out of the build would escape them.
#[test]
fn every_api_file_is_compiled() {
    let d = description();
    let api = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api");
    let mut count = 0;
    for package in ["machines", "host"] {
        let dir = format!("nestlet/{package}/v1");
        for entry in std::fs::read_dir(api.join(&dir)).unwrap() {
            let name = format!(
                "{dir}/{}",
                entry.unwrap().file_name().into_string().unwrap()
            );
            if name.ends_with(".proto") {
                count += 1;
                assert!(
                    d.pool.get_file_by_name(&name).is_some(),
                    "{name} is not compiled"
                );
            }
        }
    }
    assert!(count > 1);
}

/// Rule 141 is switched off for the API (api-linter.yaml): sizes, counts and durations are
/// unsigned on purpose, so the type says they are never negative. This keeps the exception
/// narrow: any other unsigned field needs a decision, not a silent pass.
#[test]
fn unsigned_integers_are_sizes_counts_and_durations() {
    use prost_reflect::Kind;
    let by_name = [
        "cpus",
        "mode",
        "size",
        "rows",
        "cols",
        "prefix",
        "port",
        "guest_tcp_port",
        "total_steps",
        "cached_steps",
    ];
    let d = description();
    let mut unsigned = 0;
    for message in d.pool.all_messages() {
        if !message.parent_file().package_name().starts_with("nestlet.") {
            continue;
        }
        for field in message.fields() {
            if !matches!(field.kind(), Kind::Uint32 | Kind::Uint64) {
                continue;
            }
            unsigned += 1;
            let name = field.name();
            assert!(
                ["_bytes", "_ms", "_mib"].iter().any(|s| name.ends_with(s))
                    || by_name.contains(&name),
                "{}.{name} is unsigned but is not a size, count or duration; see lint-api-description 4.2",
                message.full_name()
            );
        }
    }
    assert!(unsigned > 0);
}
