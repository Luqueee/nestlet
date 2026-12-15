//! Resolves reply messages annotated with `(nestlet.model)` into read-only SDK values and the
//! functions that build them from the wire messages.

use std::collections::{BTreeSet, HashMap};

use prost_reflect::{
    DescriptorPool, DynamicMessage, EnumDescriptor, FieldDescriptor, FileDescriptor, Kind,
    MessageDescriptor,
};
use serde::Serialize;

use crate::model::{
    Extensions, field_options_type, flag, option, option_message, text, ts_name as wire_name,
};

#[derive(Serialize)]
pub struct Models {
    pub source: String,
    pub models: Vec<Model>,
    pub enums: Vec<EnumModel>,
    /// Import of the wire messages the mappers read, aliased `Wire<Name>`.
    pub wire_import: String,
    /// Import of the models from the file that declares them.
    pub model_import: String,
    pub parses_json: bool,
}

#[derive(Serialize)]
pub struct Model {
    pub name: String,
    pub wire: String,
    pub doc: String,
    /// Condition that makes the reply malformed; empty when the reply is not checked.
    pub check: String,
    pub invalid: String,
    pub kind: String,
    pub fields: Vec<Field>,
}

#[derive(Serialize)]
pub struct EnumModel {
    pub name: String,
    pub wire: String,
    pub doc: String,
    /// Wire member (as the language's bindings name it) and SDK string, in declaration order.
    pub values: Vec<(String, String)>,
}

#[derive(Serialize)]
pub struct Field {
    pub name: String,
    pub doc: String,
    pub ts_type: String,
    pub optional: bool,
    /// Entry of the object literal the mapper returns.
    pub init: String,
}

/// Leading comments of a proto file by descriptor path.
struct Docs(HashMap<Vec<i32>, String>);

impl Docs {
    fn new(file: &FileDescriptor) -> Self {
        let locations = file
            .file_descriptor_proto()
            .source_code_info
            .iter()
            .flat_map(|info| &info.location);
        Self(
            locations
                .filter_map(|l| Some((l.path.clone(), l.leading_comments.clone()?)))
                .collect(),
        )
    }

    /// The comment as a JSDoc block indented by `indent`; empty when there is none.
    fn jsdoc(&self, path: &[i32], indent: &str) -> String {
        let Some(comment) = self.0.get(path) else {
            return String::new();
        };
        let lines: Vec<String> = comment
            .trim_end()
            .lines()
            .map(|l| l.strip_prefix(' ').unwrap_or(l).replace("*/", "*\\/"))
            .collect();
        if let [line] = lines.as_slice() {
            return format!("{indent}/** {line} */");
        }
        let body: Vec<String> = lines
            .iter()
            .map(|l| format!("{indent} * {l}").trim_end().to_owned())
            .collect();
        format!("{indent}/**\n{}\n{indent} */", body.join("\n"))
    }
}

struct Context<'a> {
    ext: &'a Extensions,
    file: &'a FileDescriptor,
    docs: Docs,
}

impl Context<'_> {
    fn model_options(&self, m: &MessageDescriptor) -> Option<DynamicMessage> {
        option(&m.options(), &self.ext.model)
    }

    fn model_name(&self, m: &MessageDescriptor) -> Option<String> {
        let o = self.model_options(m)?;
        let name = text(&o, "name");
        Some(if name.is_empty() { wire_name(m) } else { name })
    }

    /// The SDK name of a message a model refers to; it must be a model of the same file.
    fn nested(&self, owner: &FieldDescriptor, m: &MessageDescriptor) -> Result<String, String> {
        if m.parent_file().name() != self.file.name() {
            return Err(format!(
                "{}: {} is declared in another file",
                owner.full_name(),
                m.full_name()
            ));
        }
        self.model_name(m).ok_or_else(|| {
            format!(
                "{}: {} has no (nestlet.model) annotation",
                owner.full_name(),
                m.full_name()
            )
        })
    }
}

fn scalar(kind: &Kind) -> Option<&'static str> {
    Some(match kind {
        Kind::Double
        | Kind::Float
        | Kind::Int32
        | Kind::Sint32
        | Kind::Sfixed32
        | Kind::Uint32
        | Kind::Fixed32 => "number",
        Kind::Int64 | Kind::Sint64 | Kind::Sfixed64 | Kind::Uint64 | Kind::Fixed64 => "bigint",
        Kind::Bool => "boolean",
        Kind::String => "string",
        Kind::Bytes => "Uint8Array",
        Kind::Enum(_) | Kind::Message(_) => return None,
    })
}

struct Mapped {
    ts_type: String,
    /// Expression that reads the value from the wire message.
    expr: String,
    /// Key present with `undefined` instead of omitted when the value is empty.
    keep_key: bool,
    /// Condition that makes the reply malformed.
    checks: Vec<String>,
}

/// `what` names the field in the error of a malformed JSON document; `checked` tells that the
/// reply is verified, which is what lets a required flag be typed as always true.
fn map_field(
    cx: &Context,
    f: &FieldDescriptor,
    opts: &DynamicMessage,
    what: &str,
    checked: bool,
) -> Result<Mapped, String> {
    let access = format!("value.{}", f.json_name());
    let repr = text(opts, "repr");
    let fail = |what: &str| format!("{}: {what}", f.full_name());
    let validate = option_message(opts, "validate");
    let mut checks = Vec::new();
    if let Some(v) = &validate {
        if flag(v, "required") {
            checks.push(if matches!(f.kind(), Kind::Bytes) {
                format!("!{access}.length")
            } else {
                format!("!{access}")
            });
        }
        let pattern = text(v, "pattern");
        if !pattern.is_empty() {
            checks.push(format!("!/^(?:{pattern})$/.test({access})"));
        }
    }
    let plain = |ts_type: String, expr: String| Mapped {
        ts_type,
        expr,
        keep_key: false,
        checks: Vec::new(),
    };
    let mut mapped = match (repr.as_str(), f.kind()) {
        ("map", Kind::Message(entry)) if f.is_list() => {
            let mut entry_fields = entry.fields();
            let (Some(key), Some(value)) = (entry_fields.next(), entry_fields.next()) else {
                return Err(fail("a map needs a key field and a value field"));
            };
            let ts = scalar(&value.kind()).ok_or_else(|| fail("a map value must be a scalar"))?;
            plain(
                format!("Readonly<Record<string, {ts}>>"),
                format!(
                    "Object.freeze(Object.fromEntries({access}.map((e) => [e.{}, e.{}])))",
                    key.json_name(),
                    value.json_name()
                ),
            )
        }
        ("timestamp", Kind::Int64) if !f.is_list() => Mapped {
            ts_type: "Date".into(),
            expr: format!("new Date(Number({access}))"),
            keep_key: flag(opts, "omit_empty"),
            checks: Vec::new(),
        },
        ("number", Kind::Int64 | Kind::Uint64) if !f.is_list() => {
            plain("number".into(), format!("Number({access})"))
        }
        ("json", Kind::String) if !f.is_list() => {
            plain("unknown".into(), format!("parseJson({access}, {what:?})"))
        }
        ("", Kind::Message(entry)) if f.is_map() => {
            let value = entry.map_entry_value_field().kind();
            let ts = scalar(&value).ok_or_else(|| fail("a map value must be a scalar"))?;
            plain(
                format!("Readonly<Record<string, {ts}>>"),
                format!("Object.freeze({{ ...{access} }})"),
            )
        }
        ("", Kind::Message(m)) => {
            let name = cx.nested(f, &m)?;
            if f.is_list() {
                plain(
                    format!("readonly {name}[]"),
                    format!("Object.freeze({access}.map(to{name}))"),
                )
            } else {
                checks.push(format!("!{access}"));
                plain(name.clone(), format!("to{name}({access})"))
            }
        }
        ("", kind) => {
            let ts = scalar(&kind).ok_or_else(|| fail("enum fields cannot be models yet"))?;
            if f.is_list() {
                plain(
                    format!("readonly {ts}[]"),
                    format!("Object.freeze([...{access}])"),
                )
            } else if checked && matches!(kind, Kind::Bool) && !checks.is_empty() {
                // A required flag can only be true.
                plain("true".into(), "true".into())
            } else {
                plain(ts.into(), access.clone())
            }
        }
        (other, _) => {
            return Err(fail(&format!(
                "repr `{other}` does not apply to this field"
            )));
        }
    };
    mapped.checks = checks;
    Ok(mapped)
}

fn model_field(
    cx: &Context,
    f: &FieldDescriptor,
    opts: &DynamicMessage,
    reply: &str,
    checked: bool,
    parses_json: &mut bool,
) -> Result<(Field, Vec<String>), String> {
    let public = text(opts, "public_name");
    let name = if public.is_empty() {
        f.json_name().to_owned()
    } else {
        public
    };
    let mut mapped = map_field(
        cx,
        f,
        opts,
        &format!("Invalid Nestlet {reply} {name}"),
        checked,
    )?;
    if mapped.expr.starts_with("parseJson(") {
        *parses_json = true;
    }
    let access = format!("value.{}", f.json_name());
    let omit = flag(opts, "omit_empty");
    let (optional, init) = if omit && mapped.keep_key {
        mapped.ts_type.push_str(" | undefined");
        (
            false,
            format!("{name}: {access} ? {} : undefined", mapped.expr),
        )
    } else if omit {
        (
            true,
            format!("...({access} ? {{ {name}: {} }} : {{}})", mapped.expr),
        )
    } else {
        (false, format!("{name}: {}", mapped.expr))
    };
    let field = Field {
        doc: cx.docs.jsdoc(f.path(), "  "),
        name,
        ts_type: mapped.ts_type,
        optional,
        init,
    };
    Ok((field, mapped.checks))
}

fn model(cx: &Context, m: &MessageDescriptor, parses_json: &mut bool) -> Result<Model, String> {
    let o = cx.model_options(m).ok_or("not a model")?;
    let invalid = text(&o, "invalid");
    let kind = match text(&o, "kind") {
        kind if !kind.is_empty() => kind,
        _ => option(&m.options(), &cx.ext.handle)
            .map(|h| text(&h, "kind"))
            .unwrap_or_default(),
    };
    let name = cx.model_name(m).unwrap_or_default();
    let reply = if invalid.is_empty() { &name } else { &invalid };
    let mut fields = Vec::new();
    let mut checks = Vec::new();
    let mut nested = false;
    for f in m.fields() {
        let opts = option(&f.options(), &cx.ext.field)
            .unwrap_or_else(|| DynamicMessage::new(field_options_type(cx.ext)));
        if !text(&opts, "internal").is_empty() {
            continue;
        }
        nested |= matches!(f.kind(), Kind::Message(_)) && !f.is_list() && !f.is_map();
        let (field, field_checks) =
            model_field(cx, &f, &opts, reply, !invalid.is_empty(), parses_json)?;
        fields.push(field);
        checks.extend(field_checks);
    }
    if invalid.is_empty() {
        // Without `invalid` the reply is not checked; a nested message could not be missing.
        if nested {
            return Err(format!(
                "{}: has nested messages; set `invalid` on its (nestlet.model)",
                m.full_name()
            ));
        }
        checks.clear();
    }
    Ok(Model {
        name,
        wire: wire_name(m),
        doc: cx.docs.jsdoc(m.path(), ""),
        check: checks.join(" || "),
        invalid,
        kind,
        fields,
    })
}

/// Upper snake case of a CamelCase name: `MachineState` is `MACHINE_STATE`.
fn upper_snake(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push('_');
        }
        out.push(c.to_ascii_uppercase());
    }
    out
}

fn enum_model(cx: &Context, e: &EnumDescriptor) -> Result<Option<EnumModel>, String> {
    let Some(o) = option(&e.options(), &cx.ext.enum_model) else {
        return Ok(None);
    };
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
            values.push((member.to_owned(), member.to_lowercase().replace('_', "-")));
        }
    }
    let name = text(&o, "name");
    Ok(Some(EnumModel {
        name: if name.is_empty() {
            e.name().to_owned()
        } else {
            name
        },
        wire: e
            .full_name()
            .strip_prefix(&format!("{}.", e.parent_file().package_name()))
            .unwrap_or(e.full_name())
            .replace('.', "_"),
        doc: cx.docs.jsdoc(e.path(), ""),
        values,
    }))
}

/// Everything the model templates need for `file`; `None` when it declares no model.
pub fn models(
    pool: &DescriptorPool,
    file: &FileDescriptor,
    wire_module: &str,
    model_module: &str,
) -> Result<Option<Models>, String> {
    let ext = Extensions::new(pool)?;
    let cx = Context {
        ext: &ext,
        file,
        docs: Docs::new(file),
    };
    let mut parses_json = false;
    let mut models = Vec::new();
    for m in file.messages().filter(|m| cx.model_options(m).is_some()) {
        models.push(model(&cx, &m, &mut parses_json)?);
    }
    let mut enums = Vec::new();
    for e in pool
        .all_enums()
        .filter(|e| e.parent_file().name() == file.name())
    {
        enums.extend(enum_model(&cx, &e)?);
    }
    if models.is_empty() && enums.is_empty() {
        return Ok(None);
    }
    let names: BTreeSet<&String> = models
        .iter()
        .map(|m| &m.name)
        .chain(enums.iter().map(|e| &e.name))
        .collect();
    if names.len() != models.len() + enums.len() {
        return Err(format!("{}: two models share a name", file.name()));
    }
    let wire_types: BTreeSet<&String> = models.iter().map(|m| &m.wire).collect();
    let wire_names: Vec<String> = wire_types
        .iter()
        .map(|w| format!("type {w} as Wire{w}"))
        .chain(
            enums
                .iter()
                .map(|e| format!("{} as Wire{}", e.wire, e.wire)),
        )
        .collect();
    let model_names: Vec<&str> = names.iter().map(|n| n.as_str()).collect();
    Ok(Some(Models {
        source: file.name().to_owned(),
        wire_import: format!(
            "import {{ {} }} from {wire_module:?};",
            wire_names.join(", ")
        ),
        model_import: format!(
            "import type {{ {} }} from {model_module:?};",
            model_names.join(", ")
        ),
        models,
        enums,
        parses_json,
    }))
}
