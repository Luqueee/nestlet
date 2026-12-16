use std::ffi::OsString;
use std::process::ExitCode;

const USAGE: &str = "usage: nestlet-rig doctor\n       nestlet-rig sandbox -- COMMAND [ARGS...]\n\nNodes come from the environment: NESTLET_RIG_NODES and NESTLET_RIG_NODE_<NAME>_{SSH,CPUS,MEMORY_MB,RUNNERS,ENV_FILE,WORKDIR}.\nsandbox needs NESTLET_SYSTEM_DISK_STORE (and uses NESTLET_CACHE_DIR when set).";

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match args.first().and_then(|a| a.to_str()) {
        Some("doctor") if args.len() == 1 => doctor(),
        Some("sandbox") if args.len() > 2 && args[1] == "--" => {
            exit(nestlet_rig::sandbox::run(&args[2..]))
        }
        Some("sandbox-ns") if args.len() > 1 => exit(nestlet_rig::sandbox::hold(&args[1..])),
        Some("sandbox-init") if args.len() > 1 => exit(nestlet_rig::sandbox::init(&args[1..])),
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn exit(result: std::io::Result<i32>) -> ExitCode {
    match result {
        Ok(code) => ExitCode::from(code.clamp(0, 255) as u8),
        Err(error) => {
            eprintln!("nestlet-rig: {error}");
            ExitCode::from(2)
        }
    }
}

fn doctor() -> ExitCode {
    let nodes = match nestlet_rig::config::load(|name| std::env::var(name).ok()) {
        Ok(nodes) => nodes,
        Err(error) => {
            eprintln!("nestlet-rig: {error}");
            return ExitCode::from(2);
        }
    };
    if nestlet_rig::doctor::run(&nodes) {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}
