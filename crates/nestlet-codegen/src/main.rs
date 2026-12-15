use std::io::{Read, Write};
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => plugin(),
        ["--check", set, dir] => check(Path::new(set), Path::new(dir), ""),
        ["--check", set, dir, parameter] => check(Path::new(set), Path::new(dir), parameter),
        _ => {
            eprintln!(
                "usage: nestlet-codegen                         (protoc plugin: request on stdin)\n       nestlet-codegen --check <descriptor_set> <out_dir> [parameter]"
            );
            ExitCode::from(2)
        }
    }
}

fn plugin() -> ExitCode {
    let mut input = Vec::new();
    let output = std::io::stdin()
        .read_to_end(&mut input)
        .map_err(|e| e.to_string())
        .and_then(|_| nestlet_codegen::run_plugin(&input).map_err(|e| e.to_string()))
        .and_then(|out| std::io::stdout().write_all(&out).map_err(|e| e.to_string()));
    match output {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("nestlet-codegen: {e}");
            ExitCode::FAILURE
        }
    }
}

fn check(set: &Path, dir: &Path, parameter: &str) -> ExitCode {
    match nestlet_codegen::check(set, dir, parameter) {
        Ok(drifted) if drifted.is_empty() => ExitCode::SUCCESS,
        Ok(drifted) => {
            eprintln!(
                "generated output is stale; regenerate: {}",
                drifted.join(", ")
            );
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("nestlet-codegen: {e}");
            ExitCode::FAILURE
        }
    }
}
