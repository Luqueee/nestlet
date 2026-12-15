//! Plan constructors: a message annotated `(nestlet.plan)` becomes values the caller builds with
//! checked constructors and hands to a builder; the plan is checked again when it is used.

use prost_reflect::{
    DescriptorPool, DynamicMessage, FieldDescriptor, FileDescriptor, Kind, MessageDescriptor,
};

use super::{Member, exported, indent, local, pb_field, pb_message, quote, struct_decl};
use crate::core::Context;
use crate::core::model::{
    Extensions, field_options_type, flag, number, option, option_message, text,
};

struct Variant {
    method: String,
    field: FieldDescriptor,
    message: MessageDescriptor,
}

struct Plan {
    method: String,
    mode: String,
    error: String,
    message: MessageDescriptor,
    argument: Option<FieldDescriptor>,
    variants: Vec<Variant>,
}

fn field_opts(cx: &Context, f: &FieldDescriptor) -> DynamicMessage {
    option(&f.options(), &cx.ext.field)
        .unwrap_or_else(|| DynamicMessage::new(field_options_type(cx.ext)))
}

fn rule(cx: &Context, f: &FieldDescriptor) -> Option<DynamicMessage> {
    option_message(&field_opts(cx, f), "validate")
}

fn collect(cx: &Context, file: &FileDescriptor) -> Result<Vec<Plan>, String> {
    let mut out = Vec::new();
    for m in file.messages() {
        let Some(o) = option(&m.options(), &cx.ext.plan) else {
            continue;
        };
        let (mut argument, mut variants) = (None, Vec::new());
        for f in m.fields() {
            if f.containing_oneof()
                .is_some_and(|_| !f.field_descriptor_proto().proto3_optional())
            {
                let method = text(&field_opts(cx, &f), "plan_method");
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
                variants.push(Variant {
                    method,
                    field: f,
                    message: inner,
                });
            } else if matches!(f.kind(), Kind::String) && argument.is_none() {
                argument = Some(f);
            } else {
                return Err(format!("{}: unexpected field of a plan", f.full_name()));
            }
        }
        out.push(Plan {
            method: text(&o, "method"),
            mode: text(&o, "mode"),
            error: text(&o, "error_field"),
            message: m,
            argument,
            variants,
        });
    }
    Ok(out)
}

const HELPERS: &str = r#"
// parseIPv4 reads a dotted-quad IPv4 address as an unsigned integer; no leading zeros.
func parseIPv4(field, name, text string) (uint32, error) {
	bad := &ConfigError{Field: field, Problem: name + " must be an IPv4 address"}
	octets := strings.Split(text, ".")
	if len(octets) != 4 {
		return 0, bad
	}
	var value uint32
	for _, octet := range octets {
		if octet == "" || len(octet) > 3 || (len(octet) > 1 && octet[0] == '0') {
			return 0, bad
		}
		n := 0
		for _, c := range octet {
			if c < '0' || c > '9' {
				return 0, bad
			}
			n = n*10 + int(c-'0')
		}
		if n > 255 {
			return 0, bad
		}
		value = value<<8 | uint32(n)
	}
	return value, nil
}

// parseCIDR reads an IPv4 CIDR naming a host address: its address and the size of its subnet.
func parseCIDR(field, name, text string) (ip, size uint32, err error) {
	host, prefixText, found := strings.Cut(text, "/")
	if !found || len(prefixText) == 0 || len(prefixText) > 2 {
		return 0, 0, &ConfigError{Field: field, Problem: name + " must be an IPv4 CIDR like 192.168.50.10/24"}
	}
	prefix, err := strconv.Atoi(prefixText)
	if err != nil || prefixText[0] == '+' || prefixText[0] == '-' {
		return 0, 0, &ConfigError{Field: field, Problem: name + " must be an IPv4 CIDR like 192.168.50.10/24"}
	}
	if prefix < 1 || prefix > 30 {
		return 0, 0, &ConfigError{Field: field, Problem: name + " prefix must be from 1 to 30"}
	}
	if ip, err = parseIPv4(field, name, host); err != nil {
		return 0, 0, err
	}
	size = 1 << (32 - prefix)
	if ip%size == 0 || ip%size == size-1 {
		return 0, 0, &ConfigError{Field: field, Problem: name + " must be a host address of its subnet"}
	}
	return ip, size, nil
}

// ipv4List checks a list of IPv4 addresses and returns a copy.
func ipv4List(field, name string, list []string, limit int, distinct bool) ([]string, error) {
	if len(list) > limit {
		return nil, &ConfigError{Field: field, Problem: fmt.Sprintf("%s must be an array of at most %d addresses", name, limit)}
	}
	seen := make(map[uint32]bool, len(list))
	for _, entry := range list {
		n, err := parseIPv4(field, name, entry)
		if err != nil {
			return nil, err
		}
		if distinct && seen[n] {
			return nil, &ConfigError{Field: field, Problem: name + " addresses must be distinct"}
		}
		seen[n] = true
	}
	return append([]string(nil), list...), nil
}
"#;

/// The statements that check the options of one variant, in field order.
fn checks(
    cx: &Context,
    error: &str,
    v: &Variant,
) -> Result<(String, Vec<(String, String)>), String> {
    let mut out = String::new();
    let mut pairs = Vec::new();
    for f in v.message.fields() {
        let name = f.json_name();
        let go = exported(name);
        let Some(r) = rule(cx, &f) else {
            pairs.push((go.clone(), format!("o.{go}")));
            continue;
        };
        let format = text(&r, "format");
        let (field, label) = (quote(error), quote(name));
        match (format.as_str(), f.is_list()) {
            ("ipv4_cidr_host", false) => {
                out += &format!(
                    "ip, size, err := parseCIDR({field}, {label}, o.{go})\nif err != nil {{\n\treturn NetworkPlan{{}}, err\n}}\n"
                );
                pairs.push((go.clone(), format!("o.{go}")));
            }
            ("ipv4", false) => {
                let var = format!("{}IP", local(name));
                out += &format!(
                    "{var}, err := parseIPv4({field}, {label}, o.{go})\nif err != nil {{\n\treturn NetworkPlan{{}}, err\n}}\n"
                );
                let same = text(&r, "same_subnet_as");
                if !same.is_empty() {
                    out += &format!(
                        "if {var}/size != ip/size {{\n\treturn NetworkPlan{{}}, &ConfigError{{Field: {field}, Problem: {}}}\n}}\n",
                        quote(&format!("{name} must be on the {same} subnet"))
                    );
                }
                let differs = text(&r, "differs_from");
                if !differs.is_empty() {
                    out += &format!(
                        "if {var} == ip {{\n\treturn NetworkPlan{{}}, &ConfigError{{Field: {field}, Problem: {}}}\n}}\n",
                        quote(&format!("{name} must differ from the {differs}"))
                    );
                }
                pairs.push((go.clone(), format!("o.{go}")));
            }
            ("ipv4", true) => {
                let limit = number(&r, "max").unwrap_or(u64::from(u32::MAX));
                let distinct = flag(&r, "distinct");
                let var = local(name);
                out += &format!(
                    "{var}, err := ipv4List({field}, {label}, o.{go}, {limit}, {distinct})\nif err != nil {{\n\treturn NetworkPlan{{}}, err\n}}\n"
                );
                pairs.push((go.clone(), var));
            }
            ("", _) => pairs.push((go.clone(), format!("o.{go}"))),
            (other, _) => return Err(format!("{}: unknown format `{other}`", f.full_name())),
        }
    }
    Ok((out, pairs))
}

/// The capability a request that carries a plan message requires.
fn capability(
    pool: &DescriptorPool,
    cx: &Context,
    m: &MessageDescriptor,
) -> Result<String, String> {
    for request in pool.all_messages() {
        for f in request.fields() {
            if matches!(f.kind(), Kind::Message(k) if k.full_name() == m.full_name()) {
                let requires = text(&field_opts(cx, &f), "requires");
                if !requires.is_empty() {
                    return Ok(exported(&crate::core::camel(&requires)));
                }
            }
        }
    }
    Err(format!(
        "{}: no request field names the capability of the plan",
        m.full_name()
    ))
}

/// The Go plan constructors of `file`; `None` without any.
pub fn plans(pool: &DescriptorPool, file: &FileDescriptor) -> Result<Option<String>, String> {
    let ext = Extensions::new(pool)?;
    let cx = Context::new(&ext, file);
    let plans = collect(&cx, file)?;
    if plans.is_empty() {
        return Ok(None);
    }
    let first = option(&plans[0].message.options(), &ext.plan).ok_or("not a plan")?;
    let plan_type = text(&first, "plan_type");
    let error = plans[0].error.clone();
    // The union of what the plans carry.
    let mut members = vec![Member {
        doc: "// Mode is \"dhcp\", \"static\" or \"nat\".\n".into(),
        name: "Mode".into(),
        ty: "string".into(),
        tag: String::new(),
    }];
    let mut seen = vec!["Mode".to_owned()];
    for p in &plans {
        let fields = p
            .argument
            .iter()
            .cloned()
            .chain(p.variants.iter().flat_map(|v| v.message.fields()));
        for f in fields {
            let name = exported(f.json_name());
            if seen.contains(&name) {
                continue;
            }
            seen.push(name.clone());
            let ty = match (f.kind(), f.is_list()) {
                (Kind::String, false) => "string",
                (Kind::String, true) => "[]string",
                _ => return Err(format!("{}: a plan carries strings", f.full_name())),
            };
            members.push(Member {
                doc: cx.docs.go_comment(f.path(), ""),
                name,
                ty: ty.into(),
                tag: String::new(),
            });
        }
    }
    let mut out = struct_decl(
        &format!(
            "// {plan_type} describes how a machine attaches to a network. Make it with {}; nothing\n// happens until the machine starts, and the addressing is only requested: the machine's\n// network reports what the guest confirmed.\n",
            plans
                .iter()
                .map(|p| exported(&p.method))
                .collect::<Vec<_>>()
                .join(" or ")
        ),
        &plan_type,
        &members,
    );
    let mut helpers = false;
    let mut checked = String::new();
    for p in &plans {
        let doc = cx.docs.go_comment(p.message.path(), "");
        let method = exported(&p.method);
        if p.variants.is_empty() {
            out += &format!(
                "\n{doc}func {method}() {plan_type} {{\n\treturn {plan_type}{{Mode: {}}}\n}}\n",
                quote(&p.mode)
            );
            checked += &format!("\tcase {}:\n\t\treturn {method}(), nil\n", quote(&p.mode));
            continue;
        }
        let Some(argument) = &p.argument else {
            return Err(format!(
                "{}: a plan with members needs an argument",
                p.message.full_name()
            ));
        };
        let arg = argument.json_name();
        let arg_go = exported(arg);
        let arg_rule = rule(&cx, argument)
            .ok_or_else(|| format!("{}: needs validate", argument.full_name()))?;
        let plans_type = format!("{method}Plans");
        out += "\n";
        out += &struct_decl(
            &format!(
                "// {plans_type} makes the plans of one {}; the plan methods check the rest.\n",
                p.method
            ),
            &plans_type,
            &[
                Member {
                    doc: String::new(),
                    name: arg.to_owned(),
                    ty: "string".into(),
                    tag: String::new(),
                },
                Member {
                    doc: String::new(),
                    name: "err".into(),
                    ty: "error".into(),
                    tag: String::new(),
                },
            ],
        );
        out += &format!(
            "\n{doc}func {method}({arg} string) {plans_type} {{\n\tif {arg} != \"\" && !matches({}, {arg}) {{\n\t\treturn {plans_type}{{err: &ConfigError{{Field: {}, Problem: {}}}}}\n\t}}\n\treturn {plans_type}{{{arg}: {arg}}}\n}}\n",
            quote(&text(&arg_rule, "pattern")),
            quote(&p.error),
            quote(&text(&arg_rule, "reason"))
        );
        for v in &p.variants {
            let name = exported(&v.method);
            let vdoc = cx.docs.go_comment(v.message.path(), "");
            let vdoc = if vdoc.is_empty() {
                cx.docs.go_comment(v.field.path(), "")
            } else {
                vdoc
            };
            if v.message.fields().next().is_none() {
                out += &format!(
                    "\n{vdoc}func (p {plans_type}) {name}() ({plan_type}, error) {{\n\tif p.err != nil {{\n\t\treturn {plan_type}{{}}, p.err\n\t}}\n\treturn {plan_type}{{Mode: {}, {arg_go}: p.{arg}}}, nil\n}}\n",
                    quote(&v.method)
                );
                checked += &format!(
                    "\tcase {}:\n\t\treturn {method}(p.{arg_go}).{name}()\n",
                    quote(&v.method)
                );
                continue;
            }
            helpers = true;
            let options = exported(&crate::core::camel(&pb_snake(&v.message)));
            let (body, pairs) = checks(&cx, &p.error, v)?;
            let mut literal = vec![
                ("Mode".to_owned(), quote(&v.method)),
                (arg_go.clone(), format!("p.{arg}")),
            ];
            literal.extend(pairs);
            out += &struct_decl(
                &format!("\n{}", cx.docs.go_comment(v.message.path(), "")),
                &options,
                &v.message
                    .fields()
                    .map(|f| Member {
                        doc: cx.docs.go_comment(f.path(), ""),
                        name: exported(f.json_name()),
                        ty: if f.is_list() {
                            "[]string".into()
                        } else {
                            "string".into()
                        },
                        tag: String::new(),
                    })
                    .collect::<Vec<_>>(),
            );
            out += &format!(
                "\n{vdoc}func (p {plans_type}) {name}(o {options}) ({plan_type}, error) {{\n\tif p.err != nil {{\n\t\treturn {plan_type}{{}}, p.err\n\t}}\n{}\treturn {plan_type}{{\n{}\t}}, nil\n}}\n",
                indent(&body, 1),
                indent(&super::literal(&literal), 2)
            );
            let args: Vec<String> = v
                .message
                .fields()
                .map(|f| format!("{}: p.{}", exported(f.json_name()), exported(f.json_name())))
                .collect();
            checked += &format!(
                "\tcase {}:\n\t\treturn {method}(p.{arg_go}).{name}({options}{{{}}})\n",
                quote(&v.method),
                args.join(", ")
            );
        }
    }
    let cap = capability(pool, &cx, &plans[0].message)?;
    let nat = plans.iter().find(|p| p.variants.is_empty());
    let nat_cap = match nat {
        Some(p) => capability(pool, &cx, &p.message)?,
        None => String::new(),
    };
    out += &format!(
        "\n// checked rebuilds the plan through its constructor, so a plan made by hand is held to the same\n// rules.\nfunc (p {plan_type}) checked() ({plan_type}, error) {{\n\tswitch p.Mode {{\n{checked}\t}}\n\treturn {plan_type}{{}}, &ConfigError{{Field: {}, Problem: {}}}\n}}\n",
        quote(&error),
        quote(&format!(
            "must be a plan from {}",
            plans
                .iter()
                .map(|p| exported(&p.method))
                .collect::<Vec<_>>()
                .join(" or ")
        ))
    );
    // The wire form of the attachment fields of a request.
    let bridge = &plans[0].message;
    let nat_message = nat.map(|p| &p.message);
    let mut wire = format!(
        "\n// attachment is what the plan asks for, as the attachment fields of a request.\nfunc attachment(plan *{plan_type}) (*wire.{}, *wire.{}) {{\n\tswitch {{\n\tcase plan == nil:\n\t\treturn nil, nil\n",
        pb_message(bridge),
        nat_message.map_or("struct{}".to_owned(), pb_message)
    );
    if let Some(n) = nat_message {
        wire += &format!(
            "\tcase plan.Mode == {}:\n\t\treturn nil, &wire.{}{{}}\n",
            quote(
                &plans
                    .iter()
                    .find(|p| p.variants.is_empty())
                    .map(|p| p.mode.clone())
                    .unwrap_or_default()
            ),
            pb_message(n)
        );
    }
    let oneof = plans[0]
        .variants
        .first()
        .and_then(|v| v.field.containing_oneof())
        .ok_or("a plan with members needs a oneof")?;
    let argument = plans[0].argument.as_ref().ok_or("no plan argument")?;
    wire += &format!(
        "\t}}\n\tmessage := &wire.{}{{{}: plan.{}}}\n\tif plan.Mode == {} {{\n",
        pb_message(bridge),
        pb_field(argument.name()),
        exported(argument.json_name()),
        quote(&plans[0].variants[0].method)
    );
    let dhcp = &plans[0].variants[0];
    wire += &format!(
        "\t\tmessage.{} = &wire.{}_{}{{{}: &wire.{}{{}}}}\n\t\treturn message, nil\n\t}}\n",
        pb_field(oneof.name()),
        pb_message(bridge),
        pb_field(dhcp.field.name()),
        pb_field(dhcp.field.name()),
        pb_message(&dhcp.message)
    );
    for v in plans[0].variants.iter().skip(1) {
        let fields: Vec<String> = v
            .message
            .fields()
            .map(|f| format!("{}: plan.{}", pb_field(f.name()), exported(f.json_name())))
            .collect();
        wire += &format!(
            "\tmessage.{} = &wire.{}_{}{{{}: &wire.{}{{{}}}}}\n\treturn message, nil\n}}\n",
            pb_field(oneof.name()),
            pb_message(bridge),
            pb_field(v.field.name()),
            pb_field(v.field.name()),
            pb_message(&v.message),
            fields.join(", ")
        );
    }
    out += &wire;
    out += &format!(
        "\n// requireNetwork refuses a plan the host does not offer before any request.\nfunc requireNetwork(operation string, plan *{plan_type}, capabilities *HostCapabilities) error {{\n\tif plan == nil {{\n\t\treturn nil\n\t}}\n\toffered := capabilities.{cap}\n\tif plan.Mode == {} {{\n\t\toffered = capabilities.{}\n\t}}\n\tif !offered {{\n\t\treturn refuse(operation, codes.FailedPrecondition, KindUnsupportedCapability)\n\t}}\n\treturn nil\n}}\n",
        quote(
            &plans
                .iter()
                .find(|p| p.variants.is_empty())
                .map(|p| p.mode.clone())
                .unwrap_or_default()
        ),
        if nat_cap.is_empty() {
            cap.clone()
        } else {
            nat_cap
        }
    );
    if helpers {
        out += HELPERS;
    }
    Ok(Some(out))
}

/// The snake case of a message name's last word, for Go names: `StaticIpv4` is `static_ipv4`.
fn pb_snake(m: &MessageDescriptor) -> String {
    crate::core::upper_snake(m.name()).to_lowercase()
}
