//! The reason-to-kind table: the kinds an `ErrorReason` value maps to and the table itself, keyed
//! by the reason string of the host's `google.rpc.ErrorInfo`.

use prost_reflect::{DescriptorPool, FileDescriptor};

use super::{literal, member};
use crate::core::model::error_kinds;
use crate::core::quote;

pub fn table(pool: &DescriptorPool, file: &FileDescriptor) -> Result<Option<String>, String> {
    let mut out = String::new();
    for (e, reasons) in error_kinds(pool, file)? {
        let mut rows: Vec<(String, String)> = Vec::new();
        let mut kinds: Vec<String> = Vec::new();
        for (reason, kind) in reasons {
            rows.push((quote(&reason), format!("Kind{}", member(&kind))));
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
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
