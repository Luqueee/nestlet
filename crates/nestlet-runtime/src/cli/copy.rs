//! `nestlet cp`: a tar stream over a process in the machine. `tar` runs in the guest; this side
//! packs and unpacks with the `tar` crate. The guest is not trusted: nothing it sends may be
//! written outside the local destination.

use std::{
    ffi::OsStr,
    fs,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    thread,
};

use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

use super::{
    args::Transfer,
    client::Client,
    foreground::{exit_code, process_start},
    safe,
};
use crate::host_grpc::machines::wire;

type Error = Box<dyn std::error::Error>;

const CHUNK: usize = 64 * 1024;
const QUEUE: usize = 4;

/// Paths reach these scripts as arguments, never as script text.
const PROBE: &str = r#"command -v tar >/dev/null 2>&1 || exit 13
if [ -L "$1" ]; then [ -d "$1" ] && exit 11; exit 12; fi
[ -d "$1" ] && exit 10
[ -e "$1" ] && exit 12
exit 14"#;
const UNPACK: &str = r#"mkdir -p "$1" && exec tar -xof - -C "$1""#;
const PACK_DIRECTORY: &str = r#"exec tar -cf - -C "$1" ."#;
const PACK_FILE: &str = r#"exec tar -cf - -C "$1" "./$2""#;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Directory,
    LinkToDirectory,
    Other,
    Missing,
}

fn error(message: impl Into<String>) -> Error {
    io::Error::other(message.into()).into()
}

pub(super) async fn run(
    mut client: Client,
    machine_id: String,
    transfer: Transfer,
) -> Result<(), Error> {
    if transfer.into_machine {
        copy_in(&mut client, &machine_id, &transfer).await
    } else {
        copy_out(&mut client, &machine_id, &transfer).await
    }
}

/// What `path` is in the machine.
async fn probe(
    client: &mut Client,
    machine_id: &str,
    machine: &str,
    path: &str,
) -> Result<Kind, Error> {
    let needs = |why: String| {
        error(format!(
            "cannot run `sh` in machine {}: its image needs `sh` and `tar`{why}",
            safe(machine)
        ))
    };
    match guest(client, machine_id, PROBE, &[path], None, None).await {
        Ok(10) => Ok(Kind::Directory),
        Ok(11) => Ok(Kind::LinkToDirectory),
        Ok(12) => Ok(Kind::Other),
        Ok(14) => Ok(Kind::Missing),
        Ok(13) => Err(error(format!(
            "machine {} has no `tar`: its image needs `sh` and `tar`",
            safe(machine)
        ))),
        Ok(127) => Err(needs(String::new())),
        Ok(status) => Err(error(format!(
            "cannot inspect {} in machine {} (status {status})",
            safe(path),
            safe(machine)
        ))),
        Err(cause) => Err(needs(format!(" ({cause})"))),
    }
}

/// Runs `script` in the machine with `args` as `$1`…, feeding it `input` and passing its standard
/// output to `output`; its standard error is shown. Returns its exit status.
async fn guest(
    client: &mut Client,
    machine_id: &str,
    script: &str,
    args: &[&str],
    mut input: Option<mpsc::Receiver<Vec<u8>>>,
    output: Option<mpsc::Sender<Vec<u8>>>,
) -> Result<u8, Error> {
    use wire::run_machine_process_request::Message as Input;
    use wire::run_machine_process_response::Message as Event;
    let argv = ["sh", "-c", script, "sh"]
        .into_iter()
        .chain(args.iter().copied())
        .map(str::to_owned)
        .collect();
    let start = process_start(
        machine_id.to_owned(),
        argv,
        Default::default(),
        input.is_some(),
        None,
    );
    let (request, request_rx) = mpsc::channel(QUEUE);
    request
        .send(wire::RunMachineProcessRequest {
            message: Some(Input::Start(start)),
        })
        .await
        .map_err(|_| error("attachment failed"))?;
    let mut stream = tokio::time::timeout(
        super::foreground::ATTACH_TIMEOUT,
        client.run_process(ReceiverStream::new(request_rx)),
    )
    .await
    .map_err(|_| error("host attachment timed out"))?
    .map_err(|status| error(status.message()))?;
    let mut pending_input = None;
    let mut pending_output: Option<Vec<u8>> = None;
    loop {
        tokio::select! {
            data = async { input.as_mut().expect("guarded").recv().await }, if input.is_some() && pending_input.is_none() => {
                pending_input = Some(match data {
                    Some(data) => Input::Stdin(data),
                    None => {
                        input = None;
                        Input::Eof(true)
                    }
                });
            }
            permit = request.reserve(), if pending_input.is_some() => match permit {
                Ok(permit) => permit.send(wire::RunMachineProcessRequest { message: pending_input.take() }),
                // The process is over: its exit status says how it went.
                Err(_) => (input, pending_input) = (None, None),
            },
            permit = async { output.as_ref().expect("guarded").reserve().await }, if pending_output.is_some() => {
                permit
                    .map_err(|_| error("cannot unpack the archive"))?
                    .send(pending_output.take().expect("guarded"));
            }
            event = stream.message(), if pending_output.is_none() => {
                match event.map_err(|status| error(format!("attachment lost: {}", status.message())))?.and_then(|event| event.message) {
                    Some(Event::Started(_)) => {}
                    Some(Event::Stdout(data)) => pending_output = output.is_some().then_some(data),
                    Some(Event::Stderr(data)) => io::stderr().write_all(&data)?,
                    Some(Event::Exit(exit)) => {
                        return exit_code(exit).ok_or_else(|| error("invalid guest exit status"));
                    }
                    None => return Err(error("invalid attachment response")),
                }
            }
        }
    }
}

async fn copy_in(client: &mut Client, machine_id: &str, transfer: &Transfer) -> Result<(), Error> {
    let source = transfer.local.as_path();
    let text = source.as_os_str().as_encoded_bytes();
    let name = source.file_name();
    let contents =
        name.is_none() || text.ends_with(b"/.") || (cfg!(windows) && text.ends_with(b"\\."));
    // Missing source: fail before anything is created.
    let metadata = if contents {
        fs::metadata(source)
    } else {
        fs::symlink_metadata(source)
    }
    .map_err(|why| error(format!("cannot read {}: {why}", source.display())))?;
    if contents && !metadata.is_dir() {
        return Err(error(format!("{} is not a directory", source.display())));
    }
    let kind = probe(client, machine_id, &transfer.machine, &transfer.guest).await?;
    let (root, prefix) = guest_target(
        kind,
        &transfer.guest,
        metadata.is_dir(),
        name.filter(|_| !contents),
    )?;

    let (sender, receiver) = mpsc::channel(QUEUE);
    let (source, exclude) = (source.to_owned(), transfer.exclude.clone());
    let packer = thread::spawn(move || {
        let out = io::BufWriter::with_capacity(CHUNK, ChunkWriter(sender));
        pack(out, &source, &prefix, &exclude)
    });
    let status = guest(client, machine_id, UNPACK, &[&root], Some(receiver), None).await;
    let packed = packer.join().map_err(|_| error("cannot pack the files"))?;
    // A broken pipe only says that the guest stopped reading: its status tells why.
    match packed {
        Err(why) if why.kind() != io::ErrorKind::BrokenPipe => return Err(why.into()),
        _ => {}
    }
    succeeded(status?)
}

/// Where in the machine to unpack, and the name the source gets there; an empty name means that
/// the archive holds the contents of the source directory.
fn guest_target(
    kind: Kind,
    dest: &str,
    source_is_dir: bool,
    name: Option<&OsStr>,
) -> Result<(String, PathBuf), Error> {
    let directory = matches!(kind, Kind::Directory | Kind::LinkToDirectory);
    if directory {
        return Ok((dest.to_owned(), name.map(PathBuf::from).unwrap_or_default()));
    }
    if kind == Kind::Other && source_is_dir {
        return Err(error(format!("{} is not a directory", safe(dest))));
    }
    if !source_is_dir && dest.ends_with('/') {
        return Err(error(format!("no such directory: {}", safe(dest))));
    }
    let (parent, base) =
        split(dest).ok_or_else(|| error(format!("cannot create {}", safe(dest))))?;
    Ok((parent.to_owned(), base.into()))
}

/// An absolute guest path as its parent and name; `None` when it names no entry (`/`, `..`).
fn split(path: &str) -> Option<(&str, &str)> {
    let mut path = path.trim_end_matches('/');
    while let Some(rest) = path.strip_suffix("/.") {
        path = rest.trim_end_matches('/');
    }
    let (parent, base) = path.rsplit_once('/')?;
    (base != "..").then_some((if parent.is_empty() { "/" } else { parent }, base))
}

async fn copy_out(client: &mut Client, machine_id: &str, transfer: &Transfer) -> Result<(), Error> {
    let source = transfer.guest.as_str();
    let split = split(source).filter(|_| !source.ends_with("/."));
    let kind = probe(client, machine_id, &transfer.machine, source).await?;
    let is_dir = kind == Kind::Directory;
    if kind == Kind::Missing {
        return Err(error(format!(
            "no such file or directory in machine {}: {}",
            safe(&transfer.machine),
            safe(source)
        )));
    }
    // `link/.` and `link/` are answered as directories: the path follows the link.
    if split.is_none() && !is_dir {
        return Err(error(format!("{} is not a directory", safe(source))));
    }
    let name = split.map(|(_, base)| base);
    let target = local_target(&transfer.local, is_dir, name)?;
    let (script, args, what) = match split {
        _ if is_dir => {
            let created = !target.exists();
            fs::create_dir_all(&target)
                .map_err(|why| error(format!("cannot create {}: {why}", target.display())))?;
            (PACK_DIRECTORY, vec![source], What::Tree { created })
        }
        Some((parent, base)) => {
            if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
                fs::create_dir_all(parent)
                    .map_err(|why| error(format!("cannot create {}: {why}", parent.display())))?;
            }
            (PACK_FILE, vec![parent, base], What::File(base.to_owned()))
        }
        None => return Err(error(format!("{} is not a directory", safe(source)))),
    };

    let (sender, receiver) = mpsc::channel(QUEUE);
    let exclude = transfer.exclude.clone();
    let unpacker =
        thread::spawn(move || unpack(ChunkReader::new(receiver), &target, &what, &exclude));
    let status = guest(client, machine_id, script, &args, None, Some(sender)).await;
    let unpacked = unpacker
        .join()
        .map_err(|_| error("cannot unpack the archive"))?;
    // A guest that failed also cuts its archive short: its status is the cause.
    if let Ok(status) = status {
        succeeded(status)?;
    }
    unpacked.map_err(|why| error(describe(&why)))?;
    status.map(drop)
}

/// Where a copy out of a machine is written.
fn local_target(dest: &Path, is_dir: bool, name: Option<&str>) -> Result<PathBuf, Error> {
    let metadata = fs::metadata(dest).ok();
    let existing_dir = metadata.as_ref().is_some_and(fs::Metadata::is_dir);
    let refuse = |path: &Path, why: &str| Err(error(format!("{} {why}", path.display())));
    let Some(name) = name else {
        // The contents of a directory go into DEST itself.
        return match metadata {
            Some(_) if !existing_dir => refuse(dest, "is not a directory"),
            _ => Ok(dest.to_owned()),
        };
    };
    if existing_dir {
        // The name comes from the command line, but it has to be one entry on this system too.
        if relative(Path::new(name)).is_none_or(|path| path.components().count() != 1) {
            return Err(error(format!("not a file name here: {}", safe(name))));
        }
        let target = dest.join(name);
        if is_dir {
            match fs::symlink_metadata(&target) {
                // Following it could write anywhere: a machine may have made it in an earlier copy.
                Ok(found) if found.is_symlink() => return refuse(&target, "is a symbolic link"),
                Ok(found) if !found.is_dir() => return refuse(&target, "is not a directory"),
                _ => {}
            }
        }
        return Ok(target);
    }
    if is_dir && metadata.is_some() {
        return refuse(dest, "is not a directory");
    }
    let text = dest.as_os_str().as_encoded_bytes();
    if !is_dir && (text.ends_with(b"/") || (cfg!(windows) && text.ends_with(b"\\"))) {
        return refuse(dest, "is not an existing directory");
    }
    Ok(dest.to_owned())
}

fn succeeded(status: u8) -> Result<(), Error> {
    if status == 0 {
        Ok(())
    } else {
        Err(error(format!(
            "tar in the machine failed (status {status}); the copy is incomplete"
        )))
    }
}

/// The error with its causes: `tar` keeps the reason of a refusal in the cause.
fn describe(why: &io::Error) -> String {
    let mut text = safe(&why.to_string());
    let mut cause = std::error::Error::source(why);
    while let Some(next) = cause {
        text.push_str(": ");
        text.push_str(&safe(&next.to_string()));
        cause = next.source();
    }
    text
}

fn excluded(name: &OsStr, exclude: &[String]) -> bool {
    exclude.iter().any(|excluded| name == excluded.as_str())
}

/// Writes the archive of `source` to `out`, under `prefix`; with an empty prefix, the contents of
/// the directory `source`.
fn pack(out: impl Write, source: &Path, prefix: &Path, exclude: &[String]) -> io::Result<()> {
    let mut builder = tar::Builder::new(out);
    builder.follow_symlinks(false);
    // Not every guest `tar` reads sparse entries.
    builder.sparse(false);
    if prefix.as_os_str().is_empty() {
        pack_children(&mut builder, source, prefix, exclude)?;
    } else {
        pack_entry(&mut builder, source, prefix, exclude)?;
    }
    builder.into_inner()?.flush()
}

fn pack_children(
    builder: &mut tar::Builder<impl Write>,
    directory: &Path,
    name: &Path,
    exclude: &[String],
) -> io::Result<()> {
    for child in fs::read_dir(directory).map_err(|why| at(directory, why))? {
        let child = child.map_err(|why| at(directory, why))?;
        if !excluded(&child.file_name(), exclude) {
            pack_entry(
                builder,
                &child.path(),
                &name.join(child.file_name()),
                exclude,
            )?;
        }
    }
    Ok(())
}

fn pack_entry(
    builder: &mut tar::Builder<impl Write>,
    path: &Path,
    name: &Path,
    exclude: &[String],
) -> io::Result<()> {
    let kind = fs::symlink_metadata(path)
        .map_err(|why| at(path, why))?
        .file_type();
    if !(kind.is_dir() || kind.is_file() || kind.is_symlink()) {
        eprintln!("skipping special file {}", path.display());
        return Ok(());
    }
    builder
        .append_path_with_name(path, name)
        .map_err(|why| at(path, why))?;
    if kind.is_dir() {
        pack_children(builder, path, name, exclude)?;
    }
    Ok(())
}

/// Names the file in an error, keeping the kind: a broken pipe stays one.
fn at(path: &Path, why: io::Error) -> io::Error {
    io::Error::new(why.kind(), format!("cannot copy {}: {why}", path.display()))
}

/// What the archive of a copy out holds: the contents of a directory, or one entry of this name.
enum What {
    Tree { created: bool },
    File(String),
}

/// The name of an entry as a path that stays below the destination by its components, or `None`.
fn relative(path: &Path) -> Option<PathBuf> {
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => {
                // A drive or a stream name on Windows.
                if cfg!(windows) && part.as_encoded_bytes().contains(&b':') {
                    return None;
                }
                clean.push(part);
            }
            _ => return None,
        }
    }
    Some(clean)
}

fn leaves(path: &Path) -> io::Error {
    io::Error::other(format!(
        "the machine sent an entry that would leave the destination: {}",
        path.display()
    ))
}

fn unpack(input: impl Read, target: &Path, what: &What, exclude: &[String]) -> io::Result<()> {
    let mut archive = tar::Archive::new(input);
    let mut directory_modes = Vec::new();
    let mut found = false;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        if kind.is_pax_global_extensions() {
            continue;
        }
        let sent = entry.path()?.into_owned();
        let path = relative(&sent).ok_or_else(|| leaves(&sent))?;
        if kind.is_character_special() || kind.is_block_special() || kind.is_fifo() {
            eprintln!("skipping special file {}", safe(&sent.to_string_lossy()));
            continue;
        }
        match what {
            What::File(name) => {
                if found || path != Path::new(name) || kind.is_dir() || kind.is_hard_link() {
                    return Err(io::Error::other(format!(
                        "the machine sent an unexpected entry: {}",
                        sent.display()
                    )));
                }
                found = true;
                entry.unpack(target)?;
            }
            What::Tree { created } => {
                if path.as_os_str().is_empty() {
                    if *created && kind.is_dir() {
                        directory_modes.push((target.to_owned(), entry.header().mode()?));
                        writable(target, entry.header().mode()?)?;
                    }
                    continue;
                }
                if path.iter().any(|part| excluded(part, exclude)) {
                    continue;
                }
                if kind.is_hard_link() {
                    let link = entry.link_name()?.ok_or_else(|| leaves(&sent))?;
                    let link = relative(&link).ok_or_else(|| leaves(&link))?;
                    // shortcut: a hard link to an excluded file fails, its bytes came only once.
                    hard_link(target, &link, &path)?;
                    continue;
                }
                if !entry.unpack_in(target)? {
                    return Err(leaves(&sent));
                }
                if kind.is_dir() {
                    let (directory, mode) = (target.join(&path), entry.header().mode()?);
                    writable(&directory, mode)?;
                    directory_modes.push((directory, mode));
                }
            }
        }
    }
    // Read to the end, so that the guest can finish writing.
    io::copy(&mut archive.into_inner(), &mut io::sink())?;
    if matches!(what, What::File(_)) && !found {
        return Err(io::Error::other("the machine sent no file"));
    }
    // Children first: a directory without write or search permission closes what is below it.
    for (directory, mode) in directory_modes.into_iter().rev() {
        set_mode(&directory, mode)?;
    }
    Ok(())
}

/// Keeps a directory open for its own entries until all of them are written.
fn writable(directory: &Path, mode: u32) -> io::Result<()> {
    set_mode(directory, mode | 0o700)
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode & 0o777)).map_err(|why| at(path, why))
}

#[cfg(not(unix))]
fn set_mode(_: &Path, _: u32) -> io::Result<()> {
    Ok(())
}

/// A hard link between two entries of the archive; both must really be inside `root`.
fn hard_link(root: &Path, from: &Path, to: &Path) -> io::Result<()> {
    let canonical = root.canonicalize()?;
    let (from, to) = (root.join(from), root.join(to));
    for path in [&from, &to] {
        let parent = path.parent().ok_or_else(|| leaves(path))?;
        if !parent.canonicalize()?.starts_with(&canonical) {
            return Err(leaves(path));
        }
    }
    if !fs::symlink_metadata(&from)?.is_file() {
        return Err(leaves(&from));
    }
    if from == to {
        return Ok(());
    }
    match fs::remove_file(&to) {
        Err(why) if why.kind() != io::ErrorKind::NotFound => return Err(at(&to, why)),
        _ => {}
    }
    fs::hard_link(&from, &to).map_err(|why| at(&to, why))
}

struct ChunkWriter(mpsc::Sender<Vec<u8>>);

impl Write for ChunkWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let size = data.len().min(CHUNK);
        self.0
            .blocking_send(data[..size].to_vec())
            .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
        Ok(size)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct ChunkReader {
    receiver: mpsc::Receiver<Vec<u8>>,
    chunk: io::Cursor<Vec<u8>>,
}

impl ChunkReader {
    fn new(receiver: mpsc::Receiver<Vec<u8>>) -> Self {
        Self {
            receiver,
            chunk: Default::default(),
        }
    }
}

impl Read for ChunkReader {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        loop {
            let size = self.chunk.read(into)?;
            if size > 0 || into.is_empty() {
                return Ok(size);
            }
            match self.receiver.blocking_recv() {
                Some(chunk) => self.chunk = io::Cursor::new(chunk),
                None => return Ok(0),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packed(source: &Path, prefix: &str, exclude: &[&str]) -> Vec<u8> {
        let exclude: Vec<String> = exclude.iter().map(|&s| s.to_owned()).collect();
        let mut out = Vec::new();
        pack(&mut out, source, Path::new(prefix), &exclude).unwrap();
        out
    }

    fn tree(archive: &[u8], target: &Path, created: bool, exclude: &[&str]) -> io::Result<()> {
        let exclude: Vec<String> = exclude.iter().map(|&s| s.to_owned()).collect();
        unpack(archive, target, &What::Tree { created }, &exclude)
    }

    #[test]
    fn a_tree_survives_the_round_trip_without_the_excluded_names() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        fs::create_dir_all(source.join("a/node_modules/x")).unwrap();
        fs::create_dir_all(source.join("node_modules")).unwrap();
        fs::write(source.join("a/file"), "data").unwrap();
        fs::write(source.join("a/node_modules_kept"), "kept").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::os::unix::fs::symlink("/nowhere", source.join("link")).unwrap();
            fs::hard_link(source.join("a/file"), source.join("a/again")).unwrap();
            fs::create_dir(source.join("closed")).unwrap();
            fs::write(source.join("closed/inside"), "in").unwrap();
            fs::set_permissions(source.join("closed"), fs::Permissions::from_mode(0o500)).unwrap();
        }
        // Excluded while packing, and excluded again while unpacking a full archive.
        for (packing, unpacking) in [(&["node_modules"][..], &[][..]), (&[], &["node_modules"])] {
            let archive = packed(&source, "", packing);
            let target = tempfile::tempdir().unwrap();
            tree(&archive, target.path(), false, unpacking).unwrap();
            assert_eq!(fs::read(target.path().join("a/file")).unwrap(), b"data");
            assert!(target.path().join("a/node_modules_kept").exists());
            assert!(!target.path().join("node_modules").exists());
            assert!(!target.path().join("a/node_modules").exists());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    fs::read_link(target.path().join("link")).unwrap(),
                    Path::new("/nowhere")
                );
                let closed = target.path().join("closed");
                assert_eq!(fs::read(closed.join("inside")).unwrap(), b"in");
                let mode = fs::metadata(&closed).unwrap().permissions().mode();
                assert_eq!(mode & 0o777, 0o500);
                set_mode(&closed, 0o700).unwrap();
            }
        }
        #[cfg(unix)]
        set_mode(&source.join("closed"), 0o700).unwrap();
    }

    /// One header per entry, with the name and link target written as they are: the builder of
    /// the crate refuses the names a hostile guest would send.
    fn archive(entries: &[(tar::EntryType, &str, &str)]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for &(kind, name, link) in entries {
            let mut header = tar::Header::new_gnu();
            let gnu = header.as_gnu_mut().unwrap();
            gnu.name[..name.len()].copy_from_slice(name.as_bytes());
            gnu.linkname[..link.len()].copy_from_slice(link.as_bytes());
            header.set_entry_type(kind);
            header.set_mode(0o755);
            let data: &[u8] = if kind.is_file() { b"evil" } else { b"" };
            header.set_size(data.len() as u64);
            header.set_cksum();
            builder.append(&header, data).unwrap();
        }
        builder.into_inner().unwrap()
    }

    #[test]
    fn nothing_is_written_outside_the_destination() {
        use tar::EntryType::{Directory, Link, Regular, Symlink};
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("secret"), "secret").unwrap();
        let absolute = outside.join("file");
        let absolute = absolute.to_str().unwrap();
        let out = outside.to_str().unwrap();
        let secret = outside.join("secret");
        let secret = secret.to_str().unwrap();
        let mut cases = vec![
            vec![(Regular, "../outside/file", "")],
            vec![(Regular, "a/../../outside/file", "")],
            vec![(Regular, absolute, "")],
            vec![(Link, "copy", "../outside/secret")],
            vec![(Link, "copy", secret)],
        ];
        if cfg!(unix) {
            cases.extend([
                vec![(Symlink, "d", out), (Regular, "d/file", "")],
                vec![(Symlink, "d", "../outside"), (Regular, "d/sub/file", "")],
                vec![(Symlink, "d", out), (Directory, "d/sub", "")],
                vec![(Symlink, "d", out), (Directory, "d", "")],
                vec![(Symlink, "d", out), (Link, "copy", "d/secret")],
                vec![
                    (Symlink, "d", out),
                    (Regular, "f", ""),
                    (Link, "d/file", "f"),
                ],
                vec![(Symlink, "f", secret), (Link, "copy", "f")],
            ]);
        }
        for (index, case) in cases.iter().enumerate() {
            let target = dir.path().join(format!("target{index}"));
            fs::create_dir(&target).unwrap();
            assert!(
                tree(&archive(case), &target, false, &[]).is_err(),
                "{case:?}"
            );
            let left: Vec<_> = fs::read_dir(&outside)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            assert_eq!(left, ["secret"], "{case:?}");
            assert_eq!(fs::read(outside.join("secret")).unwrap(), b"secret");
        }

        // A file that takes the name of a link replaces the link and not what it points at.
        #[cfg(unix)]
        {
            let case = [(Symlink, "f", secret), (Regular, "f", "")];
            let target = dir.path().join("replaced");
            fs::create_dir(&target).unwrap();
            tree(&archive(&case), &target, false, &[]).unwrap();
            assert_eq!(fs::read(outside.join("secret")).unwrap(), b"secret");
        }

        // A single file may only be the file that was asked for.
        let single = What::File("wanted".into());
        for case in [
            &[(Regular, "other", "")][..],
            &[(Directory, "wanted", "")],
            &[(Regular, "wanted", ""), (Regular, "wanted", "")],
            &[],
        ] {
            let target = dir.path().join("single");
            assert!(
                unpack(&archive(case)[..], &target, &single, &[]).is_err(),
                "{case:?}"
            );
        }
    }

    #[test]
    fn destination_rules() {
        let name = Some(OsStr::new("src"));
        let guest = |kind, dest, source_is_dir, name| {
            guest_target(kind, dest, source_is_dir, name)
                .map(|(root, prefix)| (root, prefix.to_string_lossy().into_owned()))
                .ok()
        };
        let at = |root: &str, prefix: &str| Some((root.to_owned(), prefix.to_owned()));
        assert_eq!(
            guest(Kind::Directory, "/app", true, name),
            at("/app", "src")
        );
        assert_eq!(
            guest(Kind::LinkToDirectory, "/app", true, None),
            at("/app", "")
        );
        assert_eq!(guest(Kind::Missing, "/app", true, None), at("/", "app"));
        assert_eq!(guest(Kind::Missing, "/a/b/c/", true, name), at("/a/b", "c"));
        assert_eq!(guest(Kind::Other, "/a/f", false, name), at("/a", "f"));
        assert_eq!(guest(Kind::Other, "/a/f", true, name), None);
        assert_eq!(guest(Kind::Missing, "/a/f/", false, name), None);
        assert_eq!(split("/"), None);
        assert_eq!(split("/a/.."), None);
        assert_eq!(split("/a/./."), Some(("/", "a")));

        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let file = base.join("file");
        fs::write(&file, "").unwrap();
        let local = |dest: &Path, is_dir, name| local_target(dest, is_dir, name).ok();
        assert_eq!(local(base, true, Some("cov")), Some(base.join("cov")));
        assert_eq!(local(base, true, None), Some(base.to_owned()));
        assert_eq!(
            local(&base.join("new/x"), true, Some("cov")),
            Some(base.join("new/x"))
        );
        assert_eq!(local(&file, false, Some("cov")), Some(file.clone()));
        assert_eq!(local(&file, true, Some("cov")), None);
        assert_eq!(local(&file, true, None), None);
        assert_eq!(local(base, true, Some("file")), None);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/", base.join("link")).unwrap();
            assert_eq!(local(base, true, Some("link")), None);
        }
    }

    #[test]
    fn a_single_file_takes_the_asked_name() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("source"), vec![7u8; 200_000]).unwrap();
        let archive = packed(&dir.path().join("source"), "source", &[]);
        let target = dir.path().join("renamed");
        unpack(&archive[..], &target, &What::File("source".into()), &[]).unwrap();
        assert_eq!(fs::read(target).unwrap(), vec![7u8; 200_000]);
    }
}
