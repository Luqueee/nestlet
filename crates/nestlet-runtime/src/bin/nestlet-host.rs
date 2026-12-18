use std::{env, io, path::PathBuf};

#[path = "nestlet-host/managed.rs"]
mod managed;

fn main() -> Result<(), Box<dyn std::error::Error>> {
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
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(nestlet_runtime::serve_host(config.as_deref()))
}
