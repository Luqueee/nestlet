use std::ffi::OsString;
use std::process::ExitCode;

const USAGE: &str = "usage: nestlet-rig doctor\n       nestlet-rig run [--sdk go,ts] [--only TEXT] [--node NAMES] [--report-dir DIR] [--timeout-s N]\n       nestlet-rig sync [--node NAMES] [--lab ENV_FILE]\n       nestlet-rig agent --workdir DIR --env-file FILE --runners go (started over SSH)\n       nestlet-rig sandbox -- COMMAND [ARGS...]\n\nNodes come from the environment: NESTLET_RIG_NODES and NESTLET_RIG_NODE_<NAME>_{SSH,CPUS,MEMORY_MB,RUNNERS,ENV_FILE,WORKDIR}.\nsandbox needs NESTLET_SYSTEM_DISK_STORE (and uses NESTLET_CACHE_DIR when set).";

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match args.first().and_then(|a| a.to_str()) {
        Some("doctor") if args.len() == 1 => doctor(),
        Some("run") => run(&args[1..]),
        Some("sync") => sync(&args[1..]),
        Some("agent") => agent(&args[1..]),
        Some("prepare-node") => finish(nestlet_rig::cli::prepare_node(&strings(&args[1..]))),
        Some("cache-prune") if args.len() == 2 => finish(nestlet_rig::remote_cache::prune(
            std::path::Path::new(&args[1]),
        )),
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

fn run(args: &[OsString]) -> ExitCode {
    let args: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let result = nestlet_rig::cli::parse(&args).and_then(|options| {
        let nodes = nestlet_rig::config::load(|name| std::env::var(name).ok())
            .map_err(|e| e.to_string())?;
        nestlet_rig::cli::run(&options, &nodes)
    });
    match result {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("nestlet-rig: {error}");
            ExitCode::from(2)
        }
    }
}

fn strings(args: &[OsString]) -> Vec<String> {
    args.iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

fn finish(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("nestlet-rig: {error}");
            ExitCode::from(2)
        }
    }
}

fn sync(args: &[OsString]) -> ExitCode {
    finish(
        nestlet_rig::config::load(|name| std::env::var(name).ok())
            .map_err(|e| e.to_string())
            .and_then(|nodes| nestlet_rig::cli::sync(&strings(args), &nodes)),
    )
}

fn agent(args: &[OsString]) -> ExitCode {
    finish(nestlet_rig::cli::agent(&strings(args)))
}
