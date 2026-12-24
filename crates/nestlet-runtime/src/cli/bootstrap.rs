//! Bootstrap the system host from the authenticated release, never from the user's executable.
use std::{
    error::Error,
    ffi::{OsStr, OsString},
    fs, io,
    io::{IsTerminal, Read, Seek, SeekFrom},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use super::{args::InstallOptions, provenance};
use crate::install;

/// Most bytes read from an unpacked release.
pub(super) const UNPACKED_LIMIT: u64 = 512 * 1024 * 1024;

fn protected(path: &Path) -> bool {
    fs::canonicalize(path).is_ok_and(|path| {
        path.ancestors().all(|part| {
            fs::metadata(part)
                .is_ok_and(|metadata| metadata.uid() == 0 && metadata.mode() & 0o022 == 0)
        })
    })
}

/// Privileged helpers must not come from the invoking user's PATH.
fn system_tool(name: &str) -> io::Result<PathBuf> {
    for directory in ["/usr/bin", "/bin", "/usr/local/bin", "/usr/sbin", "/sbin"] {
        let candidate = Path::new(directory).join(name);
        let Ok(path) = fs::canonicalize(&candidate) else {
            continue;
        };
        if protected(&path)
            && fs::metadata(&path)
                .is_ok_and(|metadata| metadata.is_file() && metadata.mode() & 0o111 != 0)
        {
            return Ok(path);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!(
            "cannot find a root-owned {name}; install it or use `nestlet daemon install --user`"
        ),
    ))
}

fn sudo(sudo: &Path) -> Command {
    let mut command = Command::new(sudo);
    command
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin");
    if !io::stdin().is_terminal() {
        command.arg("-n");
    }
    command.arg("--");
    command.stdin(Stdio::inherit()).stderr(Stdio::inherit());
    command
}

fn checked_status(command: &mut Command, operation: &str) -> io::Result<()> {
    let status = command.status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("{operation} failed: {status}")))
    }
}

fn root_arguments(executable: &Path, options: &InstallOptions) -> io::Result<Vec<OsString>> {
    let mut args = vec![
        executable.as_os_str().to_owned(),
        "daemon".into(),
        "install".into(),
    ];
    if let Some(assets) = &options.assets {
        args.push("--assets".into());
        args.push(fs::canonicalize(assets)?.into_os_string());
    }
    if options.no_units {
        args.push("--no-units".into());
    }
    Ok(args)
}

pub(super) fn validate_archive(file: &mut fs::File) -> io::Result<()> {
    file.seek(SeekFrom::Start(0))?;
    let result = (|| {
        let decoder = flate2::read::GzDecoder::new(&mut *file);
        let mut archive = tar::Archive::new(decoder.take(UNPACKED_LIMIT));
        let mut found = [false; 2];
        for entry in archive.entries()? {
            let entry = entry?;
            let index = match entry.path_bytes().as_ref() {
                b"bin/nestlet" => 0,
                b"bin/nestletd" => 1,
                _ => continue,
            };
            if found[index]
                || !entry.header().entry_type().is_file()
                || entry.header().mode()? & 0o111 == 0
            {
                return Err(io::Error::other(
                    "release contains an invalid or duplicate executable",
                ));
            }
            found[index] = true;
        }
        if found != [true, true] {
            return Err(io::Error::other(
                "the verified release does not contain both nestlet and nestletd; install a compatible published version",
            ));
        }
        Ok(())
    })();
    file.seek(SeekFrom::Start(0))?;
    result
}

/// The verified memfd is retained until tar has finished reading it via the parent's proc fd.
pub(super) async fn install(options: &InstallOptions) -> Result<u8, Box<dyn Error>> {
    let sudo_path = system_tool("sudo")?;
    let mktemp = system_tool("mktemp")?;
    let tar = system_tool("tar")?;
    let rm = system_tool("rm")?;
    if !protected(Path::new("/root")) {
        return Err(io::Error::other(
            "the administrator's staging directory is not root-owned and protected",
        )
        .into());
    }
    let args = root_arguments(Path::new("/placeholder"), options)?;
    eprintln!(
        "Verifying the official Nestlet {} {} before requesting administrator privileges.",
        install::build_version(),
        if install::BRANCH_BUILD.is_some() {
            "branch build"
        } else {
            "release"
        }
    );
    let mut archive = match install::BRANCH_BUILD {
        Some((branch, commit)) => {
            let build = provenance::branch_build(branch, Some(commit)).await?;
            provenance::verified_branch(&build).await?
        }
        None => provenance::verified_release(install::VERSION).await?,
    };
    validate_archive(&mut archive)?;
    eprintln!(
        "Administrator privileges are required. Continue only if you trust this Nestlet CLI."
    );
    install_release(&archive, args, [&sudo_path, &mktemp, &tar, &rm]).map_err(Into::into)
}

fn install_release(
    archive: &fs::File,
    args: Vec<OsString>,
    [sudo_path, mktemp, tar, rm]: [&Path; 4],
) -> io::Result<u8> {
    let output = sudo(sudo_path)
        .args([
            mktemp.as_os_str(),
            OsStr::new("-d"),
            OsStr::new("/root/.nestlet-XXXXXXXX"),
        ])
        .stdout(Stdio::piped())
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "sudo could not create a private installation directory: {}",
            output.status
        )));
    }
    let stage = std::str::from_utf8(&output.stdout)
        .map_err(|error| io::Error::other(format!("invalid mktemp output: {error}")))?
        .trim();
    let suffix = stage
        .strip_prefix("/root/.nestlet-")
        .filter(|s| s.len() == 8 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
        .ok_or_else(|| io::Error::other("mktemp returned an unexpected installation directory"))?;
    let stage = PathBuf::from(format!("/root/.nestlet-{suffix}"));
    let archive_path = format!("/proc/{}/fd/{}", std::process::id(), archive.as_raw_fd());
    let result = (|| -> io::Result<()> {
        checked_status(
            sudo(sudo_path)
                .arg(tar)
                .args(["-xzf", &archive_path, "-C"])
                .arg(&stage)
                .args([
                    "--no-same-owner",
                    "--no-same-permissions",
                    "bin/nestlet",
                    "bin/nestletd",
                ]),
            "extracting the verified release",
        )?;
        let mut args = args;
        args[0] = stage.join("bin/nestlet").into_os_string();
        checked_status(sudo(sudo_path).args(args), "installing the system daemon")
    })();
    let cleanup = checked_status(
        sudo(sudo_path).arg(rm).arg("-rf").arg("--").arg(&stage),
        "removing the private installation directory",
    );
    match (result, cleanup) {
        (Ok(()), Ok(())) => Ok(0),
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
        (Err(error), Err(cleanup)) => Err(io::Error::other(format!(
            "{error}; cleanup also failed: {cleanup}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_must_contain_both_executable_binaries() {
        fn archive(names: &[&str]) -> fs::File {
            let file = tempfile::tempfile().unwrap();
            let gzip = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            let mut archive = tar::Builder::new(gzip);
            for name in names {
                let mut header = tar::Header::new_gnu();
                header.set_size(1);
                header.set_mode(0o755);
                header.set_cksum();
                archive.append_data(&mut header, *name, &b"x"[..]).unwrap();
            }
            archive.into_inner().unwrap().finish().unwrap()
        }
        assert!(validate_archive(&mut archive(&["bin/nestlet", "bin/nestletd"])).is_ok());
        assert!(validate_archive(&mut archive(&["bin/nestlet"])).is_err());
        assert!(
            validate_archive(&mut archive(&[
                "bin/nestlet",
                "bin/nestletd",
                "bin/nestletd"
            ]))
            .is_err()
        );
    }

    #[test]
    fn privileged_bootstrap_uses_verified_fd_and_cleans_up_on_failure() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls");
        let sudo = dir.path().join("sudo");
        let fail = dir.path().join("fail");
        let deny = dir.path().join("deny");
        let script = format!(
            "#!/bin/sh\nprintf '%s %s\\n' \"$PATH\" \"$*\" >> '{}'\ncase \"$*\" in *fake-mktemp*) [ ! -e '{}' ] || exit 1; echo /root/.nestlet-A1b2C3d4;; *fake-tar*) [ ! -e '{}' ] || exit 1;; esac\n",
            log.display(),
            deny.display(),
            fail.display()
        );
        // A child writes it: a parallel test's fork would inherit this process's writable
        // descriptor, and running the script then fails with ETXTBSY.
        let written = std::process::Command::new("/bin/sh")
            .args(["-c", r#"printf '%s' "$1" > "$0""#])
            .arg(&sudo)
            .arg(script)
            .status()
            .unwrap();
        assert!(written.success());
        fs::set_permissions(&sudo, fs::Permissions::from_mode(0o755)).unwrap();
        let mktemp = dir.path().join("fake-mktemp");
        let tar = dir.path().join("fake-tar");
        let rm = dir.path().join("fake-rm");
        let archive = tempfile::tempfile().unwrap();
        let args = vec![
            OsString::from("placeholder"),
            "daemon".into(),
            "install".into(),
        ];
        let run = || install_release(&archive, args.clone(), [&sudo, &mktemp, &tar, &rm]);

        assert_eq!(run().unwrap(), 0);
        let calls = fs::read_to_string(&log).unwrap();
        let lines: Vec<_> = calls.lines().collect();
        assert_eq!(lines.len(), 4);
        assert!(
            lines
                .iter()
                .all(|line| line.starts_with("/usr/sbin:/usr/bin:/sbin:/bin "))
        );
        if !io::stdin().is_terminal() {
            assert!(lines.iter().all(|line| line.contains(" -n -- ")));
        }
        assert!(lines[0].contains("fake-mktemp"));
        assert!(lines[1].contains(&format!(
            "/proc/{}/fd/{}",
            std::process::id(),
            archive.as_raw_fd()
        )));
        assert!(lines[2].contains("/root/.nestlet-A1b2C3d4/bin/nestlet daemon install"));
        assert!(lines[3].contains("fake-rm -rf -- /root/.nestlet-A1b2C3d4"));

        fs::write(&log, "").unwrap();
        fs::write(&fail, "").unwrap();
        assert!(run().is_err());
        let calls = fs::read_to_string(&log).unwrap();
        assert_eq!(calls.lines().count(), 3);
        assert!(!calls.contains("/bin/nestlet daemon install"));
        assert!(calls.contains("fake-rm -rf -- /root/.nestlet-A1b2C3d4"));

        fs::write(&log, "").unwrap();
        fs::write(&deny, "").unwrap();
        assert!(run().is_err());
        let calls = fs::read_to_string(&log).unwrap();
        assert_eq!(calls.lines().count(), 1);
        assert!(calls.contains("fake-mktemp"));
        assert!(!calls.contains("fake-tar"));
    }

    #[test]
    fn root_arguments_preserve_literal_assets_and_options() {
        let directory = tempfile::tempdir().unwrap();
        let assets = directory.path().join("files ; $(false)");
        fs::create_dir(&assets).unwrap();
        let options = InstallOptions {
            user: false,
            assets: Some(assets.clone()),
            no_units: true,
            linger: false,
        };
        let args = root_arguments(Path::new("/root/private/bin/nestlet"), &options).unwrap();
        assert_eq!(
            args,
            [
                OsString::from("/root/private/bin/nestlet"),
                "daemon".into(),
                "install".into(),
                "--assets".into(),
                fs::canonicalize(assets).unwrap().into_os_string(),
                "--no-units".into()
            ]
        );
    }
}
