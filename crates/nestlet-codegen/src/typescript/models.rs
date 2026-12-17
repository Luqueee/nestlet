//! Resolves reply messages annotated with `(nestlet.model)` into read-only SDK values and the
//! functions that build them from the wire messages.

use std::collections::BTreeSet;

use prost_reflect::{
    DescriptorPool, DynamicMessage, EnumDescriptor, FieldDescriptor, FileDescriptor, Kind,
    MessageDescriptor, OneofDescriptor,
};
use serde::Serialize;

use crate::core::{Context, homes, stem, upper_snake};

use crate::core::model::{
    Extensions, field_options_type, flag, js_regex, option, option_message, text,
    ts_name as wire_name,
};

mod fields;
use fields::*;

#[derive(Serialize)]
pub struct Models {
    pub source: String,
    pub models: Vec<Model>,
    pub enums: Vec<EnumModel>,
    /// A client method takes sizes: the file declares `ByteSize`.
    pub byte_size: bool,
    /// Options types of client methods.
    pub option_types: Vec<super::ops::OptionType>,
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
    let option_types = super::ops::option_types(pool, file)?;
    let (extra_types, extra_models) = super::ops::builder_types(pool, file)?;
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
                    "import type {{ {} }} from \"{}\";",
                    text(&o, "input_type"),
                    plan_module(&m.parent_file())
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
                    "import type {{ {input} }} from \"{}\";",
                    plan_module(&m.parent_file())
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

/// Where the plan types declared in `file` live: next to the generated files, except the
/// machines network plans, which are written by hand in `machine/plans`.
fn plan_module(file: &FileDescriptor) -> String {
    if super::plans::is_hand(file) {
        "../machine/plans".to_owned()
    } else {
        format!("./{}_plan", stem(file))
    }
}
