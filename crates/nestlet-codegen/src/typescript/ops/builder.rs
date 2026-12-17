//! The fluent builder of a request: one immutable setter per annotated request field, the rules
//! between fields, and a `start` that checks them and sends the request.

use super::*;

pub(super) struct Built {
    pub op: Op,
    /// The public interface, for the types file.
    pub types: String,
    /// Declarations the operation needs, placed before the operations factory.
    pub prelude: String,
    /// Names of models the interface mentions.
    pub models: Vec<&'static str>,
}

struct Setter {
    name: String,
    kind: String,
    field: FieldDescriptor,
    alt: Option<String>,
    sdk_default: String,
    min: u64,
    max: u64,
    reason: String,
    /// The plan type and the input a builder takes for it, when the field is a plan.
    plan: Option<(String, String)>,
}

fn u32_reason(min: u64, max: u64, given: &str) -> String {
    if !given.is_empty() {
        given.to_owned()
    } else if min == 1 && max == u64::from(u32::MAX) {
        "must be a positive 32-bit integer".to_owned()
    } else {
        String::new()
    }
}

fn setters(cx: &Context, request: &MessageDescriptor) -> Result<Vec<Setter>, String> {
    let mut out = Vec::new();
    for f in request.fields() {
        let opts = field_opts(cx, &f);
        let name = text(&opts, "setter");
        if name.is_empty() {
            continue;
        }
        let v = option_message(&opts, "validate");
        let min = v.as_ref().and_then(|v| number(v, "min")).unwrap_or(0);
        let max = v
            .as_ref()
            .and_then(|v| number(v, "max"))
            .unwrap_or(u64::from(u32::MAX));
        let given = v.as_ref().map(|v| text(v, "reason")).unwrap_or_default();
        out.push(Setter {
            reason: u32_reason(min, max, &given),
            plan: plan_of(cx, &f).map(|(_, input, plan)| (plan, input)),
            alt: option_message(&opts, "alt").map(|a| text(&a, "name")),
            kind: text(&opts, "accepts"),
            sdk_default: text(&opts, "sdk_default"),
            field: f,
            name,
            min,
            max,
        });
    }
    Ok(out)
}

fn spec_type(s: &Setter) -> Result<String, String> {
    if let (Some((plan, _)), "plan") = (&s.plan, s.kind.as_str()) {
        return Ok(plan.clone());
    }
    Ok(match s.kind.as_str() {
        "system_disk" => "string",
        "image" => "Image | string",
        "u32" => "number",
        "plan" => return Err("plan".into()),
        "mount" => "readonly MountSpec[]",
        other => {
            return Err(format!(
                "{}: unknown accepts `{other}`",
                s.field.full_name()
            ));
        }
    }
    .to_owned())
}

fn param(s: &Setter) -> Result<String, String> {
    Ok(match s.kind.as_str() {
        "system_disk" => "disk: SystemDisk | string".into(),
        "image" => "image: Image | string".into(),
        "u32" => format!("{0}: number", s.name),
        "plan" => format!("plan: {}", s.plan.as_ref().map_or("", |p| &p.1)),
        "mount" => "volume: Volume | string, path: string".into(),
        other => {
            return Err(format!(
                "{}: unknown accepts `{other}`",
                s.field.full_name()
            ));
        }
    })
}

const MOUNTS: &str = r#"
function mountPath(value: unknown): string {
  const ok =
    typeof value === 'string' &&
    value.length <= {max} &&
    {shape}.test(value) &&
    value.slice(1).split('/').every((part) => part !== '' && part !== '.' && part !== '..');
  if (!ok) throw new MachineConfigError('mount', {reason});
  return value;
}

/** Validates one more mount of a machine against those already given. */
function addMount(existing: readonly MountSpec[], volume: unknown, path: unknown): readonly MountSpec[] {
  const { name, id } = reference('mount', 'volume', volume, {volume_shape});
  const mount = { volume: name, volumeId: id, path: mountPath(path) };
  for (const other of existing)
    if (other.path === mount.path || other.path.startsWith(`${mount.path}/`) || mount.path.startsWith(`${other.path}/`))
      throw new MachineConfigError('mount', {overlap});
  return [...existing, mount];
}
"#;

pub(super) fn build(
    cx: &Context,
    method: &prost_reflect::MethodDescriptor,
    o: &DynamicMessage,
    uses: &mut Uses,
) -> Result<Built, String> {
    let name = text(o, "builder");
    let request = method.input();
    let rules = option(&request.options(), &cx.ext.builder).ok_or_else(|| {
        format!(
            "{}: the request needs (nestlet.builder)",
            request.full_name()
        )
    })?;
    let list = |m: &DynamicMessage, field: &str| -> Vec<String> {
        m.get_field_by_name(field)
            .and_then(|v| {
                v.as_list().map(|l| {
                    l.iter()
                        .filter_map(|x| x.as_str().map(str::to_owned))
                        .collect()
                })
            })
            .unwrap_or_default()
    };
    let setters = setters(cx, &request)?;
    let setter_of = |field: &str| {
        setters
            .iter()
            .find(|s| s.field.name() == field)
            .map(|s| spec_key(s).to_owned())
            .ok_or_else(|| format!("{field} has no setter"))
    };
    uses.uuid = true;
    uses.replayed = true;
    uses.optional_text = true;
    uses.bounded = true;
    let mut interface = Vec::new();
    let mut implementations = Vec::new();
    let mut spec = Vec::new();
    let mut models: Vec<&'static str> = Vec::new();
    let docs = |f: &FieldDescriptor| crate::core::Docs::new(&f.parent_file()).jsdoc(f.path(), "  ");
    let mut prelude = String::new();
    for s in &setters {
        let key = spec_key(s);
        let (ty, doc) = (spec_type(s)?, docs(&s.field));
        spec.push(if s.kind == "mount" {
            format!("  readonly {key}: {ty};")
        } else {
            format!("  readonly {key}?: {ty};")
        });
        let sig = param(s)?;
        interface.push(format!("{doc}\n  {}({sig}): {name};", s.name));
        let body = match s.kind.as_str() {
            "system_disk" => {
                uses.reference = true;
                models.push("SystemDisk");
                format!(
                    "const id = typeof disk === 'string' ? disk : disk?.kind === 'system-disk' ? disk.id : '';\n      if (!id) throw new InvalidReferenceError({:?}, 'must be a SystemDisk or a disk id');\n      return next({{ system: id }});",
                    s.name
                )
            }
            "image" => {
                uses.image = true;
                models.push("Image");
                format!(
                    "imageTarget({:?}, image);\n      return next({{ image }});",
                    s.name
                )
            }
            "u32" => {
                format!(
                    "return next({{ {0}: integer({0:?}, {0}, {1}, {2}, {3:?}) }});",
                    s.name, s.min, s.max, s.reason
                )
            }
            "plan" => {
                let Some(stem) = plan_stem(cx, &s.field) else {
                    return Err(format!(
                        "{}: accepts plan on a non-plan field",
                        s.field.full_name()
                    ));
                };
                uses.plan = Some(stem);
                format!("return next({{ {}: networkPlan(plan) }});", spec_key(s))
            }
            "mount" => {
                uses.reference = true;
                models.push("Volume");
                uses.volume = true;
                let Kind::Message(mount) = s.field.kind() else {
                    return Err(format!(
                        "{}: accepts mount on a non-message",
                        s.field.full_name()
                    ));
                };
                let by = |from: &str| {
                    mount.fields().find_map(|f| {
                        let opts = field_opts(cx, &f);
                        (text(&opts, "from") == from)
                            .then(|| option_message(&opts, "validate"))
                            .flatten()
                    })
                };
                let path = by("path").ok_or("the mount path needs validate")?;
                let volume = by("volume.name").ok_or("the mount volume needs validate")?;
                let overlap = option_message(&field_opts(cx, &s.field), "validate")
                    .map(|v| text(&v, "reason"))
                    .unwrap_or_default();
                prelude += &MOUNTS
                    .replace("{max}", &number(&path, "max").unwrap_or(255).to_string())
                    .replace("{shape}", &js_regex(&text(&path, "pattern")))
                    .replace("{reason}", &format!("{:?}", text(&path, "reason")))
                    .replace("{volume_shape}", &js_regex(&text(&volume, "pattern")))
                    .replace("{overlap}", &format!("{overlap:?}"));
                "return next({ mounts: addMount(spec.mounts, volume, path) });".to_owned()
            }
            other => {
                return Err(format!(
                    "unknown accepts `{other}`: {}",
                    s.field.full_name()
                ));
            }
        };
        implementations.push(format!(
            "{}({}) {{\n      {body}\n    }},",
            s.name,
            sig_names(s)
        ));
        if let Some(alt) = &s.alt {
            uses.mebibytes = true;
            uses.size = true;
            interface.push(format!(
                "  /** Like `{}` but as a size, rounded up to whole MiB. */\n  {alt}(size: ByteSize): {name};",
                s.name
            ));
            implementations.push(format!(
                "{alt}(size) {{\n      return next({{ {}: mebibytes({alt:?}, size) }});\n    }},",
                s.name
            ));
        }
    }
    // Rules between fields.
    let one_of = list(&rules, "one_of");
    let excluded_by = text(&rules, "excluded_by");
    let excludes = list(&rules, "excludes");
    let label = text(&rules, "excludes_label");
    let allowed_modes = list(&rules, "allows_mode");
    let key = |f: &str| setter_of(f);
    let (first, second) = match one_of.as_slice() {
        [a, b] => (key(a)?, key(b)?),
        _ => return Err(format!("{}: one_of needs two fields", request.full_name())),
    };
    let mut checks = vec![format!(
        "if (spec.{first} !== undefined && spec.{second} !== undefined) throw new MachineConfigError({second:?}, 'cannot be combined with {first}');"
    )];
    let mut excluded = Vec::new();
    for f in &excludes {
        let field = request
            .get_field_by_name(f)
            .ok_or("unknown excluded field")?;
        let is_plan = setters
            .iter()
            .any(|s| s.field.name() == *f && s.kind == "plan");
        let (cond, verb) = if field.is_list() {
            (format!("spec.{}.length", setter_of(f)?), "are")
        } else if is_plan && !allowed_modes.is_empty() {
            let stem = setter_of(f)?;
            let modes: Vec<String> = allowed_modes
                .iter()
                .map(|mode| format!("spec.{stem}.mode !== {mode:?}"))
                .collect();
            (format!("spec.{stem} && {}", modes.join(" && ")), "is")
        } else {
            (format!("spec.{}", setter_of(f)?), "is")
        };
        excluded.push(format!(
            "if ({cond}) throw new MachineConfigError({:?}, '{verb} unsupported for {label}');",
            field.json_name()
        ));
    }
    let chosen = key(&excluded_by)?;
    checks.push(format!(
        "if (spec.{chosen} !== undefined) {{\n        {}\n      }} else if (spec.{first} === undefined) throw new MachineConfigError({first:?}, 'or {second} is required');",
        excluded.join("\n        ")
    ));
    // The request.
    let mut entries = Vec::new();
    for f in request.fields() {
        let opts = field_opts(cx, &f);
        let from = text(&opts, "from");
        let json = f.json_name().to_owned();
        let setter = text(&opts, "setter");
        let accepts = text(&opts, "accepts");
        let entry = match (from.as_str(), accepts.as_str()) {
            ("uuid", _) => "requestId: randomUUID()".to_owned(),
            ("name", _) => format!("{json}: nameValue"),
            (_, "u32") => {
                let s = setters.iter().find(|s| s.name == setter).ok_or("setter")?;
                if f.supports_presence() && s.sdk_default.is_empty() {
                    format!("{json}: spec.{}", spec_key(s))
                } else {
                    let default = if s.sdk_default.is_empty() {
                        "0"
                    } else {
                        &s.sdk_default
                    };
                    format!("{json}: spec.{} ?? {default}", spec_key(s))
                }
            }
            (_, "plan") => {
                let s = setters.iter().find(|s| s.name == setter).ok_or("setter")?;
                format!("...attachment(spec.{})", spec_key(s))
            }
            (_, "mount") => {
                let s = setters.iter().find(|s| s.name == setter).ok_or("setter")?;
                format!("{json}: spec.{}", spec_key(s))
            }
            _ => continue,
        };
        entries.push(entry);
    }
    let boot_disk = setters
        .iter()
        .find(|s| s.kind == "system_disk")
        .map(|s| format!("{}: spec.system", s.field.json_name()))
        .ok_or("no system disk setter")?;
    let image_field = setters
        .iter()
        .find(|s| s.kind == "image")
        .map(|s| s.field.json_name().to_owned())
        .ok_or("no image setter")?;
    let image_requires = camel(&text(
        &field_opts(cx, &request.get_field_by_name(&excluded_by).ok_or("image")?),
        "requires",
    ));
    let start_requires = camel(&text(o, "requires"));
    uses.host_check = true;
    let start = format!(
        "async start() {{\n      {checks}\n      const request = {{ {entries} }};\n      await gate(\"start\", {start_requires:?});\n      if (spec.{chosen} === undefined) return send({{ ...request, {boot_disk} }});\n      const target = imageTarget({chosen:?}, spec.{chosen});\n      await gate(\"start\", {image_requires:?});\n      return send({{ ...request, {image_field}: target }});\n    }},",
        checks = checks.join("\n      "),
        entries = entries.join(", ")
    );
    let deadline_ms = deadline(o);
    let body = vec![
        "const nameValue = optionalText(\"name\", name, undefined, \"must be a non-empty string when given\");".to_owned(),
        format!(
            "const send = (request: object) =>\n        replayed(\"start\", async () => hooks.adopt(toMachineReply(await (await t.machines()).call(Machines.method.{rpc}, request, t.signal, {deadline_ms}))));",
            rpc = lower_first(method.name())
        ),
        format!(
            "const make = (spec: StartSpec): {name} => {{\n      const next = (change: Partial<StartSpec>) => make({{ ...spec, ...change }});\n      return {{\n    {} \n    {start}\n      }};\n    }};",
            implementations.join("\n    ")
        ),
        "return make({ mounts: [] });".to_owned(),
    ];
    let prelude = format!(
        "\ninterface MountSpec {{ readonly volume: string; readonly volumeId: string; readonly path: string }}\n\ninterface StartSpec {{\n{}\n}}\n{prelude}",
        spec.join("\n")
    );
    let types = format!(
        "{}\nexport interface {name} {{\n{}\n  /** Retries once after a lost connection; the host replays the original machine. */\n  start(): Promise<Machine>;\n}}\n",
        crate::core::Docs::new(&request.parent_file()).jsdoc(request.path(), ""),
        interface.join("\n")
    );
    Ok(Built {
        op: Op {
            doc: cx.docs.jsdoc(method.path(), "    "),
            name: "builder".into(),
            params: "name?: string".into(),
            ret: name,
            body,
            sync: true,
            state: Vec::new(),
            group: None,
            gated: false,
            on_handle: String::new(),
            hidden: false,
        },
        types,
        prelude,
        models,
    })
}

fn sig_names(s: &Setter) -> &str {
    match s.kind.as_str() {
        "system_disk" => "disk",
        "image" => "image",
        "plan" => "plan",
        "mount" => "volume, path",
        _ => &s.name,
    }
}

fn plan_stem(cx: &Context, f: &FieldDescriptor) -> Option<(String, String)> {
    plan_of(cx, f).map(|(stem, _, plan)| (stem, plan))
}

/// Where a builder keeps the value of a setter: the setter's name, or the request field's.
fn spec_key(s: &Setter) -> &str {
    match s.kind.as_str() {
        "system_disk" => "system",
        "mount" => s.field.name(),
        _ => &s.name,
    }
}
