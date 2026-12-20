//! How a field of a model maps to TypeScript: its type and the expression that builds it from
//! the wire value.

use super::*;

pub(super) fn scalar(kind: &Kind) -> Option<&'static str> {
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

pub(super) struct Mapped {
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
pub(super) fn map_field(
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
        ("timestamp", Kind::Message(m))
            if !f.is_list() && m.full_name() == "google.protobuf.Timestamp" =>
        {
            let date = format!(
                "new Date(Number({access}.seconds) * 1000 + Math.floor({access}.nanos / 1e6))"
            );
            let omit = flag(opts, "omit_empty");
            if !omit {
                checks.push(format!("!{access}"));
            }
            Mapped {
                ts_type: "Date".into(),
                expr: if omit {
                    format!("{access} ? {date} : undefined")
                } else {
                    date
                },
                keep_key: omit,
                checks: Vec::new(),
                local: None,
            }
        }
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

/// The value of an absent `optional` scalar in a model that does not omit empty values.
fn absent_value(f: &FieldDescriptor, ts_type: &str) -> Option<&'static str> {
    if f.is_list() || !f.field_descriptor_proto().proto3_optional() {
        return None;
    }
    match ts_type {
        "boolean" => Some("false"),
        "number" => Some("0"),
        "bigint" => Some("0n"),
        "string" => Some("\"\""),
        _ => None,
    }
}

pub(super) fn model_field(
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
    } else if let Some(zero) = absent_value(f, &mapped.ts_type) {
        // An `optional` scalar the host always reports: absent reads as the type's zero.
        (
            false,
            format!("{name}: {access} === undefined ? {zero} : {}", mapped.expr),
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
