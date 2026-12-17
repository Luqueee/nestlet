//! The reply messages annotated `(nestlet.model)` and the enums annotated `(nestlet.enum_model)`
//! as Go values, with the functions that build them from the wire messages.

use prost_reflect::{
    DescriptorPool, DynamicMessage, EnumDescriptor, FieldDescriptor, FileDescriptor, Kind,
    MessageDescriptor,
};

use super::{Member, exported, literal, local, member, pb_field, pb_message, quote, struct_decl};
use crate::core::model::{Extensions, field_options_type, flag, option, option_message, text};
use crate::core::{Context, upper_snake};

pub fn go_scalar(kind: &Kind) -> Option<&'static str> {
    Some(match kind {
        Kind::Double => "float64",
        Kind::Float => "float32",
        Kind::Int32 | Kind::Sint32 | Kind::Sfixed32 => "int32",
        Kind::Uint32 | Kind::Fixed32 => "uint32",
        Kind::Int64 | Kind::Sint64 | Kind::Sfixed64 => "int64",
        Kind::Uint64 | Kind::Fixed64 => "uint64",
        Kind::Bool => "bool",
        Kind::String => "string",
        Kind::Bytes => "[]byte",
        Kind::Enum(_) | Kind::Message(_) => return None,
    })
}

/// The condition that tells a wire value is its zero value.
fn is_zero(f: &FieldDescriptor, get: &str) -> String {
    match f.kind() {
        Kind::String => format!("{get} == \"\""),
        Kind::Bytes => format!("len({get}) == 0"),
        Kind::Bool => format!("!{get}"),
        Kind::Message(_) => format!("{get} == nil"),
        _ => format!("{get} == 0"),
    }
}

fn field_opts(cx: &Context, f: &FieldDescriptor) -> DynamicMessage {
    option(&f.options(), &cx.ext.field)
        .unwrap_or_else(|| DynamicMessage::new(field_options_type(cx.ext)))
}

fn synthetic(o: &prost_reflect::OneofDescriptor) -> bool {
    o.fields()
        .next()
        .is_some_and(|f| f.field_descriptor_proto().proto3_optional())
}

/// The strings of a repeated string option.
fn strings(m: &DynamicMessage, name: &str) -> Vec<String> {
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

/// One field of a model: its member, the statements that compute it and its value.
struct Part {
    member: Member,
    pre: String,
    /// Key of the composite literal.
    key: String,
    value: String,
}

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
    let field = |role: &str, name: String| {
        m.get_field_by_name(&name)
            .map(|f| f.name().to_owned())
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

/// The model a message becomes: its name below the package, or `name` of its option.
fn go_name(cx: &Context, m: &MessageDescriptor) -> Result<String, String> {
    cx.model_name(m)
        .ok_or_else(|| format!("{}: has no (nestlet.model) annotation", m.full_name()))
}

/// The constants of the wire enum, as protoc-gen-go names them.
fn wire_value(e: &EnumDescriptor, value: &str) -> String {
    match e.parent_message() {
        Some(parent) => format!("wire.{}_{value}", pb_message(&parent)),
        None => format!("wire.{}_{value}", e.name()),
    }
}

fn wire_enum(e: &EnumDescriptor) -> String {
    match e.parent_message() {
        Some(parent) => format!("{}_{}", pb_message(&parent), e.name()),
        None => e.name().to_owned(),
    }
}

fn enum_model(cx: &Context, e: &EnumDescriptor) -> Result<Option<String>, String> {
    let Some(name) = cx.enum_name(e) else {
        return Ok(None);
    };
    let prefix = format!("{}_", upper_snake(e.name()));
    let mut values = Vec::new();
    for v in e.values() {
        let Some(suffix) = v.name().strip_prefix(&prefix) else {
            return Err(format!(
                "{}: value does not start with `{prefix}`",
                v.full_name()
            ));
        };
        if suffix != "UNSPECIFIED" {
            values.push((v.name().to_owned(), suffix.to_lowercase().replace('_', "-")));
        }
    }
    let width = values
        .iter()
        .map(|(_, s)| format!("{name}{}", member(s)).len())
        .max()
        .unwrap_or(0);
    let mut out = format!(
        "{}type {name} string\n\nconst (\n",
        cx.docs.go_comment(e.path(), "")
    );
    for (_, s) in &values {
        out += &format!(
            "\t{:<width$} {name} = {}\n",
            format!("{name}{}", member(s)),
            quote(s)
        );
    }
    out += &format!(
        ")\n\nfunc {}FromWire(v wire.{}) ({name}, bool) {{\n\tswitch v {{\n",
        local(&name),
        wire_enum(e)
    );
    for (wire_name, s) in &values {
        out += &format!(
            "\tcase {}:\n\t\treturn {name}{}, true\n",
            wire_value(e, wire_name),
            member(s)
        );
    }
    out += "\t}\n\treturn \"\", false\n}\n";
    Ok(Some(out))
}

/// Mapping of one field.
struct Mapped {
    ty: String,
    pre: String,
    value: String,
    /// Conditions that make the reply malformed.
    checks: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
fn map_field(
    cx: &Context,
    f: &FieldDescriptor,
    opts: &DynamicMessage,
    local_name: &str,
    what: &str,
) -> Result<Mapped, String> {
    let get = format!("v.Get{}()", pb_field(f.name()));
    let repr = text(opts, "repr");
    let omit = flag(opts, "omit_empty");
    let validate = option_message(opts, "validate");
    let fail = |why: &str| format!("{}: {why}", f.full_name());
    let mut checks = Vec::new();
    if let Some(v) = &validate {
        if flag(v, "required") {
            checks.push(is_zero(f, &get));
        }
        let pattern = text(v, "pattern");
        if !pattern.is_empty() {
            checks.push(format!("!matches({}, {get})", quote(&pattern)));
        }
    }
    let plain = |ty: &str, value: String| Mapped {
        ty: ty.to_owned(),
        pre: String::new(),
        value,
        checks: Vec::new(),
    };
    let mut mapped = match (repr.as_str(), f.kind()) {
        ("map", Kind::Message(entry)) if f.is_list() => {
            let mut entry_fields = entry.fields();
            let (Some(key), Some(value)) = (entry_fields.next(), entry_fields.next()) else {
                return Err(fail("a map needs a key field and a value field"));
            };
            let (Some(k), Some(val)) = (go_scalar(&key.kind()), go_scalar(&value.kind())) else {
                return Err(fail("a map needs scalar keys and values"));
            };
            Mapped {
                ty: format!("map[string]{val}"),
                pre: format!(
                    "{local_name} := make(map[{k}]{val}, len({get}))\nfor _, entry := range {get} {{\n\t{local_name}[entry.Get{}()] = entry.Get{}()\n}}\n",
                    pb_field(key.name()),
                    pb_field(value.name())
                ),
                value: local_name.to_owned(),
                checks: Vec::new(),
            }
        }
        ("timestamp", Kind::Message(m))
            if !f.is_list() && m.full_name() == "google.protobuf.Timestamp" =>
        {
            let ty = "time.Time";
            if omit {
                Mapped {
                    ty: ty.into(),
                    pre: format!(
                        "var {local_name} time.Time\nif {get} != nil {{\n\t{local_name} = {get}.AsTime()\n}}\n"
                    ),
                    value: local_name.to_owned(),
                    checks: Vec::new(),
                }
            } else {
                checks.push(format!("{get} == nil"));
                plain(ty, format!("{get}.AsTime()"))
            }
        }
        ("number", Kind::Int64 | Kind::Uint64) if !f.is_list() => {
            let ty = go_scalar(&f.kind()).unwrap_or("uint64");
            plain(ty, get.clone())
        }
        ("json", Kind::String) if !f.is_list() => Mapped {
            ty: "json.RawMessage".into(),
            pre: format!(
                "if !json.Valid([]byte({get})) {{\n\treturn nil, invalidReply({})\n}}\n",
                quote(&format!("{what} {}", local_name))
            ),
            value: format!("json.RawMessage({get})"),
            checks: Vec::new(),
        },
        ("", Kind::Message(m)) => {
            let name = cx.nested(f, &m)?;
            let from = format!("{}FromWire", local(&name));
            if f.is_list() {
                Mapped {
                    ty: format!("[]{name}"),
                    pre: format!(
                        "{local_name} := make([]{name}, 0, len({get}))\nfor _, item := range {get} {{\n\tconverted, err := {from}(item)\n\tif err != nil {{\n\t\treturn nil, err\n\t}}\n\t{local_name} = append({local_name}, *converted)\n}}\n"
                    ),
                    value: local_name.to_owned(),
                    checks: Vec::new(),
                }
            } else if omit {
                Mapped {
                    ty: format!("*{name}"),
                    pre: format!(
                        "var {local_name} *{name}\nif {get} != nil {{\n\tconverted, err := {from}({get})\n\tif err != nil {{\n\t\treturn nil, err\n\t}}\n\t{local_name} = converted\n}}\n"
                    ),
                    value: local_name.to_owned(),
                    checks: Vec::new(),
                }
            } else {
                checks.push(format!("{get} == nil"));
                Mapped {
                    ty: name.clone(),
                    pre: format!(
                        "{local_name}, err := {from}({get})\nif err != nil {{\n\treturn nil, err\n}}\n"
                    ),
                    value: format!("*{local_name}"),
                    checks: Vec::new(),
                }
            }
        }
        ("", Kind::Enum(e)) if !f.is_list() => {
            let name = cx
                .enum_name(&e)
                .ok_or_else(|| fail(&format!("{} has no (nestlet.enum_model)", e.full_name())))?;
            Mapped {
                ty: name.clone(),
                pre: format!(
                    "{local_name}, ok := {}FromWire({get})\nif !ok {{\n\treturn nil, invalidReply({})\n}}\n",
                    local(&name),
                    quote(what)
                ),
                value: local_name.to_owned(),
                checks: Vec::new(),
            }
        }
        ("", Kind::String)
            if !f.is_list()
                && validate
                    .as_ref()
                    .is_some_and(|v| !strings(v, "values").is_empty()) =>
        {
            let values = validate
                .as_ref()
                .map(|v| strings(v, "values"))
                .unwrap_or_default();
            let list: Vec<String> = values.iter().map(|v| quote(v)).collect();
            checks.push(format!("!oneOf({get}, {})", list.join(", ")));
            plain("string", get.clone())
        }
        ("", kind) => {
            let ty = go_scalar(&kind).ok_or_else(|| fail("enum fields cannot be models yet"))?;
            if f.is_list() {
                plain(&format!("[]{ty}"), format!("append([]{ty}(nil), {get}...)"))
            } else {
                plain(ty, get.clone())
            }
        }
        (other, _) => {
            return Err(fail(&format!(
                "repr `{other}` does not apply to this field"
            )));
        }
    };
    mapped.checks.extend(checks);
    Ok(mapped)
}

fn model(cx: &Context, m: &MessageDescriptor, split: bool) -> Result<String, String> {
    let o = cx.model_options(m).ok_or("not a model")?;
    let name = go_name(cx, m)?;
    let invalid = text(&o, "invalid");
    let label = if invalid.is_empty() {
        name.clone()
    } else {
        invalid.clone()
    };
    let expect = text(&o, "expect");
    let gate = gate(m, &o)?;
    let flatten = text(&o, "flatten");
    let mut parts: Vec<Part> = Vec::new();
    let mut checks: Vec<String> = Vec::new();
    for f in m.fields() {
        let opts = field_opts(cx, &f);
        if !text(&opts, "internal").is_empty()
            || f.containing_oneof().is_some_and(|o| !synthetic(&o))
        {
            continue;
        }
        let public = text(&opts, "public_name");
        let camel = if public.is_empty() {
            f.json_name().to_owned()
        } else {
            public
        };
        let local_name = local(&camel);
        let omit = flag(&opts, "omit_empty");
        let mut mapped = map_field(cx, &f, &opts, &local_name, &label)?;
        if !invalid.is_empty() {
            checks.append(&mut mapped.checks);
        }
        let mut pre = mapped.pre;
        let mut value = mapped.value;
        let mut ty = mapped.ty;
        if let Some(g) = &gate {
            if f.name() == g.state_field {
                let required = m
                    .get_field_by_name(&g.requires)
                    .map(|r| format!("v.Get{}() != \"\"", pb_field(r.name())))
                    .unwrap_or_default();
                let constant = format!("{ty}{}", member(&g.state));
                let other = format!("{ty}{}", member(&g.otherwise));
                pre += &format!(
                    "confirmed := {value} == {constant} && {required}\nif {value} == {constant} && !confirmed {{\n\t{value} = {other}\n}}\n"
                );
            } else if g.fields.contains(&f.name().to_owned()) {
                if !pre.is_empty() && !f.is_list() {
                    return Err(format!("{}: a gated field must be plain", f.full_name()));
                }
                pre = format!(
                    "var {local_name} {ty}\nif confirmed {{\n\t{local_name} = {value}\n}}\n"
                );
                value = local_name.clone();
            }
        }
        let tag = format!("`json:\"{camel}{}\"`", if omit { ",omitempty" } else { "" });
        if f.name() == flatten {
            ty = ty.trim_start_matches('*').to_owned();
            parts.push(Part {
                member: Member {
                    doc: String::new(),
                    name: String::new(),
                    ty: ty.clone(),
                    tag: String::new(),
                },
                pre,
                key: ty,
                value,
            });
            continue;
        }
        let go = exported(&camel);
        parts.push(Part {
            member: Member {
                doc: cx.docs.go_comment(f.path(), ""),
                name: go.clone(),
                ty,
                tag,
            },
            pre,
            key: go,
            value,
        });
    }
    for oneof in m.oneofs().filter(|o| !synthetic(o)) {
        let access = format!("v.Get{}()", pb_field(oneof.name()));
        checks.push(format!("{access} == nil"));
        for f in oneof.fields() {
            let opts = field_opts(cx, &f);
            let public = text(&opts, "public_name");
            if public.is_empty() {
                return Err(format!(
                    "{}: oneof members need a public_name",
                    f.full_name()
                ));
            }
            let Some(ty) = go_scalar(&f.kind()) else {
                return Err(format!("{}: oneof members must be scalars", f.full_name()));
            };
            let wire_case = format!("wire.{}_{}", pb_message(m), pb_field(f.name()));
            let local_name = local(&public);
            parts.push(Part {
                member: Member {
                    doc: cx.docs.go_comment(f.path(), ""),
                    name: exported(&public),
                    ty: format!("*{ty}"),
                    tag: format!("`json:\"{public},omitempty\"`"),
                },
                pre: format!(
                    "var {local_name} *{ty}\nif c, ok := {access}.(*{wire_case}); ok {{\n\t{local_name} = &c.{}\n}}\n",
                    pb_field(f.name())
                ),
                key: exported(&public),
                value: local_name,
            });
        }
    }
    let members: Vec<Member> = parts
        .iter()
        .map(|p| Member {
            doc: p.member.doc.clone(),
            name: p.member.name.clone(),
            ty: p.member.ty.clone(),
            tag: p.member.tag.clone(),
        })
        .collect();
    let mut out = struct_decl(&cx.docs.go_comment(m.path(), ""), &name, &members);
    let expected = if expect.is_empty() {
        ""
    } else {
        ", expected string"
    };
    out += &format!(
        "\nfunc {}FromWire(v *wire.{}{expected}) (*{name}, error) {{\n",
        local(&name),
        pb_message(m)
    );
    let mut guards = Vec::new();
    if !invalid.is_empty() {
        guards.push("v == nil".to_owned());
        if let Some(e) = m.get_field_by_name(&expect) {
            guards.push(format!(
                "(expected != \"\" && v.Get{}() != expected)",
                pb_field(e.name())
            ));
        }
        guards.extend(checks);
        out += &format!(
            "\tif {} {{\n\t\treturn nil, invalidReply({})\n\t}}\n",
            guards.join(" ||\n\t\t"),
            quote(&label)
        );
    }
    for p in &parts {
        out += &super::indent(&p.pre, 1);
    }
    out += &format!("\treturn &{name}{{\n");
    let pairs: Vec<(String, String)> = parts
        .iter()
        .map(|p| (p.key.clone(), p.value.clone()))
        .collect();
    out += &super::indent(&literal(&pairs), 2);
    out += "\t}, nil\n}\n";
    // A handle names the resource it stands for.
    if let Some(h) = option(&m.options(), &cx.ext.handle) {
        out += &handle(m, &h, &name, split)?;
    }
    Ok(out)
}

/// The reference types of a handle: the handle itself, or the name of what it stands for.
fn handle(
    m: &MessageDescriptor,
    h: &DynamicMessage,
    name: &str,
    split: bool,
) -> Result<String, String> {
    let kind = text(h, "kind");
    if kind == "machine" {
        return Ok(String::new());
    }
    let id = field_of(m, h, "id_field")?;
    let target = format!("{}Target", local(name));
    // The reference interface is sealed by its unexported method; in a subpackage the client
    // reaches it through this function.
    let select = |results: &str| {
        if split {
            format!(
                "\n// {name}Target is what ref selects: the pair its {target}() method returns.\nfunc {name}Target(ref {name}Ref) {results} {{\n\treturn ref.{target}()\n}}\n"
            )
        } else {
            String::new()
        }
    };
    if kind == "image" {
        return Ok(format!(
            "\n// {name}Ref names an image: a *{name}, which selects its exact content on its host, or an\n// {name}Name, a tag or digest the host resolves.\ntype {name}Ref interface {{\n\t{target}() (hostID, reference string)\n}}\n\n// {name}Name is an image referred to by tag or digest.\ntype {name}Name string\n\nfunc (n {name}Name) {target}() (string, string) {{ return \"\", string(n) }}\n\nfunc (v *{name}) {target}() (string, string) {{\n\tif v == nil {{\n\t\treturn \"\", \"\"\n\t}}\n\treturn v.HostID, v.{id}\n}}\n{}",
            select("(hostID, reference string)")
        ));
    }
    let name_field = field_of(m, h, "name_field")?;
    Ok(format!(
        "\n// {name}Ref names a {kind}: a *{name}, which selects its exact generation, or a {name}Name,\n// which selects whatever the host calls that name now.\ntype {name}Ref interface {{\n\t{target}() (name, id string)\n}}\n\n// {name}Name is a {kind} referred to by name.\ntype {name}Name string\n\nfunc (n {name}Name) {target}() (string, string) {{ return string(n), \"\" }}\n\nfunc (v *{name}) {target}() (string, string) {{\n\tif v == nil {{\n\t\treturn \"\", \"\"\n\t}}\n\treturn v.{name_field}, v.{id}\n}}\n{}",
        select("(name, id string)")
    ))
}

fn field_of(m: &MessageDescriptor, h: &DynamicMessage, role: &str) -> Result<String, String> {
    let name = text(h, role);
    let f = m
        .get_field_by_name(&name)
        .ok_or_else(|| format!("{}: {role} `{name}` is not a field", m.full_name()))?;
    Ok(exported(f.json_name()))
}

/// The Go models of `file`; `None` when it declares none. `split` writes them for a package of
/// their own: the helpers the client package calls are exported there (`xFromWire` is
/// `XFromWire`, `invalidReply` is `InvalidReply`) and each reference gets a `XTarget` function.
pub fn models(
    pool: &DescriptorPool,
    file: &FileDescriptor,
    split: bool,
) -> Result<Option<String>, String> {
    let ext = Extensions::new(pool)?;
    let cx = Context::new(&ext, file);
    let mut blocks = Vec::new();
    for e in pool
        .all_enums()
        .filter(|e| e.parent_file().name() == file.name())
    {
        blocks.extend(enum_model(&cx, &e)?);
    }
    for m in file.messages().filter(|m| cx.model_options(m).is_some()) {
        blocks.push(model(&cx, &m, split)?);
    }
    let body = blocks.join("\n");
    Ok((!blocks.is_empty()).then(|| if split { export_helpers(&body) } else { body }))
}

/// Capitalizes every identifier of `code` that is `invalidReply` or ends in `FromWire`.
fn export_helpers(code: &str) -> String {
    let mut out = String::with_capacity(code.len());
    let mut word = String::new();
    for c in code.chars().chain(Some('\n')) {
        if c.is_alphanumeric() || c == '_' {
            word.push(c);
            continue;
        }
        let helper = word == "invalidReply"
            || (word.ends_with("FromWire") && word.starts_with(|c: char| c.is_lowercase()));
        if helper {
            let mut chars = word.chars();
            out.extend(chars.next().map(|first| first.to_ascii_uppercase()));
            out.push_str(chars.as_str());
        } else {
            out.push_str(&word);
        }
        word.clear();
        out.push(c);
    }
    out.pop();
    out
}
