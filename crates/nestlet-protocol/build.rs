fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=proto/control.proto");
    println!("cargo:rerun-if-changed=proto/control_v2.proto");
    println!("cargo:rerun-if-env-changed=PROTOC");
    let protoc = std::env::var_os("PROTOC").unwrap_or_else(|| "protoc".into());
    let version = std::process::Command::new(protoc)
        .arg("--version")
        .output()?;
    if !version.status.success() || version.stdout != b"libprotoc 36.2\n" {
        return Err("protoc 36.2 is required".into());
    }
    tonic_build::configure()
        .build_client(false)
        .compile_protos(
            &["proto/control.proto", "proto/control_v2.proto"],
            &["proto"],
        )?;
    Ok(())
}
