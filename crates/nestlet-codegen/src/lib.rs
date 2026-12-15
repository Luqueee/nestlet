//! protoc plugin that renders the Nestlet API description (`api/`) as SDK source.
//!
//! The plugin reads a `CodeGeneratorRequest`, resolves the options of `nestlet/options.proto`
//! with `prost-reflect` and renders the templates in `templates/`.
//!
//! Per proto file `<name>` it writes up to three TypeScript files: `<name>.ts` and
//! `<name>_wire.ts` for the reply messages annotated as models (the read-only values of the SDK
//! and the functions that build them from the wire messages), and `<name>_requests.ts` for the
//! request side (builders, handles, the operation table). The plugin parameter, a comma-separated
//! list, selects what is written: `models`, `requests` (both when neither is given),
//! `reasons` (the reason-to-kind table of the error reasons, `<name>_reasons.ts`) and
//! `wire=<dir>`, the directory of the wire bindings (`<name>_pb`) relative to the output file.

mod model;
mod models;
mod ops;
mod plans;
mod reasons;

use std::path::Path;

use minijinja::Environment;
use prost::Message;
use prost_reflect::DescriptorPool;
use prost_reflect::prost_types::compiler::{CodeGeneratorResponse, code_generator_response};

const TEMPLATES: [(&str, &str); 9] = [
    ("ops.ts.j2", include_str!("../templates/ops.ts.j2")),
    ("models.ts.j2", include_str!("../templates/models.ts.j2")),
    ("wire.ts.j2", include_str!("../templates/wire.ts.j2")),
    (
        "requests.ts.j2",
        include_str!("../templates/requests.ts.j2"),
    ),
    (
        "preamble.ts.j2",
        include_str!("../templates/preamble.ts.j2"),
    ),
    (
        "interface.ts.j2",
        include_str!("../templates/interface.ts.j2"),
    ),
    ("handle.ts.j2", include_str!("../templates/handle.ts.j2")),
    ("builder.ts.j2", include_str!("../templates/builder.ts.j2")),
    (
        "operations.ts.j2",
        include_str!("../templates/operations.ts.j2"),
    ),
];

/// protoc feature bit for proto3 `optional` fields, which the annotation vocabulary uses.
const FEATURE_PROTO3_OPTIONAL: u64 = 1;

/// A generated file: its path below the output directory and its content.
pub type Output = (String, String);

/// What the plugin parameter selects.
struct Params {
    models: bool,
    client: bool,
    plans: bool,
    reasons: bool,
    requests: bool,
    wire: String,
}

impl Params {
    fn parse(parameter: &str) -> Result<Self, String> {
        let mut params = Params {
            models: false,
            client: false,
            plans: false,
            reasons: false,
            requests: false,
            wire: ".".into(),
        };
        for item in parameter.split(',').filter(|item| !item.is_empty()) {
            match item {
                "models" => params.models = true,
                "client" => params.client = true,
                "plans" => params.plans = true,
                "reasons" => params.reasons = true,
                "requests" => params.requests = true,
                _ => match item.strip_prefix("wire=") {
                    Some(dir) => params.wire = dir.trim_end_matches('/').to_owned(),
                    None => return Err(format!("unknown parameter `{item}`")),
                },
            }
        }
        if !params.models && !params.requests && !params.client && !params.plans && !params.reasons
        {
            params.models = true;
            params.reasons = true;
            params.plans = true;
            params.client = true;
            params.requests = true;
        }
        Ok(params)
    }
}

fn render(pool: &DescriptorPool, files: &[String], parameter: &str) -> Result<Vec<Output>, String> {
    let params = Params::parse(parameter)?;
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
        let stem = name.strip_suffix(".proto").unwrap_or(name);
        let base = stem.rsplit('/').next().unwrap_or(stem);
        let fail = |e: minijinja::Error| format!("{name}: {e:#}");
        if params.models {
            let wire_module = format!("{}/{base}_pb", params.wire);
            let model_module = format!("./{base}");
            if let Some(models) = models::models(pool, &file, &wire_module, &model_module)? {
                outputs.push((
                    format!("{stem}.ts"),
                    template("models.ts.j2")?.render(&models).map_err(fail)?,
                ));
                if let Some(builder) = &models.builder_file {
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
        if params.client {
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
        if params.plans {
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

/// The parts of protoc's `CodeGeneratorRequest` the plugin needs. The files stay raw bytes
/// because `prost_types` drops the extension fields that carry the `nestlet.*` options.
#[derive(Message)]
struct Request {
    #[prost(string, repeated, tag = "1")]
    file_to_generate: Vec<String>,
    #[prost(string, optional, tag = "2")]
    parameter: Option<String>,
    #[prost(bytes = "vec", repeated, tag = "15")]
    proto_file: Vec<Vec<u8>>,
}

/// A `FileDescriptorSet` over raw file descriptors.
#[derive(Message)]
struct RawSet {
    #[prost(bytes = "vec", repeated, tag = "1")]
    file: Vec<Vec<u8>>,
}

/// Answers a protoc request; failures are reported in the response, as protoc expects.
fn generate(request: Request) -> CodeGeneratorResponse {
    let set = RawSet {
        file: request.proto_file,
    }
    .encode_to_vec();
    let outputs = DescriptorPool::decode(set.as_slice())
        .map_err(|e| e.to_string())
        .and_then(|pool| {
            render(
                &pool,
                &request.file_to_generate,
                request.parameter.as_deref().unwrap_or_default(),
            )
        });
    let mut response = CodeGeneratorResponse {
        supported_features: Some(FEATURE_PROTO3_OPTIONAL),
        ..Default::default()
    };
    match outputs {
        Ok(outputs) => {
            response.file = outputs
                .into_iter()
                .map(|(name, content)| code_generator_response::File {
                    name: Some(name),
                    content: Some(content),
                    ..Default::default()
                })
                .collect();
        }
        Err(e) => response.error = Some(e),
    }
    response
}

/// Regenerates from a descriptor set (`protoc --include_imports --descriptor_set_out`) and
/// returns the files under `out_dir` that are missing or differ. `parameter` is the plugin
/// parameter the output was generated with. Source comments become documentation, so the set
/// must come from `protoc --include_source_info`.
pub fn check(
    descriptor_set: &Path,
    out_dir: &Path,
    parameter: &str,
) -> Result<Vec<String>, String> {
    let bytes =
        std::fs::read(descriptor_set).map_err(|e| format!("{}: {e}", descriptor_set.display()))?;
    let pool = DescriptorPool::decode(bytes.as_slice()).map_err(|e| e.to_string())?;
    // Imports are in the set so options resolve; only the API's own files are generated.
    let files: Vec<String> = pool
        .files()
        .map(|f| f.name().to_owned())
        .filter(|n| {
            !n.starts_with("google/") && n != "nestlet/options.proto" && n != "nestlet/method.proto"
        })
        .collect();
    let drifted = render(&pool, &files, parameter)?
        .into_iter()
        .filter(|(name, content)| {
            std::fs::read_to_string(out_dir.join(name)).ok().as_ref() != Some(content)
        })
        .map(|(name, _)| name)
        .collect();
    Ok(drifted)
}

/// Decodes a request from stdin bytes and encodes the response.
pub fn run_plugin(input: &[u8]) -> Result<Vec<u8>, prost::DecodeError> {
    Ok(generate(Request::decode(input)?).encode_to_vec())
}
