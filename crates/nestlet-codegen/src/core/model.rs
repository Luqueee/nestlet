//! Resolves the `nestlet.*` options of a descriptor pool into the plain data the templates render.

use prost_reflect::{DescriptorPool, DynamicMessage, ExtensionDescriptor, Kind, MessageDescriptor};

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
