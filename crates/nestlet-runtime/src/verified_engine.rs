//! Verified engine assets held in individually sealed, anonymous files.

use std::{
    collections::BTreeMap,
    ffi::CString,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, RawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Component, Path},
};

use serde::Deserialize;
use sha2::{Digest, Sha256};

const REQUIRED: &[&str] = &[
    "bin/qemu-system-x86_64",
    "bin/qemu-img",
    "bin/passt",
    "bin/virtiofsd",
    "bin/mkfs.ext4",
    "bin/debugfs",
    "firmware/OVMF_CODE.fd",
    "firmware/OVMF_VARS.fd",
    "share/qemu/bios-256k.bin",
    "share/qemu/kvmvapic.bin",
    "share/qemu/linuxboot_dma.bin",
    "share/qemu/efi-virtio.rom",
    "guest/kernel",
    "guest/initramfs.cpio.gz",
    "guest/boot.qcow2",
    "guest/blank.qcow2",
    "guest/qboot.rom",
    "guest/SHA256SUMS",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: String,
    platform: String,
    files: BTreeMap<String, String>,
}

#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn openat2(dir: RawFd, path: &Path, flags: i32, resolve: u64) -> io::Result<File> {
    let path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| invalid("engine path contains NUL"))?;
    let how = OpenHow {
        flags: (flags | libc::O_CLOEXEC | libc::O_NOFOLLOW) as u64,
        mode: 0,
        resolve,
    };
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            dir,
            path.as_ptr(),
            &how,
            std::mem::size_of::<OpenHow>(),
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd as RawFd) })
}

fn asset_path(path: &str) -> io::Result<&Path> {
    if path.is_empty()
        || path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(invalid("invalid engine asset path"));
    }
    let path = Path::new(path);
    if path
        .components()
        .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(invalid("invalid engine asset path"));
    }
    Ok(path)
}

fn digest_string(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A release-pinned engine. Every returned descriptor refers to sealed bytes, not the source tree.
///
/// This does not construct an embedded runtime or provide a QEMU ROM directory.
#[derive(Debug)]
pub struct VerifiedEngine {
    files: BTreeMap<String, File>,
}

impl VerifiedEngine {
    /// Validate the manifest against an independently supplied SHA-256 pin, then copy and seal
    /// every manifest entry from a confined source descriptor.
    pub fn open(
        path: &Path,
        expected_version: &str,
        expected_manifest_sha256: [u8; 32],
        max_bytes: u64,
    ) -> io::Result<Self> {
        if !cfg!(target_arch = "x86_64") {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "engine requires linux-x86_64",
            ));
        }
        if path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
        {
            return Err(invalid("engine directory contains parent traversal"));
        }
        // NO_MAGICLINKS | NO_SYMLINKS; absolute paths are allowed for the directory itself.
        let root = openat2(
            libc::AT_FDCWD,
            path,
            libc::O_PATH | libc::O_DIRECTORY,
            0x02 | 0x04,
        )?;
        let mut manifest_file = openat2(
            root.as_fd().as_raw_fd(),
            Path::new("MANIFEST.json"),
            libc::O_RDONLY | libc::O_NONBLOCK,
            0x02 | 0x04 | 0x08,
        )?;
        if !manifest_file.metadata()?.is_file() {
            return Err(invalid("manifest is not a regular file"));
        }
        let mut bytes = Vec::new();
        (&mut manifest_file)
            .take(1024 * 1024 + 1)
            .read_to_end(&mut bytes)?;
        Self::from_files(
            &bytes,
            expected_version,
            expected_manifest_sha256,
            max_bytes,
            |name| {
                openat2(
                    root.as_fd().as_raw_fd(),
                    Path::new(name),
                    libc::O_RDONLY | libc::O_NONBLOCK,
                    0x02 | 0x04 | 0x08,
                )
            },
        )
    }

    /// Verify a pinned manifest and seal each file returned by `open`, without requiring paths.
    pub fn from_files(
        bytes: &[u8],
        expected_version: &str,
        expected_manifest_sha256: [u8; 32],
        max_bytes: u64,
        mut open: impl FnMut(&str) -> io::Result<File>,
    ) -> io::Result<Self> {
        if !cfg!(target_arch = "x86_64") {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "engine requires linux-x86_64",
            ));
        }
        if bytes.len() > 1024 * 1024 {
            return Err(invalid("engine manifest is too large"));
        }
        let actual_manifest: [u8; 32] = Sha256::digest(bytes).into();
        if actual_manifest != expected_manifest_sha256 {
            return Err(invalid("engine manifest digest mismatch"));
        }
        let manifest: Manifest = serde_json::from_slice(bytes)
            .map_err(|e| invalid(format!("invalid engine manifest: {e}")))?;
        if manifest.version != expected_version || manifest.platform != "linux-x86_64" {
            return Err(invalid("engine version or platform mismatch"));
        }
        for required in REQUIRED {
            if !manifest.files.contains_key(*required) {
                return Err(invalid(format!("missing engine asset {required}")));
            }
        }
        let mut files = BTreeMap::new();
        let mut remaining_bytes = max_bytes;
        for (name, expected) in manifest.files {
            asset_path(&name)?;
            if name == "MANIFEST.json" || !digest_string(&expected) {
                return Err(invalid("invalid engine asset digest"));
            }
            let mut input = open(&name)?;
            let metadata = input.metadata()?;
            remaining_bytes = remaining_bytes
                .checked_sub(metadata.len())
                .ok_or_else(|| invalid("engine exceeds its byte limit"))?;
            if !metadata.is_file() || (name.starts_with("bin/") && metadata.mode() & 0o111 == 0) {
                return Err(invalid(format!("invalid engine asset {name}")));
            }
            input.seek(SeekFrom::Start(0))?;
            // MFD_EXEC (Linux 6.3+) permits executing sealed binary assets even with noexec defaults.
            let raw = unsafe {
                libc::syscall(
                    libc::SYS_memfd_create,
                    c"nestlet-engine".as_ptr(),
                    libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING | 0x10,
                )
            };
            if raw < 0 {
                return Err(io::Error::last_os_error());
            }
            let mut copy = unsafe { File::from_raw_fd(raw as RawFd) };
            let mut hash = Sha256::new();
            let mut remaining = metadata.len();
            let mut buffer = [0u8; 65536];
            while remaining != 0 {
                let size = usize::try_from(remaining.min(buffer.len() as u64)).unwrap();
                let n = input.read(&mut buffer[..size])?;
                if n == 0 {
                    return Err(invalid(format!("engine asset changed: {name}")));
                }
                copy.write_all(&buffer[..n])?;
                hash.update(&buffer[..n]);
                remaining -= n as u64;
            }
            if input.read(&mut buffer[..1])? != 0 || format!("{:x}", hash.finalize()) != expected {
                return Err(invalid(format!("engine asset digest mismatch: {name}")));
            }
            let seals =
                libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL;
            if unsafe { libc::fcntl(copy.as_fd().as_raw_fd(), libc::F_ADD_SEALS, seals) } < 0 {
                return Err(io::Error::last_os_error());
            }
            copy.seek(SeekFrom::Start(0))?;
            let mut final_hash = Sha256::new();
            loop {
                let n = copy.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                final_hash.update(&buffer[..n]);
            }
            if format!("{:x}", final_hash.finalize()) != expected {
                return Err(invalid(format!(
                    "sealed engine asset digest mismatch: {name}"
                )));
            }
            copy.seek(SeekFrom::Start(0))?;
            files.insert(name, copy);
        }
        Ok(Self { files })
    }

    /// Borrow an immutable asset descriptor; it remains valid while this engine is retained.
    pub fn asset(&self, path: &str) -> Option<BorrowedFd<'_>> {
        self.files.get(path).map(AsFd::as_fd)
    }

    /// Bind an unused process owner to this engine's sealed assets.
    /// `prefix` is a logical asset namespace, not a filesystem lookup.
    pub fn install_engine(
        &self,
        owner: &nestlet_vmm::ProcessOwner,
        prefix: &Path,
    ) -> io::Result<()> {
        if !prefix.is_absolute()
            || prefix
                .components()
                .any(|component| matches!(component, Component::ParentDir))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid engine command prefix",
            ));
        }
        let files = self
            .files
            .iter()
            .map(|(name, file)| {
                Ok((
                    prefix.join(name).into_os_string(),
                    file.as_fd().try_clone_to_owned()?,
                    name.starts_with("bin/"),
                ))
            })
            .collect::<io::Result<Vec<_>>>()?;
        owner.install_engine(files)
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    fn fixture() -> (tempfile::TempDir, serde_json::Value) {
        let dir = tempfile::tempdir().unwrap();
        let mut files = serde_json::Map::new();
        for name in REQUIRED {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, name.as_bytes()).unwrap();
            if name.starts_with("bin/") {
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            }
            files.insert(
                (*name).into(),
                format!("{:x}", Sha256::digest(name.as_bytes())).into(),
            );
        }
        (
            dir,
            serde_json::json!({"version":"test", "platform":"linux-x86_64", "files":files}),
        )
    }

    fn manifest(dir: &Path, value: &serde_json::Value) -> [u8; 32] {
        let bytes = serde_json::to_vec(value).unwrap();
        fs::write(dir.join("MANIFEST.json"), &bytes).unwrap();
        Sha256::digest(bytes).into()
    }

    #[test]
    fn ingests_and_seals_anonymous_assets_without_paths() {
        let (_, value) = fixture();
        let manifest = serde_json::to_vec(&value).unwrap();
        let pin = Sha256::digest(&manifest).into();
        let open = |name: &str| -> io::Result<File> {
            let fd = unsafe { libc::memfd_create(c"asset".as_ptr(), libc::MFD_CLOEXEC) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let mut file = unsafe { File::from_raw_fd(fd) };
            file.write_all(name.as_bytes())?;
            Ok(file)
        };
        let engine = VerifiedEngine::from_files(&manifest, "test", pin, 1 << 20, open).unwrap();
        let fd = engine.asset("bin/qemu-img").unwrap();
        let mut bytes = [0; 12];
        assert_eq!(
            unsafe { libc::pread(fd.as_raw_fd(), bytes.as_mut_ptr().cast(), bytes.len(), 0) },
            12
        );
        assert_eq!(&bytes, b"bin/qemu-img");
        assert_eq!(
            unsafe { libc::pwrite(fd.as_raw_fd(), bytes.as_ptr().cast(), 1, 0) },
            -1
        );
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::EPERM));
        assert!(VerifiedEngine::from_files(&manifest, "test", [0; 32], 1 << 20, open).is_err());
        assert!(VerifiedEngine::from_files(&manifest, "test", pin, 1, open).is_err());
    }

    #[test]
    fn pins_and_seals_every_asset_and_rejects_bad_inputs() {
        let (dir, mut value) = fixture();
        let pin = manifest(dir.path(), &value);
        let engine = VerifiedEngine::open(dir.path(), "test", pin, 1 << 20).unwrap();
        assert!(VerifiedEngine::open(dir.path(), "test", pin, 0).is_err());
        let fd = engine.asset("bin/qemu-img").unwrap();
        let byte = [0u8];
        assert_eq!(
            unsafe { libc::pwrite(fd.as_raw_fd(), byte.as_ptr().cast(), 1, 0) },
            -1
        );
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::EPERM));
        fs::write(dir.path().join("bin/qemu-img"), b"modified").unwrap();
        let mut read = [0u8; 12];
        assert_eq!(
            unsafe { libc::pread(fd.as_raw_fd(), read.as_mut_ptr().cast(), read.len(), 0) },
            12
        );
        assert_eq!(&read, b"bin/qemu-img");
        assert!(VerifiedEngine::open(dir.path(), "test", pin, 1 << 20).is_err());
        fs::write(dir.path().join("bin/qemu-img"), b"bin/qemu-img").unwrap();
        // The guest's firmware is pinned like its kernel.
        fs::write(dir.path().join("guest/qboot.rom"), b"changed").unwrap();
        let changed = VerifiedEngine::open(dir.path(), "test", pin, 1 << 20).unwrap_err();
        assert!(changed.to_string().contains("guest/qboot.rom"), "{changed}");
        fs::write(dir.path().join("guest/qboot.rom"), b"guest/qboot.rom").unwrap();
        assert!(VerifiedEngine::open(dir.path(), "wrong", pin, 1 << 20).is_err());
        assert!(VerifiedEngine::open(dir.path(), "test", [0; 32], 1 << 20).is_err());

        value["files"]["../escape"] = "0".repeat(64).into();
        let pin = manifest(dir.path(), &value);
        assert!(VerifiedEngine::open(dir.path(), "test", pin, 1 << 20).is_err());
    }

    #[test]
    #[ignore = "requires a packaged patched engine and KVM; set NESTLET_TEST_ENGINE_DIR"]
    fn real_qemu_requires_sealed_listed_roms_and_preserves_normal_search() {
        use std::{
            os::{fd::AsRawFd, unix::process::CommandExt},
            path::PathBuf,
            process::{Command, Stdio},
            time::{Duration, Instant},
        };

        let dir = PathBuf::from(std::env::var_os("NESTLET_TEST_ENGINE_DIR").unwrap());
        let bytes = fs::read(dir.join("MANIFEST.json")).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let version = value["version"].as_str().unwrap();
        let engine =
            VerifiedEngine::open(&dir, version, Sha256::digest(&bytes).into(), 1 << 32).unwrap();

        // Start the verified executable through its sealed descriptor, with no executable path.
        // Set the owner's mapped target to that same descriptor to exercise collision handling.
        let executable = engine
            .asset("bin/qemu-system-x86_64")
            .unwrap()
            .try_clone_to_owned()
            .unwrap();
        let target = executable.as_raw_fd();
        let root = std::fs::File::open(&dir).unwrap();
        let retained = std::sync::Arc::new(());
        let owner = std::sync::Arc::new(
            nestlet_vmm::ProcessOwner::with_descriptor(retained, root.as_raw_fd(), target).unwrap(),
        );
        let mut command =
            nestlet_vmm::ProcessCommand::from_executable(executable, std::ffi::OsStr::new("qemu"));
        command.arguments.push("--version".into());
        command.stdout = nestlet_vmm::ProcessRedirect::Pipe;
        let output = owner.spawn(command).unwrap().wait_with_output().unwrap();
        assert!(output.status.success());
        assert!(output.stdout.starts_with(b"QEMU emulator version"));

        // The real backend also uses that sealed executable rather than the named path.
        let executable = std::fs::File::from(
            engine
                .asset("bin/qemu-system-x86_64")
                .unwrap()
                .try_clone_to_owned()
                .unwrap(),
        );
        let backend = nestlet_vmm::qemu::QemuBackend::new(
            PathBuf::from("/nonexistent/qemu"),
            dir.join("bin/qemu-img"),
        )
        .with_sealed_executable(executable, owner.clone())
        .unwrap();
        let properties = nestlet_vmm::Backend::checkpoint_compatibility(&backend).unwrap();
        assert!(
            properties.iter().any(|(key, value)| {
                key == "qemu" && value.starts_with("QEMU emulator version")
            })
        );
        let unsealed = std::fs::File::open(dir.join("bin/qemu-system-x86_64")).unwrap();
        assert!(
            nestlet_vmm::qemu::QemuBackend::new(PathBuf::from("/nonexistent/qemu"), PathBuf::new())
                .with_sealed_executable(unsealed, owner)
                .is_err()
        );

        let retained = std::sync::Arc::new(());
        let owner = std::sync::Arc::new(nestlet_vmm::ProcessOwner::new(retained).unwrap());
        engine
            .install_engine(&owner, Path::new("/verified-engine"))
            .unwrap();
        let mut command = std::process::Command::new("/verified-engine/bin/qemu-img");
        command.arg("--version");
        let output = nestlet_vmm::spawn_configured(
            Some(&owner),
            command,
            nestlet_vmm::ProcessRedirect::Null,
            nestlet_vmm::ProcessRedirect::Pipe,
            nestlet_vmm::ProcessRedirect::Pipe,
            &[],
            true,
        )
        .unwrap()
        .wait_with_output()
        .unwrap();
        assert!(output.status.success());
        assert!(output.stdout.starts_with(b"qemu-img version"));
        let error = owner
            .spawn(nestlet_vmm::ProcessCommand::new(Path::new("/bin/true")))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);

        let work = tempfile::tempdir().unwrap();
        let backend = nestlet_vmm::qemu::QemuBackend::new(
            PathBuf::from("/verified-engine/bin/qemu-system-x86_64"),
            PathBuf::from("/verified-engine/bin/qemu-img"),
        )
        .with_process_owner(owner.clone());
        let output = work.path().join("overlay.qcow2");
        nestlet_vmm::Backend::disks(&backend)
            .create_overlay(
                &dir.join("guest/blank.qcow2"),
                output.clone(),
                Duration::from_secs(30),
            )
            .unwrap();
        assert!(output.is_file());

        let names = [
            "bios-256k.bin",
            "kvmvapic.bin",
            "linuxboot_dma.bin",
            "efi-virtio.rom",
        ];
        let fds: Vec<_> = names
            .iter()
            .map(|name| {
                engine
                    .asset(&format!("share/qemu/{name}"))
                    .unwrap()
                    .as_raw_fd()
            })
            .collect();

        let run = |map: &str, bios: &str, inherited: &[RawFd]| {
            let mut command = Command::new(dir.join("bin/qemu-system-x86_64"));
            command
                .args([
                    "-machine",
                    "q35,accel=kvm",
                    "-cpu",
                    "host",
                    "-display",
                    "none",
                ])
                .args([
                    "-nodefaults",
                    "-S",
                    "-qmp",
                    "stdio",
                    "-L",
                    map,
                    "-bios",
                    bios,
                ])
                .arg("-kernel")
                .arg(dir.join("guest/kernel"))
                .arg("-initrd")
                .arg(dir.join("guest/initramfs.cpio.gz"))
                .args(["-option-rom", "efi-virtio.rom"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let inherited = inherited.to_vec();
            unsafe {
                command.pre_exec(move || {
                    for &fd in &inherited {
                        if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                            return Err(io::Error::last_os_error());
                        }
                    }
                    Ok(())
                });
            }
            let mut child = command.spawn().unwrap();
            let _ = child
                .stdin
                .take()
                .unwrap()
                .write_all(b"{\"execute\":\"qmp_capabilities\"}\n{\"execute\":\"quit\"}\n");
            let deadline = Instant::now() + Duration::from_secs(15);
            loop {
                if child.try_wait().unwrap().is_some() {
                    break;
                }
                if Instant::now() >= deadline {
                    child.kill().unwrap();
                    let _ = child.wait();
                    panic!("QEMU did not exit after QMP quit");
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            child.wait_with_output().unwrap()
        };
        let map = format!("nestlet-fd-map={},{},{},{}", fds[0], fds[1], fds[2], fds[3]);
        let result = run(&map, names[0], &fds);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );

        let result = run(&map, "not-listed.rom", &fds);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("not in the sealed ROM map"));

        let invalid = format!("nestlet-fd-map=2147483647,{},{},{}", fds[1], fds[2], fds[3]);
        assert!(!run(&invalid, names[0], &fds).status.success());

        let seals =
            libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL;
        for missing in [
            libc::F_SEAL_WRITE,
            libc::F_SEAL_GROW,
            libc::F_SEAL_SHRINK,
            libc::F_SEAL_SEAL,
        ] {
            let fd = unsafe {
                libc::memfd_create(
                    c"unsealed".as_ptr(),
                    libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
                )
            };
            assert!(fd >= 0);
            let file = unsafe { File::from_raw_fd(fd) };
            assert_eq!(
                unsafe { libc::fcntl(fd, libc::F_ADD_SEALS, seals & !missing) },
                0
            );
            let invalid = format!("nestlet-fd-map={},{},{},{}", fd, fds[1], fds[2], fds[3]);
            let result = run(&invalid, names[0], &[fd, fds[1], fds[2], fds[3]]);
            assert!(!result.status.success());
            assert!(String::from_utf8_lossy(&result.stderr).contains("not a sealed memfd"));
            drop(file);
        }

        let normal = dir.join("share/qemu");
        let result = run(normal.to_str().unwrap(), names[0], &[]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }

    #[test]
    fn rejects_symlinked_manifest_and_assets() {
        let (dir, value) = fixture();
        let pin = manifest(dir.path(), &value);
        let asset = dir.path().join("guest/kernel");
        fs::remove_file(&asset).unwrap();
        symlink("/etc/passwd", &asset).unwrap();
        assert!(VerifiedEngine::open(dir.path(), "test", pin, 1 << 20).is_err());
        fs::remove_file(dir.path().join("MANIFEST.json")).unwrap();
        symlink("/etc/passwd", dir.path().join("MANIFEST.json")).unwrap();
        assert!(VerifiedEngine::open(dir.path(), "test", pin, 1 << 20).is_err());
    }
}
