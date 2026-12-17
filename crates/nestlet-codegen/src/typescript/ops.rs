//! Resolves the unary RPCs annotated `client: true` into the SDK client's operations: argument
//! checks, the request the arguments fill, the capability gate and the call.

use prost_reflect::{
    DescriptorPool, DynamicMessage, FieldDescriptor, FileDescriptor, Kind, MessageDescriptor,
};
use serde::Serialize;

use crate::core::model::number;
use crate::core::model::{Extensions, flag, js_regex, option, option_message, text};
use crate::core::{Context, camel, field_opts};

mod options;
mod streams;
mod support;
use options::collect_options;
pub use options::{OptionType, builder_types, option_types};
use support::*;

mod builder;

#[derive(Serialize)]
pub struct Client {
    pub source: String,
    pub imports: String,
    pub support: String,
    pub adopts: bool,
    pub prelude: String,
    pub ops: Vec<Op>,
    /// The byte size codec, when the operations take sizes.
    pub size_file: Option<String>,
    /// Operations on one resource of the machines service, bound to a handle.
    pub calls: Vec<Op>,
    pub call_state: Vec<String>,
    /// Handle operations in named groups, such as `files`.
    pub call_groups: Vec<(String, Vec<Op>)>,
    /// An operation of the handle checks a capability.
    pub call_gate: bool,
    /// The public types of the operations: the client, the handle and its groups.
    pub api_file: String,
    /// Keeps the capabilities the host reported for the connection.
    pub negotiator: Option<String>,
    /// The hand-written families whose operations are spread into the operations object.
    pub hand: Vec<String>,
    /// Every operation of the handle is written by hand: no `machineCalls` is emitted.
    pub hand_calls: bool,
}

#[derive(Serialize, Clone)]
pub struct Op {
    pub doc: String,
    pub name: String,
    pub params: String,
    pub ret: String,
    pub body: Vec<String>,
    /// Not a promise: the operation returns its value at once.
    pub sync: bool,
    /// Declarations the operation keeps between calls, placed before the operations.
    pub state: Vec<String>,
    /// Member of a named group of the handle, such as `files`.
    pub group: Option<String>,
    /// The operation checks a capability through `gate`.
    pub gated: bool,
    /// Name the machine handle offers this client operation under; empty when it does not.
    pub on_handle: String,
    /// Not part of the public types.
    pub hidden: bool,
    /// Written by hand in `src/machine`: kept in the public types, not emitted as a body.
    pub hand: bool,
}

/// A family of client operations the TypeScript SDK writes by hand in `src/machine/<module>.ts`
/// (task 3.1 of `retire-nestlet-codegen`): the emitter keeps their public types and spreads
/// `factory(args)` into the operations. Go still generates them.
struct Hand {
    ops: &'static [&'static str],
    factory: &'static str,
    module: &'static str,
    args: &'static str,
}

const HAND_WRITTEN: &[Hand] = &[
    Hand {
        ops: &["createVolume", "openVolume", "removeVolume"],
        factory: "volumeOperations",
        module: "volumes",
        args: "t, gate",
    },
    Hand {
        ops: &["snapshot", "openSnapshot", "removeSnapshot", "restore"],
        factory: "snapshotOperations",
        module: "snapshots",
        args: "t, gate, hooks",
    },
    Hand {
        ops: &[
            "loadImage",
            "saveImage",
            "listImages",
            "inspectImage",
            "tagImage",
            "removeImage",
            "pullImage",
            "pruneImages",
        ],
        factory: "imageOperations",
        module: "images",
        args: "t, gate",
    },
    Hand {
        ops: &["openDisk"],
        factory: "diskOperations",
        module: "disks",
        args: "t, gate",
    },
    Hand {
        ops: &["listMachines", "fork", "commitMachine"],
        factory: "inventoryOperations",
        module: "inventory",
        args: "t, gate, hooks",
    },
    Hand {
        ops: &["uploadBuild"],
        factory: "buildOperations",
        module: "build/upload",
        args: "t",
    },
    Hand {
        ops: &["builder"],
        factory: "startBuilder",
        module: "start",
        args: "t, gate, hooks",
    },
];

/// Whether the whole client layer of this file (operations, public types, builder, size codec,
/// negotiator) is written by hand in `src/machine`: the machines service's.
pub fn is_hand_client(file: &FileDescriptor) -> bool {
    file.name() == "nestlet/machines/v1/machines.proto"
}

/// Whether the fluent builder of this file is written by hand: the machines service's `start`
/// (`src/machine/start.ts`); another service's builder is still generated.
fn hand_builder(file: &FileDescriptor) -> bool {
    is_hand("builder") && file.name() == "nestlet/machines/v1/machines.proto"
}

/// Whether the client operation `name` is written by hand.
fn is_hand(name: &str) -> bool {
    HAND_WRITTEN.iter().any(|h| h.ops.contains(&name))
}

/// The machine handle's operations the TypeScript SDK writes by hand in `src/machine/calls.ts`
/// (task 3.2 of `retire-nestlet-codegen`); the emitter keeps their public types only.
const HAND_CALLS: &[&str] = &[
    "refresh",
    "exec",
    "stop",
    "seal",
    "destroy",
    "restart",
    "files.read",
    "files.write",
    "files.upload",
];

/// Whether the handle operation `name` is written by hand.
fn is_hand_call(name: &str) -> bool {
    HAND_CALLS.contains(&name)
}

/// An argument after resolution.
struct Arg {
    name: String,
    kind: String,
    error_field: String,
    ty: String,
    cancel: bool,
}

fn args(o: &DynamicMessage) -> Vec<Arg> {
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
                        cancel: flag(a, "cancel"),
                        name,
                        error_field,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn ts_param(a: &Arg) -> Result<String, String> {
    let ty = match a.kind.as_str() {
        "text" => "string",
        "byte_size" => "ByteSize",
        "volume" => "Volume | string",
        "snapshot" => "Snapshot | string",
        "image" => "Image | string",
        "machine" => "Machine | string",
        "command" => "readonly string[] | string",
        "options" | "cancel" => return Ok(format!("{}: {} = {{}}", a.name, a.ty)),
        other => return Err(format!("argument `{}`: unknown kind `{other}`", a.name)),
    };
    Ok(format!("{}: {ty}", a.name))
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

fn conversion(
    cx: &Context,
    request: &MessageDescriptor,
    a: &Arg,
    uses: &mut Uses,
) -> Result<String, String> {
    let field = format!("{:?}", a.error_field);
    Ok(match a.kind.as_str() {
        "text" => {
            uses.text = true;
            match shape(request, cx, &a.name) {
                Some((pattern, reason)) => {
                    format!(
                        "text({field}, {}, {}, {reason:?})",
                        a.name,
                        js_regex(&pattern)
                    )
                }
                None => format!("text({field}, {})", a.name),
            }
        }
        "byte_size" => {
            uses.size = true;
            format!("size64({field}, {})", a.name)
        }
        "image" => {
            uses.image = true;
            format!("imageTarget({field}, {})", a.name)
        }
        "machine" => {
            uses.machine = true;
            format!("sourceId({field}, {})", a.name)
        }
        "command" => {
            uses.command = true;
            format!("shellOrArgv({field}, {})", a.name)
        }
        "options" | "cancel" => String::new(),
        kind @ ("volume" | "snapshot") => {
            uses.reference = true;
            uses.volume |= kind == "volume";
            uses.snapshot |= kind == "snapshot";
            let regex = shape(request, cx, &format!("{}.name", a.name))
                .map_or("undefined".to_owned(), |(p, _)| js_regex(&p));
            format!("reference({field}, {kind:?}, {}, {regex})", a.name)
        }
        other => return Err(format!("argument `{}`: unknown kind `{other}`", a.name)),
    })
}

/// Types only the public interfaces of hand-written operations name: no helper or import of the
/// generated operations file follows from them.
#[derive(Default)]
struct Named {
    size: bool,
    volume: bool,
    snapshot: bool,
    image: bool,
    report: bool,
}

#[derive(Default)]
struct Uses {
    named: Named,
    text: bool,
    size: bool,
    reference: bool,
    volume: bool,
    snapshot: bool,
    image: bool,
    machine: bool,
    uuid: bool,
    bounded: bool,
    replayed: bool,
    cancel: bool,
    host_check: bool,
    optional_text: bool,
    registry: bool,
    mebibytes: bool,
    command: bool,
    report: bool,
    stream: bool,
    file_checks: bool,
    local_file: bool,
    archive_file: bool,
    new_file: bool,
    /// Wire schemas (file stem, name) that the parts of a stream are typed by.
    parts: Vec<(String, String)>,
    /// Stem of the file that declares the plan constructors a request uses.
    plan: Option<(String, String)>,
}

impl Uses {
    /// Builds with the helpers of the generated code only for an operation it emits: a hand-written
    /// one needs no support block or import here, only the public types it names.
    fn build<T>(&mut self, hand: bool, f: impl FnOnce(&mut Uses) -> T) -> T {
        if !hand {
            return f(self);
        }
        let mut own = Uses::default();
        let built = f(&mut own);
        self.named.size |= own.size;
        self.named.volume |= own.volume;
        self.named.snapshot |= own.snapshot;
        self.named.image |= own.image;
        self.named.report |= own.report;
        built
    }
}

/// The messages of the repeated field `name` of an option.
fn messages(o: Option<&DynamicMessage>, name: &str) -> Vec<DynamicMessage> {
    o.and_then(|o| o.get_field_by_name(name))
        .and_then(|v| v.as_list().map(<[_]>::to_vec))
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_message().cloned())
        .collect()
}

/// Renders the imports of the given type names: names, file suffix, name prefix, import kind.
type Grouper<'a> = dyn Fn(&[String], &str, &str, &str) -> String + 'a;

/// Whole-word replacement of `from` by `to`.
fn replace_word(text: &str, from: &str, to: &str) -> String {
    let mut out = String::new();
    let mut word = String::new();
    for c in text.chars().chain(std::iter::once('\0')) {
        if c.is_alphanumeric() || c == '_' {
            word.push(c);
            continue;
        }
        out += if word == from { to } else { &word };
        word.clear();
        if c != '\0' {
            out.push(c);
        }
    }
    out
}

/// The parameters as an interface declares them: optional ones with `?`, the first one dropped
/// for a client operation the handle offers for itself.
fn public_params(params: &str, drop_first: bool) -> String {
    params
        .split(", ")
        .skip(usize::from(drop_first))
        .map(
            |p| match p.strip_suffix(" = {}").and_then(|h| h.split_once(": ")) {
                Some((name, ty)) => format!("{name}?: {ty}"),
                None => p.to_owned(),
            },
        )
        .collect::<Vec<_>>()
        .join(", ")
}

fn member(op: &Op, name: &str, drop_first: bool, indent: &str) -> String {
    let ret = if op.sync {
        "B".to_owned()
    } else {
        format!("Promise<{}>", op.ret)
    };
    let doc = if op.doc.is_empty() {
        String::new()
    } else {
        format!("{indent}{}\n", op.doc.trim())
    };
    format!(
        "{doc}{indent}{name}({}): {ret};\n",
        public_params(&op.params, drop_first)
    )
}

/// The public types of the operations: what the client and the machine handle offer, with the
/// machine and its builder as type parameters because they are the SDK's own types.
fn api_file(
    ops: &[Op],
    calls: &[Op],
    groups: &[(String, Vec<Op>)],
    negotiates: bool,
    types: &[String],
    group: &Grouper<'_>,
) -> String {
    let mut text = String::new();
    for (name, list) in groups {
        let title = name[..1].to_uppercase() + &name[1..];
        text += &format!("export interface Machine{title} {{\n");
        for op in list.iter().filter(|o| !o.hidden) {
            text += &member(op, &op.name, false, "  ");
        }
        text += "}\n\n";
    }
    text += "export interface MachineHandleOps<M> {\n";
    for op in calls.iter().filter(|o| !o.hidden && o.group.is_none()) {
        text += &member(op, &op.name, false, "  ");
    }
    for (name, _) in groups {
        text += &format!(
            "  readonly {name}: Machine{};\n",
            name[..1].to_uppercase() + &name[1..]
        );
    }
    for op in ops.iter().filter(|o| !o.on_handle.is_empty()) {
        text += &member(op, &op.on_handle, true, "  ");
    }
    text += "}\n\nexport interface MachineClientOps<M, B> {\n";
    if negotiates {
        text += "  negotiate(): Promise<HostCapabilities>;\n";
    }
    for op in ops.iter().filter(|o| !o.hidden) {
        text += &member(op, &op.name, false, "  ");
    }
    text += "}\n";
    let text = replace_word(&text, "Machine", "M");
    let used: Vec<String> = types
        .iter()
        .filter(|t| !replace_word(&text, t, "").eq(&text))
        .cloned()
        .collect();
    format!(
        "// Code generated by nestlet-codegen. DO NOT EDIT.\n{}\n\n{text}",
        group(&used, "", "", "type ")
    )
}

fn lower_first(name: &str) -> String {
    let mut c = name.chars();
    c.next()
        .map(|f| f.to_lowercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

fn deadline(o: &DynamicMessage) -> String {
    let d = option_message(o, "deadline");
    let base = d
        .as_ref()
        .and_then(|d| crate::core::model::number(d, "base_ms"))
        .filter(|b| *b > 0)
        .unwrap_or(5_000);
    let Some(d) = d else {
        return base.to_string();
    };
    let extend = text(&d, "extend");
    if extend.is_empty() {
        return base.to_string();
    }
    let grace = crate::core::model::number(&d, "grace_ms").unwrap_or(0);
    if flag(&d, "field_or_base") {
        return format!("(request.{} || {base}) + {grace}", camel(&extend));
    }
    format!("Math.max({base}, request.{} + {grace})", camel(&extend))
}

/// The file that declares the plan constructors for a field of a plan message, and their input.
fn plan_of(cx: &Context, f: &FieldDescriptor) -> Option<(String, String, String)> {
    let Kind::Message(m) = f.kind() else {
        return None;
    };
    let o = option(&m.options(), &cx.ext.plan)?;
    Some((
        crate::core::stem(&m.parent_file()),
        text(&o, "input_type"),
        text(&o, "plan_type"),
    ))
}

/// The value a request field takes, as TypeScript, from its `from` annotation.
fn source_value(
    cx: &Context,
    f: &FieldDescriptor,
    from: &str,
    uses: &mut Uses,
) -> Result<String, String> {
    if from == "uuid" {
        uses.uuid = true;
        return Ok("randomUUID()".into());
    }
    if from == "id" {
        return Ok("id".into());
    }
    if let Some((arg, part)) = from.split_once('.')
        && (part == "shell" || part == "argv")
    {
        return Ok(if part == "shell" {
            format!("'shell' in {arg}Value ? {arg}Value.shell : ''")
        } else {
            format!("'argv' in {arg}Value ? [...{arg}Value.argv] : []")
        });
    }
    if let Some(member) = from.strip_prefix("options.") {
        let opts = field_opts(cx, f);
        let v = option_message(&opts, "validate");
        if matches!(f.kind(), Kind::String) {
            uses.optional_text = true;
            let (pattern, reason) = v
                .as_ref()
                .map(|v| (text(v, "pattern"), text(v, "reason")))
                .unwrap_or_default();
            let shape = if pattern.is_empty() {
                "undefined".to_owned()
            } else {
                js_regex(&pattern)
            };
            let reason = if reason.is_empty() {
                "must be a non-empty string".to_owned()
            } else {
                reason
            };
            return Ok(format!(
                "optionalText({member:?}, options.{member}, {shape}, {reason:?})"
            ));
        }
        let (min, max) = v
            .as_ref()
            .map(|v| {
                (
                    crate::core::model::number(v, "min").unwrap_or(0),
                    crate::core::model::number(v, "max").unwrap_or(u64::from(u32::MAX)),
                )
            })
            .unwrap_or((0, u64::from(u32::MAX)));
        let reason = match v.as_ref().map(|v| text(v, "reason")) {
            Some(r) if !r.is_empty() => r,
            _ if min == 1 && max == u64::from(u32::MAX) => {
                "must be a positive 32-bit integer".to_owned()
            }
            _ => {
                return Err(format!(
                    "{}: a bounded option needs a validate.reason",
                    f.full_name()
                ));
            }
        };
        uses.bounded = true;
        let bound = format!("bounded({member:?}, options.{member}, {min}, {max}, {reason:?})");
        let alt = option_message(&opts, "alt").map(|a| text(&a, "name"));
        let Some(alt) = alt else {
            return Ok(bound);
        };
        uses.mebibytes = true;
        uses.size = true;
        return Ok(format!(
            "options.{alt} === undefined ? {bound} : (exclusive({alt:?}, {member:?}, options.{member}), mebibytes({alt:?}, options.{alt}))"
        ));
    }
    Ok(match from.split_once('.') {
        Some((arg, part)) => format!("{arg}Value.{part}"),
        None => format!("{from}Value"),
    })
}

fn op(
    cx: &Context,
    method: &prost_reflect::MethodDescriptor,
    o: &DynamicMessage,
    uses: &mut Uses,
    option_types: &mut Vec<OptionType>,
) -> Result<Op, String> {
    let bound = option_message(o, "bound");
    let label = bound
        .as_ref()
        .map_or_else(|| text(o, "client"), |b| text(b, "name"));
    // Errors name the operation as the host does.
    let name = if bound.is_some() {
        text(o, "operation")
    } else {
        label.clone()
    };
    let adopts_in_place = bound.as_ref().is_some_and(|b| flag(b, "adopt"));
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
    let ret = if adopts_in_place {
        "void".to_owned()
    } else if !adopt.is_empty() {
        uses.machine = true;
        uses.report |= wrapped;
        "Machine".to_owned()
    } else if unwrap.is_empty() {
        cx.model_name(&output)
            .ok_or_else(|| format!("{}: the reply is not a (nestlet.model)", method.full_name()))?
    } else {
        let list = output
            .get_field_by_name(&unwrap)
            .ok_or_else(|| format!("{}: unwrap `{unwrap}` is not a field", method.full_name()))?;
        let Kind::Message(item) = list.kind() else {
            return Err(format!(
                "{}: unwrap needs a repeated message",
                method.full_name()
            ));
        };
        format!("readonly {}[]", cx.model_name(&item).unwrap_or_default())
    };
    let params = arguments
        .iter()
        .map(ts_param)
        .collect::<Result<Vec<_>, _>>()?
        .join(", ");
    let mut body = Vec::new();
    for a in &arguments {
        match a.kind.as_str() {
            "options" => {
                collect_options(cx, &request, a, &mut *option_types)?;
                if a.cancel {
                    uses.cancel = true;
                    body.push(format!(
                        "const signal = {}.signal ? AbortSignal.any([t.signal, {0}.signal]) : t.signal;",
                        a.name
                    ));
                }
            }
            "cancel" => {
                uses.cancel = true;
                option_types.push(OptionType::cancel(&a.ty));
                body.push(format!(
                    "const signal = {}.signal ? AbortSignal.any([t.signal, {0}.signal]) : t.signal;",
                    a.name
                ));
            }
            _ => body.push(format!(
                "const {}Value = {};",
                a.name,
                conversion(cx, &request, a, uses)?
            )),
        }
    }
    let mut entries = Vec::new();
    for f in request.fields() {
        let from = text(&field_opts(cx, &f), "from");
        if let (Some((stem, _, plan_type)), Some(member)) =
            (plan_of(cx, &f), from.strip_prefix("options."))
        {
            uses.plan = Some((stem, plan_type));
            body.push(format!(
                "const planValue = options.{member} === undefined ? undefined : networkPlan(options.{member});"
            ));
            entries.push("...attachment(planValue)".to_owned());
            continue;
        }
        if !from.is_empty() {
            entries.push(format!(
                "{}: {}",
                f.json_name(),
                source_value(cx, &f, &from, uses)?
            ));
        }
    }
    body.push(format!("const request = {{ {} }};", entries.join(", ")));
    let requires = text(o, "requires");
    let needs_capabilities = request
        .fields()
        .any(|f| !text(&field_opts(cx, &f), "permitted_by").is_empty());
    if !requires.is_empty() && bound.is_none() {
        let capability = camel(&requires);
        let refusal = text(o, "refusal");
        let refusal = if refusal.is_empty() {
            String::new()
        } else {
            format!(", {{ kind: {refusal:?} }}")
        };
        body.push(format!(
            "{}await gate({name:?}, {capability:?}{refusal});",
            if needs_capabilities {
                "const capabilities = "
            } else {
                ""
            }
        ));
    } else if needs_capabilities && bound.is_none() {
        return Err(format!(
            "{}: a capability check needs `requires`",
            method.full_name()
        ));
    }
    for f in request.fields() {
        let opts = field_opts(cx, &f);
        let list = text(&opts, "permitted_by");
        if !list.is_empty() {
            uses.registry = true;
            body.push(format!(
                "if (!capabilities.{}.includes(registryOf({}Value))) throw new MachineError({name:?}, permissionDenied, {{ kind: 'registry-not-permitted' }});",
                camel(&list),
                text(&opts, "from")
            ));
        }
    }
    let rpc = lower_first(method.name());
    let signal = if uses_cancel(&arguments) {
        "signal"
    } else {
        "t.signal"
    };
    let send = if flag(o, "idempotent") && bound.as_ref().is_none_or(|b| flag(b, "replay")) {
        uses.replayed = true;
        "replayed"
    } else {
        "mapped"
    };
    let once = bound.as_ref().is_some_and(|b| flag(b, "once"));
    let signal = if once { "detached" } else { signal };
    let call_with = |request: &str| {
        format!(
            "await (await t.machines()).call(Machines.method.{rpc}, {request}, {signal}, {})",
            deadline(o)
        )
    };
    let reply = call_with("request");
    let mut state = Vec::new();
    let mapped = if !adopt.is_empty() && !wrapped {
        format!("hooks.adopt(toMachineReply({reply}))")
    } else if !adopt.is_empty() {
        format!(
            "{{\n  const reply = {reply};\n  if (!reply.machine) throw new Error({:?});\n  return hooks.adopt(toMachineReply(reply.machine), toRestoreReport(reply));\n}}",
            format!("Invalid Nestlet {adopt}")
        )
    } else if adopts_in_place || ret == "MachineReply" {
        format!("toMachineReply({reply}, id)")
    } else if unwrap.is_empty() {
        format!("to{ret}({reply})")
    } else if paginate {
        let item = ret.trim_start_matches("readonly ").trim_end_matches("[]");
        let call = call_with("{ ...request, pageToken }");
        // Every page's own deadline; the walk ends on an empty token, and a token seen twice
        // would never end.
        format!(
            "{{\n  const items: {item}[] = [];\n  const seen = new Set<string>();\n  for (let pageToken = ''; ; ) {{\n    const reply = {call};\n    items.push(...reply.{unwrap}.map(value => to{item}(value)));\n    pageToken = reply.nextPageToken;\n    if (pageToken === '') return Object.freeze(items);\n    if (seen.has(pageToken)) throw new Error('Invalid Nestlet page token');\n    seen.add(pageToken);\n  }}\n}}"
        )
    } else {
        let item = ret.trim_start_matches("readonly ").trim_end_matches("[]");
        format!("Object.freeze(({reply}).{unwrap}.map(value => to{item}(value)))")
    };
    let refresh_after = bound
        .as_ref()
        .map(|b| text(b, "refresh_after"))
        .unwrap_or_default();
    if once {
        // The outcome is shared; the SDK client closing is when machines get destroyed, so it
        // does not cancel the call.
        let pending = format!("{rpc}Pending");
        state.push(format!("let {pending}: Promise<void> | undefined;"));
        body.push("const detached = new AbortController().signal;".to_owned());
        body.push(format!(
            "{pending} ??= {send}({name:?}, async () => {mapped}).then(done, (error: unknown) => {{ {pending} = undefined; throw error; }});"
        ));
        body.push(format!("return {pending};"));
    } else if adopts_in_place {
        body.push(format!(
            "done(await {send}({name:?}, async () => {mapped}));"
        ));
    } else if !refresh_after.is_empty() {
        let again = method
            .parent_service()
            .methods()
            .find(|m| m.name() == refresh_after)
            .ok_or("refresh_after names no method")?;
        let again_ms = option(&again.options(), &cx.ext.method).map_or_else(
            || "5000".to_owned(),
            |o| deadline(&o).replace("request.", "ignored."),
        );
        body.push(format!(
            "const result = await {send}({name:?}, async () => {mapped});"
        ));
        body.push(format!(
            "// The result exists already; a failed read must not hide it.\n      const again = await t.machines().then((api) => api.call(Machines.method.{}, {{ machineId: id }}, t.signal, {again_ms})).catch(() => undefined);",
            lower_first(again.name())
        ));
        body.push("if (again) done(toMachineReply(again, id));".to_owned());
        body.push("return result;".to_owned());
    } else {
        body.push(format!("return {send}({name:?}, async () => {mapped});"));
    }
    let hand = if bound.is_some() {
        is_hand_call(&label)
    } else {
        is_hand(&name)
    };
    Ok(Op {
        doc: cx.docs.jsdoc(method.path(), "    "),
        name: label,
        params,
        ret,
        body,
        sync: false,
        state,
        group: None,
        gated: false,
        on_handle: text(o, "on_handle"),
        hidden: bound.as_ref().is_some_and(|b| flag(b, "internal")),
        hand,
    })
}

fn uses_cancel(arguments: &[Arg]) -> bool {
    arguments
        .iter()
        .any(|a| a.kind == "cancel" || (a.kind == "options" && a.cancel))
}

pub fn client(
    pool: &DescriptorPool,
    file: &FileDescriptor,
    wire_module: &str,
) -> Result<Option<Client>, String> {
    let ext = Extensions::new(pool)?;
    let cx = Context::new(&ext, file);
    let mut uses = Uses::default();
    let mut ops = Vec::new();
    let mut calls = Vec::new();
    let mut negotiate_info = None;
    let mut prelude = String::new();
    for service in file.services() {
        for method in service.methods() {
            let Some(o) = option(&method.options(), &ext.method) else {
                continue;
            };
            if !text(&o, "builder").is_empty() {
                let hand = hand_builder(file);
                let built = uses.build(hand, |u| builder::build(&cx, &method, &o, u, hand))?;
                prelude += &built.prelude;
                ops.push(built.op);
            }
            if flag(&o, "memoize") {
                let model = cx
                    .model_name(&method.output())
                    .ok_or("negotiate has no model")?;
                negotiate_info = Some((model, lower_first(method.name()), deadline(&o)));
            }
            for s in messages(Some(&o), "streams") {
                let hand = is_hand(&text(&s, "name")) || is_hand_call(&text(&s, "name"));
                let built = uses.build(hand, |u| {
                    streams::build(&cx, &method, &o, &s, u, &mut Vec::new())
                })?;
                if built.handle {
                    calls.push(built.op);
                } else {
                    ops.push(built.op);
                }
            }
            if let Some(bound) = option_message(&o, "bound") {
                let hand = is_hand_call(&text(&bound, "name"));
                calls.push(uses.build(hand, |u| op(&cx, &method, &o, u, &mut Vec::new()))?);
            } else if !text(&o, "client").is_empty() {
                let hand = is_hand(&text(&o, "client"));
                ops.push(uses.build(hand, |u| op(&cx, &method, &o, u, &mut Vec::new()))?);
            }
        }
    }
    if ops.is_empty() {
        return Ok(None);
    }
    let hand: Vec<&Hand> = HAND_WRITTEN
        .iter()
        .filter(|h| {
            ops.iter()
                .any(|o| o.hand && h.ops.contains(&o.name.as_str()))
        })
        .collect();
    let mut support = String::new();
    for (used, block) in [
        (uses.text, SUPPORT_TEXT),
        (uses.size, SUPPORT_SIZE),
        (uses.bounded, SUPPORT_BOUNDED),
        (uses.reference, SUPPORT_REFERENCE),
        (uses.image, SUPPORT_IMAGE),
        (uses.machine, SUPPORT_SOURCE),
        (uses.optional_text, SUPPORT_OPTIONAL_TEXT),
        (uses.mebibytes, SUPPORT_MEBIBYTES),
        (uses.command, SUPPORT_COMMAND),
        (uses.registry, SUPPORT_REGISTRY),
        (uses.stream, streams::SUPPORT_FRAMES),
        (!uses.parts.is_empty(), streams::SUPPORT_PARTS),
        (uses.file_checks, streams::SUPPORT_FILE_CHECKS),
        (uses.local_file, streams::SUPPORT_LOCAL_FILE),
        (uses.archive_file, streams::SUPPORT_ARCHIVE_FILE),
        (uses.new_file, streams::SUPPORT_NEW_FILE),
    ] {
        if used {
            support += block;
        }
    }
    let homes = crate::core::homes(pool, &ext);
    let own = crate::core::stem(file);
    let ret_types = |skip_hand: bool| {
        let mut types: Vec<String> = ops
            .iter()
            .chain(&calls)
            .filter(|o| !(skip_hand && o.hand))
            .filter(|o| o.ret != "Machine" && o.ret != "void" && o.ret != "Uint8Array" && !o.sync)
            .map(|o| {
                o.ret
                    .trim_start_matches("readonly ")
                    .trim_end_matches("[]")
                    .to_owned()
            })
            .collect::<Vec<_>>();
        if ops.iter().any(|o| o.ret == "Machine") || calls.iter().any(|o| o.ret == "void") {
            types.push("MachineReply".into());
        }
        types
    };
    let mut types = ret_types(true);
    let mut api_types = ret_types(false);
    if uses.report {
        types.push("RestoreReport".into());
        api_types.push("RestoreReport".into());
    }
    // A hand-written operation adopts replies itself: only an emitted one needs `toMachineReply`.
    let adopts_here = ops.iter().any(|o| !o.hand && o.ret == "Machine")
        || calls.iter().any(|o| !o.hand && o.ret == "void");
    let mut wired: Vec<String> = types
        .iter()
        .filter(|n| adopts_here || *n != "MachineReply")
        .cloned()
        .collect();
    if negotiate_info.is_some() {
        wired.push("HostCapabilities".into());
    }
    let mut extra: Vec<String> = Vec::new();
    if ops.iter().any(|o| o.ret == "Machine") && !uses.report {
        extra.push("RestoreReport".into());
    }
    extra.push("HostCapabilities".into());
    for (flag, name) in [
        (uses.size, "ByteSize"),
        (uses.volume, "Volume"),
        (uses.snapshot, "Snapshot"),
        (uses.image, "Image"),
    ] {
        if flag {
            extra.push(name.into());
        }
    }
    let mut api_extra = extra.clone();
    if uses.named.report {
        api_extra.push("RestoreReport".into());
    }
    for (flag, name) in [
        (uses.named.size, "ByteSize"),
        (uses.named.volume, "Volume"),
        (uses.named.snapshot, "Snapshot"),
        (uses.named.image, "Image"),
    ] {
        if flag {
            api_extra.push(name.into());
        }
    }
    // The option types of a hand-written operation are only named by the public types.
    let emitted: String = ops
        .iter()
        .chain(&calls)
        .filter(|o| !o.hand)
        .map(|o| o.params.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let options = option_types(pool, file)?;
    api_types.extend(options.iter().map(|t| t.name.clone()));
    types.extend(
        options
            .into_iter()
            .map(|t| t.name)
            .filter(|n| replace_word(&emitted, n, "") != emitted),
    );
    types.extend(extra.iter().cloned());
    api_types.extend(api_extra);
    let home = |name: &str| homes.get(name).cloned().unwrap_or_else(|| own.clone());
    let group = |names: &[String], suffix: &str, prefix: &str, kind: &str| {
        let mut by: std::collections::BTreeMap<String, std::collections::BTreeSet<String>> =
            Default::default();
        for n in names {
            if n != "ByteSize" || prefix.is_empty() {
                by.entry(home(n))
                    .or_default()
                    .insert(format!("{prefix}{n}"));
            }
        }
        by.into_iter()
            .map(|(stem, set)| {
                let list: Vec<String> = set.into_iter().collect();
                format!(
                    "import {kind}{{ {} }} from \"./{stem}{suffix}\";",
                    list.join(", ")
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mut errors = vec!["MachineError", "failedPrecondition", "mapped"];
    if uses.replayed {
        errors.push("replayed");
    }
    if uses.registry {
        errors.push("permissionDenied");
    }
    if uses.text || uses.size || uses.bounded || uses.host_check || uses.optional_text {
        errors.push("MachineConfigError");
    }
    if uses.reference || uses.image || uses.machine {
        errors.push("InvalidReferenceError");
    }
    if uses.stream {
        errors.push("resourceExhausted");
    }
    errors.sort_unstable();
    let builders: String = ops
        .iter()
        .filter(|o| o.sync && !o.hand)
        .map(|o| format!("\nimport type {{ {} }} from \"./{own}_builder\";", o.ret))
        .collect();
    let service = file
        .services()
        .next()
        .map(|s| s.name().to_owned())
        .ok_or("no service")?;
    for op in ops.iter_mut().chain(calls.iter_mut()) {
        for line in &mut op.body {
            *line = line.replace("Machines.method.", &format!("{service}.method."));
        }
    }
    let mut imports = format!(
        "import {{ {service} }} from {wire_module:?};\n{}\n{}\nimport {{ {} }} from \"../machine/errors\";\nimport type {{ Transport }} from \"../machine/transport\";",
        group(&types, "", "", "type "),
        group(&wired, "_wire", "to", ""),
        errors.join(", "),
        service = service,
    );
    imports += &builders;
    for h in &hand {
        imports += &format!(
            "\nimport {{ {} }} from \"../machine/{}\";",
            h.factory, h.module
        );
    }
    if uses.size {
        imports += &format!("\nimport {{ parseSize }} from \"./{own}_size\";");
    }
    if let Some((plan, plan_type)) = &uses.plan {
        imports += &format!(
            "\nimport type {{ {plan_type} }} from \"./{plan}_plan\";\nimport {{ networkPlan }} from \"./{plan}_planner\";\nimport {{ attachment }} from \"./{plan}_plan_wire\";"
        );
    }
    if uses.uuid {
        imports += "\nimport { randomUUID } from \"node:crypto\";";
    }
    if uses.new_file {
        imports += "\nimport { randomBytes } from \"node:crypto\";";
    }
    if uses.new_file || uses.local_file || uses.archive_file {
        let names = if uses.new_file {
            "link, lstat, open, unlink"
        } else {
            "open"
        };
        imports += &format!("\nimport {{ {names} }} from \"node:fs/promises\";");
    }
    if uses.local_file || uses.archive_file {
        imports += "\nimport { constants } from \"node:fs\";\nimport type { FileHandle } from \"node:fs/promises\";";
    }
    if uses.machine || ops.iter().any(|o| o.ret == "Machine") {
        imports += "\nimport type { Machine } from \"../model/core\";";
    }
    if !uses.parts.is_empty() {
        imports += "\nimport type { MessageInitShape } from \"@bufbuild/protobuf\";";
        let mut schemas = uses.parts.clone();
        schemas.sort_unstable();
        schemas.dedup();
        let mut stems: Vec<&String> = schemas.iter().map(|(stem, _)| stem).collect();
        stems.dedup();
        for stem in stems {
            let names: Vec<&str> = schemas
                .iter()
                .filter(|(s, _)| s == stem)
                .map(|(_, name)| name.as_str())
                .collect();
            imports += &format!(
                "\nimport type {{ {} }} from \"../generated/{stem}_pb\";",
                names.join(", ")
            );
        }
    }
    let (grouped, plain): (Vec<_>, Vec<_>) = calls.iter().cloned().partition(|c| c.group.is_some());
    let mut groups: Vec<(String, Vec<Op>)> = Vec::new();
    for op in grouped {
        let name = op.group.clone().unwrap_or_default();
        match groups.iter_mut().find(|(g, _)| *g == name) {
            Some((_, list)) => list.push(op),
            None => groups.push((name, vec![op])),
        }
    }
    let negotiator = negotiate_info.map(|(model, rpc, timeout)| {
        format!(
            "/** Asks the host once what it can do and keeps the answer; a failure is not kept. */\nexport function negotiator(t: Transport): () => Promise<HostCapabilities> {{\n  let negotiated: Promise<HostCapabilities> | undefined;\n  return () =>\n    (negotiated ??= mapped('negotiate', async () =>\n      to{model}(await (await t.machines()).call({service}.method.{rpc}, {{}}, t.signal, {timeout})),\n    ).catch((error: unknown) => {{\n      negotiated = undefined;\n      throw error;\n    }}));\n}}"
        )
    });
    let api_file = api_file(
        &ops,
        &calls,
        &groups,
        negotiator.is_some(),
        &api_types,
        &group,
    );
    Ok(Some(Client {
        api_file,
        negotiator,
        adopts: ops.iter().any(|o| o.ret == "Machine"),
        prelude,
        source: file.name().to_owned(),
        imports,
        support,
        size_file: (uses.size || uses.named.size)
            .then(|| format!("{SIZE_FILE_HEAD}{own}\";\n{SIZE_FILE}",)),
        call_state: calls.iter().flat_map(|c| c.state.clone()).collect(),
        call_gate: calls.iter().any(|c| c.gated),
        call_groups: groups,
        hand_calls: !calls.is_empty() && calls.iter().all(|c| c.hand),
        calls: plain,
        hand: hand
            .iter()
            .map(|h| format!("...{}({}),", h.factory, h.args))
            .collect(),
        ops,
    }))
}
