//! The TypeScript target; the templates are in `templates/typescript/`.
//!
//! Per proto file `<name>` it writes up to three TypeScript files: `<name>.ts` and
//! `<name>_wire.ts` for the reply messages annotated as models (the read-only values of the SDK
//! and the functions that build them from the wire messages), and `<name>_requests.ts` for the
//! request side (builders, handles, the operation table). The plugin parameter selects what is
//! written: `models`, `requests` (both when neither is given), `reasons` (the reason-to-kind
//! table of the error reasons, `<name>_reasons.ts`) and `wire=<dir>`, the directory of the wire
//! bindings (`<name>_pb`) relative to the output file.

mod doc;
mod models;
mod ops;
mod plans;
mod reasons;

use minijinja::Environment;
use prost_reflect::DescriptorPool;

use crate::core::{Language, Output, Params, model};

const TEMPLATES: [(&str, &str); 9] = [
    (
        "ops.ts.j2",
        include_str!("../../templates/typescript/ops.ts.j2"),
    ),
    (
        "models.ts.j2",
        include_str!("../../templates/typescript/models.ts.j2"),
    ),
    (
        "wire.ts.j2",
        include_str!("../../templates/typescript/wire.ts.j2"),
    ),
    (
        "requests.ts.j2",
        include_str!("../../templates/typescript/requests.ts.j2"),
    ),
    (
        "preamble.ts.j2",
        include_str!("../../templates/typescript/preamble.ts.j2"),
    ),
    (
        "interface.ts.j2",
        include_str!("../../templates/typescript/interface.ts.j2"),
    ),
    (
        "handle.ts.j2",
        include_str!("../../templates/typescript/handle.ts.j2"),
    ),
    (
        "builder.ts.j2",
        include_str!("../../templates/typescript/builder.ts.j2"),
    ),
    (
        "operations.ts.j2",
        include_str!("../../templates/typescript/operations.ts.j2"),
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
            let base = &stem;
            let fail = |e: minijinja::Error| format!("{name}: {e:#}");
            if params.models {
                let wire_module = format!("{}/{base}_pb", params.wire);
                let model_module = format!("./{base}");
                if let Some(models) = models::models(pool, &file, &wire_module, &model_module)? {
                    outputs.push((
                        format!("{stem}.ts"),
                        template("models.ts.j2")?.render(&models).map_err(fail)?,
                    ));
                    if let Some(builder) = models
                        .builder_file
                        .as_ref()
                        .filter(|_| !ops::is_hand_client(&file))
                    {
                        outputs.push((format!("{stem}_builder.ts"), builder.clone()));
                    }
                    if !models.models.is_empty() || !models.enums.is_empty() {
                        outputs.push((
                            format!("{stem}_wire.ts"),
                            template("wire.ts.j2")?.render(&models).map_err(fail)?,
                        ));
                    }
                }
            }
            if params.client && !ops::is_hand_client(&file) {
                let wire_module = format!("{}/{base}_pb", params.wire);
                if let Some(client) = ops::client(pool, &file, &wire_module)? {
                    outputs.push((format!("{stem}_api.ts"), client.api_file.clone()));
                    if let Some(size) = &client.size_file {
                        outputs.push((format!("{stem}_size.ts"), size.clone()));
                    }
                    outputs.push((
                        format!("{stem}_ops.ts"),
                        template("ops.ts.j2")?.render(&client).map_err(fail)?,
                    ));
                }
            }
            if params.plans && !plans::is_hand(&file) {
                let wire_module = params.wire.clone();
                if let Some(plan) = plans::generate(pool, &file, &wire_module)? {
                    outputs.push((format!("{stem}_plan.ts"), plan.types));
                    outputs.push((format!("{stem}_planner.ts"), plan.planner));
                    outputs.push((format!("{stem}_plan_wire.ts"), plan.wire));
                }
            }
            if params.reasons
                && let Some(table) = reasons::table(pool, &file)?
            {
                outputs.push((format!("{stem}_reasons.ts"), table));
            }
            if params.requests {
                outputs.push((
                    format!("{stem}_requests.ts"),
                    template("requests.ts.j2")?
                        .render(model::file(pool, &file)?)
                        .map_err(fail)?,
                ));
            }
        }
        Ok(outputs)
    }
}
