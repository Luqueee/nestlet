#[cfg(target_os = "linux")]
use std::fs::File;
#[cfg(target_os = "linux")]
use std::io;
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;
#[cfg(target_os = "linux")]
use std::path::Path;
#[cfg(target_os = "linux")]
use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::time::Duration;

#[cfg(target_os = "linux")]
use super::image::confined::pin_chain;
#[cfg(target_os = "linux")]
use crate::{Boot, DiskFormat, DiskRole, MachineSpec, ProcessOwner};

/// What a confined QEMU is given instead of paths. Only Linux makes one.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) struct ConfinedLaunch {
    #[cfg(target_os = "linux")]
    files: Vec<File>,
    pub roms: String,
    pub kernel: Option<String>,
    pub initrd: Option<String>,
    pub code: Option<String>,
    pub vars: Option<String>,
    pub disks: Vec<(String, String)>,
}

#[cfg(target_os = "linux")]
impl ConfinedLaunch {
    fn pin(&mut self, file: File, target: i32) -> io::Result<String> {
        let file = if file.as_raw_fd() == target {
            file.try_clone()?
        } else {
            file
        };
        let name = format!("/proc/self/fd/{}", file.as_raw_fd());
        self.files.push(file);
        Ok(name)
    }

    pub fn descriptors(&self) -> impl Iterator<Item = i32> + '_ {
        self.files.iter().map(AsRawFd::as_raw_fd)
    }

    pub fn prepare(
        owner: &Arc<ProcessOwner>,
        image_tool: &Path,
        rom_dir: &Path,
        spec: &MachineSpec<'_>,
        timeout: Duration,
    ) -> io::Result<Self> {
        let (source, target) = owner.mapped_descriptor().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "owner has no storage root")
        })?;
        let root = format!("/proc/{}/fd/{source}", std::process::id());
        let mut prepared = Self {
            files: Vec::new(),
            roms: String::new(),
            kernel: None,
            initrd: None,
            code: None,
            vars: None,
            disks: Vec::new(),
        };
        let mut rom_fds = Vec::new();
        // The sealed QEMU takes ROMs from this list alone, each entry standing for the name at its
        // position, and refuses a `-bios` path: the guest's firmware goes in the default BIOS's place.
        let bios = rom_dir.join("bios-256k.bin");
        let bios = match &spec.boot {
            Boot::Direct(boot) => boot.firmware.unwrap_or(&bios),
            _ => &bios,
        };
        for rom in [
            bios,
            &rom_dir.join("kvmvapic.bin"),
            &rom_dir.join("linuxboot_dma.bin"),
            &rom_dir.join("efi-virtio.rom"),
        ] {
            let file = owner.engine_asset(rom)?;
            let path = prepared.pin(file, target)?;
            rom_fds.push(path.rsplit('/').next().expect("descriptor path").to_owned());
        }
        prepared.roms = format!("nestlet-fd-map={}", rom_fds.join(","));
        match &spec.boot {
            Boot::Direct(boot) => {
                prepared.kernel = Some(prepared.pin(owner.engine_asset(boot.kernel)?, target)?);
                prepared.initrd = Some(prepared.pin(owner.engine_asset(boot.initramfs)?, target)?);
            }
            Boot::SystemDisk(boot) => {
                prepared.code = Some(prepared.pin(owner.engine_asset(boot.code)?, target)?);
                prepared.vars = Some(prepared.pin(owner.open_storage_file(boot.vars)?, target)?);
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "unsupported confined boot",
                ));
            }
        }
        // `werror=report`: a full disk fails the guest's write. By default QEMU would pause the
        // machine, and nothing would resume it.
        let mut volume = 0;
        let started = std::time::Instant::now();
        for (index, disk) in spec.disks.iter().enumerate() {
            let name = format!("nestlet-disk-{index}");
            let mut graph = match disk.format {
                DiskFormat::Qcow2 => {
                    let chain = pin_chain(
                        image_tool,
                        disk.path,
                        Path::new(&root),
                        timeout
                            .checked_sub(started.elapsed())
                            .filter(|left| !left.is_zero())
                            .ok_or_else(|| {
                                io::Error::new(
                                    io::ErrorKind::TimedOut,
                                    "disk preparation deadline exceeded",
                                )
                            })?,
                        Some(owner),
                        !disk.read_only,
                        true,
                    )
                    .map_err(|error| {
                        let cleanup = error
                            .cleanup
                            .map(|cleanup| format!("; cleanup: {cleanup}"))
                            .unwrap_or_default();
                        io::Error::new(
                            error.source.kind(),
                            format!("{}: {}{cleanup}", error.stage, error.source),
                        )
                    })?;
                    let mut backing = serde_json::Value::Null;
                    let count = chain.nodes.len();
                    for (position, (_, file)) in chain.nodes.into_iter().enumerate().rev() {
                        let readonly = disk.read_only || position != 0;
                        let path = prepared.pin(file, target)?;
                        backing = serde_json::json!({
                            "driver": "qcow2", "read-only": readonly,
                            // Owned snapshots share immutable backing nodes across QEMU processes.
                            "file": { "driver": "file", "filename": path, "read-only": readonly, "locking": "off" },
                            "backing": backing,
                        });
                    }
                    if count == 0 {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "empty disk chain",
                        ));
                    }
                    backing
                }
                DiskFormat::Raw => {
                    let path = prepared.pin(owner.open_storage_file(disk.path)?, target)?;
                    serde_json::json!({
                        "driver": "raw", "read-only": disk.read_only,
                        "file": { "driver": "file", "filename": path, "read-only": disk.read_only },
                    })
                }
            };
            graph["node-name"] = name.clone().into();
            let device = if disk.role == DiskRole::Volume {
                if disk.format != DiskFormat::Raw || disk.read_only {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "volumes are writable raw disks",
                    ));
                }
                let device =
                    format!("virtio-blk-pci,drive={name},werror=report,serial=nstvol{volume}");
                volume += 1;
                device
            } else if index == 0 && matches!(spec.boot, Boot::SystemDisk(_)) {
                format!("virtio-blk-pci,drive={name},werror=report,id=system")
            } else {
                format!("virtio-blk-pci,drive={name},werror=report")
            };
            prepared.disks.push((graph.to_string(), device));
        }
        Ok(prepared)
    }
}
