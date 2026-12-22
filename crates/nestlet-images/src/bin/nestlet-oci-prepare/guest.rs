use std::{
    fs::{self, OpenOptions},
    io::{self, BufWriter, Write},
    path::Path,
};

use nestlet_images::{
    GuestArch, MaterializeLimits, OciLimits, VerifiedOci, materialize_oci_layout,
};
use rustix::mount::{MountFlags, UnmountFlags, mount, unmount};

#[derive(serde::Serialize)]
struct Metadata<'a> {
    version: u32,
    manifest_digest: &'a str,
    config: &'a serde_json::Value,
}

struct BoundedWriter<W> {
    inner: W,
    remaining: u64,
}

impl<W: Write> Write for BoundedWriter<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() as u64 > self.remaining {
            return Err(io::Error::other("metadata exceeds output limit"));
        }
        let written = self.inner.write(data)?;
        self.remaining -= written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn save_metadata(output: &Path, image: &VerifiedOci, config_limit: u64) -> io::Result<()> {
    let path = output.join("nestlet-oci-metadata.json");
    let file = OpenOptions::new().write(true).create_new(true).open(path)?;
    let mut writer = BoundedWriter {
        inner: BufWriter::new(file),
        remaining: config_limit.saturating_mul(6).saturating_add(256),
    };
    serde_json::to_writer(
        &mut writer,
        &Metadata {
            version: 1,
            manifest_digest: &image.manifest_digest,
            config: &image.config,
        },
    )
    .map_err(io::Error::other)?;
    writer.flush()?;
    writer.inner.get_ref().sync_all()?;
    let size = writer.inner.get_ref().metadata()?.len();
    let mut limit = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output.join("nestlet-oci-metadata.size"))?;
    write!(limit, "{size}")?;
    limit.sync_all()
}

fn prepare() -> Result<(), String> {
    let mut args = std::env::args();
    let _ = args.next();
    let limits = args.next().ok_or("missing guest limits")?;
    if args.next().is_some() || limits.len() > 4096 {
        return Err("expected one bounded guest limits argument".into());
    }
    let (oci_limits, materialize_limits): (OciLimits, MaterializeLimits) =
        serde_json::from_str(&limits).map_err(|e| format!("invalid guest limits: {e}"))?;
    let input = "/nestlet-oci-input";
    let output = "/nestlet-oci-output";
    fs::create_dir_all(input).map_err(|e| format!("create input mountpoint: {e}"))?;
    fs::create_dir_all(output).map_err(|e| format!("create output mountpoint: {e}"))?;
    mount(
        "/dev/vdc",
        input,
        "ext4",
        MountFlags::RDONLY | MountFlags::NOEXEC | MountFlags::NODEV | MountFlags::NOSUID,
        None,
    )
    .map_err(|e| format!("mount input: {e}"))?;
    let mut result = match mount(
        "/dev/vdb",
        output,
        "ext4",
        MountFlags::NODEV | MountFlags::NOSUID,
        // Else the kernel writes the unused inode tables, and the disk's overlay grows by them.
        Some(c"noinit_itable"),
    ) {
        Ok(()) => {
            let result = materialize_oci_layout(
                input,
                format!("{output}/rootfs"),
                GuestArch::native(),
                oci_limits,
                materialize_limits,
            )
            .map_err(|e| format!("materialize: {e}"))
            .and_then(|image| {
                save_metadata(Path::new(output), &image, oci_limits.config_bytes)
                    .map_err(|e| format!("save verified OCI metadata: {e}"))
            });
            let unmounted =
                unmount(output, UnmountFlags::empty()).map_err(|e| format!("unmount output: {e}"));
            combine(result, unmounted)
        }
        Err(e) => Err(format!("mount output: {e}")),
    };
    result = combine(
        result,
        unmount(input, UnmountFlags::empty()).map_err(|e| format!("unmount input: {e}")),
    );
    result
}

fn combine(primary: Result<(), String>, cleanup: Result<(), String>) -> Result<(), String> {
    match (primary, cleanup) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
        (Err(error), Err(cleanup)) => Err(format!("{error}; {cleanup}")),
    }
}

pub(crate) fn main() -> io::Result<()> {
    match prepare() {
        Ok(()) => Ok(()),
        Err(error) => Err(io::Error::other(error)),
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/oci_prepare.rs"]
mod tests;
