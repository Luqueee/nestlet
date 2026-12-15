//! protoc plugin that renders the Nestlet API description (`api/`) as SDK source.
//!
//! The plugin reads a `CodeGeneratorRequest`, resolves the options of `nestlet/options.proto`
//! with `prost-reflect` (`core`) and hands them to the language the parameter `lang=` names
//! (`typescript`, the default, or `go`). This file keeps only the plugin protocol, `check` and
//! the dispatch; see the README for the layout and for how to add a language.

mod core;
mod go;
mod typescript;

use std::path::Path;

use prost::Message;
use prost_reflect::DescriptorPool;
use prost_reflect::prost_types::compiler::{CodeGeneratorResponse, code_generator_response};

use core::{Language, Output, Params};

/// The languages the plugin can generate, selected by `lang=<name>`.
const LANGUAGES: [&dyn Language; 2] = [&typescript::TypeScript, &go::Go];

/// protoc feature bit for proto3 `optional` fields, which the annotation vocabulary uses.
const FEATURE_PROTO3_OPTIONAL: u64 = 1;

fn render(pool: &DescriptorPool, files: &[String], parameter: &str) -> Result<Vec<Output>, String> {
    let params = Params::parse(parameter)?;
    let language = LANGUAGES
        .iter()
        .find(|l| l.name() == params.language)
        .ok_or_else(|| {
            let names: Vec<_> = LANGUAGES.iter().map(|l| l.name()).collect();
            format!(
                "unknown language `{}`; one of {}",
                params.language,
                names.join(", ")
            )
        })?;
    language.render(pool, files, &params)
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
