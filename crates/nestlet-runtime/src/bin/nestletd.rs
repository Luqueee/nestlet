use std::{env, io, path::PathBuf};

#[cfg(target_os = "linux")]
#[path = "nestletd/managed.rs"]
mod managed;
#[cfg(unix)]
#[path = "../volume_path.rs"]
mod volume_path;

const USAGE: &str = if cfg!(windows) {
    "usage: nestletd [--engine DIR] [CONFIG.json] | nestletd --version | nestletd --state-version"
} else {
    "usage: nestletd [--engine DIR] [CONFIG.json] | nestletd [--engine DIR] --managed --socket <path> | nestletd [--engine DIR] --system | nestletd --version | nestletd --state-version"
};

fn main() {
    // `Display`, not the `Debug` form a returned error would print: this is what the journal shows.
    if let Err(error) = run() {
        eprintln!("nestletd: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args: Vec<_> = env::args_os().skip(1).collect();
    // Given by `nestlet daemon start` and `nestlet-signin.exe`, which start a host nobody reads.
    #[cfg(windows)]
    if let Some(at) = args.iter().position(|arg| arg == "--signin") {
        args.remove(at);
        nestlet_runtime::install::enter_signin_mode();
    }
    #[cfg(unix)]
    if args.first().is_some_and(|arg| arg == "--volume-validate") {
        if args.len() != 2 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "volume validation needs one path",
            )
            .into());
        }
        volume_path::validate(std::path::Path::new(&args[1]))?;
        return Ok(());
    }
    // Workers run by `shared_volume` under the volume owner's identity; they take nothing else.
    #[cfg(target_os = "linux")]
    if args
        .first()
        .is_some_and(|arg| arg == "--share-worker" || arg == "--copy-worker")
    {
        std::process::exit(nestlet_runtime::shared_volume::worker(&args));
    }
    // `--engine DIR` is `NESTLET_ENGINE=DIR`, which the processes of a managed host inherit.
    if let Some(at) = args.iter().position(|arg| arg == "--engine") {
        let Some(dir) = args.get(at + 1).cloned() else {
            return Err(
                io::Error::new(io::ErrorKind::InvalidInput, "--engine needs a directory").into(),
            );
        };
        args.drain(at..=at + 1);
        // SAFETY: set before any thread starts, in the only thread of the process.
        unsafe { env::set_var("NESTLET_ENGINE", dir) };
    }
    let system = args
        .iter()
        .position(|arg| arg == "--system")
        .map(|at| args.remove(at))
        .is_some();
    if system && cfg!(windows) {
        return Err("a system host is not available on Windows: run `nestletd`, or `nestlet daemon install`".into());
    }
    if system {
        // A system host takes nothing from its caller: no configuration file argument, no
        // managed mode and no environment (it ignores `XDG_*` and `HOME`).
        if !args.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "usage: nestletd --system (a system host takes no other argument)",
            )
            .into());
        }
        #[cfg(target_os = "linux")]
        nestlet_runtime::install::enter_system_mode()?;
        #[cfg(target_os = "macos")]
        return Err("a system host needs Linux".into());
    }
    let mut args = args.into_iter();
    let first = args.next();
    if first.as_deref() == Some("--version".as_ref()) {
        println!("nestletd {}", nestlet_runtime::install::build_version());
        return Ok(());
    }
    // Asked by an update before it installs this binary: an older version could not open the state.
    if first.as_deref() == Some("--state-version".as_ref()) {
        println!("{}", nestlet_runtime::SCHEMA_VERSION);
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if first.as_deref() == Some("--managed".as_ref()) {
        std::process::exit(managed::run(&args.collect::<Vec<_>>()));
    }
    // Without this, `--managed` would be taken for the name of a configuration file.
    let unknown = cfg!(windows)
        && first
            .as_ref()
            .is_some_and(|arg| arg.to_string_lossy().starts_with("--"));
    let config = match (first, args.next()) {
        (config, None) if !unknown => config.map(PathBuf::from),
        _ => {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE).into());
        }
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(nestlet_runtime::serve_host(config.as_deref()));
    // A blocking task stuck behind a killed process must not hold up the exit.
    runtime.shutdown_background();
    result
}
