//! The operations of the client and of the machine handle, from `(nestlet.method)`: argument
//! checks, the request the arguments fill, the capability gate and the call.

use std::collections::BTreeMap;

use prost_reflect::{
    DescriptorPool, DynamicMessage, FieldDescriptor, FileDescriptor, Kind, MessageDescriptor,
    MethodDescriptor,
};

use super::{Member, exported, indent, local, pb_field, pb_message, quote, struct_decl};
use crate::core::Context;
use crate::core::model::{
    Extensions, field_options_type, flag, number, option, option_message, text,
};

mod streams;

pub struct Client {
    pub ops: String,
    pub builder: Option<String>,
}

/// An argument after resolution.
#[derive(Clone)]
pub(super) struct Arg {
    pub name: String,
    pub kind: String,
    pub error_field: String,
    pub ty: String,
}

pub(super) fn args(o: &DynamicMessage) -> Vec<Arg> {
    let Some(list) = o.get_field_by_name("args") else {
        return Vec::new();
    };
    list.as_list()
        .map(|l| {
            l.iter()
                .filter_map(|v| v.as_message())
                .map(|a| {
                    let name = text(a, "name");
                    let error_field = match text(a, "error_field") {
                        e if e.is_empty() => name.clone(),
                        e => e,
                    };
                    Arg {
                        kind: text(a, "kind"),
                        ty: text(a, "type"),
                        name,
                        error_field,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn messages(o: Option<&DynamicMessage>, name: &str) -> Vec<DynamicMessage> {
    o.and_then(|o| o.get_field_by_name(name))
        .and_then(|v| v.as_list().map(<[_]>::to_vec))
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_message().cloned())
        .collect()
}

pub(super) fn field_opts(cx: &Context, f: &FieldDescriptor) -> DynamicMessage {
    option(&f.options(), &cx.ext.field)
        .unwrap_or_else(|| DynamicMessage::new(field_options_type(cx.ext)))
}

/// The pattern a text or reference argument must match, from the request field it fills.
fn shape(request: &MessageDescriptor, cx: &Context, from: &str) -> Option<(String, String)> {
    request.fields().find_map(|f| {
        let opts = field_opts(cx, &f);
        if text(&opts, "from") != from {
            return None;
        }
        let v = option_message(&opts, "validate")?;
        let pattern = text(&v, "pattern");
        (!pattern.is_empty()).then(|| (pattern, text(&v, "reason")))
    })
}

/// A member of an options type.
#[derive(Clone)]
pub(super) struct Option_ {
    pub name: String,
    pub ty: String,
    pub doc: String,
}

/// The members of the options type an argument names: the request fields it fills.
pub(super) fn option_members(
    cx: &Context,
    request: &MessageDescriptor,
) -> Result<Vec<Option_>, String> {
    let mut members = Vec::new();
    for f in request.fields() {
        let opts = field_opts(cx, &f);
        let Some(member) = text(&opts, "from")
            .strip_prefix("options.")
            .map(str::to_owned)
        else {
            continue;
        };
        let ty = match (f.kind(), plan_of(cx, &f)) {
            (_, Some(_)) => "*NetworkPlan".to_owned(),
            (Kind::String, _) => "string".to_owned(),
            (Kind::Uint32, _) => "uint32".to_owned(),
            (Kind::Int32, _) => "int32".to_owned(),
            (Kind::Uint64, _) => "uint64".to_owned(),
            _ => return Err(format!("{}: unsupported option type", f.full_name())),
        };
        let doc = cx.docs.go_comment(f.path(), "");
        members.push(Option_ {
            name: exported(&member),
            ty,
            doc,
        });
        if let Some(alt) = option_message(&opts, "alt") {
            members.push(Option_ {
                name: exported(&text(&alt, "name")),
                ty: "uint64".to_owned(),
                doc: format!(
                    "// {} is like {} but as a size in bytes, rounded up to whole MiB; not\n// combinable with it.\n",
                    exported(&text(&alt, "name")),
                    exported(&member)
                ),
            });
        }
    }
    Ok(members)
}

/// The plan type a field of a request takes, when its message is a plan.
fn plan_of(cx: &Context, f: &FieldDescriptor) -> Option<String> {
    let Kind::Message(m) = f.kind() else {
        return None;
    };
    option(&m.options(), &cx.ext.plan).map(|o| text(&o, "plan_type"))
}

fn lower_first(name: &str) -> String {
    let mut c = name.chars();
    c.next()
        .map(|f| f.to_lowercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// A wire message type or field `(nestlet.method)` knows by name: the Go expression of an RPC.
pub(super) fn rpc(method: &MethodDescriptor) -> String {
    method.name().to_owned()
}

/// The time the SDK waits for the host.
pub(super) fn deadline(o: &DynamicMessage, request: &str) -> String {
    let d = option_message(o, "deadline");
    let base = d
        .as_ref()
        .and_then(|d| number(d, "base_ms"))
        .filter(|b| *b > 0)
        .unwrap_or(5_000);
    let Some(d) = d else {
        return format!("{base}*time.Millisecond");
    };
    let extend = text(&d, "extend");
    if extend.is_empty() {
        return format!("{base}*time.Millisecond");
    }
    let grace = number(&d, "grace_ms").unwrap_or(0);
    format!(
        "deadlineOf({base}, {request}.Get{}(), {grace}, {})",
        pb_field(&extend),
        flag(&d, "field_or_base")
    )
}

pub(super) fn go_type_of_kind(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "text" => "string",
        "byte_size" => "uint64",
        "volume" => "VolumeRef",
        "snapshot" => "SnapshotRef",
        "image" => "ImageRef",
        "machine" => "MachineRef",
        "command" => "Command",
        _ => return None,
    })
}

/// What an operation returns.
#[derive(Clone, PartialEq)]
enum Ret {
    Void,
    Machine,
    Model(String),
    List(String),
}

impl Ret {
    fn go(&self) -> String {
        match self {
            Ret::Void => "error".into(),
            Ret::Machine => "(*Machine, error)".into(),
            Ret::Model(n) => format!("(*{n}, error)"),
            Ret::List(n) => format!("([]{n}, error)"),
        }
    }

    /// `return <zero>, <err>`.
    fn fail(&self, err: &str) -> String {
        match self {
            Ret::Void => format!("return {err}"),
            _ => format!("return nil, {err}"),
        }
    }
}

/// One operation resolved from a method: the function text and what delegates to it.
struct Op {
    /// Receiver and name, e.g. `(c *Client) OpenDisk`.
    code: String,
    /// The handle method that forwards to a client operation, when the method has `on_handle`.
    delegate: Option<String>,
    options: Vec<(String, Vec<Option_>)>,
}

/// The name of an argument as a Go parameter.
fn param(a: &Arg) -> String {
    local(&a.name)
}

/// The statements and values an argument yields.
struct Prepared {
    params: Vec<String>,
    body: String,
}

fn prepare(
    cx: &Context,
    request: &MessageDescriptor,
    a: &Arg,
    ret: &Ret,
    options: &mut Vec<(String, Vec<Option_>)>,
) -> Result<Prepared, String> {
    let p = param(a);
    let field = quote(&a.error_field);
    let check = |call: String| {
        format!(
            "if err := {call}; err != nil {{\n\t{}\n}}\n",
            ret.fail("err")
        )
    };
    let mut out = Prepared {
        params: Vec::new(),
        body: String::new(),
    };
    match a.kind.as_str() {
        "text" => {
            out.params.push(format!("{p} string"));
            let (pattern, reason) = shape(request, cx, &a.name).unwrap_or_default();
            out.body += &check(format!(
                "checkText({field}, {p}, {}, {})",
                quote(&pattern),
                quote(&reason)
            ));
        }
        "byte_size" => out.params.push(format!("{p} uint64")),
        kind @ ("volume" | "snapshot") => {
            let model = exported(kind);
            out.params.push(format!("{p} {model}Ref"));
            let (pattern, _) = shape(request, cx, &format!("{}.name", a.name)).unwrap_or_default();
            out.body += &format!(
                "var {p}Name, {p}ID string\nif {p} != nil {{\n\t{p}Name, {p}ID = {p}.{kind}Target()\n}}\n"
            );
            out.body += &check(format!(
                "checkReference({field}, {}, {p}Name, {})",
                quote(&model),
                quote(&pattern)
            ));
        }
        "image" => {
            out.params.push(format!("{p} ImageRef"));
            out.body += &format!(
                "{p}Host, {p}Reference, err := imageParts({field}, {p})\nif err != nil {{\n\t{}\n}}\n",
                ret.fail("err")
            );
        }
        "machine" => {
            out.params.push(format!("{p} MachineRef"));
            out.body += &format!(
                "{p}ID, {p}State, err := machineTarget({field}, {p})\nif err != nil {{\n\t{}\n}}\n",
                ret.fail("err")
            );
        }
        "command" => {
            out.params.push(format!("{p} Command"));
            out.body += &format!(
                "{p}Argv, {p}Shell, err := {p}.parts({field})\nif err != nil {{\n\t{}\n}}\n",
                ret.fail("err")
            );
        }
        "options" => {
            let members = option_members(cx, request)?;
            if !members.is_empty() {
                out.params.push(format!("{p} *{}", a.ty));
                out.body += &format!("if {p} == nil {{\n\t{p} = &{}{{}}\n}}\n", a.ty);
                options.push((a.ty.clone(), members));
            }
        }
        "cancel" => {}
        other => return Err(format!("argument `{}`: unknown kind `{other}`", a.name)),
    }
    Ok(out)
}

/// The Go value a request field takes from its `from` annotation.
fn source(
    cx: &Context,
    f: &FieldDescriptor,
    from: &str,
    arguments: &[Arg],
    body: &mut String,
    ret: &Ret,
    bound: bool,
) -> Result<String, String> {
    if from == "uuid" {
        return Ok("newRequestID()".into());
    }
    if from == "id" {
        return Ok(if bound { "m.id".into() } else { "id".into() });
    }
    if let Some(member) = from.strip_prefix("options.") {
        let opts = arguments
            .iter()
            .find(|a| a.kind == "options")
            .map(param)
            .unwrap_or_else(|| "options".into());
        let value = format!("{opts}.{}", exported(member));
        let o = field_opts(cx, f);
        let v = option_message(&o, "validate");
        let name = quote(member);
        let temp = format!("{}Value", local(member));
        if matches!(f.kind(), Kind::String) {
            let pattern = v.as_ref().map(|v| text(v, "pattern")).unwrap_or_default();
            if pattern.is_empty() {
                return Ok(value);
            }
            let reason = match v.as_ref().map(|v| text(v, "reason")) {
                Some(r) if !r.is_empty() => r,
                _ => "must be a non-empty string".to_owned(),
            };
            *body += &format!(
                "if {value} != \"\" && !matches({}, {value}) {{\n\t{}\n}}\n",
                quote(&pattern),
                ret.fail(&format!(
                    "&ConfigError{{Field: {name}, Problem: {}}}",
                    quote(&reason)
                ))
            );
            return Ok(value);
        }
        let max = v
            .as_ref()
            .and_then(|v| number(v, "max"))
            .unwrap_or(u64::from(u32::MAX));
        let alt = option_message(&o, "alt").map(|a| exported(&text(&a, "name")));
        let mut expr = value.clone();
        if max < u64::from(u32::MAX) {
            let reason = v.as_ref().map(|v| text(v, "reason")).unwrap_or_default();
            *body += &format!(
                "if {value} > {max} {{\n\t{}\n}}\n",
                ret.fail(&format!(
                    "&ConfigError{{Field: {name}, Problem: {}}}",
                    quote(&reason)
                ))
            );
        }
        if let Some(alt) = alt {
            let alt_name = quote(&lower_first(&alt));
            *body += &format!(
                "{temp} := {value}\nif options.{alt} != 0 {{\n\tif {value} != 0 {{\n\t\t{}\n\t}}\n\tmib, err := mebibytes({alt_name}, options.{alt})\n\tif err != nil {{\n\t\t{}\n\t}}\n\t{temp} = mib\n}}\n",
                ret.fail(&format!(
                    "&ConfigError{{Field: {alt_name}, Problem: {}}}",
                    quote(&format!("cannot be combined with {member}"))
                )),
                ret.fail("err")
            );
            expr = temp;
        }
        return Ok(expr);
    }
    let (arg_name, part) = match from.split_once('.') {
        Some((a, p)) => (a, Some(p)),
        None => (from, None),
    };
    let arg = arguments
        .iter()
        .find(|a| a.name == arg_name)
        .ok_or_else(|| format!("{}: from `{from}` names no argument", f.full_name()))?;
    let p = param(arg);
    Ok(match (arg.kind.as_str(), part) {
        ("text" | "byte_size", None) => p,
        ("machine", None) => format!("{p}ID"),
        ("volume" | "snapshot", Some("name")) => format!("{p}Name"),
        ("volume" | "snapshot", Some("id")) => format!("{p}ID"),
        ("image", Some("hostId")) => format!("{p}Host"),
        ("image", Some("reference")) => format!("{p}Reference"),
        ("image", None) => format!("&wire.ImageRef{{HostId: {p}Host, Reference: {p}Reference}}"),
        ("command", Some("argv")) => format!("{p}Argv"),
        ("command", Some("shell")) => format!("{p}Shell"),
        _ => return Err(format!("{}: unsupported from `{from}`", f.full_name())),
    })
}

/// `func(h *HostCapabilities) bool { return h.X }`
fn capability(requires: &str) -> String {
    format!(
        "func(h *HostCapabilities) bool {{ return h.{} }}",
        exported(&crate::core::camel(requires))
    )
}

fn unary(cx: &Context, method: &MethodDescriptor, o: &DynamicMessage) -> Result<Op, String> {
    let bound = option_message(o, "bound");
    let is_bound = bound.is_some();
    let label = bound
        .as_ref()
        .map_or_else(|| text(o, "client"), |b| text(b, "name"));
    // Errors name the operation as the host does.
    let name = if is_bound {
        text(o, "operation")
    } else {
        label.clone()
    };
    let adopts_in_place = bound.as_ref().is_some_and(|b| flag(b, "adopt"));
    let once = bound.as_ref().is_some_and(|b| flag(b, "once"));
    let request = method.input();
    let output = method.output();
    let arguments = args(o);
    let unwrap = text(o, "unwrap");
    let adopt = text(o, "adopt");
    let paginate = flag(o, "paginate");
    if paginate
        && (unwrap.is_empty()
            || request.get_field_by_name("page_token").is_none()
            || output.get_field_by_name("next_page_token").is_none())
    {
        return Err(format!(
            "{}: paginate needs unwrap, `page_token` and `next_page_token`",
            method.full_name()
        ));
    }
    let wrapped = output.get_field_by_name("machine").is_some();
    let ret =
        if adopts_in_place {
            Ret::Void
        } else if !adopt.is_empty() {
            Ret::Machine
        } else if unwrap.is_empty() {
            Ret::Model(cx.model_name(&output).ok_or_else(|| {
                format!("{}: the reply is not a (nestlet.model)", method.full_name())
            })?)
        } else {
            let list = output.get_field_by_name(&unwrap).ok_or_else(|| {
                format!("{}: unwrap `{unwrap}` is not a field", method.full_name())
            })?;
            let Kind::Message(item) = list.kind() else {
                return Err(format!(
                    "{}: unwrap needs a repeated message",
                    method.full_name()
                ));
            };
            Ret::List(cx.model_name(&item).unwrap_or_default())
        };
    let mut options = Vec::new();
    let mut params = vec!["ctx context.Context".to_owned()];
    let mut body = String::new();
    if is_bound {
        body += "c := m.client\n";
    }
    for a in &arguments {
        let prepared = prepare(cx, &request, a, &ret, &mut options)?;
        params.extend(prepared.params);
        body += &prepared.body;
    }
    // The request.
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut plan = None;
    let mut statements = String::new();
    for f in request.fields() {
        let opts = field_opts(cx, &f);
        let from = text(&opts, "from");
        if plan_of(cx, &f).is_some()
            && let Some(member) = from.strip_prefix("options.")
        {
            let opts_name = arguments
                .iter()
                .find(|a| a.kind == "options")
                .map(param)
                .ok_or("a plan option needs an options argument")?;
            statements += &format!(
                "var planValue *NetworkPlan\nif {opts_name}.{} != nil {{\n\tchecked, err := {opts_name}.{}.checked()\n\tif err != nil {{\n\t\t{}\n\t}}\n\tplanValue = &checked\n}}\nnetwork, nat := attachment(planValue)\n",
                exported(member),
                exported(member),
                ret.fail("err")
            );
            pairs.push((pb_field(f.name()), "network".into()));
            plan = Some(());
            continue;
        }
        if !from.is_empty() {
            let value = source(cx, &f, &from, &arguments, &mut statements, &ret, is_bound)?;
            pairs.push((pb_field(f.name()), value));
        }
    }
    if plan.is_some() && request.get_field_by_name("nat").is_some() {
        pairs.push(("Nat".into(), "nat".into()));
    }
    body += &statements;
    body += &if pairs.is_empty() {
        format!("req := &wire.{}{{}}\n", pb_message(&request))
    } else {
        format!(
            "req := &wire.{}{{\n{}}}\n",
            pb_message(&request),
            indent(&super::literal(&pairs), 1)
        )
    };
    // The state of a machine given by handle.
    for a in arguments.iter().filter(|a| a.kind == "machine") {
        let p = param(a);
        body += &format!(
            "if {p}State != \"\" && {p}State != MachineStateRunning {{\n\t{}\n}}\n",
            ret.fail(&format!(
                "refuse({}, codes.FailedPrecondition, KindFailedPrecondition)",
                quote(&name)
            ))
        );
    }
    let requires = text(o, "requires");
    let image = arguments.iter().find(|a| a.kind == "image");
    let permitted: Vec<(FieldDescriptor, String)> = request
        .fields()
        .filter_map(|f| {
            let list = text(&field_opts(cx, &f), "permitted_by");
            (!list.is_empty()).then_some((f, list))
        })
        .collect();
    let needs_capabilities = image.is_some() || plan.is_some() || !permitted.is_empty();
    if !requires.is_empty() && !is_bound {
        let refusal = match text(o, "refusal").as_str() {
            "" => "\"\"".to_owned(),
            kind => format!("Kind{}", super::member(kind)),
        };
        let call = format!(
            "c.gate(ctx, {}, {}, {refusal})",
            quote(&name),
            capability(&requires)
        );
        body += &if needs_capabilities {
            format!(
                "capabilities, err := {call}\nif err != nil {{\n\t{}\n}}\n",
                ret.fail("err")
            )
        } else {
            format!(
                "if _, err := {call}; err != nil {{\n\t{}\n}}\n",
                ret.fail("err")
            )
        };
    } else if needs_capabilities && !is_bound {
        return Err(format!(
            "{}: a capability check needs `requires`",
            method.full_name()
        ));
    }
    if plan.is_some() {
        body += &format!(
            "if err := requireNetwork({}, planValue, capabilities); err != nil {{\n\t{}\n}}\n",
            quote(&name),
            ret.fail("err")
        );
    }
    if let Some(a) = image {
        let p = param(a);
        body += &format!(
            "if {p}Host != \"\" && {p}Host != capabilities.HostID {{\n\t{}\n}}\n",
            ret.fail("&ConfigError{Field: \"image\", Problem: \"was issued by another host\"}")
        );
    }
    for (f, list) in &permitted {
        let from = text(&field_opts(cx, f), "from");
        let value = source(cx, f, &from, &arguments, &mut String::new(), &ret, is_bound)?;
        body += &format!(
            "if !slices.Contains(capabilities.{}, registryOf({value})) {{\n\t{}\n}}\n",
            exported(&crate::core::camel(list)),
            ret.fail(&format!(
                "refuse({}, codes.PermissionDenied, KindRegistryNotPermitted)",
                quote(&name)
            ))
        );
    }
    // The call.
    let rpc = rpc(method);
    let dl = deadline(o, "req");
    let replayed = flag(o, "idempotent") && bound.as_ref().is_none_or(|b| flag(b, "replay"));
    let reply_ty = format!("*wire.{}", pb_message(&output));
    let ctx_for_failure = "ctx";
    let call = if replayed {
        format!(
            "reply, err := replayed(ctx, func() ({reply_ty}, error) {{\n\tcallCtx, cancel := context.WithTimeout(ctx, {dl})\n\tdefer cancel()\n\treply, err := c.wire.{rpc}(callCtx, req)\n\treturn reply, failure({ctx_for_failure}, {}, err)\n}})\nif err != nil {{\n\t{}\n}}\n",
            quote(&name),
            ret.fail("err")
        )
    } else {
        format!(
            "callCtx, cancel := context.WithTimeout(ctx, {dl})\ndefer cancel()\nreply, err := c.wire.{rpc}(callCtx, req)\nif err := failure({ctx_for_failure}, {}, err); err != nil {{\n\t{}\n}}\n",
            quote(&name),
            ret.fail("err")
        )
    };
    if paginate {
        let Ret::List(n) = &ret else {
            return Err(format!("{}: paginate needs unwrap", method.full_name()));
        };
        // Every page's own deadline; the walk ends on an empty token, and a token seen twice
        // would never end.
        body += &format!(
            "items := make([]{n}, 0)\nseen := map[string]struct{{}}{{}}\nfor {{\n\tcallCtx, cancel := context.WithTimeout(ctx, {dl})\n\treply, err := c.wire.{rpc}(callCtx, req)\n\tcancel()\n\tif err := failure(ctx, {}, err); err != nil {{\n\t\t{}\n\t}}\n\tfor _, entry := range reply.Get{}() {{\n\t\tconverted, err := {}FromWire(entry)\n\t\tif err != nil {{\n\t\t\treturn nil, err\n\t\t}}\n\t\titems = append(items, *converted)\n\t}}\n\treq.PageToken = reply.GetNextPageToken()\n\tif req.PageToken == \"\" {{\n\t\treturn items, nil\n\t}}\n\tif _, repeated := seen[req.PageToken]; repeated {{\n\t\treturn nil, invalidReply(\"page token\")\n\t}}\n\tseen[req.PageToken] = struct{{}}{{}}\n}}\n",
            quote(&name),
            ret.fail("err"),
            pb_field(&unwrap),
            local(n)
        );
    } else {
        body += &call;
    }
    // The result.
    let item = |n: &str| format!("{}FromWire", local(n));
    let result = if paginate {
        String::new()
    } else {
        match &ret {
        Ret::Machine if !wrapped => "state, err := machineReplyFromWire(reply, \"\")\nif err != nil {\n\treturn nil, err\n}\nreturn c.adopt(state, nil), nil\n".to_owned(),
        Ret::Machine => format!(
            "state, err := machineReplyFromWire(reply.GetMachine(), \"\")\nif err != nil {{\n\treturn nil, err\n}}\nreport, err := {}(reply)\nif err != nil {{\n\treturn nil, err\n}}\nreturn c.adopt(state, report), nil\n",
            item(&cx.model_name(&output).unwrap_or_default())
        ),
        Ret::Void => "state, err := machineReplyFromWire(reply, m.id)\nif err != nil {\n\treturn err\n}\nm.take(state)\nreturn nil\n".to_owned(),
        Ret::Model(n) => {
            let refresh = bound
                .as_ref()
                .map(|b| text(b, "refresh_after"))
                .unwrap_or_default();
            if refresh.is_empty() {
                format!("return {}(reply)\n", item(n))
            } else {
                let again = method
                    .parent_service()
                    .methods()
                    .find(|m| m.name() == refresh)
                    .ok_or("refresh_after names no method")?;
                let again_request = pb_message(&again.input());
                let again_deadline = option(&again.options(), &cx.ext.method).map_or_else(
                    || "5000*time.Millisecond".to_owned(),
                    |o| deadline(&o, "nil"),
                );
                format!(
                    "result, err := {}(reply)\nif err != nil {{\n\treturn nil, err\n}}\n// The result exists already; a failed read must not hide it.\nagainCtx, againCancel := context.WithTimeout(ctx, {again_deadline})\ndefer againCancel()\nif again, err := c.wire.{refresh}(againCtx, &wire.{again_request}{{MachineId: m.id}}); err == nil {{\n\tif state, err := machineReplyFromWire(again, m.id); err == nil {{\n\t\tm.take(state)\n\t}}\n}}\nreturn result, nil\n",
                    item(n)
                )
            }
        }
        Ret::List(n) => format!(
            "items := make([]{n}, 0, len(reply.Get{}()))\nfor _, entry := range reply.Get{}() {{\n\tconverted, err := {}(entry)\n\tif err != nil {{\n\t\treturn nil, err\n\t}}\n\titems = append(items, *converted)\n}}\nreturn items, nil\n",
            pb_field(&unwrap),
            pb_field(&unwrap),
            item(n)
        ),
    }
    };
    body += &result;
    if once {
        let flight = format!("{}Flight", lower_first(&label));
        // The outcome is shared and the call outlives the caller's cancellation: the client closing
        // is when machines get destroyed.
        body = format!(
            "if m.destroyed() {{\n\treturn nil\n}}\nreturn m.{flight}.do(func() error {{\n\tctx := context.WithoutCancel(ctx)\n{}}})\n",
            indent(&body, 1)
        );
    }
    let doc = cx.docs.go_comment(method.path(), "");
    let go_name = exported(&label);
    let receiver = if is_bound {
        "(m *Machine)"
    } else {
        "(c *Client)"
    };
    let code = format!(
        "\n{doc}func {receiver} {go_name}({}) {} {{\n{}}}\n",
        params.join(", "),
        ret.go(),
        indent(&body, 1)
    );
    let delegate = (!text(o, "on_handle").is_empty()).then(|| {
        let forwarded: Vec<String> = arguments
            .iter()
            .skip(1)
            .filter(|a| go_type_of_kind(&a.kind).is_some() || a.kind == "options")
            .map(param)
            .collect();
        let signature: Vec<String> = params
            .iter()
            .enumerate()
            .filter(|(i, p)| {
                // The machine argument is the handle itself.
                *i != 1 || !p.ends_with("MachineRef")
            })
            .map(|(_, p)| p.clone())
            .collect();
        let call = std::iter::once("ctx".to_owned())
            .chain(std::iter::once("m".to_owned()))
            .chain(forwarded)
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "\n{doc}func (m *Machine) {}({}) {} {{\n\treturn m.client.{go_name}({call})\n}}\n",
            exported(&text(o, "on_handle")),
            signature.join(", "),
            ret.go()
        )
    });
    Ok(Op {
        code,
        delegate,
        options,
    })
}

/// The Go declaration of an options type.
fn options_type(name: &str, members: &[Option_]) -> String {
    let members: Vec<Member> = members
        .iter()
        .map(|m| Member {
            doc: m.doc.clone(),
            name: m.name.clone(),
            ty: m.ty.clone(),
            tag: String::new(),
        })
        .collect();
    let doc = format!(
        "// {name} are the optional arguments of an operation; the zero value of a member\n// selects its default.\n"
    );
    struct_decl(&doc, name, &members)
}

pub fn client(pool: &DescriptorPool, file: &FileDescriptor) -> Result<Option<Client>, String> {
    let ext = Extensions::new(pool)?;
    let cx = Context::new(&ext, file);
    let mut code = String::new();
    let mut options: BTreeMap<String, Vec<Option_>> = BTreeMap::new();
    let mut builder = None;
    let mut files = String::new();
    let mut produced = false;
    for service in file.services() {
        for method in service.methods() {
            let Some(o) = option(&method.options(), &ext.method) else {
                continue;
            };
            if !text(&o, "builder").is_empty() {
                builder = Some(builder::build(&cx, &method, &o)?);
                produced = true;
            }
            if flag(&o, "memoize") {
                code += &negotiate(&cx, &method, &o)?;
                produced = true;
            }
            for s in messages(Some(&o), "streams") {
                let built = streams::build(&cx, &method, &o, &s)?;
                if built.group.is_empty() {
                    code += &built.code;
                } else {
                    files += &built.code;
                }
                if let Some((name, members)) = built.options {
                    options.insert(name, members);
                }
                produced = true;
            }
            if option_message(&o, "bound").is_some() || !text(&o, "client").is_empty() {
                let op = unary(&cx, &method, &o)?;
                code += &op.code;
                if let Some(d) = op.delegate {
                    code += &d;
                }
                for (name, members) in op.options {
                    options.insert(name, members);
                }
                produced = true;
            }
        }
    }
    if !produced {
        return Ok(None);
    }
    let mut out = String::new();
    for (name, members) in &options {
        out += &options_type(name, members);
        out += "\n";
    }
    if !files.is_empty() {
        out += "// MachineFiles moves files in and out of a running machine.\ntype MachineFiles struct{ m *Machine }\n\n// Files returns the file operations of the machine.\nfunc (m *Machine) Files() MachineFiles { return MachineFiles{m} }\n";
        out += &files;
    }
    out += &code;
    Ok(Some(Client { ops: out, builder }))
}

fn negotiate(
    cx: &Context,
    method: &MethodDescriptor,
    o: &DynamicMessage,
) -> Result<String, String> {
    let model = cx
        .model_name(&method.output())
        .ok_or("negotiate has no model")?;
    let doc = cx.docs.go_comment(method.path(), "");
    let go = exported(&text(o, "operation"));
    Ok(format!(
        "\n{doc}func (c *Client) {go}(ctx context.Context) (*{model}, error) {{\n\treturn c.negotiated.get(func() (*{model}, error) {{\n\t\tcallCtx, cancel := context.WithTimeout(ctx, {})\n\t\tdefer cancel()\n\t\treply, err := c.wire.{}(callCtx, &wire.{}{{}})\n\t\tif err := failure(ctx, {}, err); err != nil {{\n\t\t\treturn nil, err\n\t\t}}\n\t\treturn {}FromWire(reply)\n\t}})\n}}\n",
        deadline(o, "nil"),
        rpc(method),
        pb_message(&method.input()),
        quote(&text(o, "operation")),
        local(&model)
    ))
}

mod builder;
