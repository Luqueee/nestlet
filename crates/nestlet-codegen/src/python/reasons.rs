//! The reason-to-kind table: the SDK error kinds as an enum and the kind of each `ErrorReason`,
//! keyed by the reason string of the host's `google.rpc.ErrorInfo`.

use prost_reflect::{DescriptorPool, FileDescriptor};

use super::doc::docstring;
use super::{Imports, constant};
use crate::core::model::error_kinds;
use crate::core::{quote, upper_snake};

/// The definitions of the table module; empty when `file` declares no annotated enum.
pub(super) fn table(
    pool: &DescriptorPool,
    file: &FileDescriptor,
    imports: &mut Imports,
) -> Result<Vec<String>, String> {
    let tables = error_kinds(pool, file)?;
    if tables.is_empty() {
        return Ok(Vec::new());
    }
    imports.add("collections.abc", "Mapping");
    imports.add("enum", "StrEnum");
    imports.add("typing", "Final");
    let mut kinds: Vec<&str> = Vec::new();
    for (_, kind) in tables.iter().flat_map(|(_, rows)| rows) {
        if !kinds.contains(&kind.as_str()) {
            kinds.push(kind);
        }
    }
    let mut class = format!(
        "class ErrorKind(StrEnum):\n{}\n",
        docstring("What an SDK error says about a failure.", "    ")
    );
    for kind in kinds {
        class += &format!("    {} = {}\n", constant(kind), quote(kind));
    }
    let mut blocks = vec![class];
    for (e, rows) in &tables {
        let mut table = format!(
            "{}_KINDS: Final[Mapping[str, ErrorKind]] = {{\n",
            upper_snake(e.name())
        );
        for (reason, kind) in rows {
            table += &format!("    {}: ErrorKind.{},\n", quote(reason), constant(kind));
        }
        table += "}\n";
        table += &docstring(
            &format!(
                "The kind of each `{}` the host reports, by the reason string of its \
                 `google.rpc.ErrorInfo`.",
                e.name()
            ),
            "",
        );
        blocks.push(table);
    }
    Ok(blocks)
}
