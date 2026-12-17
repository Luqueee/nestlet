//! The TypeScript target; the templates are in `templates/typescript/`.
//!
//! Per proto file `<name>` it writes `<name>.ts` and `<name>_wire.ts` for the reply messages
//! annotated as models (the read-only values of the SDK and the functions that build them from
//! the wire messages), and `<name>_reasons.ts`, the reason-to-kind table of the error reasons.
//! `wire=<dir>` is the directory of the wire bindings (`<name>_pb`) relative to the output file.

mod doc;
mod models;
mod reasons;

use minijinja::Environment;
use prost_reflect::DescriptorPool;

use crate::core::{Language, Output, Params};

const TEMPLATES: [(&str, &str); 2] = [
    (
        "models.ts.j2",
        include_str!("../../templates/typescript/models.ts.j2"),
    ),
    (
        "wire.ts.j2",
        include_str!("../../templates/typescript/wire.ts.j2"),
    ),
];

pub struct TypeScript;

impl Language for TypeScript {
    fn name(&self) -> &'static str {
        "typescript"
    }

    fn render(
        &self,
        pool: &DescriptorPool,
        files: &[String],
        params: &Params,
    ) -> Result<Vec<Output>, String> {
        let mut env = Environment::new();
        env.set_trim_blocks(true);
        env.set_lstrip_blocks(true);
        for (name, source) in TEMPLATES {
            env.add_template(name, source).map_err(|e| e.to_string())?;
        }
        let template = |name: &str| env.get_template(name).map_err(|e| e.to_string());
        let mut outputs = Vec::new();
        for name in files {
            let file = pool
                .get_file_by_name(name)
                .ok_or_else(|| format!("{name} is not in the request"))?;
            let stem = crate::core::stem(&file);
            let fail = |e: minijinja::Error| format!("{name}: {e:#}");
            let wire_module = format!("{}/{stem}_pb", params.wire);
            let model_module = format!("./{stem}");
            if let Some(models) = models::models(pool, &file, &wire_module, &model_module)? {
                outputs.push((
                    format!("{stem}.ts"),
                    template("models.ts.j2")?.render(&models).map_err(fail)?,
                ));
                outputs.push((
                    format!("{stem}_wire.ts"),
                    template("wire.ts.j2")?.render(&models).map_err(fail)?,
                ));
            }
            if let Some(table) = reasons::table(pool, &file)? {
                outputs.push((format!("{stem}_reasons.ts"), table));
            }
        }
        Ok(outputs)
    }
}
