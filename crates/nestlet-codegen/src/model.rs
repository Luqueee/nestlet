//! Resolves the `nestlet.*` options of a descriptor pool into the plain data the templates render.

use prost_reflect::{
    DescriptorPool, DynamicMessage, ExtensionDescriptor, FieldDescriptor, FileDescriptor, Kind,
    MessageDescriptor,
};
use serde::Serialize;

#[derive(Serialize)]
pub struct File {
    pub source: String,
    pub messages: Vec<Message>,
    pub handles: Vec<Handle>,
    pub builders: Vec<Builder>,
    pub operations: Vec<Operation>,
}

#[derive(Serialize)]
pub struct Message {
    pub name: String,
    pub fields: Vec<Field>,
}

#[derive(Serialize)]
pub struct Field {
    pub name: String,
    pub ts_type: String,
    pub repeated: bool,
    pub setter: String,
    pub unit: String,
    pub default_value: String,
    pub requires: String,
    pub validate: Option<Validate>,
    pub internal: bool,
}

#[derive(Serialize)]
pub struct Validate {
    pub min: Option<u64>,
    pub max: Option<u64>,
    pub pattern: String,
    pub required: bool,
    /// Expression the bounds apply to: the value itself or its length.
    pub measure: String,
    /// What `measure` is, for error messages.
    pub what: String,
    /// Literal suffix of a bound: `n` when values are `bigint`.
    pub suffix: String,
}

#[derive(Serialize)]
pub struct Handle {
    pub name: String,
    pub kind: String,
    pub id_field: String,
    pub id_type: String,
    pub name_field: String,
    pub name_type: String,
}

#[derive(Serialize)]
pub struct Builder {
    pub name: String,
    pub entry: String,
    /// The message's fields the SDK user may set.
    pub fields: Vec<Field>,
}

#[derive(Serialize)]
pub struct Operation {
    pub key: String,
    pub rpc: String,
    pub input: String,
    pub output: String,
    pub idempotent: bool,
    pub requires: String,
    pub reasons: Vec<String>,
}

/// The extensions of `nestlet/options.proto`, looked up once per pool.
pub(crate) struct Extensions {
    pub(crate) handle: ExtensionDescriptor,
    pub(crate) builder: ExtensionDescriptor,
    pub(crate) method: ExtensionDescriptor,
    pub(crate) field: ExtensionDescriptor,
    pub(crate) model: ExtensionDescriptor,
    pub(crate) enum_model: ExtensionDescriptor,
    pub(crate) plan: ExtensionDescriptor,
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
            builder: get("nestlet.builder")?,
            method: get("nestlet.method")?,
            field: get("nestlet.field")?,
            model: get("nestlet.model")?,
            enum_model: get("nestlet.enum_model")?,
            plan: get("nestlet.plan")?,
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

pub(crate) fn number(m: &DynamicMessage, name: &str) -> Option<u64> {
    if m.has_field_by_name(name) {
        m.get_field_by_name(name)
            .and_then(|v| v.as_u64().or_else(|| v.as_u32().map(u64::from)))
    } else {
        None
    }
}

/// TypeScript name of a message: its name below the package, nested names joined by `_`.
pub(crate) fn ts_name(m: &MessageDescriptor) -> String {
    let package = m.parent_file().package_name().to_owned();
    m.full_name()
        .strip_prefix(&format!("{package}."))
        .unwrap_or(m.full_name())
        .replace('.', "_")
}

fn scalar_type(kind: &Kind) -> String {
    match kind {
        Kind::Double
        | Kind::Float
        | Kind::Int32
        | Kind::Sint32
        | Kind::Sfixed32
        | Kind::Uint32
        | Kind::Fixed32
        | Kind::Enum(_) => "number".into(),
        Kind::Int64 | Kind::Sint64 | Kind::Sfixed64 | Kind::Uint64 | Kind::Fixed64 => {
            "bigint".into()
        }
        Kind::Bool => "boolean".into(),
        Kind::String => "string".into(),
        Kind::Bytes => "Uint8Array".into(),
        Kind::Message(m) => ts_name(m),
    }
}

fn field_type(f: &FieldDescriptor) -> String {
    if f.is_map() {
        let Kind::Message(entry) = f.kind() else {
            unreachable!("map fields are messages")
        };
        return format!(
            "Record<string, {}>",
            scalar_type(&entry.map_entry_value_field().kind())
        );
    }
    scalar_type(&f.kind())
}

fn validate(opts: &DynamicMessage, f: &FieldDescriptor, ts_type: &str) -> Option<Validate> {
    let v = option_message(opts, "validate")?;
    let sized = matches!(f.kind(), Kind::String | Kind::Bytes) || f.is_list();
    let (measure, what) = if sized {
        ("value.length", " length")
    } else {
        ("value", "")
    };
    let suffix = if !sized && ts_type == "bigint" {
        "n"
    } else {
        ""
    };
    Some(Validate {
        min: number(&v, "min"),
        max: number(&v, "max"),
        pattern: text(&v, "pattern"),
        required: flag(&v, "required"),
        measure: measure.into(),
        what: what.into(),
        suffix: suffix.into(),
    })
}

pub(crate) fn option_message(m: &DynamicMessage, name: &str) -> Option<DynamicMessage> {
    if !m.has_field_by_name(name) {
        return None;
    }
    m.get_field_by_name(name)?.as_message().cloned()
}

fn field(ext: &Extensions, f: &FieldDescriptor) -> Field {
    let opts = option(&f.options(), &ext.field)
        .unwrap_or_else(|| DynamicMessage::new(field_options_type(ext)));
    let ts_type = field_type(f);
    let setter = text(&opts, "setter");
    Field {
        name: f.json_name().to_owned(),
        repeated: f.is_list(),
        setter: if setter.is_empty() {
            f.json_name().to_owned()
        } else {
            setter
        },
        unit: text(&opts, "unit"),
        default_value: text(&opts, "default_value"),
        requires: text(&opts, "requires"),
        validate: validate(&opts, f, &ts_type),
        internal: !text(&opts, "internal").is_empty(),
        ts_type,
    }
}

fn handle(m: &MessageDescriptor, o: &DynamicMessage) -> Result<Handle, String> {
    let find = |role: &str, name: String| -> Result<(String, String), String> {
        let f = m
            .get_field_by_name(&name)
            .ok_or_else(|| format!("{}: {role} `{name}` is not a field", m.full_name()))?;
        Ok((f.json_name().to_owned(), field_type(&f)))
    };
    let (id_field, id_type) = find("id_field", text(o, "id_field"))?;
    let name_field = text(o, "name_field");
    let (name_field, name_type) = if name_field.is_empty() {
        Default::default()
    } else {
        find("name_field", name_field)?
    };
    Ok(Handle {
        name: ts_name(m),
        kind: text(o, "kind"),
        id_field,
        id_type,
        name_field,
        name_type,
    })
}

fn operations(ext: &Extensions, file: &FileDescriptor) -> Vec<Operation> {
    let mut ops = Vec::new();
    for service in file.services() {
        for method in service.methods() {
            let Some(o) = option(&method.options(), &ext.method) else {
                continue;
            };
            let reasons = o
                .get_field_by_name("reasons")
                .and_then(|v| {
                    v.as_list().map(|l| {
                        l.iter()
                            .filter_map(|r| r.as_str().map(str::to_owned))
                            .collect()
                    })
                })
                .unwrap_or_default();
            ops.push(Operation {
                key: format!("{}.{}", service.name(), text(&o, "operation")),
                rpc: format!("/{}/{}", service.full_name(), method.name()),
                input: ts_name(&method.input()),
                output: ts_name(&method.output()),
                idempotent: flag(&o, "idempotent"),
                requires: text(&o, "requires"),
                reasons,
            });
        }
    }
    ops
}

/// Resolves everything the templates need to render `file`.
pub fn file(pool: &DescriptorPool, file: &FileDescriptor) -> Result<File, String> {
    let ext = Extensions::new(pool)?;
    let (mut messages, mut handles, mut builders) = (Vec::new(), Vec::new(), Vec::new());
    for m in pool
        .all_messages()
        .filter(|m| m.parent_file().name() == file.name() && !m.is_map_entry())
    {
        let fields: Vec<Field> = m.fields().map(|f| field(&ext, &f)).collect();
        let options = m.options();
        if let Some(o) = option(&options, &ext.handle) {
            handles.push(handle(&m, &o)?);
        }
        if let Some(o) = option(&options, &ext.builder) {
            let fields = m
                .fields()
                .map(|f| field(&ext, &f))
                .filter(|f| !f.internal)
                .collect();
            builders.push(Builder {
                name: ts_name(&m),
                entry: text(&o, "name"),
                fields,
            });
        }
        messages.push(Message {
            name: ts_name(&m),
            fields,
        });
    }
    Ok(File {
        source: file.name().to_owned(),
        messages,
        handles,
        builders,
        operations: operations(&ext, file),
    })
}

pub(crate) fn field_options_type(ext: &Extensions) -> MessageDescriptor {
    match ext.field.kind() {
        Kind::Message(m) => m,
        _ => unreachable!("nestlet.field is a message extension"),
    }
}

/// A JavaScript regular expression literal that matches the whole string against `pattern`.
pub(crate) fn js_regex(pattern: &str) -> String {
    format!("/^(?:{})$/", pattern.replace('/', "\\/"))
}
