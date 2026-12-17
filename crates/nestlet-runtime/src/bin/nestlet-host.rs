use std::{env, io, path::PathBuf};

#[path = "nestlet-host/managed.rs"]
mod managed;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let first = args.next();
    if first.as_deref() == Some("--managed".as_ref()) {
        std::process::exit(managed::run(&args.collect::<Vec<_>>()));
    }
    let config = first.filter(|_| args.next().is_none()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "usage: nestlet-host CONFIG.json | nestlet-host --managed --socket <path>",
        )
    })?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(nestlet_runtime::serve_host(&PathBuf::from(config)))
}
