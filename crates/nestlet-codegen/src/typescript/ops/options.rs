//! The options types of the client (`ForkOptions`, ...) and the interfaces of the builders.

use prost_reflect::{DescriptorPool, FileDescriptor, Kind, MessageDescriptor};
use serde::Serialize;

use super::*;
use crate::core::model::{Extensions, option, option_message, text};
use crate::core::{Context, field_opts};

/// An options type of the SDK: its members fill request fields, or it only carries a signal.
#[derive(Serialize, Clone)]
pub struct OptionType {
    pub name: String,
    pub members: Vec<(String, String, String)>,
    pub signal: bool,
}

impl OptionType {
    pub(super) fn cancel(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            members: Vec::new(),
            signal: true,
        }
    }
}

pub(super) fn collect_options(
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
                (_, Some((_, input, _))) => input,
                (Kind::String, _) => "string".to_owned(),
                (Kind::Uint32 | Kind::Int32 | Kind::Uint64, _) => "number".to_owned(),
                _ => return Err(format!("{}: unsupported option type", f.full_name())),
            };
            let docs = crate::core::Docs::new(&f.parent_file());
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
                && (!text(&o, "client").is_empty() || option_message(&o, "bound").is_some())
            {
                op(&cx, &method, &o, &mut uses, &mut found)?;
            }
            for s in messages(option(&method.options(), &ext.method).as_ref(), "streams") {
                let o = option(&method.options(), &ext.method).ok_or("no options")?;
                streams::build(&cx, &method, &o, &s, &mut uses, &mut found)?;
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
                let built = builder::build(&cx, &method, &o, &mut Uses::default(), false)?;
                types += &built.types;
                models.extend(built.models);
            }
        }
    }
    Ok((types, models))
}
