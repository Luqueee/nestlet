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
    let mut args = env::args_os().skip(1);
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
                "usage: nestlet-host [CONFIG.json] | nestlet-host --managed --socket <path> | nestlet-host --version",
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
