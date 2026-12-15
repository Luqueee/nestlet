//! What every language reads a file through: its documentation comments, and the models and
//! enums it refers to.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use prost_reflect::{
    DescriptorPool, DynamicMessage, EnumDescriptor, FieldDescriptor, FileDescriptor,
    MessageDescriptor,
};

use super::model::{Extensions, option, text, ts_name as wire_name};

/// Leading comments of a proto file by descriptor path.
pub(crate) struct Docs(HashMap<Vec<i32>, String>);

impl Docs {
    pub(crate) fn new(file: &FileDescriptor) -> Self {
        let locations = file
            .file_descriptor_proto()
            .source_code_info
            .iter()
            .flat_map(|info| &info.location);
        Self(
            locations
                .filter_map(|l| Some((l.path.clone(), l.leading_comments.clone()?)))
                .collect(),
        )
    }

    /// The leading comment at a descriptor path, as written in the proto file.
    pub(crate) fn comment(&self, path: &[i32]) -> Option<&str> {
        self.0.get(path).map(String::as_str)
    }
}

pub(crate) struct Context<'a> {
    pub(crate) ext: &'a Extensions,
    pub(crate) file: &'a FileDescriptor,
    pub(crate) docs: Docs,
    /// Models of other files this file refers to, by the stem of the file that declares them.
    pub(crate) foreign: std::cell::RefCell<BTreeMap<String, BTreeSet<String>>>,
}

/// The name of a file without directory and extension: where its generated output is named.
pub(crate) fn stem(file: &FileDescriptor) -> String {
    let name = file.name();
    let name = name.strip_suffix(".proto").unwrap_or(name);
    name.rsplit('/').next().unwrap_or(name).to_owned()
}

/// The stem of the file that declares each model and enum model of the pool.
pub(crate) fn homes(
    pool: &DescriptorPool,
    ext: &Extensions,
) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    for m in pool.all_messages() {
        if let Some(o) = option(&m.options(), &ext.model) {
            let name = text(&o, "name");
            out.insert(
                if name.is_empty() { wire_name(&m) } else { name },
                stem(&m.parent_file()),
            );
        }
    }
    for e in pool.all_enums() {
        if let Some(o) = option(&e.options(), &ext.enum_model) {
            let name = text(&o, "name");
            out.insert(
                if name.is_empty() {
                    e.name().to_owned()
                } else {
                    name
                },
                stem(&e.parent_file()),
            );
        }
    }
    out
}

impl<'a> Context<'a> {
    pub(crate) fn new(ext: &'a Extensions, file: &'a FileDescriptor) -> Self {
        Self {
            ext,
            file,
            docs: Docs::new(file),
            foreign: Default::default(),
        }
    }

    pub(crate) fn refer(&self, other: &FileDescriptor, name: &str) {
        if other.name() != self.file.name() {
            self.foreign
                .borrow_mut()
                .entry(stem(other))
                .or_default()
                .insert(name.to_owned());
        }
    }
}

impl Context<'_> {
    pub(crate) fn model_options(&self, m: &MessageDescriptor) -> Option<DynamicMessage> {
        option(&m.options(), &self.ext.model)
    }

    pub(crate) fn model_name(&self, m: &MessageDescriptor) -> Option<String> {
        let o = self.model_options(m)?;
        let name = text(&o, "name");
        Some(if name.is_empty() { wire_name(m) } else { name })
    }

    pub(crate) fn enum_name(&self, e: &EnumDescriptor) -> Option<String> {
        let o = option(&e.options(), &self.ext.enum_model)?;
        let name = text(&o, "name");
        let name = if name.is_empty() {
            e.name().to_owned()
        } else {
            name
        };
        self.refer(&e.parent_file(), &name);
        Some(name)
    }

    /// The SDK name of a message a model refers to; it must be a model.
    pub(crate) fn nested(
        &self,
        owner: &FieldDescriptor,
        m: &MessageDescriptor,
    ) -> Result<String, String> {
        let name = self.model_name(m).ok_or_else(|| {
            format!(
                "{}: {} has no (nestlet.model) annotation",
                owner.full_name(),
                m.full_name()
            )
        })?;
        self.refer(&m.parent_file(), &name);
        Ok(name)
    }
}
