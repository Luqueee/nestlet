use std::{
    env,
    error::Error,
    fs, io,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    time::Duration,
};

use hyper_util::rt::TokioIo;
use tokio::net::UnixStream;
use tonic::transport::Endpoint;

use crate::{
    host::default_argv,
    host_grpc::{Config, wire},
    oci::image_metadata,
};

mod args;
mod client;
mod foreground;
mod terminal;

const TIMEOUT: Duration = Duration::from_secs(5);
const USAGE: &str = "Usage: nestlet run [-i|-t|-it] IMAGE [COMMAND [ARG...]]\n       nestlet run\n       nestlet ps | list\n       nestlet help";

fn error(message: &'static str) -> io::Error {
    io::Error::other(message)
}

fn config_path() -> io::Result<PathBuf> {
    if let Some(path) = env::var_os("NESTLET_CONFIG") {
        return Ok(path.into());
    }
    let base = env::var_os("XDG_CONFIG_HOME")
        .filter(|p| !p.is_empty() && Path::new(p).is_absolute())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .filter(|p| !p.is_empty())
                .map(|p| PathBuf::from(p).join(".config"))
        })
        .ok_or_else(|| error("cannot locate host configuration"))?;
    Ok(base.join("nestlet/host.json"))
}

async fn connect(socket: &Path) -> Result<client::Client, Box<dyn Error>> {
    let dir = socket
        .parent()
        .filter(|_| socket.is_absolute() && socket.file_name().is_some())
        .ok_or_else(|| error("invalid host socket path"))?;
    let owner = rustix::process::geteuid().as_raw();
    let parent = fs::symlink_metadata(dir).map_err(|_| error("host socket unavailable"))?;
    let file = fs::symlink_metadata(socket).map_err(|_| error("host socket unavailable"))?;
    if !parent.is_dir()
        || parent.uid() != owner
        || parent.mode() & 0o7777 != 0o700
        || !file.file_type().is_socket()
        || file.uid() != owner
        || file.mode() & 0o7777 != 0o600
    {
        return Err(error("host socket must be private and owned by this user").into());
    }
    let path = socket.to_owned();
    let channel = tokio::time::timeout(
        TIMEOUT,
        Endpoint::from_static("http://[::]:50051").connect_with_connector(tower::service_fn(
            move |_| {
                let path = path.clone();
                async move { UnixStream::connect(path).await.map(TokioIo::new) }
            },
        )),
    )
    .await
    .map_err(|_| error("host connection timed out"))?
    .map_err(|_| error("host connection failed"))?;
    Ok(client::Client::new(channel))
}

fn safe(value: &str) -> String {
    use std::fmt::Write;
    let mut result = String::new();
    for c in value.chars() {
        if c.is_control() {
            write!(result, "{}", c.escape_default()).expect("writing to a string cannot fail");
        } else {
            result.push(c);
        }
    }
    result
}

/// Run the local foreground CLI without starting a host.
pub async fn cli(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<u8, Box<dyn Error>> {
    let command = args::parse(args)?;
    if command == args::Command::Help {
        println!("{USAGE}");
        return Ok(0);
    }
    let config =
        Config::load(&config_path()?).map_err(|_| error("cannot read valid host configuration"))?;
    match command {
        args::Command::Help => unreachable!(),
        args::Command::List => {
            let mut client = connect(&config.socket).await?;
            let response = tokio::time::timeout(TIMEOUT, client.list())
                .await
                .map_err(|_| error("host inventory timed out"))?
                .map_err(|_| error("host inventory failed"))?;
            println!("WORKSPACE ID\tIMAGE\tSTATE");
            for workspace in response.workspaces {
                let state = match wire::WorkspaceState::try_from(workspace.state) {
                    Ok(wire::WorkspaceState::Starting) => "starting",
                    Ok(wire::WorkspaceState::Running) => "running",
                    Ok(wire::WorkspaceState::Failed) => "failed",
                    Ok(wire::WorkspaceState::Releasing) => "releasing",
                    Ok(wire::WorkspaceState::Released) => "released",
                    Ok(wire::WorkspaceState::CleanupFailed) => "cleanup_failed",
                    _ => "unknown",
                };
                println!(
                    "{}\t{}\t{}",
                    safe(&workspace.workspace_id),
                    safe(&workspace.image_id),
                    state
                );
            }
            Ok(0)
        }
        args::Command::Run {
            image,
            mut argv,
            mut stdin,
            mut tty,
        } => {
            let image = match image {
                Some(image) => image,
                None => {
                    stdin = true;
                    tty = true;
                    argv = config
                        .default_shell
                        .ok_or_else(|| error("default shell is not configured"))?;
                    if argv.first().is_none_or(|s| s.is_empty()) {
                        return Err(error("default shell must have an executable").into());
                    }
                    config
                        .default_image
                        .ok_or_else(|| error("default image is not configured"))?
                }
            };
            if image.is_empty() || image.len() > 128 {
                return Err(error("invalid image ID").into());
            }
            let layout = config
                .images
                .get(&image)
                .filter(|path| path.is_absolute())
                .ok_or_else(|| error("image is not in the local catalog"))?;
            if argv.is_empty() {
                let metadata = image_metadata(layout)
                    .map_err(|_| error("cannot read valid local image metadata"))?;
                argv = default_argv(&metadata.config)
                    .ok_or_else(|| error("image has no executable default command"))?;
            }
            if argv.first().is_none_or(|s| s.is_empty()) || argv.iter().any(|s| s.contains('\0')) {
                return Err(error("command must have a valid executable and arguments").into());
            }
            let workspace_id = fs::read_to_string("/proc/sys/kernel/random/uuid")
                .map_err(|_| error("cannot generate workspace ID"))?
                .trim()
                .to_owned();
            if workspace_id.is_empty() {
                return Err(error("cannot generate workspace ID").into());
            }
            let client = connect(&config.socket).await?;
            foreground::run(
                client,
                wire::AttachStart {
                    workspace_id,
                    image_id: image,
                    argv,
                    env: Default::default(),
                    stdin,
                    terminal: None,
                },
                tty,
            )
            .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_fields_cannot_inject_terminal_controls() {
        assert_eq!(safe("image\u{1b}[2J\nnext"), "image\\u{1b}[2J\\nnext");
    }
}
