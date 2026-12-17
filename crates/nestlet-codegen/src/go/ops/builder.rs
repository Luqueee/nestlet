//! The fluent builder of a request: one setter per annotated request field, the rules between
//! fields, and a `Start` that checks them and sends the request. A setter that fails keeps its
//! error and the builder reports it at `Start`.

use prost_reflect::{DynamicMessage, FieldDescriptor, Kind, MessageDescriptor, MethodDescriptor};

use super::{capability, deadline, field_opts, plan_of, rpc};
use crate::core::Context;
use crate::core::model::{Extensions, flag, number, option, option_message, text};
use crate::go::{
    Member, exported, indent, literal, local, pb_field, pb_message, quote, struct_decl,
};

struct Setter {
    name: String,
    kind: String,
    field: FieldDescriptor,
    alt: Option<String>,
    sdk_default: String,
    min: u64,
    max: u64,
    reason: String,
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
        let reason = if !given.is_empty() {
            given
        } else if min == 1 && max == u64::from(u32::MAX) {
            "must be a positive 32-bit integer".to_owned()
        } else {
            String::new()
        };
        out.push(Setter {
            reason,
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

/// Where a builder keeps the value of a setter.
fn key(s: &Setter) -> String {
    match s.kind.as_str() {
        "system_disk" => "system".to_owned(),
        "mount" => local(s.field.json_name()),
        _ => local(&s.name),
    }
}

fn member_type(s: &Setter) -> Result<&'static str, String> {
    Ok(match s.kind.as_str() {
        "system_disk" => "string",
        "image" => "ImageRef",
        "u32" if s.field.supports_presence() => "*uint32",
        "u32" => "uint32",
        "plan" => "*NetworkPlan",
        "mount" => "[]mountSpec",
        other => {
            return Err(format!(
                "{}: unknown accepts `{other}`",
                s.field.full_name()
            ));
        }
    })
}

/// The condition that tells a setter was used.
fn present(s: &Setter) -> String {
    let k = key(s);
    match s.kind.as_str() {
        "system_disk" => format!("b.{k} != \"\""),
        "mount" => format!("len(b.{k}) > 0"),
        _ => format!("b.{k} != nil"),
    }
}

/// The condition that tells a setter was not used.
fn absent(s: &Setter) -> String {
    let k = key(s);
    match s.kind.as_str() {
        "system_disk" => format!("b.{k} == \"\""),
        "mount" => format!("len(b.{k}) == 0"),
        _ => format!("b.{k} == nil"),
    }
}

fn setter_of<'a>(setters: &'a [Setter], field: &str) -> Result<&'a Setter, String> {
    setters
        .iter()
        .find(|s| s.field.name() == field)
        .ok_or_else(|| format!("{field} has no setter"))
}

fn list(m: &DynamicMessage, field: &str) -> Vec<String> {
    m.get_field_by_name(field)
        .and_then(|v| {
            v.as_list().map(|l| {
                l.iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect()
            })
        })
        .unwrap_or_default()
}

pub fn build(
    cx: &Context,
    method: &MethodDescriptor,
    o: &DynamicMessage,
) -> Result<String, String> {
    let name = text(o, "builder");
    let request = method.input();
    let rules = option(&request.options(), &cx.ext.builder).ok_or_else(|| {
        format!(
            "{}: the request needs (nestlet.builder)",
            request.full_name()
        )
    })?;
    let setters = setters(cx, &request)?;
    let one_of = list(&rules, "one_of");
    let excluded_by = text(&rules, "excluded_by");
    let excludes = list(&rules, "excludes");
    let label = text(&rules, "excludes_label");
    let allowed_modes = list(&rules, "allows_mode");
    let [first_field, second_field] = one_of.as_slice() else {
        return Err(format!("{}: one_of needs two fields", request.full_name()));
    };
    let first = setter_of(&setters, first_field)?;
    let second = setter_of(&setters, second_field)?;
    let chosen = setter_of(&setters, &excluded_by)?;

    // The type.
    let mut members = vec![
        Member {
            doc: String::new(),
            name: "client".into(),
            ty: "*Client".into(),
            tag: String::new(),
        },
        Member {
            doc: String::new(),
            name: "name".into(),
            ty: "string".into(),
            tag: String::new(),
        },
    ];
    for s in &setters {
        members.push(Member {
            doc: String::new(),
            name: key(s),
            ty: member_type(s)?.to_owned(),
            tag: String::new(),
        });
    }
    members.push(Member {
        doc: String::new(),
        name: "err".into(),
        ty: "error".into(),
        tag: String::new(),
    });
    let mut out = struct_decl(&cx.docs.go_comment(request.path(), ""), &name, &members);
    out +=
        "\ntype mountSpec struct {\n\tvolume   string\n\tvolumeID string\n\tpath     string\n}\n";
    out += &format!(
        "\n{}func (c *Client) Builder(name string) *{name} {{\n\treturn &{name}{{client: c, name: name}}\n}}\n",
        cx.docs.go_comment(method.path(), "")
    );
    out += &format!(
        "\n// fail keeps the first error of a setter; Start reports it.\nfunc (b *{name}) fail(err error) *{name} {{\n\tif b.err == nil {{\n\t\tb.err = err\n\t}}\n\treturn b\n}}\n"
    );
    let mut prelude = String::new();
    for s in &setters {
        let doc = cx.docs.go_comment(s.field.path(), "");
        let k = key(s);
        let go = exported(&s.name);
        let p = local(&s.name);
        match s.kind.as_str() {
            "system_disk" => {
                prelude += "\n// SystemDiskRef names a system disk: a *SystemDisk, or a DiskID.\ntype SystemDiskRef interface {\n\tsystemDiskID() string\n}\n\n// DiskID is a system disk referred to by its id.\ntype DiskID string\n\nfunc (d DiskID) systemDiskID() string { return string(d) }\n\nfunc (d *SystemDisk) systemDiskID() string { return d.ID }\n";
                out += &format!(
                    "\n{doc}func (b *{name}) {go}(disk SystemDiskRef) *{name} {{\n\tvar id string\n\tif disk != nil {{\n\t\tid = disk.systemDiskID()\n\t}}\n\tif id == \"\" {{\n\t\treturn b.fail(&ConfigError{{Field: {}, Problem: \"must be a SystemDisk or its id\"}})\n\t}}\n\tb.{k} = id\n\treturn b\n}}\n",
                    quote(&s.name)
                );
            }
            "image" => {
                out += &format!(
                    "\n{doc}func (b *{name}) {go}(image ImageRef) *{name} {{\n\tif _, _, err := imageParts({}, image); err != nil {{\n\t\treturn b.fail(err)\n\t}}\n\tb.{k} = image\n\treturn b\n}}\n",
                    quote(&s.name)
                );
            }
            "u32" => {
                let mut invalid = Vec::new();
                if s.min > 0 {
                    invalid.push(format!("{p} < {}", s.min));
                }
                if s.max < u64::from(u32::MAX) {
                    invalid.push(format!("{p} > {}", s.max));
                }
                if s.reason.is_empty() {
                    return Err(format!(
                        "{}: a u32 setter needs a reason",
                        s.field.full_name()
                    ));
                }
                let check = if invalid.is_empty() {
                    String::new()
                } else {
                    format!(
                        "\tif {} {{\n\t\treturn b.fail(&ConfigError{{Field: {}, Problem: {}}})\n\t}}\n",
                        invalid.join(" || "),
                        quote(&s.name),
                        quote(&s.reason)
                    )
                };
                let value = if s.field.supports_presence() {
                    format!("&{p}")
                } else {
                    p.clone()
                };
                out += &format!(
                    "\n{doc}func (b *{name}) {go}({p} uint32) *{name} {{\n{check}\tb.{k} = {value}\n\treturn b\n}}\n",
                );
            }
            "plan" => {
                if plan_of(cx, &s.field).is_none() {
                    return Err(format!(
                        "{}: accepts plan on a non-plan field",
                        s.field.full_name()
                    ));
                }
                out += &format!(
                    "\n{doc}func (b *{name}) {go}(plan NetworkPlan) *{name} {{\n\tchecked, err := plan.checked()\n\tif err != nil {{\n\t\treturn b.fail(err)\n\t}}\n\tb.{k} = &checked\n\treturn b\n}}\n"
                );
            }
            "mount" => {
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
                prelude += &format!(
                    "\n// addMount validates one more mount of a machine against those already given.\nfunc addMount(existing []mountSpec, volume VolumeRef, path string) ([]mountSpec, error) {{\n\tvar name, id string\n\tif volume != nil {{\n\t\tname, id = volume.volumeTarget()\n\t}}\n\tif err := checkReference(\"mount\", \"Volume\", name, {}); err != nil {{\n\t\treturn nil, err\n\t}}\n\tif len(path) > {} || !matches({}, path) || !normalized(path) {{\n\t\treturn nil, &ConfigError{{Field: \"mount\", Problem: {}}}\n\t}}\n\tfor _, other := range existing {{\n\t\tif other.path == path || strings.HasPrefix(other.path, path+\"/\") || strings.HasPrefix(path, other.path+\"/\") {{\n\t\t\treturn nil, &ConfigError{{Field: \"mount\", Problem: {}}}\n\t\t}}\n\t}}\n\treturn append(existing[:len(existing):len(existing)], mountSpec{{volume: name, volumeID: id, path: path}}), nil\n}}\n",
                    quote(&text(&volume, "pattern")),
                    number(&path, "max").unwrap_or(255),
                    quote(&text(&path, "pattern")),
                    quote(&text(&path, "reason")),
                    quote(&overlap)
                );
                out += &format!(
                    "\n{doc}func (b *{name}) {go}(volume VolumeRef, path string) *{name} {{\n\tmounts, err := addMount(b.{k}, volume, path)\n\tif err != nil {{\n\t\treturn b.fail(err)\n\t}}\n\tb.{k} = mounts\n\treturn b\n}}\n"
                );
            }
            other => {
                return Err(format!(
                    "unknown accepts `{other}`: {}",
                    s.field.full_name()
                ));
            }
        }
        if let Some(alt) = &s.alt {
            let value = if s.field.supports_presence() {
                "&mib"
            } else {
                "mib"
            };
            out += &format!(
                "\n// {} is like {go} but as a size in bytes, rounded up to whole MiB.\nfunc (b *{name}) {}(size uint64) *{name} {{\n\tmib, err := mebibytes({}, size)\n\tif err != nil {{\n\t\treturn b.fail(err)\n\t}}\n\tb.{k} = {value}\n\treturn b\n}}\n",
                exported(alt),
                exported(alt),
                quote(alt)
            );
        }
    }
    out += &prelude;

    // Start.
    let (first_k, second_k) = (key(first), key(second));
    let mut checks = format!(
        "if {} && {} {{\n\treturn nil, &ConfigError{{Field: {}, Problem: {}}}\n}}\n",
        present(first),
        present(second),
        quote(&second.name),
        quote(&format!("cannot be combined with {}", first_k))
    );
    let mut excluded = String::new();
    for f in &excludes {
        let field = request
            .get_field_by_name(f)
            .ok_or("unknown excluded field")?;
        let s = setter_of(&setters, f)?;
        let verb = if field.is_list() { "are" } else { "is" };
        let mut found = present(s);
        if s.kind == "plan" {
            for mode in &allowed_modes {
                found += &format!(" && b.{}.Mode != {}", key(s), quote(mode));
            }
        }
        excluded += &format!(
            "\tif {found} {{\n\t\treturn nil, &ConfigError{{Field: {}, Problem: {}}}\n\t}}\n",
            quote(field.json_name()),
            quote(&format!("{verb} unsupported for {label}"))
        );
    }
    checks += &format!(
        "if {} {{\n{excluded}}} else if {} {{\n\treturn nil, &ConfigError{{Field: {}, Problem: {}}}\n}}\n",
        present(chosen),
        absent(first),
        quote(&first_k),
        quote(&format!("or {second_k} is required"))
    );
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut defaults = String::new();
    let mut plan = None;
    let mut mount_field = None;
    for f in request.fields() {
        let opts = field_opts(cx, &f);
        let from = text(&opts, "from");
        let setter = text(&opts, "setter");
        let accepts = text(&opts, "accepts");
        let go = pb_field(f.name());
        match (from.as_str(), accepts.as_str()) {
            ("uuid", _) => pairs.push((go, "newRequestID()".into())),
            ("name", _) => pairs.push((go, "b.name".into())),
            (_, "u32") => {
                let s = setters.iter().find(|s| s.name == setter).ok_or("setter")?;
                let k = key(s);
                if s.sdk_default.is_empty() {
                    pairs.push((go, format!("b.{k}")));
                } else {
                    defaults += &format!(
                        "{k} := b.{k}\nif {k} == 0 {{\n\t{k} = {}\n}}\n",
                        s.sdk_default
                    );
                    pairs.push((go, k));
                }
            }
            (_, "plan") => {
                let s = setters.iter().find(|s| s.name == setter).ok_or("setter")?;
                plan = Some(key(s));
                pairs.push((go, "network".into()));
                pairs.push(("Nat".into(), "nat".into()));
            }
            (_, "mount") => {
                let s = setters.iter().find(|s| s.name == setter).ok_or("setter")?;
                mount_field = Some((
                    go.clone(),
                    key(s),
                    pb_message(&match f.kind() {
                        Kind::Message(m) => m,
                        _ => return Err("mounts are messages".into()),
                    }),
                ));
                pairs.push((go, "mounts".into()));
            }
            _ => {}
        }
    }
    let plan = plan.ok_or("no plan setter")?;
    let (_, mount_key, mount_message) = mount_field.ok_or("no mount setter")?;
    let boot_disk = pb_field(first.field.name());
    let image_field = pb_field(chosen.field.name());
    let image_requires = text(
        &field_opts(cx, &request.get_field_by_name(&excluded_by).ok_or("image")?),
        "requires",
    );
    let start_requires = text(o, "requires");
    let mut start = format!("{checks}{defaults}");
    start += &format!("network, nat := attachment(b.{plan})\n");
    start += &format!(
        "mounts := make([]*wire.{mount_message}, 0, len(b.{mount_key}))\nfor _, mount := range b.{mount_key} {{\n\tmounts = append(mounts, &wire.{mount_message}{{Volume: mount.volume, VolumeId: mount.volumeID, Path: mount.path}})\n}}\n"
    );
    start += &format!(
        "req := &wire.{}{{\n{}}}\n",
        pb_message(&request),
        indent(&literal(&pairs), 1)
    );
    start += &format!(
        "if _, err := b.client.gate(ctx, \"start\", {}, \"\"); err != nil {{\n\treturn nil, err\n}}\nif b.{} == nil {{\n\treq.{boot_disk} = b.{first_k}\n\treturn b.send(ctx, req)\n}}\n",
        capability(&start_requires),
        key(chosen)
    );
    start += &format!(
        "imageHost, imageReference, err := imageParts({}, b.{})\nif err != nil {{\n\treturn nil, err\n}}\nif _, err := b.client.gate(ctx, \"start\", {}, \"\"); err != nil {{\n\treturn nil, err\n}}\nreq.{image_field} = &wire.ImageRef{{HostId: imageHost, Reference: imageReference}}\nreturn b.send(ctx, req)\n",
        quote(&chosen.name),
        key(chosen),
        capability(&image_requires)
    );
    out += &format!(
        "\n// Start retries once after a lost connection; the host replays the original machine.\nfunc (b *{name}) Start(ctx context.Context) (*Machine, error) {{\n\tif b.err != nil {{\n\t\treturn nil, b.err\n\t}}\n{}}}\n",
        indent(&start, 1)
    );
    let output = method.output();
    out += &format!(
        "\nfunc (b *{name}) send(ctx context.Context, req *wire.{}) (*Machine, error) {{\n\tc := b.client\n\treply, err := replayed(ctx, func() (*wire.{}, error) {{\n\t\tcallCtx, cancel := context.WithTimeout(ctx, {})\n\t\tdefer cancel()\n\t\treply, err := c.wire.{}(callCtx, req)\n\t\treturn reply, failure(ctx, {}, err)\n\t}})\n\tif err != nil {{\n\t\treturn nil, err\n\t}}\n\tstate, err := machineReplyFromWire(reply, \"\")\n\tif err != nil {{\n\t\treturn nil, err\n\t}}\n\treturn c.adopt(state, nil), nil\n}}\n",
        pb_message(&request),
        pb_message(&output),
        deadline(o, "req"),
        rpc(method),
        quote(&text(o, "operation"))
    );
    let _ = flag(o, "idempotent");
    let _ = Extensions::new;
    Ok(out)
}
