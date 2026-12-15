use std::{env, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=../../api/nestlet/v1/workspaces.proto");
    println!("cargo:rerun-if-changed=../../api/nestlet/v1/machines.proto");
    println!("cargo:rerun-if-changed=../../api/nestlet/options.proto");
    println!("cargo:rerun-if-env-changed=PROTOC");
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing Cargo OUT_DIR")?);
    tonic_build::configure()
        .build_client(false)
        .file_descriptor_set_path(out.join("nestlet.host.v1.bin"))
        .compile_protos(
            &[
                "../../api/nestlet/v1/workspaces.proto",
                "../../api/nestlet/v1/machines.proto",
            ],
            &["../../api"],
        )?;
    Ok(())
}
