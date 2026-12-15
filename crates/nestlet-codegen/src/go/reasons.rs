//! The reason-to-kind table: the kinds an `ErrorReason` value maps to and the table itself, keyed
//! by the reason string of the host's `google.rpc.ErrorInfo`.

use prost_reflect::{DescriptorPool, FileDescriptor};

use super::{literal, member, quote};
use crate::core::upper_snake;

pub fn table(pool: &DescriptorPool, file: &FileDescriptor) -> Result<Option<String>, String> {
    let error_kind = pool
        .get_extension_by_name("nestlet.error_kind")
        .ok_or("extension nestlet.error_kind not found; is nestlet/options.proto imported?")?;
    let mut out = String::new();
    for e in pool
        .all_enums()
        .filter(|e| e.parent_file().name() == file.name())
    {
        let prefix = format!("{}_", upper_snake(e.name()));
        let mut rows: Vec<(String, String)> = Vec::new();
        let mut kinds: Vec<String> = Vec::new();
        for v in e.values() {
            let options = v.options();
            if !options.has_extension(&error_kind) {
                continue;
            }
            let kind = options.get_extension(&error_kind);
            let kind = kind.as_str().unwrap_or_default().to_owned();
            let reason = v.name().strip_prefix(&prefix).ok_or_else(|| {
                format!("{}: value does not start with `{prefix}`", v.full_name())
            })?;
            if kind.is_empty() || !kind.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') {
                return Err(format!(
                    "{}: error_kind `{kind}` is not a kind",
                    v.full_name()
                ));
            }
            rows.push((
                quote(&reason.to_ascii_lowercase()),
                format!("Kind{}", member(&kind)),
            ));
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
        if rows.is_empty() {
            continue;
        }
        let width = kinds
            .iter()
            .map(|k| format!("Kind{}", member(k)).len())
            .max()
            .unwrap_or(0);
        out += &format!(
            "\n// ErrorKind is what an SDK error says about a failure, in the dash-separated form of the\n// `error_kind` of each `{name}` value.\ntype ErrorKind string\n\nconst (\n",
            name = e.name()
        );
        for k in &kinds {
            out += &format!(
                "\t{:<width$} ErrorKind = {}\n",
                format!("Kind{}", member(k)),
                quote(k)
            );
        }
        out += &format!(
            ")\n\n// reasonKinds is the SDK error kind of each `{}` the host reports, by the reason string of\n// its `google.rpc.ErrorInfo`.\nvar reasonKinds = map[string]ErrorKind{{\n",
            e.name()
        );
        out += &super::indent(&literal(&rows), 1);
        out += "}\n";
    }
    Ok((!out.is_empty()).then_some(out))
}
