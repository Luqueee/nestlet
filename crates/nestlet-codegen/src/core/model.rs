//! Resolves the `nestlet.*` options of a descriptor pool into the plain data the templates render.

use prost_reflect::{
    DescriptorPool, DynamicMessage, EnumDescriptor, EnumValueDescriptor, ExtensionDescriptor,
    FieldDescriptor, FileDescriptor, Kind, MessageDescriptor, OneofDescriptor,
};

use super::upper_snake;

/// The extensions of `nestlet/options.proto`, looked up once per pool.
pub(crate) struct Extensions {
    pub(crate) handle: ExtensionDescriptor,
    pub(crate) field: ExtensionDescriptor,
    pub(crate) model: ExtensionDescriptor,
    pub(crate) enum_model: ExtensionDescriptor,
}

impl Extensions {
    pub(crate) fn new(pool: &DescriptorPool) -> Result<Self, String> {
        let get = |name: &str| {
            pool.get_extension_by_name(name).ok_or_else(|| {
                format!("extension {name} not found; is nestlet/options.proto imported?")
            })
        };
        Ok(Self {
            handle: get("nestlet.handle")?,
            field: get("nestlet.field")?,
            model: get("nestlet.model")?,
            enum_model: get("nestlet.enum_model")?,
        })
    }
}

/// The value of a message-typed extension, `None` when the option is not set.
pub(crate) fn option(
    options: &DynamicMessage,
    ext: &ExtensionDescriptor,
) -> Option<DynamicMessage> {
    if !options.has_extension(ext) {
        return None;
    }
    options.get_extension(ext).as_message().cloned()
}

pub(crate) fn text(m: &DynamicMessage, name: &str) -> String {
    m.get_field_by_name(name)
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

pub(crate) fn flag(m: &DynamicMessage, name: &str) -> bool {
    m.get_field_by_name(name)
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// TypeScript name of a message: its name below the package, nested names joined by `_`.
pub(crate) fn ts_name(m: &MessageDescriptor) -> String {
    let package = m.parent_file().package_name().to_owned();
    m.full_name()
        .strip_prefix(&format!("{package}."))
        .unwrap_or(m.full_name())
        .replace('.', "_")
}

pub(crate) fn option_message(m: &DynamicMessage, name: &str) -> Option<DynamicMessage> {
    if !m.has_field_by_name(name) {
        return None;
    }
    m.get_field_by_name(name)?.as_message().cloned()
}

/// The strings of a repeated string option.
pub(crate) fn strings(m: &DynamicMessage, name: &str) -> Vec<String> {
    m.get_field_by_name(name)
        .and_then(|v| {
            v.as_list().map(|l| {
                l.iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect()
            })
        })
        .unwrap_or_default()
}

/// The `(nestlet.field)` options of a field, empty when it has none.
pub(crate) fn field_options(ext: &Extensions, f: &FieldDescriptor) -> DynamicMessage {
    option(&f.options(), &ext.field).unwrap_or_else(|| match ext.field.kind() {
        Kind::Message(m) => DynamicMessage::new(m),
        _ => unreachable!("nestlet.field is a message extension"),
    })
}

/// The oneof protoc adds for a proto3 `optional` field.
pub(crate) fn synthetic(o: &OneofDescriptor) -> bool {
    o.fields()
        .next()
        .is_some_and(|f| f.field_descriptor_proto().proto3_optional())
}

/// The `StateGate` of a model, with its field names resolved.
pub(crate) struct Gate {
    pub(crate) state_field: FieldDescriptor,
    pub(crate) state: String,
    pub(crate) requires: FieldDescriptor,
    pub(crate) otherwise: String,
    pub(crate) fields: Vec<FieldDescriptor>,
}

pub(crate) fn gate(m: &MessageDescriptor, model: &DynamicMessage) -> Result<Option<Gate>, String> {
    let Some(g) = option_message(model, "gate") else {
        return Ok(None);
    };
    let field = |role: &str, name: String| {
        m.get_field_by_name(&name)
            .ok_or_else(|| format!("{}: gate {role} `{name}` is not a field", m.full_name()))
    };
    Ok(Some(Gate {
        state_field: field("state_field", text(&g, "state_field"))?,
        state: text(&g, "state"),
        requires: field("requires", text(&g, "requires"))?,
        otherwise: text(&g, "otherwise"),
        fields: strings(&g, "fields")
            .into_iter()
            .map(|f| field("field", f))
            .collect::<Result<_, _>>()?,
    }))
}

/// The values of an annotated enum with their SDK strings (`MACHINE_STATE_CLEANUP_FAILED` is
/// "cleanup-failed"), in declaration order and without `UNSPECIFIED`.
pub(crate) fn enum_values(
    e: &EnumDescriptor,
) -> Result<Vec<(EnumValueDescriptor, String)>, String> {
    let prefix = format!("{}_", upper_snake(e.name()));
    let mut values = Vec::new();
    for v in e.values() {
        let Some(member) = v.name().strip_prefix(&prefix) else {
            return Err(format!(
                "{}: value does not start with `{prefix}`",
                v.full_name()
            ));
        };
        if member != "UNSPECIFIED" {
            let string = member.to_lowercase().replace('_', "-");
            values.push((v, string));
        }
    }
    Ok(values)
}

/// The enums of `file` whose values carry `(nestlet.error_kind)`, each with its rows: the reason
/// string the host reports and the SDK error kind.
#[allow(clippy::type_complexity)]
pub(crate) fn error_kinds(
    pool: &DescriptorPool,
    file: &FileDescriptor,
) -> Result<Vec<(EnumDescriptor, Vec<(String, String)>)>, String> {
    let error_kind = pool
        .get_extension_by_name("nestlet.error_kind")
        .ok_or("extension nestlet.error_kind not found; is nestlet/options.proto imported?")?;
    let mut tables = Vec::new();
    for e in pool
        .all_enums()
        .filter(|e| e.parent_file().name() == file.name())
    {
        let prefix = format!("{}_", upper_snake(e.name()));
        let mut rows = Vec::new();
        for v in e.values() {
            let options = v.options();
            if !options.has_extension(&error_kind) {
                continue;
            }
            let kind = options.get_extension(&error_kind);
            let kind = kind.as_str().unwrap_or_default();
            let reason = v.name().strip_prefix(&prefix).ok_or_else(|| {
                format!("{}: value does not start with `{prefix}`", v.full_name())
            })?;
            if kind.is_empty() || !kind.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') {
                return Err(format!(
                    "{}: error_kind `{kind}` is not a kind",
                    v.full_name()
                ));
            }
            rows.push((reason.to_ascii_lowercase(), kind.to_owned()));
        }
        if !rows.is_empty() {
            tables.push((e, rows));
        }
    }
    Ok(tables)
}

/// A JavaScript regular expression literal that matches the whole string against `pattern`.
pub(crate) fn js_regex(pattern: &str) -> String {
    format!("/^(?:{})$/", pattern.replace('/', "\\/"))
}
