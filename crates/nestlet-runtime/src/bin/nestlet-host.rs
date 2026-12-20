use std::{env, io, path::PathBuf};

#[path = "nestlet-host/managed.rs"]
mod managed;

fn main() {
    // `Display`, not the `Debug` form a returned error would print: this is what the journal shows.
    if let Err(error) = run() {
        eprintln!("nestlet-host: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args: Vec<_> = env::args_os().skip(1).collect();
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
    let mut args = args.into_iter();
    let first = args.next();
    if first.as_deref() == Some("--version".as_ref()) {
        println!("nestlet-host {}", nestlet_runtime::install::VERSION);
        return Ok(());
    }
    if first.as_deref() == Some("--managed".as_ref()) {
        std::process::exit(managed::run(&args.collect::<Vec<_>>()));
    }
    let config = match (first, args.next()) {
        (config, None) => config.map(PathBuf::from),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "usage: nestlet-host [--engine DIR] [CONFIG.json] | nestlet-host [--engine DIR] --managed --socket <path> | nestlet-host --version",
            )
            .into());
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
