//! Resolves the unary RPCs annotated `client: true` into the SDK client's operations: argument
//! checks, the request the arguments fill, the capability gate and the call.

use prost_reflect::{
    DescriptorPool, DynamicMessage, FieldDescriptor, FileDescriptor, Kind, MessageDescriptor,
};
use serde::Serialize;

use crate::model::number;
use crate::model::{Extensions, field_options_type, flag, js_regex, option, option_message, text};
use crate::models::Context;

mod builder;

#[derive(Serialize)]
pub struct Client {
    pub source: String,
    pub imports: String,
    pub support: String,
    pub adopts: bool,
    pub prelude: String,
    pub ops: Vec<Op>,
}

#[derive(Serialize)]
pub struct Op {
    pub doc: String,
    pub name: String,
    pub params: String,
    pub ret: String,
    pub body: Vec<String>,
    /// Not a promise: the operation returns its value at once.
    pub sync: bool,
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
        "options" | "cancel" => return Ok(format!("{}: {} = {{}}", a.name, a.ty)),
        other => return Err(format!("argument `{}`: unknown kind `{other}`", a.name)),
    };
    Ok(format!("{}: {ty}", a.name))
}

fn field_opts(cx: &Context, f: &FieldDescriptor) -> DynamicMessage {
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

#[derive(Default)]
struct Uses {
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
    report: bool,
    /// Stem of the file that declares the plan constructors a request uses.
    plan: Option<String>,
}

fn lower_first(name: &str) -> String {
    let mut c = name.chars();
    c.next()
        .map(|f| f.to_lowercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

pub(crate) fn camel(snake: &str) -> String {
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

fn deadline(o: &DynamicMessage) -> String {
    let d = option_message(o, "deadline");
    let base = d
        .as_ref()
        .and_then(|d| crate::model::number(d, "base_ms"))
        .filter(|b| *b > 0)
        .unwrap_or(5_000);
    let Some(d) = d else {
        return base.to_string();
    };
    let extend = text(&d, "extend");
    if extend.is_empty() {
        return base.to_string();
    }
    let grace = crate::model::number(&d, "grace_ms").unwrap_or(0);
    format!("Math.max({base}, request.{} + {grace})", camel(&extend))
}

const SUPPORT_TEXT: &str = r#"
function text(field: string, value: unknown, shape?: RegExp, reason = 'must be a non-empty string'): string {
  if (typeof value !== 'string' || !value || (shape && !shape.test(value)))
    throw new MachineConfigError(field, reason);
  return value;
}
"#;

const SUPPORT_SIZE: &str = r#"
function size64(field: string, value: ByteSize): bigint {
  const size = parseSize(field, value);
  if (size > 0xffff_ffff_ffff_ffffn) throw new MachineConfigError(field, 'must fit in 64 bits');
  return size;
}
"#;

const SUPPORT_BOUNDED: &str = r#"
function integer(field: string, value: unknown, min: number, max: number, reason: string): number {
  if (typeof value !== 'number' || !Number.isInteger(value) || value < min || value > max)
    throw new MachineConfigError(field, reason);
  return value;
}

function bounded(field: string, value: number | undefined, min: number, max: number, reason: string): number {
  return value === undefined ? 0 : integer(field, value, min, max, reason);
}
"#;

const SUPPORT_IMAGE: &str = r#"
const isImage = (value: unknown): value is { hostId: string; digest: string } =>
  typeof value === 'object' &&
  value !== null &&
  'kind' in value &&
  value.kind === 'image' &&
  'hostId' in value &&
  'digest' in value &&
  typeof value.hostId === 'string' &&
  typeof value.digest === 'string' &&
  value.hostId !== '' &&
  value.digest !== '';

/** The handle's host (empty for a string) and the reference to send, checked before any request. */
function imageTarget(field: string, value: unknown): { hostId: string; reference: string } {
  if (typeof value === 'string' && value) return { hostId: '', reference: value };
  if (isImage(value)) return { hostId: value.hostId, reference: value.digest };
  throw new InvalidReferenceError(field, 'must be an Image or a tag or digest string');
}
"#;

const SUPPORT_SOURCE: &str = r#"
function sourceId(field: string, source: Machine | string): string {
  const id = typeof source === 'string' ? source : source?.id;
  if (typeof id !== 'string' || !id || (typeof source !== 'string' && !source.fork))
    throw new InvalidReferenceError(field, 'must be a Machine or a machine ID or name');
  return id;
}
"#;

const SUPPORT_MEBIBYTES: &str = r#"
function mebibytes(field: string, value: ByteSize): number {
  const mib = (parseSize(field, value) + 1048575n) / 1048576n;
  if (mib > 0xffff_ffffn) throw new MachineConfigError(field, 'is too large');
  return Number(mib);
}

function exclusive(field: string, other: string, otherValue: unknown): void {
  if (otherValue !== undefined) throw new MachineConfigError(field, `cannot be combined with ${other}`);
}
"#;

const SUPPORT_OPTIONAL_TEXT: &str = r#"
function optionalText(field: string, value: string | undefined, shape: RegExp | undefined, reason: string): string {
  if (value === undefined) return '';
  if (typeof value !== 'string' || !value || (shape && !shape.test(value)))
    throw new MachineConfigError(field, reason);
  return value;
}
"#;

const SUPPORT_REGISTRY: &str = r#"
/** The registry a reference names: docker's rule, a first component with `.` or `:` or `localhost`. */
function registryOf(reference: string): string {
  const [first = '', ...rest] = reference.split('/');
  return rest.length > 0 && /[.:]|^localhost$/.test(first) ? first : 'docker.io';
}
"#;

const SUPPORT_REFERENCE: &str = r#"
/**
 * A handle selects its exact generation (name and id); a string selects whatever the host
 * currently calls that name. Anything else, or a malformed name, is refused before any request.
 */
function reference(
  field: string,
  kind: 'volume' | 'snapshot',
  value: unknown,
  shape?: RegExp,
): { name: string; id: string } {
  const found = typeof value === 'string' ? { name: value, id: '' } : handleOf(kind, value);
  if (found && typeof found.name === 'string' && found.name && (!shape || shape.test(found.name)))
    return { name: found.name, id: found.id };
  throw new InvalidReferenceError(
    field,
    `must be a ${kind === 'volume' ? 'Volume' : 'Snapshot'} or its name`,
  );
}

function handleOf(kind: string, value: unknown): { name: unknown; id: string } | undefined {
  if (typeof value !== 'object' || value === null || !('kind' in value) || value.kind !== kind)
    return undefined;
  const id: unknown = 'id' in value ? value.id : undefined;
  return typeof id === 'string' && id
    ? { name: 'name' in value ? value.name : undefined, id }
    : undefined;
}
"#;

/// The file that declares the plan constructors for a field of a plan message, and their input.
fn plan_of(cx: &Context, f: &FieldDescriptor) -> Option<(String, String)> {
    let Kind::Message(m) = f.kind() else {
        return None;
    };
    let o = option(&m.options(), &cx.ext.plan)?;
    Some((
        crate::models::stem(&m.parent_file()),
        text(&o, "input_type"),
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
                    crate::model::number(v, "min").unwrap_or(0),
                    crate::model::number(v, "max").unwrap_or(u64::from(u32::MAX)),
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
    let name = text(o, "client");
    let request = method.input();
    let output = method.output();
    let arguments = args(o);
    let unwrap = text(o, "unwrap");
    let adopt = text(o, "adopt");
    let wrapped = output.get_field_by_name("machine").is_some();
    let ret = if !adopt.is_empty() {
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
    let mut plan_local = None;
    for f in request.fields() {
        let from = text(&field_opts(cx, &f), "from");
        if let (Some((stem, _)), Some(member)) = (plan_of(cx, &f), from.strip_prefix("options.")) {
            uses.plan = Some(stem);
            body.push(format!(
                "const planValue = options.{member} === undefined ? undefined : networkPlan(options.{member});"
            ));
            entries.push("...attachment(planValue)".to_owned());
            plan_local = Some(());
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
    let image = arguments.iter().find(|a| a.kind == "image");
    let needs_capabilities = image.is_some()
        || plan_local.is_some()
        || request
            .fields()
            .any(|f| !text(&field_opts(cx, &f), "permitted_by").is_empty());
    let mut state = Vec::new();
    for a in arguments.iter().filter(|a| a.kind == "machine") {
        state.push(format!(
            "if (typeof {0} !== 'string' && {0}.state !== 'running') throw new MachineError({name:?}, failedPrecondition);",
            a.name
        ));
    }
    body.extend(state);
    if !requires.is_empty() {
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
    } else if needs_capabilities {
        return Err(format!(
            "{}: a capability check needs `requires`",
            method.full_name()
        ));
    }
    if plan_local.is_some() {
        body.push(format!(
            "requireNetwork({name:?}, planValue, capabilities);"
        ));
    }
    if let Some(a) = image {
        uses.host_check = true;
        body.push(format!(
            "if ({0}Value.hostId !== '' && {0}Value.hostId !== capabilities.hostId) throw new MachineConfigError('image', 'was issued by another host');",
            a.name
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
    let send = if flag(o, "idempotent") {
        uses.replayed = true;
        "replayed"
    } else {
        "mapped"
    };
    let reply = format!(
        "await (await t.machines()).call(Machines.method.{rpc}, request, {signal}, {})",
        deadline(o)
    );
    let mapped = if !adopt.is_empty() && !wrapped {
        format!("hooks.adopt(toMachineReply({reply}))")
    } else if !adopt.is_empty() {
        format!(
            "{{\n  const reply = {reply};\n  if (!reply.machine) throw new Error({:?});\n  return hooks.adopt(toMachineReply(reply.machine), toRestoreReport(reply));\n}}",
            format!("Invalid Nestlet {adopt}")
        )
    } else if unwrap.is_empty() {
        format!("to{ret}({reply})")
    } else {
        let item = ret.trim_start_matches("readonly ").trim_end_matches("[]");
        format!("Object.freeze(({reply}).{unwrap}.map(to{item}))")
    };
    body.push(format!("return {send}({name:?}, async () => {mapped});"));
    Ok(Op {
        doc: cx.docs.jsdoc(method.path(), "    "),
        name,
        params,
        ret,
        body,
        sync: false,
    })
}

fn uses_cancel(arguments: &[Arg]) -> bool {
    arguments
        .iter()
        .any(|a| a.kind == "cancel" || (a.kind == "options" && a.cancel))
}

/// An options type of the SDK: its members fill request fields, or it only carries a signal.
#[derive(Serialize, Clone)]
pub struct OptionType {
    pub name: String,
    pub members: Vec<(String, String, String)>,
    pub signal: bool,
}

impl OptionType {
    fn cancel(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            members: Vec::new(),
            signal: true,
        }
    }
}

fn collect_options(
    cx: &Context,
    request: &MessageDescriptor,
    a: &Arg,
    out: &mut Vec<OptionType>,
) -> Result<(), String> {
    let mut members = Vec::new();
    for f in request.fields() {
        let opts = field_opts(cx, &f);
        let from = text(&opts, "from");
        if let Some(member) = from.strip_prefix("options.") {
            let ty = match (f.kind(), plan_of(cx, &f)) {
                (_, Some((_, input))) => input,
                (Kind::String, _) => "string".to_owned(),
                (Kind::Uint32 | Kind::Int32, _) => "number".to_owned(),
                _ => return Err(format!("{}: unsupported option type", f.full_name())),
            };
            let docs = crate::models::Docs::new(&f.parent_file());
            members.push((member.to_owned(), ty, docs.jsdoc(f.path(), "  ")));
            if let Some(alt) = option_message(&opts, "alt") {
                members.push((
                    text(&alt, "name"),
                    "ByteSize".to_owned(),
                    "  /** Like the member above but as a size; not combinable with it. */"
                        .to_owned(),
                ));
            }
        }
    }
    out.push(OptionType {
        name: a.ty.clone(),
        members,
        signal: a.cancel,
    });
    Ok(())
}

pub fn option_types(
    pool: &DescriptorPool,
    file: &FileDescriptor,
) -> Result<Vec<OptionType>, String> {
    let ext = Extensions::new(pool)?;
    let cx = Context::new(&ext, file);
    let mut uses = Uses::default();
    let mut found = Vec::new();
    for service in file.services() {
        for method in service.methods() {
            if let Some(o) = option(&method.options(), &ext.method)
                && !text(&o, "client").is_empty()
            {
                op(&cx, &method, &o, &mut uses, &mut found)?;
            }
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found.dedup_by(|a, b| a.name == b.name);
    Ok(found)
}

/// The interface of each builder of `file`, and the models it mentions.
pub fn builder_types(
    pool: &DescriptorPool,
    file: &FileDescriptor,
) -> Result<(String, Vec<&'static str>), String> {
    let ext = Extensions::new(pool)?;
    let cx = Context::new(&ext, file);
    let (mut types, mut models) = (String::new(), Vec::new());
    for service in file.services() {
        for method in service.methods() {
            if let Some(o) = option(&method.options(), &ext.method)
                && !text(&o, "builder").is_empty()
            {
                let built = builder::build(&cx, &method, &o, &mut Uses::default())?;
                types += &built.types;
                models.extend(built.models);
            }
        }
    }
    Ok((types, models))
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
    let mut prelude = String::new();
    for service in file.services() {
        for method in service.methods() {
            let Some(o) = option(&method.options(), &ext.method) else {
                continue;
            };
            if !text(&o, "builder").is_empty() {
                let built = builder::build(&cx, &method, &o, &mut uses)?;
                prelude += &built.prelude;
                ops.push(built.op);
            }
            if !text(&o, "client").is_empty() {
                ops.push(op(&cx, &method, &o, &mut uses, &mut Vec::new())?);
            }
        }
    }
    if ops.is_empty() {
        return Ok(None);
    }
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
        (uses.registry, SUPPORT_REGISTRY),
    ] {
        if used {
            support += block;
        }
    }
    let homes = crate::models::homes(pool, &ext);
    let own = crate::models::stem(file);
    let mut types: Vec<String> = ops
        .iter()
        .filter(|o| o.ret != "Machine" && !o.sync)
        .map(|o| {
            o.ret
                .trim_start_matches("readonly ")
                .trim_end_matches("[]")
                .to_owned()
        })
        .collect();
    if ops.iter().any(|o| o.ret == "Machine") {
        types.push("MachineReply".into());
    }
    if uses.report {
        types.push("RestoreReport".into());
    }
    let wired = types.clone();
    if ops.iter().any(|o| o.ret == "Machine") && !uses.report {
        types.push("RestoreReport".into());
    }
    types.push("HostCapabilities".into());

    for (flag, name) in [
        (uses.size, "ByteSize"),
        (uses.volume, "Volume"),
        (uses.snapshot, "Snapshot"),
        (uses.image, "Image"),
    ] {
        if flag {
            types.push(name.into());
        }
    }
    for t in option_types(pool, file)? {
        types.push(t.name);
    }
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
    errors.sort_unstable();
    let builders: String = ops
        .iter()
        .filter(|o| o.sync)
        .map(|o| format!("\nimport type {{ {} }} from \"./{own}_builder\";", o.ret))
        .collect();
    let mut imports = format!(
        "import {{ Machines }} from {wire_module:?};\n{}\n{}\nimport {{ {} }} from \"../machine/errors\";\nimport type {{ Transport }} from \"../machine/machine\";",
        group(&types, "", "", "type "),
        group(&wired, "_wire", "to", ""),
        errors.join(", ")
    );
    imports += &builders;
    if uses.size {
        imports += "\nimport { parseSize } from \"../machine/size\";";
    }
    if let Some(plan) = &uses.plan {
        imports += &format!(
            "\nimport type {{ NetworkPlan }} from \"./{plan}_plan\";\nimport {{ networkPlan, requireNetwork }} from \"./{plan}_planner\";\nimport {{ attachment }} from \"./{plan}_plan_wire\";"
        );
    }
    if uses.uuid {
        imports += "\nimport { randomUUID } from \"node:crypto\";";
    }
    if uses.machine {
        imports += "\nimport type { Machine } from \"../model/core\";";
    }
    Ok(Some(Client {
        adopts: ops.iter().any(|o| o.ret == "Machine"),
        prelude,
        source: file.name().to_owned(),
        imports,
        support,
        ops,
    }))
}
