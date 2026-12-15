//! Checks the API description (`api/nestlet`) at the descriptor level: what SDK generators read
//! must be complete and consistent before any generator runs.

use std::collections::BTreeSet;

use prost_reflect::{DescriptorPool, DynamicMessage, ExtensionDescriptor, Kind, MessageDescriptor};

const DESCRIPTORS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/nestlet.host.v1.bin"));
const GRPC_CODES: [&str; 16] = [
    "CANCELLED",
    "UNKNOWN",
    "INVALID_ARGUMENT",
    "DEADLINE_EXCEEDED",
    "NOT_FOUND",
    "ALREADY_EXISTS",
    "PERMISSION_DENIED",
    "RESOURCE_EXHAUSTED",
    "FAILED_PRECONDITION",
    "ABORTED",
    "OUT_OF_RANGE",
    "UNIMPLEMENTED",
    "INTERNAL",
    "UNAVAILABLE",
    "DATA_LOSS",
    "UNAUTHENTICATED",
];

struct Description {
    pool: DescriptorPool,
    handle: ExtensionDescriptor,
    method: ExtensionDescriptor,
    field: ExtensionDescriptor,
}

fn description() -> Description {
    let pool = DescriptorPool::decode(DESCRIPTORS).expect("descriptor set decodes");
    let ext = |name: &str| {
        pool.get_extension_by_name(name)
            .unwrap_or_else(|| panic!("{name}"))
    };
    Description {
        handle: ext("nestlet.handle"),
        method: ext("nestlet.method"),
        field: ext("nestlet.field"),
        pool,
    }
}

fn text(message: &DynamicMessage, name: &str) -> String {
    message
        .get_field_by_name(name)
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn strings(message: &DynamicMessage, name: &str) -> Vec<String> {
    message
        .get_field_by_name(name)
        .and_then(|value| value.as_list().map(<[_]>::to_vec))
        .unwrap_or_default()
        .iter()
        .filter_map(|value| value.as_str().map(str::to_owned))
        .collect()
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

/// Capabilities the host reports: the boolean fields of `NegotiateCapabilitiesResponse`.
fn capabilities(description: &Description) -> BTreeSet<String> {
    description
        .pool
        .get_message_by_name("nestlet.machines.v1.NegotiateCapabilitiesResponse")
        .expect("NegotiateCapabilitiesResponse")
        .fields()
        .filter(|field| field.kind() == Kind::Bool)
        .map(|field| field.name().to_owned())
        .collect()
}

/// Services whose methods carry `nestlet.method`; the rest are not described yet.
fn annotated_services(description: &Description) -> Vec<prost_reflect::ServiceDescriptor> {
    description
        .pool
        .services()
        .filter(|service| {
            service
                .methods()
                .any(|method| method.options().has_extension(&description.method))
        })
        .collect()
}

fn request_messages(description: &Description) -> Vec<MessageDescriptor> {
    let mut seen = BTreeSet::new();
    let mut pending: Vec<MessageDescriptor> = annotated_services(description)
        .iter()
        .flat_map(|service| service.methods().map(|method| method.input()))
        .collect();
    let mut found = Vec::new();
    while let Some(message) = pending.pop() {
        if !seen.insert(message.full_name().to_owned()) {
            continue;
        }
        pending.extend(message.fields().filter_map(|field| match field.kind() {
            Kind::Message(nested) => Some(nested),
            _ => None,
        }));
        found.push(message);
    }
    found
}

#[test]
fn every_method_and_request_field_is_annotated() {
    let description = description();
    let mut problems = Vec::new();
    for service in annotated_services(&description) {
        for method in service.methods() {
            let name = method.full_name().to_owned();
            let Some(options) = options(&method.options(), &description.method) else {
                problems.push(format!("{name}: missing nestlet.method"));
                continue;
            };
            if text(&options, "operation").is_empty() {
                problems.push(format!("{name}: empty operation"));
            }
            for reason in strings(&options, "reasons") {
                if !GRPC_CODES.contains(&reason.as_str()) {
                    problems.push(format!("{name}: unknown reason {reason}"));
                }
            }
        }
    }
    for message in request_messages(&description) {
        for field in message.fields() {
            let name = field.full_name().to_owned();
            match options(&field.options(), &description.field) {
                None => problems.push(format!("{name}: missing nestlet.field")),
                Some(options) => {
                    // `internal` is an annotation only with its reason.
                    if options.has_field_by_name("internal")
                        && text(&options, "internal").is_empty()
                    {
                        problems.push(format!("{name}: internal without a reason"));
                    }
                }
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn requires_name_negotiate_capabilities() {
    let description = description();
    let known = capabilities(&description);
    let mut problems = Vec::new();
    let mut check = |owner: String, capability: String| {
        if !capability.is_empty() && !known.contains(&capability) {
            problems.push(format!("{owner}: requires unknown capability {capability}"));
        }
    };
    for service in annotated_services(&description) {
        for method in service.methods() {
            if let Some(options) = options(&method.options(), &description.method) {
                check(method.full_name().to_owned(), text(&options, "requires"));
            }
        }
    }
    for message in request_messages(&description) {
        for field in message.fields() {
            if let Some(options) = options(&field.options(), &description.field) {
                check(field.full_name().to_owned(), text(&options, "requires"));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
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
