use std::{env, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=../../api");
    println!("cargo:rerun-if-env-changed=PROTOC");
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing Cargo OUT_DIR")?);
    // Every file of every package is compiled; imports are paths from `api/`.
    let mut files = Vec::new();
    for package in ["machines", "host"] {
        for entry in fs::read_dir(format!("../../api/nestlet/{package}/v1"))? {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "proto") {
                files.push(path);
            }
        }
    }
    files.sort();
    // The vendored `google.rpc` details of a failed call.
    files.push("../../api/google/rpc/status.proto".into());
    files.push("../../api/google/rpc/error_details.proto".into());
    tonic_build::configure()
        .build_client(false)
        .file_descriptor_set_path(out.join("nestlet.host.v1.bin"))
        .compile_protos(&files, &["../../api"])?;
    Ok(())
}
