//! The Go target: the same annotations, rendered as the generated layer of a Go package.
//!
//! Per proto file `<name>` it writes `<name>_gen.go` (the models and their wire mappers),
//! `<name>_ops_gen.go` and `<name>_builder_gen.go` (the client's operations, the handle's
//! methods, the fluent builder), `<name>_plan_gen.go` (plan constructors) and
//! `<name>_reasons_gen.go` (the reason-to-kind table), plus `support_gen.go` once: the argument
//! checks and stream helpers every operation shares. The output is gofmt-clean by construction.

mod doc;
mod models;
mod ops;
mod plans;
mod reasons;

use prost_reflect::{DescriptorPool, FileDescriptor, MessageDescriptor};

use crate::core::{Language, Output, Params, stem};

const SUPPORT: &str = include_str!("../../templates/go/support.go.tmpl");

pub struct Go;

impl Language for Go {
    fn name(&self) -> &'static str {
        "go"
    }

    fn render(
        &self,
        pool: &DescriptorPool,
        files: &[String],
        params: &Params,
    ) -> Result<Vec<Output>, String> {
        render(pool, files, params)
    }
}

/// Go renders the files in this order of groups; each group is optional.
fn render(pool: &DescriptorPool, files: &[String], params: &Params) -> Result<Vec<Output>, String> {
    let mut outputs = Vec::new();
    let mut ops_written = false;
    let mut split_bodies = Vec::new();
    for name in files {
        let file = pool
            .get_file_by_name(name)
            .ok_or_else(|| format!("{name} is not in the request"))?;
        let stem = stem(&file);
        let unit = Unit {
            package: &params.package,
            wire: &params.wire,
            model: &params.model,
            source: name.rsplit('/').next().unwrap_or(name),
        };
        let split = split_models(&file, params);
        if params.models
            && let Some(body) = models::models(pool, &file, split)?
        {
            if split {
                let package = params.model.rsplit('/').next().unwrap_or(&params.model);
                let unit = Unit { package, ..unit };
                outputs.push((format!("{package}/{stem}_gen.go"), unit.file(&body)));
                split_bodies.push(body);
            } else {
                outputs.push((format!("{stem}_gen.go"), unit.file(&body)));
            }
        }
        if params.client
            && let Some(client) = ops::client(pool, &file)?
        {
            if !client.ops.is_empty() {
                outputs.push((format!("{stem}_ops_gen.go"), unit.file(&client.ops)));
            }
            if let Some(builder) = client.builder {
                outputs.push((format!("{stem}_builder_gen.go"), unit.file(&builder)));
            }
            // The machines SDK keeps its helpers in `sdks/go/src/support.go` (task 3.3).
            ops_written |= !ops::hand_ops(&file);
        }
        if params.plans
            && !hand_plans(&file)
            && let Some(body) = plans::plans(pool, &file)?
        {
            outputs.push((format!("{stem}_plan_gen.go"), unit.file(&body)));
        }
        if params.reasons
            && let Some(body) = reasons::table(pool, &file)?
        {
            outputs.push((format!("{stem}_reasons_gen.go"), unit.file(&body)));
        }
    }
    let unit = Unit {
        package: &params.package,
        wire: &params.wire,
        model: &params.model,
        source: "the API description",
    };
    if !split_bodies.is_empty() {
        outputs.push((
            "models_alias_gen.go".to_owned(),
            unit.file(&aliases(&params.model, &split_bodies)),
        ));
    }
    if ops_written {
        outputs.push(("support_gen.go".to_owned(), unit.file(SUPPORT)));
    }
    Ok(outputs)
}

/// The machines models go into their own package when `model=` names it; the root package
/// keeps every name through `models_alias_gen.go`.
fn split_models(file: &FileDescriptor, params: &Params) -> bool {
    !params.model.is_empty() && file.package_name() == "nestlet.machines.v1"
}

/// The root package's view of the split models: a type alias for every type, a constant for
/// every constant, and an unexported variable for each helper the client calls
/// (`imageFromWire`, `imageTarget`), read off the generated models.
fn aliases(model: &str, bodies: &[String]) -> String {
    let package = model.rsplit('/').next().unwrap_or(model);
    let (mut types, mut consts, mut helpers) = (Vec::new(), Vec::new(), Vec::new());
    let exported = |name: &str| name.starts_with(|c: char| c.is_uppercase());
    for line in bodies.iter().flat_map(|b| b.lines()) {
        if let Some(rest) = line.strip_prefix("type ") {
            let name = rest.split(' ').next().unwrap_or_default();
            if exported(name) {
                types.push(format!("type {name} = {package}.{name}"));
            }
        } else if let Some(rest) = line.strip_prefix('\t')
            && rest.contains(" = \"")
            && exported(rest)
        {
            let name = rest.split(' ').next().unwrap_or_default();
            consts.push(format!("const {name} = {package}.{name}"));
        } else if let Some(rest) = line.strip_prefix("func ")
            && exported(rest)
        {
            let name = rest.split('(').next().unwrap_or_default();
            let mut chars = name.chars();
            let first = chars
                .next()
                .map(|c| c.to_ascii_lowercase())
                .unwrap_or_default();
            helpers.push(format!("var {first}{} = {package}.{name}", chars.as_str()));
        }
    }
    // The order of the files differs between protoc and a descriptor set.
    for list in [&mut types, &mut consts, &mut helpers] {
        list.sort();
    }
    format!(
        "// The models are declared in package {package}; these are the names the SDK exposes.\n\n{}\n\n{}\n\n// The helpers the client uses to read replies.\n{}\n",
        types.join("\n"),
        consts.join("\n"),
        helpers.join("\n")
    )
}

/// The machines network plans are written by hand (task 3.2 of `retire-nestlet-codegen`) in
/// `sdks/go/src/network_plan.go`; another file's plans are still generated.
fn hand_plans(file: &FileDescriptor) -> bool {
    file.name() == "nestlet/machines/v1/network.proto"
}

/// What every generated file shares.
struct Unit<'a> {
    package: &'a str,
    wire: &'a str,
    /// The import path of the models package; empty when they are in `package`.
    model: &'a str,
    source: &'a str,
}

/// Packages the generated code may use, each recognized by `<name>.` in the code.
const STANDARD: [(&str, &str); 16] = [
    ("bytes", "bytes."),
    ("context", "context."),
    ("crypto/rand", "rand."),
    ("encoding/json", "json."),
    ("errors", "errors."),
    ("fmt", "fmt."),
    ("io", "io."),
    ("math", "math."),
    ("os", "os."),
    ("regexp", "regexp."),
    ("slices", "slices."),
    ("strconv", "strconv."),
    ("strings", "strings."),
    ("sync", "sync."),
    ("syscall", "syscall."),
    ("time", "time."),
];

impl Unit<'_> {
    /// A Go file: the header, the imports the body uses and the body.
    fn file(&self, body: &str) -> String {
        let code: String = body
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .map(|l| format!("{l}\n"))
            .collect();
        let uses = |token: &str| {
            code.match_indices(token).any(|(at, _)| {
                at == 0
                    || !code.as_bytes()[at - 1].is_ascii_alphanumeric()
                        && code.as_bytes()[at - 1] != b'.'
            })
        };
        let std: Vec<String> = STANDARD
            .iter()
            .filter(|(_, token)| uses(token))
            .map(|(path, _)| format!("\t\"{path}\""))
            .collect();
        let mut external = Vec::new();
        if uses("codes.") {
            external.push("\t\"google.golang.org/grpc/codes\"".to_owned());
        }
        if uses("grpc.") {
            external.push("\t\"google.golang.org/grpc\"".to_owned());
        }
        if uses("wire.") {
            external.push(format!("\t\"{}\"", self.wire));
        }
        if uses(&format!(
            "{}.",
            self.model.rsplit('/').next().unwrap_or_default()
        )) && !self.model.is_empty()
        {
            external.push(format!("\t\"{}\"", self.model));
        }
        external.sort();
        let mut imports = Vec::new();
        if !std.is_empty() {
            imports.push(std.join("\n"));
        }
        if !external.is_empty() {
            imports.push(external.join("\n"));
        }
        let imports = if imports.is_empty() {
            String::new()
        } else {
            format!("import (\n{}\n)\n\n", imports.join("\n\n"))
        };
        format!(
            "// Code generated by nestlet-codegen from {}. DO NOT EDIT.\n\npackage {}\n\n{imports}{}",
            self.source,
            self.package,
            body.trim_start_matches('\n')
        )
    }
}

/// `memory_mib` as `MemoryMib`: the name protoc-gen-go gives a field.
pub(crate) fn pb_field(name: &str) -> String {
    let mut out = String::new();
    let mut up = true;
    for c in name.chars() {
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

/// The Go name of a message of the wire package: nested names are joined by `_`.
pub(crate) fn pb_message(m: &MessageDescriptor) -> String {
    crate::core::model::ts_name(m)
}

const INITIALISMS: [(&str, &str); 8] = [
    ("Id", "ID"),
    ("Ip", "IP"),
    ("Dns", "DNS"),
    ("Dhcp", "DHCP"),
    ("Nat", "NAT"),
    ("Tcp", "TCP"),
    ("Ipv4", "IPv4"),
    ("Url", "URL"),
];

/// `hostId` as `HostID`, `memoryMiB` as `MemoryMiB`: an exported Go name.
pub(crate) fn exported(camel: &str) -> String {
    let mut words = Vec::new();
    let mut word = String::new();
    for c in camel.chars() {
        if c.is_ascii_uppercase()
            && !word.is_empty()
            && !word.chars().all(|w| w.is_ascii_uppercase())
        {
            words.push(std::mem::take(&mut word));
        }
        word.push(c);
    }
    words.push(word);
    let mut out = String::new();
    for word in words {
        let mut chars = word.chars();
        let first = chars
            .next()
            .map(|c| c.to_ascii_uppercase())
            .unwrap_or_default();
        let word = format!("{first}{}", chars.as_str());
        out.push_str(
            INITIALISMS
                .iter()
                .find(|(from, _)| *from == word)
                .map_or(word.as_str(), |(_, to)| to),
        );
    }
    out
}

/// `diskId` as `diskID`: a Go parameter or local name.
pub(crate) fn local(camel: &str) -> String {
    let name = exported(camel);
    let upper = name.chars().take_while(char::is_ascii_uppercase).count();
    let keep = if upper == name.chars().count() || upper <= 1 {
        upper.max(1)
    } else {
        upper - 1
    };
    let (head, tail) = name.split_at(keep);
    let head = head.to_ascii_lowercase();
    // `type` and the like cannot name a variable.
    match format!("{head}{tail}").as_str() {
        "type" | "func" | "range" | "map" | "var" | "go" | "package" => format!("{head}{tail}_"),
        other => other.to_owned(),
    }
}

/// The member of a dash-separated SDK string as a Go name: `cleanup-failed` is `CleanupFailed`.
pub(crate) fn member(value: &str) -> String {
    value
        .split('-')
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        })
        .collect()
}

/// A Go interpreted string literal.
pub(crate) fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Indents every non-empty line of `text` by `n` tabs.
pub(crate) fn indent(text: &str, n: usize) -> String {
    let pad = "\t".repeat(n);
    text.lines()
        .map(|l| {
            if l.is_empty() {
                "\n".to_owned()
            } else {
                format!("{pad}{l}\n")
            }
        })
        .collect()
}

/// One `name type tag` line of a struct, or of a parameter-like list.
pub(crate) struct Member {
    pub doc: String,
    pub name: String,
    pub ty: String,
    pub tag: String,
}

/// A struct declaration as gofmt prints it: consecutive members without a comment between them
/// are aligned in columns.
pub(crate) fn struct_decl(doc: &str, name: &str, members: &[Member]) -> String {
    let mut out = format!("{doc}type {name} struct {{\n");
    let mut at = 0;
    while at < members.len() {
        let mut end = at + 1;
        while end < members.len() && members[end].doc.is_empty() {
            end += 1;
        }
        let group = &members[at..end];
        let width = group.iter().map(|m| m.name.len()).max().unwrap_or(0);
        let ty_width = group.iter().map(|m| m.ty.len()).max().unwrap_or(0);
        for (i, m) in group.iter().enumerate() {
            if i == 0 {
                out.push_str(&indent(m.doc.trim_end_matches('\n'), 1).replace("\n\n", "\n"));
                if !m.doc.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            if m.name.is_empty() {
                out.push_str(&format!("\t{}\n", m.ty));
            } else if m.tag.is_empty() {
                out.push_str(&format!("\t{:<width$} {}\n", m.name, m.ty));
            } else {
                out.push_str(&format!(
                    "\t{:<width$} {:<ty_width$} {}\n",
                    m.name, m.ty, m.tag
                ));
            }
        }
        at = end;
    }
    out.push_str("}\n");
    out
}

/// `Key: value` lines of a composite literal, values aligned as gofmt does.
pub(crate) fn literal(pairs: &[(String, String)]) -> String {
    let width = pairs.iter().map(|(k, _)| k.len() + 1).max().unwrap_or(0);
    pairs
        .iter()
        .map(|(k, v)| format!("{:<width$} {v},\n", format!("{k}:")))
        .collect()
}
