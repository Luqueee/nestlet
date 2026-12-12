use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use serde::Deserialize;
use tokio::net::UnixListener;
use tokio_stream::wrappers::UnixListenerStream;

use crate::{Host, HostAssets};

mod driver;
mod state;
mod wire {
    tonic::include_proto!("nestlet.host.v1");
}

const MAX_MESSAGE_BYTES: usize = 64 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    socket: PathBuf,
    assets: Assets,
    images: BTreeMap<String, PathBuf>,
    lease_ms: u32,
    max_records: usize,
    max_active: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Assets {
    kernel: PathBuf,
    initramfs: PathBuf,
    boot_image: PathBuf,
    blank_disk: PathBuf,
    cache_dir: PathBuf,
    qemu: Option<PathBuf>,
    qemu_img: Option<PathBuf>,
    mkfs_ext4: Option<PathBuf>,
}

impl Config {
    fn load(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let mut bytes = Vec::new();
        file.take(MAX_MESSAGE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_MESSAGE_BYTES {
            return Err(invalid("host configuration exceeds 64 KiB"));
        }
        let config: Self = serde_json::from_slice(&bytes)
            .map_err(|_| invalid("invalid host JSON configuration"))?;
        if !(1_000..=300_000).contains(&config.lease_ms)
            || !(1..=1_024).contains(&config.max_records)
            || !(1..=64.min(config.max_records)).contains(&config.max_active)
        {
            return Err(invalid("host lease or capacity out of range"));
        }
        if config.images.is_empty()
            || config.images.iter().any(|(id, path)| {
                id.is_empty() || id.len() > 128 || !path.is_absolute() || !path.is_dir()
            })
        {
            return Err(invalid(
                "catalog requires image IDs and absolute local directories",
            ));
        }
        Ok(config)
    }
}

impl Assets {
    fn into_host(self) -> io::Result<Host> {
        let required = [
            &self.kernel,
            &self.initramfs,
            &self.boot_image,
            &self.blank_disk,
            &self.cache_dir,
        ];
        let tools = [&self.qemu, &self.qemu_img, &self.mkfs_ext4];
        if required
            .into_iter()
            .chain(tools.into_iter().flatten())
            .any(|p| !p.is_absolute())
        {
            return Err(invalid(
                "host asset paths and tool overrides must be absolute",
            ));
        }
        Host::new(HostAssets {
            kernel: self.kernel,
            initramfs: self.initramfs,
            boot_image: self.boot_image,
            blank_disk: self.blank_disk,
            cache_dir: self.cache_dir,
            qemu: self.qemu,
            qemu_img: self.qemu_img,
            mkfs_ext4: self.mkfs_ext4,
        })
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn bind(socket: &Path) -> io::Result<UnixListener> {
    let dir = socket
        .parent()
        .filter(|_| socket.is_absolute() && socket.file_name().is_some())
        .ok_or_else(|| invalid("socket must have an absolute path"))?;
    let metadata = fs::symlink_metadata(dir)?;
    if !metadata.is_dir()
        || metadata.mode() & 0o7777 != 0o700
        || metadata.uid() != rustix::process::geteuid().as_raw()
    {
        return Err(invalid(
            "socket directory must be owned by this user with mode 0700",
        ));
    }
    let listener = UnixListener::bind(socket)?;
    fs::set_permissions(socket, fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// Start the private per-session host service from the launcher's JSON configuration.
pub async fn serve_host(config_file: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::load(config_file)?;
    let host = config.assets.into_host()?;
    let listener = bind(&config.socket)?;
    let ttl = Duration::from_millis(config.lease_ms.into());
    let service = state::Service::new(
        Arc::new(driver::RuntimeDriver(host)),
        config.images,
        ttl,
        config.max_records,
        config.max_active,
    );
    let server = tonic::transport::Server::builder()
        .add_service(
            wire::workspaces_server::WorkspacesServer::new(service.clone())
                .max_decoding_message_size(MAX_MESSAGE_BYTES),
        )
        .serve_with_incoming(UnixListenerStream::new(listener));
    tokio::pin!(server);
    let mut timer = tokio::time::interval((ttl / 4).min(Duration::from_millis(250)));
    loop {
        tokio::select! {
            result = &mut server => return result.map_err(Into::into),
            _ = timer.tick() => service.expire(),
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/host_grpc_launcher.rs"]
mod tests;
