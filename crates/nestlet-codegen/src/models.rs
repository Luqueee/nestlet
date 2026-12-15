//! Resolves reply messages annotated with `(nestlet.model)` into read-only SDK values and the
//! functions that build them from the wire messages.

use std::collections::{BTreeSet, HashMap};

use prost_reflect::{
    DescriptorPool, DynamicMessage, EnumDescriptor, FieldDescriptor, FileDescriptor, Kind,
    MessageDescriptor, OneofDescriptor,
};
use serde::Serialize;

use crate::model::{
    Extensions, field_options_type, flag, js_regex, option, option_message, text,
    ts_name as wire_name,
};

#[derive(Serialize)]
pub struct Models {
    pub source: String,
    pub models: Vec<Model>,
    pub enums: Vec<EnumModel>,
    /// A client method takes sizes: the file declares `ByteSize`.
    pub byte_size: bool,
    /// Options types of client methods.
    pub option_types: Vec<crate::ops::OptionType>,
    /// Import of the wire messages the mappers read, aliased `Wire<Name>`.
    pub wire_import: String,
    /// Import of the models from the file that declares them.
    pub model_import: String,
    /// Imports of the models of other files, for the interfaces and for the mappers.
    pub type_imports: String,
    /// The file that declares the interfaces of the builders the file's service offers.
    pub builder_file: Option<String>,
    pub mapper_imports: String,
    pub parses_json: bool,
}

#[derive(Serialize)]
pub struct Model {
    pub name: String,
    pub wire: String,
    pub doc: String,
    /// Condition that makes the reply malformed; empty when the reply is not checked.
    /// Statements that run before the check, binding values the check and the fields share.
    pub locals: Vec<String>,
    pub check: String,
    pub invalid: String,
    /// The reply must carry the identity the caller passes as the optional second argument.
    pub expect: String,
    pub kind: String,
    /// The model whose members this one repeats, from a nested message field it flattens.
    pub extends: String,
    /// Entry of the mapper's object literal that carries the flattened model.
    pub spread: String,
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
pub(crate) struct Docs(HashMap<Vec<i32>, String>);

impl Docs {
    pub(crate) fn new(file: &FileDescriptor) -> Self {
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
    pub(crate) fn jsdoc(&self, path: &[i32], indent: &str) -> String {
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

pub(crate) struct Context<'a> {
    pub(crate) ext: &'a Extensions,
    pub(crate) file: &'a FileDescriptor,
    pub(crate) docs: Docs,
    /// Models of other files this file refers to, by the stem of the file that declares them.
    foreign: std::cell::RefCell<std::collections::BTreeMap<String, BTreeSet<String>>>,
}

/// The name of a file without directory and extension: where its generated output is named.
pub(crate) fn stem(file: &FileDescriptor) -> String {
    let name = file.name();
    let name = name.strip_suffix(".proto").unwrap_or(name);
    name.rsplit('/').next().unwrap_or(name).to_owned()
}

/// The stem of the file that declares each model and enum model of the pool.
pub(crate) fn homes(
    pool: &DescriptorPool,
    ext: &Extensions,
) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    for m in pool.all_messages() {
        if let Some(o) = option(&m.options(), &ext.model) {
            let name = text(&o, "name");
            out.insert(
                if name.is_empty() { wire_name(&m) } else { name },
                stem(&m.parent_file()),
            );
        }
    }
    for e in pool.all_enums() {
        if let Some(o) = option(&e.options(), &ext.enum_model) {
            let name = text(&o, "name");
            out.insert(
                if name.is_empty() {
                    e.name().to_owned()
                } else {
                    name
                },
                stem(&e.parent_file()),
            );
        }
    }
    out
}

impl<'a> Context<'a> {
    pub(crate) fn new(ext: &'a Extensions, file: &'a FileDescriptor) -> Self {
        Self {
            ext,
            file,
            docs: Docs::new(file),
            foreign: Default::default(),
        }
    }

    fn refer(&self, other: &FileDescriptor, name: &str) {
        if other.name() != self.file.name() {
            self.foreign
                .borrow_mut()
                .entry(stem(other))
                .or_default()
                .insert(name.to_owned());
        }
    }
}

impl Context<'_> {
    fn model_options(&self, m: &MessageDescriptor) -> Option<DynamicMessage> {
        option(&m.options(), &self.ext.model)
    }

    pub(crate) fn model_name(&self, m: &MessageDescriptor) -> Option<String> {
        let o = self.model_options(m)?;
        let name = text(&o, "name");
        Some(if name.is_empty() { wire_name(m) } else { name })
    }

    fn enum_name(&self, e: &EnumDescriptor) -> Option<String> {
        let o = option(&e.options(), &self.ext.enum_model)?;
        let name = text(&o, "name");
        let name = if name.is_empty() {
            e.name().to_owned()
        } else {
            name
        };
        self.refer(&e.parent_file(), &name);
        Some(name)
    }

    /// The SDK name of a message a model refers to; it must be a model.
    fn nested(&self, owner: &FieldDescriptor, m: &MessageDescriptor) -> Result<String, String> {
        let name = self.model_name(m).ok_or_else(|| {
            format!(
                "{}: {} has no (nestlet.model) annotation",
                owner.full_name(),
                m.full_name()
            )
        })?;
        self.refer(&m.parent_file(), &name);
        Ok(name)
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
    /// Statement that binds the value the expression names.
    local: Option<String>,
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
            checks.push(format!("!{}.test({access})", js_regex(&pattern)));
        }
    }
    let plain = |ts_type: String, expr: String| Mapped {
        ts_type,
        expr,
        keep_key: false,
        checks: Vec::new(),
        local: None,
    };
    let values: Vec<String> = validate
        .as_ref()
        .and_then(|v| v.get_field_by_name("values"))
        .and_then(|v| {
            v.as_list().map(|l| {
                l.iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect()
            })
        })
        .unwrap_or_default();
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
            local: None,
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
                if !flag(opts, "omit_empty") {
                    checks.push(format!("!{access}"));
                }
                plain(name.clone(), format!("to{name}({access})"))
            }
        }
        ("", Kind::Enum(e)) if !f.is_list() => {
            let name = cx.enum_name(&e).ok_or_else(|| {
                fail(&format!(
                    "{} has no (nestlet.enum_model) annotation",
                    e.full_name()
                ))
            })?;
            let var = format!("{}Value", f.json_name());
            checks.push(format!("!{var}"));
            Mapped {
                ts_type: name.clone(),
                local: Some(format!("const {var} = to{name}({access});")),
                ..plain(String::new(), var)
            }
        }
        ("", Kind::String) if !f.is_list() && !values.is_empty() => {
            let var = format!("{}Value", f.json_name());
            let list: Vec<String> = values.iter().map(|v| format!("{v:?}")).collect();
            checks.push(format!("!{var}"));
            Mapped {
                ts_type: list.join(" | "),
                local: Some(format!(
                    "const {var} = ([{}] as const).find((c) => c === {access});",
                    list.join(", ")
                )),
                ..plain(String::new(), var)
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
    locals: &mut Vec<String>,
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
    locals.extend(mapped.local.take());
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

/// The gate of a model: `(state variable, public state value, requires access, otherwise)`.
struct Gate {
    state_field: String,
    state: String,
    requires: String,
    otherwise: String,
    fields: Vec<String>,
}

fn gate(m: &MessageDescriptor, o: &DynamicMessage) -> Result<Option<Gate>, String> {
    let Some(g) = option_message(o, "gate") else {
        return Ok(None);
    };
    let name = |role: &str, field: String| {
        m.get_field_by_name(&field)
            .map(|f| f.json_name().to_owned())
            .ok_or_else(|| format!("{}: gate {role} `{field}` is not a field", m.full_name()))
    };
    let fields = g
        .get_field_by_name("fields")
        .and_then(|v| {
            v.as_list().map(|l| {
                l.iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect::<Vec<_>>()
            })
        })
        .unwrap_or_default();
    Ok(Some(Gate {
        state_field: name("state_field", text(&g, "state_field"))?,
        state: text(&g, "state"),
        requires: name("requires", text(&g, "requires"))?,
        otherwise: text(&g, "otherwise"),
        fields: fields
            .into_iter()
            .map(|f| name("field", f))
            .collect::<Result<_, _>>()?,
    }))
}

/// The members of a oneof as optional fields, and the check that one of them is set.
fn oneof_fields(
    cx: &Context,
    m: &MessageDescriptor,
    checks: &mut Vec<String>,
) -> Result<Vec<Field>, String> {
    let mut out = Vec::new();
    for oneof in m.oneofs().filter(|o| !synthetic(o)) {
        let access = format!("value.{}", to_camel(oneof.name()));
        checks.push(format!("{access}.case === undefined"));
        for f in oneof.fields() {
            let opts = option(&f.options(), &cx.ext.field)
                .unwrap_or_else(|| DynamicMessage::new(field_options_type(cx.ext)));
            let name = text(&opts, "public_name");
            let ts = scalar(&f.kind())
                .ok_or_else(|| format!("{}: oneof members must be scalars", f.full_name()))?;
            if name.is_empty() {
                return Err(format!(
                    "{}: oneof members need a public_name",
                    f.full_name()
                ));
            }
            out.push(Field {
                doc: cx.docs.jsdoc(f.path(), "  "),
                init: format!(
                    "...({access}.case === {:?} ? {{ {name}: {access}.value }} : {{}})",
                    f.json_name()
                ),
                name,
                ts_type: ts.into(),
                optional: true,
            });
        }
    }
    Ok(out)
}

/// The oneof protoc adds for a proto3 `optional` field.
fn synthetic(o: &OneofDescriptor) -> bool {
    o.fields()
        .next()
        .is_some_and(|f| f.field_descriptor_proto().proto3_optional())
}

fn to_camel(snake: &str) -> String {
    let mut out = String::new();
    let mut up = false;
    for c in snake.chars() {
        if c == '_' {
            up = true;
        } else if up {
            out.push(c.to_ascii_uppercase());
            up = false;
        } else {
            out.push(c);
        }
    }
    out
}

fn model(cx: &Context, m: &MessageDescriptor, parses_json: &mut bool) -> Result<Model, String> {
    let o = cx.model_options(m).ok_or("not a model")?;
    let invalid = text(&o, "invalid");
    let kind = text(&o, "kind");
    let gate = gate(m, &o)?;
    let expect = match text(&o, "expect") {
        e if e.is_empty() => String::new(),
        e => m
            .get_field_by_name(&e)
            .ok_or_else(|| format!("{}: expect `{e}` is not a field", m.full_name()))?
            .json_name()
            .to_owned(),
    };
    let name = cx.model_name(m).unwrap_or_default();
    let reply = if invalid.is_empty() { &name } else { &invalid };
    let mut fields = Vec::new();
    let mut checks = Vec::new();
    let mut locals = Vec::new();
    let mut nested = false;
    for f in m.fields() {
        let opts = option(&f.options(), &cx.ext.field)
            .unwrap_or_else(|| DynamicMessage::new(field_options_type(cx.ext)));
        if !text(&opts, "internal").is_empty()
            || f.containing_oneof().is_some_and(|o| !synthetic(&o))
        {
            continue;
        }
        nested |= matches!(f.kind(), Kind::Message(_))
            && !f.is_list()
            && !f.is_map()
            && !flag(&opts, "omit_empty");
        let (mut field, field_checks) = model_field(
            cx,
            &f,
            &opts,
            reply,
            !invalid.is_empty(),
            parses_json,
            &mut locals,
        )?;
        if let Some(g) = &gate {
            gated(&mut field, &f, g)?;
        }
        fields.push(field);
        checks.extend(field_checks);
    }
    fields.extend(oneof_fields(cx, m, &mut checks)?);
    let mut extends = String::new();
    let mut spread = String::new();
    let flatten = text(&o, "flatten");
    if !flatten.is_empty() {
        let at = fields
            .iter()
            .position(|f| f.name == flatten)
            .ok_or_else(|| {
                format!(
                    "{}: flatten `{flatten}` is not a model field",
                    m.full_name()
                )
            })?;
        let merged = fields.remove(at);
        extends = merged.ts_type;
        let init = merged.init.replacen(&format!("{flatten}: "), "...", 1);
        spread = init;
    }
    if let Some(g) = &gate {
        locals.push(format!(
            "const confirmed = {}Value === {:?} && !!value.{};",
            g.state_field, g.state, g.requires
        ));
    }
    if !expect.is_empty() {
        checks.insert(
            0,
            format!("(expected !== undefined && value.{expect} !== expected)"),
        );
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
        locals,
        check: checks.join(" || "),
        invalid,
        expect,
        kind,
        extends,
        spread,
        fields,
    })
}

/// Rewrites the initializer of a field a gate governs (or of the gate's state field).
fn gated(field: &mut Field, f: &FieldDescriptor, g: &Gate) -> Result<(), String> {
    let json = f.json_name();
    if json == g.state_field {
        let var = format!("{json}Value");
        field.init = format!(
            "{}: {var} === {:?} && !confirmed ? {:?} : {var}",
            field.name, g.state, g.otherwise
        );
    } else if g.fields.iter().any(|x| x == json) {
        let access = format!("value.{json}");
        if f.is_list() {
            let expr = field
                .init
                .split_once(": ")
                .map(|(_, e)| e.to_owned())
                .unwrap_or_default();
            field.init = format!("{}: confirmed ? {expr} : Object.freeze([])", field.name);
        } else if let Some(inner) = field
            .init
            .strip_prefix("...(")
            .and_then(|i| i.strip_suffix(" : {})"))
            .and_then(|i| i.strip_prefix(&format!("{access} ? ")))
        {
            field.init = format!("...(confirmed && {access} ? {inner} : {{}})");
        } else {
            return Err(format!(
                "{}: a gated field must be omit_empty or repeated",
                f.full_name()
            ));
        }
    }
    Ok(())
}

/// Upper snake case of a CamelCase name: `MachineState` is `MACHINE_STATE`.
pub(crate) fn upper_snake(name: &str) -> String {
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
    let cx = Context::new(&ext, file);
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
    let option_types = crate::ops::option_types(pool, file)?;
    let (extra_types, extra_models) = crate::ops::builder_types(pool, file)?;
    let names: BTreeSet<&String> = models
        .iter()
        .map(|m| &m.name)
        .chain(enums.iter().map(|e| &e.name))
        .collect();
    if names.len() != models.len() + enums.len() {
        return Err(format!("{}: two models share a name", file.name()));
    }
    let byte_size = option_types
        .iter()
        .any(|t| t.members.iter().any(|m| m.1 == "ByteSize"))
        || file.services().any(|s| {
            s.methods().any(|m| {
                option(&m.options(), &cx.ext.method).is_some_and(|o| {
                    o.get_field_by_name("args").is_some_and(|a| {
                        a.as_list().is_some_and(|l| {
                            l.iter()
                                .filter_map(|v| v.as_message())
                                .any(|a| text(a, "kind") == "byte_size")
                        })
                    })
                })
            })
        });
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
    if models.is_empty()
        && enums.is_empty()
        && !byte_size
        && option_types.is_empty()
        && extra_types.is_empty()
    {
        return Ok(None);
    }
    let builder_file = if extra_types.is_empty() {
        None
    } else {
        let home_of = homes(pool, &ext);
        let mut imports = vec![
            "import type { Machine } from \"../model/core\";".to_owned(),
            format!("import type {{ ByteSize }} from \"./{}\";", stem(file)),
        ];
        for name in &extra_models {
            if let Some(home) = home_of.get(*name) {
                imports.push(format!("import type {{ {name} }} from \"./{home}\";"));
            }
        }
        for m in pool.all_messages() {
            if let Some(o) = option(&m.options(), &ext.plan) {
                let line = format!(
                    "import type {{ {} }} from \"./{}_plan\";",
                    text(&o, "input_type"),
                    stem(&m.parent_file())
                );
                if !imports.contains(&line) {
                    imports.push(line);
                }
            }
        }
        Some(format!(
            "// Code generated by nestlet-codegen from {}. DO NOT EDIT.\n{}\n{extra_types}",
            file.name(),
            imports.join("\n")
        ))
    };
    let foreign = cx.foreign.borrow();
    let mut type_imports: Vec<String> = foreign
        .iter()
        .map(|(stem, names)| {
            let list: Vec<&str> = names.iter().map(String::as_str).collect();
            format!("import type {{ {} }} from \"./{stem}\";", list.join(", "))
        })
        .collect();
    // Plan inputs an options type takes are declared next to the plan constructors.
    for m in pool.all_messages() {
        if let Some(o) = option(&m.options(), &ext.plan) {
            let input = text(&o, "input_type");
            if option_types
                .iter()
                .any(|t| t.members.iter().any(|x| x.1 == input))
            {
                let line = format!(
                    "import type {{ {input} }} from \"./{}_plan\";",
                    stem(&m.parent_file())
                );
                if !type_imports.contains(&line) {
                    type_imports.push(line);
                }
            }
        }
    }
    let mapper_imports: Vec<String> = foreign
        .iter()
        .map(|(stem, names)| {
            let list: Vec<String> = names.iter().map(|n| format!("to{n}")).collect();
            format!("import {{ {} }} from \"./{stem}_wire\";", list.join(", "))
        })
        .collect();
    Ok(Some(Models {
        builder_file,
        type_imports: type_imports.join("\n"),
        mapper_imports: mapper_imports.join("\n"),
        source: file.name().to_owned(),
        wire_import: format!(
            "import {{ {} }} from {wire_module:?};",
            wire_names.join(", ")
        ),
        model_import: if model_names.is_empty() {
            String::new()
        } else {
            format!(
                "import type {{ {} }} from {model_module:?};",
                model_names.join(", ")
            )
        },
        models,
        enums,
        byte_size,
        option_types,
        parses_json,
    }))
}
