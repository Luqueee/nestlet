//! Messages annotated `(nestlet.plan)` become plan constructors: plain, checked values a builder
//! takes for an attachment (a network), and the mapping of a plan to the request that carries it.

use prost_reflect::{
    DescriptorPool, DynamicMessage, FieldDescriptor, FileDescriptor, Kind, MessageDescriptor,
};

use crate::core::model::{Extensions, flag, js_regex, number, option, option_message, text};
use crate::core::{Context, camel as camel_case, stem};

/// A `oneof` member that selects a constructor: `Network.bridge().static(...)`.
struct Variant<'a> {
    method: String,
    field: FieldDescriptor,
    /// Fields of the member's message, which are the options of the constructor.
    options: Vec<FieldDescriptor>,
    message: MessageDescriptor,
    cx: &'a Context<'a>,
}

struct Plan<'a> {
    message: MessageDescriptor,
    factory: String,
    method: String,
    mode: String,
    error: String,
    plan_type: String,
    input_type: String,
    shorthand: String,
    /// The scalar field outside the `oneof`: the optional argument of the constructor.
    argument: Option<FieldDescriptor>,
    oneof: Option<String>,
    variants: Vec<Variant<'a>>,
}

fn field_options(cx: &Context, f: &FieldDescriptor) -> DynamicMessage {
    option(&f.options(), &cx.ext.field)
        .unwrap_or_else(|| DynamicMessage::new(crate::core::model::field_options_type(cx.ext)))
}

fn validate(cx: &Context, f: &FieldDescriptor) -> Option<DynamicMessage> {
    option_message(&field_options(cx, f), "validate")
}

fn plans<'a>(cx: &'a Context<'a>, file: &FileDescriptor) -> Result<Vec<Plan<'a>>, String> {
    let mut out = Vec::new();
    for m in file.messages() {
        let Some(o) = option(&m.options(), &cx.ext.plan) else {
            continue;
        };
        let mut argument = None;
        let mut oneof = None;
        let mut variants = Vec::new();
        for f in m.fields() {
            if let Some(real) = f
                .containing_oneof()
                .filter(|_| !f.field_descriptor_proto().proto3_optional())
            {
                let method = text(&field_options(cx, &f), "plan_method");
                let Kind::Message(inner) = f.kind() else {
                    return Err(format!(
                        "{}: a plan member must be a message",
                        f.full_name()
                    ));
                };
                if method.is_empty() {
                    return Err(format!(
                        "{}: a plan member needs plan_method",
                        f.full_name()
                    ));
                }
                oneof = Some(real.name().to_owned());
                variants.push(Variant {
                    method,
                    options: inner.fields().collect(),
                    message: inner,
                    field: f,
                    cx,
                });
            } else if matches!(f.kind(), Kind::String) && argument.is_none() {
                argument = Some(f);
            } else {
                return Err(format!("{}: unexpected field of a plan", f.full_name()));
            }
        }
        out.push(Plan {
            factory: text(&o, "factory"),
            method: text(&o, "method"),
            mode: text(&o, "mode"),
            error: text(&o, "error_field"),
            plan_type: text(&o, "plan_type"),
            input_type: text(&o, "input_type"),
            shorthand: text(&o, "shorthand"),
            message: m,
            argument,
            oneof,
            variants,
        });
    }
    Ok(out)
}

const SUPPORT: &str = r#"
function optionalArgument(error: string, value: string | undefined, shape: RegExp, reason: string): string | undefined {
  if (value === undefined) return undefined;
  if (typeof value !== 'string' || !shape.test(value)) throw new MachineConfigError(error, reason);
  return value;
}
"#;

const SUPPORT_IPV4: &str = r#"
/** A dotted-quad IPv4 address as an unsigned integer; no leading zeros. */
function ipv4(error: string, field: string, text: unknown): number {
  const octets = typeof text === 'string' ? text.split('.') : [];
  if (octets.length !== 4 || !octets.every((o) => /^(0|[1-9][0-9]{0,2})$/.test(o) && +o < 256))
    throw new MachineConfigError(error, `${field} must be an IPv4 address`);
  return octets.reduce((value, octet) => value * 256 + +octet, 0);
}
"#;

const SUPPORT_CIDR: &str = r#"
/** The address and the size of the subnet of an IPv4 CIDR naming a host address of it. */
function cidr(error: string, field: string, text: unknown): { ip: number; size: number } {
  const [host, prefixText, ...extra] = typeof text === 'string' ? text.split('/') : [];
  if (extra.length || prefixText === undefined || !/^[0-9]{1,2}$/.test(prefixText))
    throw new MachineConfigError(error, `${field} must be an IPv4 CIDR like 192.168.50.10/24`);
  const prefix = +prefixText;
  if (prefix < 1 || prefix > 30)
    throw new MachineConfigError(error, `${field} prefix must be from 1 to 30`);
  const ip = ipv4(error, field, host);
  const size = 2 ** (32 - prefix);
  if (ip % size === 0 || ip % size === size - 1)
    throw new MachineConfigError(error, `${field} must be a host address of its subnet`);
  return { ip, size };
}
"#;

const SUPPORT_LIST: &str = r#"
function ipv4List(error: string, field: string, list: readonly unknown[], max: number, distinct: boolean): readonly string[] {
  if (!Array.isArray(list) || list.length > max)
    throw new MachineConfigError(error, `${field} must be an array of at most ${max} addresses`);
  const numbers = list.map((entry) => ipv4(error, field, entry));
  if (distinct && new Set(numbers).size !== numbers.length)
    throw new MachineConfigError(error, `${field} addresses must be distinct`);
  return Object.freeze([...(list as readonly string[])]);
}
"#;

impl Variant<'_> {
    fn has_options(&self) -> bool {
        !self.options.is_empty()
    }

    fn options_type(&self) -> String {
        crate::core::model::ts_name(&self.message)
    }
}

/// The statements that check the options of one variant, in field order.
fn checks(error: &str, v: &Variant) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for f in &v.options {
        let name = f.json_name();
        let Some(rule) = validate(v.cx, f) else {
            continue;
        };
        let format = text(&rule, "format");
        let q = |s: &str| format!("{s:?}");
        match (format.as_str(), f.is_list()) {
            ("ipv4_cidr_host", false) => out.push(format!(
                "const {{ ip, size }} = cidr({}, {}, {name});",
                q(error),
                q(name)
            )),
            ("ipv4", false) => {
                out.push(format!(
                    "const {name}Ip = ipv4({}, {}, {name});",
                    q(error),
                    q(name)
                ));
                let same = text(&rule, "same_subnet_as");
                if !same.is_empty() {
                    out.push(format!(
                        "if (Math.floor({name}Ip / size) !== Math.floor(ip / size)) throw new MachineConfigError({}, {});",
                        q(error),
                        q(&format!("{name} must be on the {same} subnet"))
                    ));
                }
                let differs = text(&rule, "differs_from");
                if !differs.is_empty() {
                    out.push(format!(
                        "if ({name}Ip === ip) throw new MachineConfigError({}, {});",
                        q(error),
                        q(&format!("{name} must differ from the {differs}"))
                    ));
                }
            }
            ("ipv4", true) | ("", true) if !format.is_empty() => {}
            ("", _) => {}
            (other, _) => return Err(format!("{}: unknown format `{other}`", f.full_name())),
        }
    }
    Ok(out)
}

fn option_names(v: &Variant) -> String {
    v.options
        .iter()
        .map(|f| {
            if f.is_list() {
                format!("{} = []", f.json_name())
            } else {
                f.json_name().to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub struct Output {
    pub types: String,
    pub planner: String,
    pub wire: String,
}

/// The plan constructors declared in `file`, and the wire mapping; `None` without any.
pub fn generate(
    pool: &DescriptorPool,
    file: &FileDescriptor,
    wire_module: &str,
) -> Result<Option<Output>, String> {
    let ext = Extensions::new(pool)?;
    let cx = Context::new(&ext, file);
    let plans = plans(&cx, file)?;
    let Some(first) = plans.first() else {
        return Ok(None);
    };
    let source = file.name();
    let (factory, plan_type, input_type) = (
        first.factory.clone(),
        first.plan_type.clone(),
        first.input_type.clone(),
    );
    let tag = {
        let mut t = String::new();
        for (i, c) in plan_type.chars().enumerate() {
            if c.is_uppercase() && i > 0 {
                t.push('-');
            }
            t.push(c.to_ascii_lowercase());
        }
        t
    };
    let error = first.error.clone();
    let doc = |m: &MessageDescriptor, indent: &str| cx.docs.jsdoc(m.path(), indent);
    let mut uses = (false, false, false); // ipv4, cidr, list
    let mut body = String::new();
    let mut members = Vec::new();
    let mut factory_members = Vec::new();
    let mut helpers = String::new();
    let mut revalidate = Vec::new();
    let mut shorthand = String::new();
    for p in &plans {
        let arg_type = "string | undefined";
        let tail = |extra: &str| {
            let a = p
                .argument
                .as_ref()
                .map(|f| format!("; readonly {}?: string", f.json_name()))
                .unwrap_or_default();
            format!("{a}{extra}")
        };
        let spread = p
            .argument
            .as_ref()
            .map(|f| {
                let n = f.json_name();
                format!(", ...({n} === undefined ? {{}} : {{ {n} }})")
            })
            .unwrap_or_default();
        let argument_check = if let Some(f) = &p.argument {
            let rule =
                validate(&cx, f).ok_or_else(|| format!("{}: needs validate", f.full_name()))?;
            format!(
                "    const {} = optionalArgument({:?}, name, {}, {:?});\n",
                f.json_name(),
                p.error,
                js_regex(&text(&rule, "pattern")),
                text(&rule, "reason")
            )
        } else {
            String::new()
        };
        let argument_name = p.argument.as_ref().map(|f| f.json_name().to_owned());
        if p.oneof.is_none() {
            members.push(format!(
                "  | {{ readonly kind: {tag:?}; readonly mode: {:?} }}",
                p.mode
            ));
            factory_members.push(format!(
                "{}\n  {}: (): {plan_type} => Object.freeze({{ kind: {tag:?}, mode: {:?} }}),",
                doc(&p.message, "  "),
                p.method,
                p.mode
            ));
            revalidate.push(format!(
                "    if (input.mode === {:?}) return {factory}.{}();",
                p.mode, p.method
            ));
            continue;
        }
        let mut entries = Vec::new();
        let mut returns = Vec::new();
        for v in &p.variants {
            let options_ty = if v.has_options() {
                format!("options: {}", v.options_type())
            } else {
                String::new()
            };
            returns.push(format!("{}({options_ty}): {plan_type}", v.method));
            let fields: String = v
                .options
                .iter()
                .map(|f| {
                    let ty = if f.is_list() {
                        "readonly string[]"
                    } else {
                        "string"
                    };
                    format!("; readonly {}: {ty}", f.json_name())
                })
                .collect();
            members.push(format!(
                "  | {{ readonly kind: {tag:?}; readonly mode: {:?}{}{fields} }}",
                v.method,
                tail("")
            ));
            let bridge = argument_name.clone().unwrap_or_default();
            if v.has_options() {
                let steps = checks(&p.error, v)?;
                uses.0 |= steps.iter().any(|s| s.contains("ipv4("));
                uses.1 |= steps.iter().any(|s| s.contains("cidr("));
                let mut lists = Vec::new();
                for f in v.options.iter().filter(|f| f.is_list()) {
                    let rule = validate(&cx, f);
                    let max = rule
                        .as_ref()
                        .and_then(|r| number(r, "max"))
                        .unwrap_or(u32::MAX as u64);
                    let distinct = rule.as_ref().is_some_and(|r| flag(r, "distinct"));
                    uses.0 = true;
                    uses.2 = true;
                    lists.push((f.json_name().to_owned(), max, distinct));
                }
                let values: Vec<String> = v
                    .options
                    .iter()
                    .map(|f| {
                        let n = f.json_name();
                        match lists.iter().find(|l| l.0 == n) {
                            Some((_, max, distinct)) => {
                                format!(
                                    "{n}: ipv4List({:?}, {n:?}, {n}, {max}, {distinct})",
                                    p.error
                                )
                            }
                            None => n.to_owned(),
                        }
                    })
                    .collect();
                let sequence: String = steps.iter().map(|s| format!("  {s}\n")).collect();
                helpers += &format!(
                    "\nfunction {m}Plan({bridge}: {arg_type}, {{ {names} }}: {ty}): {plan_type} {{\n{sequence}  return Object.freeze({{ kind: {tag:?}, mode: {mode:?}{spread}, {values} }});\n}}\n",
                    m = v.method,
                    names = option_names(v),
                    ty = v.options_type(),
                    mode = v.method,
                    values = values.join(", ")
                );
                entries.push(format!(
                    "      {m}: (options) => {m}Plan({bridge}, options),",
                    m = v.method
                ));
                revalidate.push(format!(
                    "    if (input.mode === {:?}) return {factory}.{}(input.{bridge}).{}(input);",
                    v.method, p.method, v.method
                ));
            } else {
                entries.push(format!(
                    "      {m}: () => Object.freeze({{ kind: {tag:?}, mode: {m:?}{spread} }}),",
                    m = v.method
                ));
                revalidate.push(format!(
                    "    if (input.mode === {:?}) return {factory}.{}(input.{bridge}).{}();",
                    v.method, p.method, v.method
                ));
            }
        }
        let name_param = if p.argument.is_some() {
            "name?: string"
        } else {
            ""
        };
        factory_members.push(format!(
            "{}\n  {}({name_param}): {{ {} }} {{\n{argument_check}    return {{\n{}\n    }};\n  }},",
            doc(&p.message, "  "),
            p.method,
            returns.join("; "),
            entries.join("\n")
        ));
        if !p.shorthand.is_empty() {
            shorthand = format!(
                "  if (input === {:?}) return {factory}.{}().{}();\n",
                p.shorthand, p.method, p.shorthand
            );
        }
    }
    let shorthand_type = plans
        .iter()
        .filter(|p| !p.shorthand.is_empty())
        .map(|p| format!(" | {:?}", p.shorthand))
        .collect::<String>();
    let mut interfaces = String::new();
    let mut seen = std::collections::BTreeSet::new();
    for p in &plans {
        for v in &p.variants {
            if v.has_options() && seen.insert(v.options_type()) {
                let mut fields = String::new();
                for f in &v.options {
                    let d = cx.docs.jsdoc(f.path(), "  ");
                    let ty = if f.is_list() {
                        "readonly string[]"
                    } else {
                        "string"
                    };
                    let opt = if f.is_list() { "?" } else { "" };
                    fields += &format!("{d}\n  readonly {}{opt}: {ty};\n", f.json_name());
                }
                interfaces += &format!(
                    "\n{}\nexport interface {} {{\n{fields}}}\n",
                    doc(&v.message, ""),
                    v.options_type()
                );
            }
        }
    }
    let _ = &mut body;
    let support = format!(
        "{SUPPORT}{}{}{}",
        if uses.0 { SUPPORT_IPV4 } else { "" },
        if uses.1 { SUPPORT_CIDR } else { "" },
        if uses.2 { SUPPORT_LIST } else { "" }
    );
    // Capability that offers each constructor, from the request field that carries it.
    let mut caps = Vec::new();
    for p in &plans {
        let cap = pool
            .all_messages()
            .flat_map(|m| m.fields().collect::<Vec<_>>())
            .find_map(|f| match f.kind() {
                Kind::Message(k) if k.full_name() == p.message.full_name() => {
                    let r = text(&field_options(&cx, &f), "requires");
                    (!r.is_empty()).then_some(r)
                }
                _ => None,
            })
            .ok_or_else(|| {
                format!(
                    "{}: no request field requires a capability",
                    p.message.full_name()
                )
            })?;
        let modes: Vec<String> = if p.oneof.is_none() {
            vec![p.mode.clone()]
        } else {
            p.variants.iter().map(|v| v.method.clone()).collect()
        };
        caps.push((modes, camel_case(&cap)));
    }
    let (last, rest) = caps.split_last().ok_or("no plans")?;
    let mut condition = format!("caps.{}", last.1);
    for (modes, cap) in rest.iter().rev() {
        let test: Vec<String> = modes
            .iter()
            .map(|m| format!("plan.mode === {m:?}"))
            .collect();
        condition = format!("({}) ? caps.{cap} : {condition}", test.join(" || "));
    }
    let message = format!(
        "must be a plan from {factory}{}",
        if shorthand_type.is_empty() {
            String::new()
        } else {
            format!(
                " or {}",
                shorthand_type.trim_start_matches(" | ").replace('"', "'")
            )
        }
    );
    let own = stem(file);
    let types = format!(
        "// Code generated by nestlet-codegen from {source}. DO NOT EDIT.\n{interfaces}\n/**\n * A network attachment plan from `{factory}`. Describes the attachment; nothing happens until\n * start, and the addressing is only requested: `Machine.network` reports what the guest confirmed.\n */\nexport type {plan_type} =\n{};\n\n/** A plan, or {}: the default bridge with DHCP, never NAT. */\nexport type {input_type} = {plan_type}{shorthand_type};\n",
        members.join("\n"),
        shorthand_type.trim_start_matches(" | ").replace('"', "'"),
    );
    let planner = format!(
        "// Code generated by nestlet-codegen from {source}. DO NOT EDIT.\nimport {{ MachineConfigError, MachineError, failedPrecondition }} from \"../machine/errors\";\nimport type {{ HostCapabilities }} from \"./capabilities\";\nimport type {{ {plan_type}, {input_type}{statics} }} from \"./{own}_plan\";\n{support}{helpers}\n/**\n * Network plans. Addressing is requested at start and validated here and again by the host. No\n * plan is chosen by default: a machine without one has no network.\n */\nexport const {factory} = {{\n{}\n}};\n\n/** Checks a plan or its shorthand, rebuilding it so a forged object cannot pass. */\nexport function networkPlan(input: {input_type}): {plan_type} {{\n{shorthand}  if (input?.kind === {tag:?}) {{\n{}\n  }}\n  throw new MachineConfigError({error:?}, {:?});\n}}\n\n/** A plan the host does not offer fails before the request; a missing default bridge is the host's to report. */\nexport function requireNetwork(operation: string, plan: {plan_type} | undefined, caps: HostCapabilities): void {{\n  if (plan && !({condition}))\n    throw new MachineError(operation, failedPrecondition, {{ kind: 'unsupported-capability' }});\n}}\n",
        factory_members.join("\n"),
        revalidate.join("\n"),
        message,
        statics = seen.iter().map(|n| format!(", {n}")).collect::<String>()
    );
    // The wire: the request message that carries the plans.
    let carrier = pool
        .all_messages()
        .find(|m| {
            m.fields().any(|f| {
                matches!(f.kind(), Kind::Message(k) if plans.iter().any(|p| p.message.full_name() == k.full_name()))
            })
        })
        .ok_or("no request carries the plans")?;
    let mut wire_steps = Vec::new();
    let mut ordered: Vec<&Plan> = plans.iter().collect();
    ordered.sort_by_key(|p| p.oneof.is_some());
    for p in ordered {
        let field = carrier
            .fields()
            .find(
                |f| matches!(f.kind(), Kind::Message(k) if k.full_name() == p.message.full_name()),
            )
            .ok_or("a plan has no request field")?;
        let key = field.json_name().to_owned();
        if p.oneof.is_none() {
            wire_steps.push(format!(
                "  if (plan.mode === {:?}) return {{ {key}: {{}} }};",
                p.mode
            ));
            continue;
        }
        let bridge = p
            .argument
            .as_ref()
            .map(|f| format!("{n}: plan.{n} ?? '', ", n = f.json_name()))
            .unwrap_or_default();
        let oneof = camel_case(p.oneof.as_deref().unwrap_or_default());
        let mut chain = String::new();
        let mut closing = String::new();
        let count = p.variants.len();
        for (i, v) in p.variants.iter().enumerate() {
            let value = if v.has_options() {
                let list: Vec<String> = v
                    .options
                    .iter()
                    .map(|f| {
                        let n = f.json_name();
                        if f.is_list() {
                            format!("{n}: [...plan.{n}]")
                        } else {
                            format!("{n}: plan.{n}")
                        }
                    })
                    .collect();
                format!("{{ {} }}", list.join(", "))
            } else {
                "{}".to_owned()
            };
            let case = format!(
                "{{ case: {:?} as const, value: {value} }}",
                v.field.json_name()
            );
            if i + 1 < count {
                chain += &format!("plan.mode === {:?} ? {case} : ", v.method);
            } else {
                chain += &case;
            }
        }
        let _ = &mut closing;
        wire_steps.push(format!(
            "  return {{ {key}: {{ {bridge}{oneof}: {chain} }} }};"
        ));
    }
    let carrier_file = carrier.parent_file();
    let wire = format!(
        "// Code generated by nestlet-codegen from {source}. DO NOT EDIT.\nimport type {{ MessageInitShape }} from \"@bufbuild/protobuf\";\nimport type {{ {carrier_schema} }} from \"{wire_module}/{carrier_stem}_pb\";\nimport type {{ {plan_type} }} from \"./{own}_plan\";\n\n/** The attachment fields of a request: what the plan asks for. */\nexport function attachment(plan: {plan_type} | undefined): Pick<MessageInitShape<typeof {carrier_schema}>, {keys}> {{\n  if (plan === undefined) return {{}};\n{}\n}}\n",
        wire_steps.join("\n"),
        carrier_schema = format!("{}Schema", carrier.name()),
        carrier_stem = stem(&carrier_file),
        own = stem(file),
        keys = plans
            .iter()
            .filter_map(|p| carrier
                .fields()
                .find(|f| matches!(f.kind(), Kind::Message(k) if k.full_name() == p.message.full_name()))
                .map(|f| format!("{:?}", f.json_name())))
            .collect::<Vec<_>>()
            .join(" | ")
            .replace('"', "'"),
    );
    Ok(Some(Output {
        types,
        planner,
        wire,
    }))
}
