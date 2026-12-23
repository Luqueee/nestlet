//! The reply messages annotated `(nestlet.model)` and the enums annotated `(nestlet.enum_model)`
//! as Python values, with the functions that build them from the wire messages.

use prost_reflect::{
    DescriptorPool, DynamicMessage, EnumDescriptor, FieldDescriptor, FileDescriptor, Kind,
    MessageDescriptor,
};

use super::{Imports, WIDTH, constant};
use crate::core::model::{
    Extensions, enum_values, field_options, flag, gate, option_message, strings, synthetic, text,
};
use crate::core::{Context, quote, stem, upper_snake};

/// Hand-written base classes: the model, the module of its base and the base.
const MIXINS: [(&str, &str, &str); 1] = [("Image", ".._plans", "ImageBase")];

/// The hand-written module that declares `invalid_reply`.
const ERRORS: &str = ".._errors";

const PARSE_JSON: &str = "\
def _parse_json(text: str, what: str) -> Any:
    try:
        return json.loads(text)
    except ValueError as error:
        raise invalid_reply(what) from error
";

/// What the definitions of a module share while they are rendered.
struct Module<'a, 'w> {
    cx: &'a Context<'a>,
    imports: &'a mut Imports<'w>,
    /// The private tables that turn a wire value into a member of a closed set.
    tables: Vec<String>,
    parses_json: bool,
}

/// The value of a member: `then`, or the second of `unless` when its condition does not hold.
struct Value {
    then: String,
    unless: Option<(String, String)>,
}

impl Value {
    fn plain(then: String) -> Self {
        Self { then, unless: None }
    }

    fn when(condition: String, then: String, otherwise: &str) -> Self {
        Self {
            then,
            unless: Some((condition, otherwise.to_owned())),
        }
    }
}

struct Member {
    name: String,
    doc: String,
    ty: String,
    optional: bool,
    value: Value,
}

/// How a field maps to Python.
struct Mapped {
    ty: String,
    /// Expression that reads the value from the wire message.
    expr: String,
    /// Conditions that make the reply malformed.
    checks: Vec<String>,
    /// Statement that binds the member of a closed set `expr` names; `None` is outside it.
    local: Option<String>,
}

fn scalar(kind: &Kind) -> Option<&'static str> {
    Some(match kind {
        Kind::Double | Kind::Float => "float",
        Kind::Int32
        | Kind::Sint32
        | Kind::Sfixed32
        | Kind::Uint32
        | Kind::Fixed32
        | Kind::Int64
        | Kind::Sint64
        | Kind::Sfixed64
        | Kind::Uint64
        | Kind::Fixed64 => "int",
        Kind::Bool => "bool",
        Kind::String => "str",
        Kind::Bytes => "bytes",
        Kind::Enum(_) | Kind::Message(_) => return None,
    })
}

/// `sizeBytes` as `size_bytes`, `memoryMiB` as `memory_mib`, `MachineReply` as `machine_reply`.
fn snake(camel: &str) -> String {
    upper_snake(&camel.replace("MiB", "Mib")).to_ascii_lowercase()
}

fn converter(model: &str) -> String {
    format!("to_{}", snake(model))
}

fn member_name(f: &FieldDescriptor, opts: &DynamicMessage) -> String {
    let public = text(opts, "public_name");
    if public.is_empty() {
        f.name().to_owned()
    } else {
        snake(&public)
    }
}

/// The names of all members of the model `m` becomes, those it inherits included.
fn member_names(cx: &Context, m: &MessageDescriptor) -> Vec<String> {
    let flatten = cx
        .model_options(m)
        .map(|o| text(&o, "flatten"))
        .unwrap_or_default();
    let mut names = Vec::new();
    for f in m.fields() {
        let opts = field_options(cx.ext, &f);
        match f.kind() {
            _ if !text(&opts, "internal").is_empty() => {}
            Kind::Message(base) if f.name() == flatten => names.extend(member_names(cx, &base)),
            _ => names.push(member_name(&f, &opts)),
        }
    }
    names
}

/// The name of a message, enum or enum value below its package.
fn below_package<'n>(file: &FileDescriptor, full_name: &'n str) -> &'n str {
    full_name
        .strip_prefix(file.package_name())
        .map_or(full_name, |name| name.trim_start_matches('.'))
}

/// A singular message field: Python reads an absent one as an empty message.
fn is_message(f: &FieldDescriptor) -> bool {
    matches!(f.kind(), Kind::Message(_)) && !f.is_list() && !f.is_map()
}

/// The condition that tells a wire value is present and not its zero value.
fn is_set(f: &FieldDescriptor) -> String {
    if is_message(f) {
        format!("value.HasField({})", quote(f.name()))
    } else {
        format!("value.{}", f.name())
    }
}

fn from_wire(name: &str) -> String {
    format!("_{}_FROM_WIRE", upper_snake(name))
}

impl Module<'_, '_> {
    /// A name of the module generated for `file`, imported unless that is this module.
    fn import(&mut self, file: &FileDescriptor, name: &str) {
        if file.name() != self.cx.file.name() {
            self.imports.add(&format!(".{}", stem(file)), name);
        }
    }

    /// The wire name of a message, enum or enum value of this file.
    fn wire(&mut self, full_name: &str) -> String {
        let module = format!("{}_pb2", stem(self.cx.file));
        self.imports.add(self.imports.wire, &module);
        format!("{module}.{}", below_package(self.cx.file, full_name))
    }

    fn enum_model(&mut self, e: &EnumDescriptor) -> Result<Option<String>, String> {
        let Some(name) = self.cx.enum_name(e) else {
            return Ok(None);
        };
        self.imports.add("collections.abc", "Mapping");
        self.imports.add("enum", "StrEnum");
        self.imports.add("typing", "Final");
        let mut class = format!("class {name}(StrEnum):\n");
        let doc = self.cx.docs.docstring(e.path(), "    ");
        if !doc.is_empty() {
            class += &format!("{doc}\n");
        }
        let mut table = format!("{}: Final[Mapping[int, {name}]] = {{\n", from_wire(&name));
        for (value, string) in enum_values(e)? {
            let member = constant(&string);
            class += &format!("    {member} = {}\n", quote(&string));
            let wire = self.wire(value.full_name());
            table += &format!("    {wire}: {name}.{member},\n");
        }
        self.tables.push(table + "}\n");
        Ok(Some(class))
    }

    /// `owner` is the model of the field and `reply` what an error calls it.
    fn map_field(
        &mut self,
        f: &FieldDescriptor,
        opts: &DynamicMessage,
        owner: &str,
        reply: &str,
    ) -> Result<Mapped, String> {
        let access = format!("value.{}", f.name());
        let name = member_name(f, opts);
        let fail = |what: &str| format!("{}: {what}", f.full_name());
        let validate = option_message(opts, "validate");
        let required = validate.as_ref().is_some_and(|v| flag(v, "required"));
        let mut checks = Vec::new();
        if required || is_message(f) && !flag(opts, "omit_empty") {
            checks.push(format!("not {}", is_set(f)));
        }
        let pattern = validate
            .as_ref()
            .map(|v| text(v, "pattern"))
            .unwrap_or_default();
        if !pattern.is_empty() {
            self.imports.module("re");
            checks.push(format!(
                "re.fullmatch({}, {access}) is None",
                quote(&pattern)
            ));
        }
        let values = validate
            .as_ref()
            .map(|v| strings(v, "values"))
            .unwrap_or_default();
        let mut local = None;
        let mut closed = |table: &str, checks: &mut Vec<String>| {
            local = Some(format!("{name}_value = {table}.get({access})"));
            checks.push(format!("{name}_value is None"));
            format!("{name}_value")
        };
        let (ty, expr) = match (text(opts, "repr").as_str(), f.kind()) {
            ("map", Kind::Message(entry)) if f.is_list() => {
                let mut entry_fields = entry.fields();
                let (Some(key), Some(value)) = (entry_fields.next(), entry_fields.next()) else {
                    return Err(fail("a map needs a key field and a value field"));
                };
                let (Some(k), Some(v)) = (scalar(&key.kind()), scalar(&value.kind())) else {
                    return Err(fail("a map needs scalar keys and values"));
                };
                self.imports.add("collections.abc", "Mapping");
                (
                    format!("Mapping[{k}, {v}]"),
                    format!(
                        "{{entry.{}: entry.{} for entry in {access}}}",
                        key.name(),
                        value.name()
                    ),
                )
            }
            ("timestamp", Kind::Message(m))
                if !f.is_list() && m.full_name() == "google.protobuf.Timestamp" =>
            {
                self.imports.add("datetime", "datetime");
                self.imports.add("datetime", "timezone");
                (
                    "datetime".into(),
                    format!("{access}.ToDatetime(tzinfo=timezone.utc)"),
                )
            }
            ("number", Kind::Int64 | Kind::Uint64) if !f.is_list() => ("int".into(), access),
            ("json", Kind::String) if !f.is_list() => {
                self.parses_json = true;
                self.imports.module("json");
                self.imports.add("typing", "Any");
                self.imports.add(ERRORS, "invalid_reply");
                (
                    "Any".into(),
                    format!(
                        "_parse_json({access}, {})",
                        quote(&format!("{reply} {name}"))
                    ),
                )
            }
            ("", Kind::Message(entry)) if f.is_map() => {
                let key = scalar(&entry.map_entry_key_field().kind());
                let value = scalar(&entry.map_entry_value_field().kind());
                let (Some(k), Some(v)) = (key, value) else {
                    return Err(fail("a map value must be a scalar"));
                };
                self.imports.add("collections.abc", "Mapping");
                (format!("Mapping[{k}, {v}]"), format!("dict({access})"))
            }
            ("", Kind::Message(m)) => {
                let model = self.cx.nested(f, &m)?;
                let convert = converter(&model);
                self.import(&m.parent_file(), &model);
                self.import(&m.parent_file(), &convert);
                if f.is_list() {
                    (
                        format!("tuple[{model}, ...]"),
                        format!("tuple({convert}(item) for item in {access})"),
                    )
                } else {
                    (model, format!("{convert}({access})"))
                }
            }
            ("", Kind::Enum(e)) if !f.is_list() => {
                let model = self.cx.enum_name(&e).ok_or_else(|| {
                    fail(&format!(
                        "{} has no (nestlet.enum_model) annotation",
                        e.full_name()
                    ))
                })?;
                let table = from_wire(&model);
                self.import(&e.parent_file(), &model);
                self.import(&e.parent_file(), &table);
                (model, closed(&table, &mut checks))
            }
            ("", Kind::String) if !f.is_list() && !values.is_empty() => {
                self.imports.add("collections.abc", "Mapping");
                self.imports.add("typing", "Final");
                self.imports.add("typing", "Literal");
                let values: Vec<String> = values.iter().map(|v| quote(v)).collect();
                let ty = format!("Literal[{}]", values.join(", "));
                let table = format!("_{}_{}_FROM_WIRE", upper_snake(owner), name.to_uppercase());
                let rows: String = values.iter().map(|v| format!("    {v}: {v},\n")).collect();
                self.tables.push(format!(
                    "{table}: Final[Mapping[str, {ty}]] = {{\n{rows}}}\n"
                ));
                (ty, closed(&table, &mut checks))
            }
            ("", kind) => {
                let ty = scalar(&kind).ok_or_else(|| fail("enum fields cannot be models yet"))?;
                if f.is_list() {
                    (format!("tuple[{ty}, ...]"), format!("tuple({access})"))
                } else {
                    (ty.into(), access)
                }
            }
            (other, _) => {
                return Err(fail(&format!(
                    "repr `{other}` does not apply to this field"
                )));
            }
        };
        Ok(Mapped {
            ty,
            expr,
            checks,
            local,
        })
    }

    /// The class of a model and its converter.
    fn model(&mut self, m: &MessageDescriptor) -> Result<(String, String), String> {
        let o = self.cx.model_options(m).ok_or("not a model")?;
        let name = self.cx.model_name(m).unwrap_or_default();
        let invalid = text(&o, "invalid");
        let reply = if invalid.is_empty() { &name } else { &invalid };
        let gate = gate(m, &o)?;
        let expect = text(&o, "expect");
        let flatten = text(&o, "flatten");
        let mut checks = Vec::new();
        if !expect.is_empty() {
            let f = m
                .get_field_by_name(&expect)
                .ok_or_else(|| format!("{}: expect `{expect}` is not a field", m.full_name()))?;
            checks.push(format!(
                "(expected is not None and value.{} != expected)",
                f.name()
            ));
        }
        let mut bases = Vec::new();
        for (_, module, base) in MIXINS.iter().filter(|(model, ..)| *model == name) {
            self.imports.add(module, base);
            bases.push((*base).to_owned());
        }
        let mut members = Vec::new();
        let mut inherited = Vec::new();
        let mut locals = Vec::new();
        let mut base = None;
        for f in m.fields() {
            let opts = field_options(self.cx.ext, &f);
            if !text(&opts, "internal").is_empty()
                || f.containing_oneof().is_some_and(|o| !synthetic(&o))
            {
                continue;
            }
            let mapped = self.map_field(&f, &opts, &name, reply)?;
            let omit = flag(&opts, "omit_empty");
            // Only the check turns an absent message or a value outside its set into an error.
            if invalid.is_empty() && (is_message(&f) && !omit || mapped.local.is_some()) {
                return Err(format!(
                    "{}: can be malformed; set `invalid` on the (nestlet.model) of {}",
                    f.full_name(),
                    m.full_name()
                ));
            }
            checks.extend(mapped.checks);
            locals.extend(mapped.local);
            if let Kind::Message(nested) = f.kind()
                && f.name() == flatten
            {
                bases.push(mapped.ty);
                base = Some(mapped.expr);
                inherited = member_names(self.cx, &nested);
                continue;
            }
            let value = match &gate {
                Some(g) if f == g.state_field => {
                    let state = format!("{}.{}", mapped.ty, constant(&g.state));
                    locals.push(format!(
                        "confirmed = {} is {state} and bool({})",
                        mapped.expr,
                        is_set(&g.requires)
                    ));
                    Value::when(
                        format!("{} is {state} and not confirmed", mapped.expr),
                        format!("{}.{}", mapped.ty, constant(&g.otherwise)),
                        &mapped.expr,
                    )
                }
                Some(g) if g.fields.contains(&f) => gated(&f, omit, mapped.expr)?,
                _ if omit && mapped.expr == is_set(&f) => {
                    Value::plain(format!("{} or None", mapped.expr))
                }
                _ if omit => Value::when(is_set(&f), mapped.expr, "None"),
                _ => Value::plain(mapped.expr),
            };
            members.push(Member {
                name: member_name(&f, &opts),
                doc: self.cx.docs.docstring(f.path(), "    "),
                ty: mapped.ty,
                optional: omit,
                value,
            });
        }
        if base.is_none() && !flatten.is_empty() {
            return Err(format!(
                "{}: flatten `{flatten}` is not a model field",
                m.full_name()
            ));
        }
        self.oneofs(m, &mut members, &mut checks)?;

        let mut class = format!(
            "@dataclass(frozen=True, slots=True, kw_only=True)\nclass {name}{}:\n",
            if bases.is_empty() {
                String::new()
            } else {
                format!("({})", bases.join(", "))
            }
        );
        let doc = self.cx.docs.docstring(m.path(), "    ");
        if !doc.is_empty() {
            class += &format!("{doc}\n");
        }
        for f in &members {
            let optional = if f.optional { " | None = None" } else { "" };
            class += &format!("    {}: {}{optional}\n{}", f.name, f.ty, f.doc);
        }

        let mut arguments = vec![format!("value: {}", self.wire(m.full_name()))];
        if !expect.is_empty() {
            arguments.push("expected: str | None = None".to_owned());
        }
        let mut convert = signature(&converter(&name), &arguments, &name);
        convert += &format!(
            "    \"\"\"Reads the host's `{}` as `{name}`.\"\"\"\n",
            below_package(self.cx.file, m.full_name())
        );
        for local in locals {
            convert += &format!("    {local}\n");
        }
        if !invalid.is_empty() && !checks.is_empty() {
            self.imports.add(ERRORS, "invalid_reply");
            convert += &condition(&checks);
            convert += &format!("        raise invalid_reply({})\n", quote(&invalid));
        }
        if let Some(base) = base {
            convert += &format!("    base = {base}\n");
        }
        convert += &format!("    return {name}(\n");
        for name in inherited {
            convert += &format!("        {name}=base.{name},\n");
        }
        for f in &members {
            convert += &argument(&f.name, &f.value);
        }
        convert += "    )\n";
        Ok((class, convert))
    }

    /// The members of a oneof as optional fields, and the check that one of them is set.
    fn oneofs(
        &self,
        m: &MessageDescriptor,
        members: &mut Vec<Member>,
        checks: &mut Vec<String>,
    ) -> Result<(), String> {
        for oneof in m.oneofs().filter(|o| !synthetic(o)) {
            checks.push(format!("value.WhichOneof({}) is None", quote(oneof.name())));
            for f in oneof.fields() {
                let opts = field_options(self.cx.ext, &f);
                if text(&opts, "public_name").is_empty() {
                    return Err(format!(
                        "{}: oneof members need a public_name",
                        f.full_name()
                    ));
                }
                let ty = scalar(&f.kind())
                    .ok_or_else(|| format!("{}: oneof members must be scalars", f.full_name()))?;
                members.push(Member {
                    name: member_name(&f, &opts),
                    doc: self.cx.docs.docstring(f.path(), "    "),
                    ty: ty.into(),
                    optional: true,
                    value: Value::when(
                        format!("value.HasField({})", quote(f.name())),
                        format!("value.{}", f.name()),
                        "None",
                    ),
                });
            }
        }
        Ok(())
    }
}

/// The value of a field its model reports only while the state is confirmed.
fn gated(f: &FieldDescriptor, omit: bool, expr: String) -> Result<Value, String> {
    if f.is_list() {
        Ok(Value::when("confirmed".into(), expr, "()"))
    } else if omit {
        Ok(Value::when(
            format!("confirmed and {}", is_set(f)),
            expr,
            "None",
        ))
    } else {
        Err(format!(
            "{}: a gated field must be omit_empty or repeated",
            f.full_name()
        ))
    }
}

/// `def name(arguments) -> result:`, the arguments on their own line when it is too long.
fn signature(name: &str, arguments: &[String], result: &str) -> String {
    let arguments = arguments.join(", ");
    let line = format!("def {name}({arguments}) -> {result}:");
    if line.len() <= WIDTH {
        format!("{line}\n")
    } else {
        format!("def {name}(\n    {arguments}\n) -> {result}:\n")
    }
}

/// `if a or b:` in the body of a function, one condition per line when it is too long.
fn condition(checks: &[String]) -> String {
    let line = format!("    if {}:\n", checks.join(" or "));
    if line.len() <= WIDTH + 1 {
        line
    } else {
        format!(
            "    if (\n        {}\n    ):\n",
            checks.join("\n        or ")
        )
    }
}

/// One `name=value,` line of the call that builds a model, parenthesized when it is too long.
fn argument(name: &str, value: &Value) -> String {
    let Some((condition, otherwise)) = &value.unless else {
        return format!("        {name}={},\n", value.then);
    };
    let line = format!(
        "        {name}={} if {condition} else {otherwise},\n",
        value.then
    );
    if line.len() <= WIDTH + 1 {
        line
    } else {
        format!(
            "        {name}=(\n            {}\n            if {condition}\n            \
             else {otherwise}\n        ),\n",
            value.then
        )
    }
}

/// The definitions of the module for `file`; empty when it declares no model.
pub(super) fn models(
    pool: &DescriptorPool,
    file: &FileDescriptor,
    imports: &mut Imports,
) -> Result<Vec<String>, String> {
    let ext = Extensions::new(pool)?;
    let cx = Context::new(&ext, file);
    let mut module = Module {
        cx: &cx,
        imports,
        tables: Vec::new(),
        parses_json: false,
    };
    let mut blocks = Vec::new();
    for e in pool
        .all_enums()
        .filter(|e| e.parent_file().name() == file.name())
    {
        blocks.extend(module.enum_model(&e)?);
    }
    let mut converters = Vec::new();
    for m in file.messages().filter(|m| cx.model_options(m).is_some()) {
        let (class, convert) = module.model(&m)?;
        blocks.push(class);
        converters.push(convert);
    }
    if !converters.is_empty() {
        // A model can name one that is declared after it.
        module.imports.add("__future__", "annotations");
        module.imports.add("dataclasses", "dataclass");
    }
    blocks.append(&mut module.tables);
    if module.parses_json {
        blocks.push(PARSE_JSON.to_owned());
    }
    blocks.append(&mut converters);
    Ok(blocks)
}
