//! Check a sealed macOS bundle the way the runtime does and print what it records:
//! `cargo run -p nestlet-vmm --example verify-bundle -- <bundle-directory>`.

use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut arguments = std::env::args_os().skip(1);
    let (Some(directory), None) = (arguments.next(), arguments.next()) else {
        eprintln!("usage: verify-bundle <bundle-directory>");
        return ExitCode::from(64);
    };
    match nestlet_vmm::macos_bundle::verify(Path::new(&directory)) {
        Ok(bundle) => {
            println!("bundle digest (manifest SHA-256): {}", bundle.digest());
            println!(
                "guest build: {}",
                bundle.guest_build().unwrap_or("not recorded")
            );
            println!(
                "agent SHA-256: {}",
                bundle.agent_sha256().unwrap_or("not recorded")
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
