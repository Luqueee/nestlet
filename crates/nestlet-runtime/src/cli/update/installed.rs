//! `nestlet update` on macOS and Windows: the layout of `install.sh` and `install.ps1`, where each
//! version is in `versions/<version>` and links switch to it. Nothing changes until the release is
//! verified and the user has agreed.

use std::{
    env,
    error::Error,
    fs::{self, File},
    io::{self, Seek},
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::Duration,
};

use nestlet_vmm::sys;

#[cfg(target_os = "macos")]
use super::super::launchd as host;
#[cfg(windows)]
use super::super::signin as host;
use super::{
    Channel, ahead, announce, ask, channel_file, confirm, error, install_daemon, newer_state,
    newest, parse, read_channel, state_version_of, write_channel,
};
use crate::{cli::provenance, install};

#[cfg(target_os = "macos")]
const SYSTEM: &str = "macOS";
#[cfg(windows)]
const SYSTEM: &str = "Windows";
#[cfg(target_os = "macos")]
const INSTALLER: &str =
    "curl -fsSL https://github.com/tinfra-dev/nestlet/releases/latest/download/install.sh | sh";
#[cfg(windows)]
const INSTALLER: &str = "powershell -c \"irm https://github.com/tinfra-dev/nestlet/releases/latest/download/install.ps1 | iex\"";

/// An installation of the installer, every path with its links followed except `bin`.
struct Layout {
    /// What is on `PATH`: the directory of the links, or the junction.
    bin: PathBuf,
    versions: PathBuf,
    /// The version directory of this program.
    running: PathBuf,
}

fn program(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}{}", env::consts::EXE_SUFFIX))
}

/// The version directory of a program in its `bin`.
fn version_dir(program: &Path) -> Option<PathBuf> {
    let program = sys::canonicalize(program).ok()?;
    Some(program.parent()?.parent()?.to_owned())
}

fn not_installed() -> io::Error {
    error(format!(
        "nestlet update only updates what the installer installed: run it ({INSTALLER})"
    ))
}

/// This program was started through the link `install.sh` makes.
#[cfg(target_os = "macos")]
fn layout() -> io::Result<Layout> {
    let cli = env::current_exe()?;
    let bin = cli.parent().ok_or_else(not_installed)?;
    let target = fs::read_link(&cli).map_err(|_| not_installed())?;
    if !target.ends_with("bin/nestlet") || fs::read_link(bin.join("nestletd")).is_err() {
        return Err(not_installed());
    }
    let running = version_dir(&target).ok_or_else(not_installed)?;
    let versions = running
        .parent()
        .filter(|versions| versions.ends_with("nestlet/versions"))
        .ok_or_else(not_installed)?;
    Ok(Layout {
        bin: bin.to_owned(),
        versions: versions.to_owned(),
        running,
    })
}

/// This program is in a version of `%LOCALAPPDATA%\nestlet`.
#[cfg(windows)]
fn layout() -> io::Result<Layout> {
    let local = env::var_os("LOCALAPPDATA").ok_or_else(not_installed)?;
    let local = PathBuf::from(local).join("nestlet");
    let bin = local.join("bin");
    let versions = sys::canonicalize(local.join("versions")).map_err(|_| not_installed())?;
    let running = version_dir(&env::current_exe()?).ok_or_else(not_installed)?;
    if running.parent() != Some(&*versions) || fs::read_link(&bin).is_err() {
        return Err(not_installed());
    }
    Ok(Layout {
        bin,
        versions,
        running,
    })
}

/// Unpack with the system's `tar`, which reads the very file that was verified.
fn unpack(archive: &mut File, dir: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    let tar = PathBuf::from("/usr/bin/tar");
    #[cfg(windows)]
    let tar =
        PathBuf::from(env::var_os("SystemRoot").ok_or_else(|| error("SystemRoot is not set"))?)
            .join(r"System32\tar.exe");
    archive.rewind()?;
    let status = Command::new(&tar)
        .args(["-xf", "-", "-C"])
        .arg(dir)
        .stdin(archive.try_clone()?)
        .status()?;
    if status.success() {
        return Ok(());
    }
    Err(error(format!(
        "{} could not unpack the release ({status}); nothing changed",
        tar.display()
    )))
}

/// Windows renames no directory while something in it is open, as an antivirus does with files that
/// were just written, so a rename is tried for a few seconds.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    for _ in 1..10 {
        if fs::rename(from, to).is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(500));
    }
    fs::rename(from, to).map_err(|failure| {
        io::Error::new(
            failure.kind(),
            format!(
                "cannot rename {} to {}: {failure}; close what uses it and try again",
                from.display(),
                to.display()
            ),
        )
    })
}

/// The host goes first: stopped in between, the CLI is still the old one and updates again.
#[cfg(target_os = "macos")]
fn switch(bin: &Path, version: &Path) -> io::Result<()> {
    for name in ["nestletd", "nestlet"] {
        let new = bin.join(format!("{name}.new"));
        let _ = fs::remove_file(&new);
        std::os::unix::fs::symlink(version.join("bin").join(name), &new)?;
        fs::rename(&new, bin.join(name))?;
    }
    Ok(())
}

/// Point the junction `bin` at the programs of `version` in one call, so that it is never missing.
#[cfg(windows)]
fn switch(bin: &Path, version: &Path) -> io::Result<()> {
    use std::{
        os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
        ptr::null_mut,
    };

    use windows_sys::Win32::{
        Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT},
        System::{IO::DeviceIoControl, Ioctl::FSCTL_SET_REPARSE_POINT},
    };

    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;

    let target: Vec<u16> = version.join("bin").as_os_str().encode_wide().collect();
    let substitute: Vec<u16> = r"\??\"
        .encode_utf16()
        .chain(target.iter().copied())
        .collect();
    // A REPARSE_DATA_BUFFER of a mount point: both names end in NUL, the lengths are in bytes and
    // leave it out.
    let substitute_bytes = substitute.len() * 2;
    let target_bytes = target.len() * 2;
    let data_length = 8 + substitute_bytes + 2 + target_bytes + 2;
    let too_long = |_| error(format!("{} is too long a path", version.display()));
    let short = |value: usize| u16::try_from(value).map_err(too_long);
    let mut buffer = Vec::with_capacity(8 + data_length);
    buffer.extend_from_slice(&IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
    for field in [
        short(data_length)?,
        0,
        0,
        short(substitute_bytes)?,
        short(substitute_bytes + 2)?,
        short(target_bytes)?,
    ] {
        buffer.extend_from_slice(&field.to_le_bytes());
    }
    for name in [&substitute, &target] {
        buffer.extend(name.iter().chain([&0]).flat_map(|unit| unit.to_le_bytes()));
    }
    let junction = fs::OpenOptions::new()
        .write(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(bin)?;
    let mut returned = 0;
    // SAFETY: the handle is open to write, and `buffer` has the length given.
    let set = unsafe {
        DeviceIoControl(
            junction.as_raw_handle(),
            FSCTL_SET_REPARSE_POINT,
            buffer.as_ptr().cast(),
            buffer.len() as u32,
            null_mut(),
            0,
            &mut returned,
            null_mut(),
        )
    };
    if set == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Whether the host of this user runs. When it cannot tell, it counts as running: the user is then
/// asked before machines could stop.
fn running(cli: &Path) -> bool {
    !Command::new(cli)
        .args(["daemon", "status"])
        .output()
        .is_ok_and(|output| {
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("STOPPED")
        })
}

/// Delete the version directories that are not in `keep`.
fn remove_old(versions: &Path, keep: &[&Path]) -> io::Result<()> {
    for entry in fs::read_dir(versions)? {
        let entry = entry?;
        let path = entry.path();
        // A link is no directory here, and what has no host is no version.
        if entry.file_type()?.is_dir()
            && !keep.contains(&path.as_path())
            && program(&path.join("bin"), "nestletd").is_file()
        {
            // What is in use stays for the next update.
            let _ = fs::remove_dir_all(path);
        }
    }
    Ok(())
}

pub(in crate::cli) async fn run(choice: Option<Channel>, yes: bool) -> Result<u8, Box<dyn Error>> {
    if matches!(choice, Some(Channel::Branch(_))) {
        return Err(error(format!(
            "`nestlet update --branch` is not available on {SYSTEM}: branch builds are for Linux"
        ))
        .into());
    }
    #[cfg(target_os = "macos")]
    if rustix::process::geteuid().is_root() {
        return Err(error("run `nestlet update` as your user, without sudo").into());
    }
    let Layout {
        bin,
        versions,
        running: own_dir,
    } = layout()?;
    let channel_file = channel_file()?;
    let saved = read_channel(&channel_file);
    let channel = match (&choice, &saved) {
        (Some(channel), _) | (None, Ok(channel)) => channel,
        (None, Err(failure)) => return Err(error(failure.to_string()).into()),
    };

    let own = install::build_version();
    let installed = parse(install::VERSION).ok_or_else(|| error("this build has no version"))?;
    let (target, mut name) = newest(provenance::releases().await?, channel)
        .ok_or_else(|| error(format!("no version is published in the {channel}")))?;
    if choice.is_none() && target < installed {
        ahead(channel, &name, &own);
        name.clone_from(&own);
    }

    let host_program = program(&bin, "nestletd");
    let replace = own != name || ask(&host_program, "--version").as_ref() != Some(&name);
    let new_dir = versions.join(&name);
    let entry = host::program()?;
    let entry_dir = entry.as_deref().and_then(version_dir);
    // The programs are current but the host is still set to start another version.
    let stale =
        entry.is_some() && (entry_dir.is_none() || entry_dir != sys::canonicalize(&new_dir).ok());
    if !(replace || stale) {
        if choice.is_some() {
            write_channel(&channel_file, channel)?;
        }
        println!("nestlet {name} is up to date ({channel})");
        return Ok(0);
    }

    // Beside its final place, so that it moves there in one step; deleted with what is left in it.
    let staged = if replace {
        let staging = tempfile::Builder::new()
            .prefix(".new-")
            .tempdir_in(&versions)?;
        let archive = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(staging.path().join("archive"))?;
        println!("Verifying the official Nestlet {name} release.");
        let mut archive = provenance::verified_release_into(&name, archive).await?;
        let files = staging.path().join("files");
        fs::create_dir(&files)?;
        #[cfg(target_os = "macos")]
        fs::set_permissions(&files, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        unpack(&mut archive, &files)?;
        let state = state_version_of(&program(&files.join("bin"), "nestletd"));
        let current = state_version_of(&host_program).map_or(crate::SCHEMA_VERSION, |found| {
            found.max(crate::SCHEMA_VERSION)
        });
        newer_state(state, current, &name)?;
        Some((staging, files))
    } else {
        None
    };
    // The new CLI asks about the host and sets it up.
    let new_cli = |dir: &Path| program(&dir.join("bin"), "nestlet");
    let host_runs = entry.is_some()
        && running(&new_cli(
            staged.as_ref().map_or(&new_dir, |(_, files)| files),
        ));

    if replace {
        announce(&own, &name, channel, &choice, &saved);
    } else {
        println!("The host is not set up for nestlet {name} yet.");
    }
    if host_runs && !yes && !confirm(true, false)? {
        eprintln!("Nothing changed.");
        return Ok(1);
    }
    if choice.is_some() {
        write_channel(&channel_file, channel)?;
    }

    let mut failures = Vec::new();
    let previous = if replace {
        version_dir(&host_program)
    } else {
        entry_dir
    };
    if let Some((staging, files)) = &staged {
        let aside = staging.path().join("old");
        let replaced = new_dir.exists();
        if replaced {
            rename(&new_dir, &aside)?;
        }
        if let Err(failure) = rename(files, &new_dir) {
            if replaced {
                rename(&aside, &new_dir)?;
            }
            return Err(failure.into());
        }
        switch(&bin, &new_dir)?;
        println!("ok       nestlet {name} installed in {}", new_dir.display());
        #[cfg(target_os = "macos")]
        if let Some(data) = versions.parent()
            && let Err(failure) = super::refresh_completions(&new_cli(&new_dir), data)
        {
            failures.push(format!(
                "the shell completion is still the old one ({failure}): run install.sh again"
            ));
        }
    }
    drop(staged);

    let mut set_up = true;
    if entry.is_some() {
        let cli = new_cli(&new_dir);
        if let Err(failure) = install_daemon(&cli, &[]) {
            set_up = false;
            failures.push(format!(
                "the host is not updated ({failure}): run `nestlet daemon install`"
            ));
        }
        // Also after a failure, which may have left it started.
        if !host_runs {
            let stopped = Command::new(&cli).args(["daemon", "stop"]).status();
            if !stopped.is_ok_and(|status| status.success()) && set_up {
                failures.push(
                    "the host was stopped before and could not be stopped again: run `nestlet daemon stop`"
                        .into(),
                );
            }
        }
    }
    // Only now: until it is set up again, the host comes from an older version.
    if set_up
        && let Some(previous) = previous.filter(|previous| *previous != new_dir)
        && let Err(failure) = remove_old(&versions, &[&new_dir, &previous, &own_dir])
    {
        failures.push(format!("older versions were not removed ({failure})"));
    }
    if failures.is_empty() {
        println!("nestlet {name} is ready");
        return Ok(0);
    }
    for failure in &failures {
        eprintln!("nestlet update: {failure}");
    }
    Ok(1)
}
