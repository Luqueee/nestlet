//! A minimal QMP client: one short-lived connection per command sequence.
use std::io::{self, BufRead, BufReader, Write};
#[cfg(target_os = "linux")]
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[derive(Debug)]
pub(super) struct Qmp {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    next_id: u64,
    broken: bool,
}

impl Qmp {
    /// Connect to `socket` (retrying until QEMU creates it) and negotiate capabilities.
    pub(super) fn connect(socket: &Path, timeout: Duration) -> io::Result<Self> {
        let started = Instant::now();
        let stream = loop {
            match UnixStream::connect(socket) {
                Ok(stream) => break stream,
                Err(error) if started.elapsed() < timeout => {
                    let _ = error;
                    thread::sleep(Duration::from_millis(50));
                }
                Err(error) => return Err(error),
            }
        };
        let left = timeout
            .saturating_sub(started.elapsed())
            .max(Duration::from_secs(1));
        Self::from_stream(stream, left)
    }

    pub(super) fn from_stream(stream: UnixStream, timeout: Duration) -> io::Result<Self> {
        let timeout = timeout.max(Duration::from_millis(1));
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        let mut qmp = Self {
            reader: BufReader::new(stream.try_clone()?),
            writer: stream,
            next_id: 0,
            broken: false,
        };
        if qmp.read()?.get("QMP").is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "no QMP greeting",
            ));
        }
        qmp.execute("qmp_capabilities", json!({}))?;
        Ok(qmp)
    }

    pub(super) fn set_timeout(&self, timeout: Duration) -> io::Result<()> {
        if self.broken {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "QMP stream is no longer synchronized",
            ));
        }
        let timeout = timeout.max(Duration::from_millis(1));
        self.reader.get_ref().set_read_timeout(Some(timeout))?;
        self.writer.set_write_timeout(Some(timeout))
    }

    fn read(&mut self) -> io::Result<Value> {
        let mut line = String::new();
        let result = self.reader.read_line(&mut line).and_then(|count| {
            if count == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            serde_json::from_str(&line).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
        });
        if result.is_err() {
            self.broken = true;
        }
        result
    }

    /// Poll `query-migrate` until the migration (outgoing or incoming) completes.
    pub(super) fn wait_migration(&mut self, timeout: Duration) -> io::Result<()> {
        let started = Instant::now();
        loop {
            let reply = self.execute("query-migrate", json!({}))?;
            match reply.get("status").and_then(Value::as_str) {
                Some("completed") => return Ok(()),
                Some(status @ ("failed" | "cancelled")) => {
                    let detail = reply
                        .get("error-desc")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    return Err(io::Error::other(format!("migration {status}: {detail}")));
                }
                _ => {}
            }
            if started.elapsed() >= timeout {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "migration did not finish in time",
                ));
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Transfer a pinned file into a QEMU fd set without reopening its pathname.
    #[cfg(target_os = "linux")]
    pub(super) fn add_fd(&mut self, fd: RawFd) -> io::Result<u64> {
        self.send_fd(fd, "add-fd", json!({}))?
            .get("fdset-id")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "QMP add-fd returned no fdset-id",
                )
            })
    }

    #[cfg(target_os = "linux")]
    fn send_fd(&mut self, fd: RawFd, operation: &str, arguments: Value) -> io::Result<Value> {
        if self.broken {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "QMP stream is no longer synchronized",
            ));
        }
        let request = format!(
            "{}\n",
            json!({ "execute": operation, "arguments": arguments, "id": "nestlet-pass-fd" })
        );
        let mut iov = libc::iovec {
            iov_base: request.as_ptr().cast_mut().cast(),
            iov_len: request.len(),
        };
        // usize provides the alignment required by cmsghdr.
        let mut control = [0usize; 8];
        let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
        message.msg_iov = &mut iov;
        message.msg_iovlen = 1;
        message.msg_control = control.as_mut_ptr().cast();
        message.msg_controllen =
            unsafe { libc::CMSG_SPACE(std::mem::size_of::<RawFd>() as _) as _ };
        let header = unsafe { libc::CMSG_FIRSTHDR(&message) };
        if header.is_null() {
            return Err(io::Error::other("cannot construct SCM_RIGHTS message"));
        }
        unsafe {
            (*header).cmsg_level = libc::SOL_SOCKET;
            (*header).cmsg_type = libc::SCM_RIGHTS;
            (*header).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<RawFd>() as _) as _;
            libc::CMSG_DATA(header).cast::<RawFd>().write(fd);
        }
        let sent = loop {
            let sent =
                unsafe { libc::sendmsg(self.writer.as_raw_fd(), &message, libc::MSG_NOSIGNAL) };
            if sent >= 0 {
                break sent as usize;
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                self.broken = true;
                return Err(error);
            }
        };
        if sent == 0 {
            self.broken = true;
            return Err(io::ErrorKind::WriteZero.into());
        }
        if let Err(error) = self.writer.write_all(&request.as_bytes()[sent..]) {
            self.broken = true;
            return Err(error);
        }
        loop {
            let reply = self.read()?;
            let Some(id) = reply.get("id") else {
                if reply.get("event").is_some() {
                    continue;
                }
                self.broken = true;
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "QMP response has no id",
                ));
            };
            if id != "nestlet-pass-fd" {
                self.broken = true;
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected QMP response id",
                ));
            }
            if let Some(error) = reply.get("error") {
                let text = error
                    .get("desc")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                return Err(io::Error::other(format!("QMP {operation}: {text}")));
            }
            return reply.get("return").cloned().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "QMP fd response has no return value",
                )
            });
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn snapshot_with_fd(
        &mut self,
        node: &str,
        overlay: &str,
        fd: RawFd,
    ) -> io::Result<()> {
        let fdset = self.add_fd(fd)?;
        let added = self.execute(
            "blockdev-add",
            json!({
                "driver": "qcow2",
                "node-name": overlay,
                "file": { "driver": "file", "filename": format!("/dev/fdset/{fdset}"), "locking": "off" },
                "backing": null,
            }),
        );
        let cleanup = self.execute("remove-fd", json!({ "fdset-id": fdset }));
        match (added, cleanup) {
            (Ok(_), Ok(_)) => {}
            (Err(error), Ok(_)) => return Err(error),
            (Err(error), Err(cleanup)) => {
                return Err(io::Error::other(format!(
                    "{error}; QMP fd cleanup failed: {cleanup}"
                )));
            }
            (Ok(_), Err(cleanup)) => {
                let delete = self.execute("blockdev-del", json!({ "node-name": overlay }));
                return Err(match delete {
                    Ok(_) => cleanup,
                    Err(delete) => io::Error::other(format!(
                        "QMP fd cleanup failed: {cleanup}; block node cleanup failed: {delete}"
                    )),
                });
            }
        }
        if let Err(error) = self.execute(
            "blockdev-snapshot",
            json!({ "node": node, "overlay": overlay }),
        ) {
            return Err(
                match self.execute("blockdev-del", json!({ "node-name": overlay })) {
                    Ok(_) => error,
                    Err(cleanup) => {
                        io::Error::other(format!("{error}; block node cleanup failed: {cleanup}"))
                    }
                },
            );
        }
        Ok(())
    }

    /// Run one command and return its `return` value; asynchronous events are skipped.
    pub(super) fn execute(&mut self, command: &str, arguments: Value) -> io::Result<Value> {
        if self.broken {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "QMP stream is no longer synchronized",
            ));
        }
        let id = self.next_id;
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| io::Error::other("QMP request id exhausted"))?;
        let request = json!({ "execute": command, "arguments": arguments, "id": id });
        if let Err(error) = writeln!(self.writer, "{request}") {
            self.broken = true;
            return Err(error);
        }
        loop {
            let reply = self.read()?;
            if reply.get("event").is_some() && reply.get("id").is_none() {
                continue;
            }
            if reply.get("id").and_then(Value::as_u64) != Some(id) {
                self.broken = true;
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected QMP response id",
                ));
            }
            if let Some(value) = reply.get("return") {
                return Ok(value.clone());
            }
            if let Some(error) = reply.get("error") {
                let text = error
                    .get("desc")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                return Err(io::Error::other(format!("QMP {command}: {text}")));
            }
            self.broken = true;
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid QMP response",
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tempfile_dir;
    use super::*;
    use std::os::unix::net::UnixListener;

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires packaged QEMU and KVM; set NESTLET_TEST_ENGINE_DIR"]
    fn real_qemu_receives_scm_rights_on_inherited_monitor() {
        use std::{
            fs::File,
            os::unix::process::CommandExt,
            process::{Child, Command, Stdio},
        };

        struct Guard(Child);
        impl Drop for Guard {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let engine = std::path::PathBuf::from(std::env::var_os("NESTLET_TEST_ENGINE_DIR").unwrap());
        let (host, child) = UnixStream::pair().unwrap();
        let fd = child.as_raw_fd();
        let mut command = Command::new(engine.join("bin/qemu-system-x86_64"));
        command
            .args([
                "-machine",
                "q35,accel=kvm",
                "-cpu",
                "host",
                "-nodefaults",
                "-display",
                "none",
                "-S",
            ])
            .arg("-L")
            .arg(engine.join("share/qemu"))
            .arg("-chardev")
            .arg(format!("socket,id=monitor,fd={fd}"))
            .args(["-mon", "chardev=monitor,mode=control"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        unsafe {
            command.pre_exec(move || {
                let flags = libc::fcntl(fd, libc::F_GETFD);
                if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut process = Guard(command.spawn().unwrap());
        drop(child);
        let mut qmp = Qmp::from_stream(host, Duration::from_secs(10)).unwrap();
        let file = File::open(engine.join("guest/kernel")).unwrap();
        let fdset = qmp.add_fd(file.as_raw_fd()).unwrap();
        let sets = qmp.execute("query-fdsets", json!({})).unwrap();
        assert!(
            sets.as_array()
                .unwrap()
                .iter()
                .any(|set| set["fdset-id"] == fdset)
        );
        qmp.execute("remove-fd", json!({ "fdset-id": fdset }))
            .unwrap();
        assert!(
            qmp.execute("query-fdsets", json!({}))
                .unwrap()
                .as_array()
                .unwrap()
                .is_empty()
        );
        process.0.kill().unwrap();
        process.0.wait().unwrap();
        assert!(qmp.execute("query-status", json!({})).is_err());
        assert_eq!(
            qmp.set_timeout(Duration::from_secs(1)).unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn add_fd_transfers_the_open_file_and_correlates_responses() {
        use std::fs::File;
        use std::io::Read;
        use std::os::fd::FromRawFd;

        for reply in [
            r#"{"event":"TEST"}\n{"return":{"fdset-id":4,"fd":17},"id":"nestlet-pass-fd"}"#,
            r#"{"error":{"desc":"denied"},"id":"nestlet-pass-fd"}"#,
            r#"{"return":{"fdset-id":4},"id":"other"}"#,
        ] {
            let dir = tempfile_dir::Dir::new();
            let socket = dir.path().join("qmp-fd");
            let listener = UnixListener::bind(&socket).unwrap();
            let response = reply.replace("\\n", "\n");
            let server = thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                let mut writer = stream.try_clone().unwrap();
                let mut reader = BufReader::new(stream);
                writeln!(writer, r#"{{"QMP":{{"version":{{}},"capabilities":[]}}}}"#).unwrap();
                let mut capabilities = String::new();
                reader.read_line(&mut capabilities).unwrap();
                let capabilities: Value = serde_json::from_str(&capabilities).unwrap();
                writeln!(
                    writer,
                    "{}",
                    json!({"return": {}, "id": capabilities["id"]})
                )
                .unwrap();

                let mut bytes = [0u8; 1024];
                let mut iov = libc::iovec {
                    iov_base: bytes.as_mut_ptr().cast(),
                    iov_len: bytes.len(),
                };
                let mut control = [0usize; 8];
                let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
                message.msg_iov = &mut iov;
                message.msg_iovlen = 1;
                message.msg_control = control.as_mut_ptr().cast();
                message.msg_controllen = std::mem::size_of_val(&control);
                let n = unsafe { libc::recvmsg(reader.get_ref().as_raw_fd(), &mut message, 0) };
                assert!(n > 0);
                let header = unsafe { libc::CMSG_FIRSTHDR(&message) };
                assert!(!header.is_null());
                assert_eq!(unsafe { (*header).cmsg_level }, libc::SOL_SOCKET);
                assert_eq!(unsafe { (*header).cmsg_type }, libc::SCM_RIGHTS);
                let fd = unsafe { libc::CMSG_DATA(header).cast::<RawFd>().read() };
                let mut file = unsafe { File::from_raw_fd(fd) };
                let mut contents = String::new();
                file.read_to_string(&mut contents).unwrap();
                let mut request = bytes[..n as usize].to_vec();
                if !request.ends_with(b"\n") {
                    reader.read_until(b'\n', &mut request).unwrap();
                }
                let request: Value = serde_json::from_slice(&request).unwrap();
                assert_eq!(request["execute"], "add-fd");
                writeln!(writer, "{response}").unwrap();
                contents
            });

            let file_path = dir.path().join("source");
            std::fs::write(&file_path, "pinned").unwrap();
            let file = File::open(&file_path).unwrap();
            std::fs::remove_file(file_path).unwrap();
            let mut qmp = Qmp::connect(&socket, Duration::from_secs(2)).unwrap();
            let result = qmp.add_fd(file.as_raw_fd());
            if reply.starts_with(r#"{"event""#) {
                assert_eq!(result.unwrap(), 4);
            } else {
                assert!(result.is_err());
            }
            assert_eq!(server.join().unwrap(), "pinned");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires qemu-system-x86_64, qemu-img and KVM"]
    fn real_qemu_snapshots_a_pinned_unlinked_overlay() {
        use std::fs::OpenOptions;
        use std::process::{Child, Command, Stdio};

        struct Guard(Child);
        impl Drop for Guard {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let dir = tempfile_dir::Dir::new();
        let base = dir.path().join("base.qcow2");
        let overlay = dir.path().join("overlay.qcow2");
        assert!(
            Command::new("qemu-img")
                .args(["create", "-f", "qcow2"])
                .arg(&base)
                .arg("1M")
                .status()
                .unwrap()
                .success()
        );
        assert!(
            Command::new("qemu-img")
                .args(["create", "-f", "qcow2", "-F", "qcow2", "-b"])
                .arg(&base)
                .arg(&overlay)
                .status()
                .unwrap()
                .success()
        );
        let socket = dir.path().join("real-qmp");
        let _qemu = Guard(
            Command::new("qemu-system-x86_64")
                .args([
                    "-machine",
                    "q35,accel=kvm",
                    "-cpu",
                    "host",
                    "-nodefaults",
                    "-display",
                    "none",
                    "-S",
                ])
                .arg("-qmp")
                .arg(format!("unix:{},server=on,wait=off", socket.display()))
                .arg("-drive")
                .arg(format!(
                    "file={},format=qcow2,if=none,id=system",
                    base.display()
                ))
                .args(["-device", "virtio-blk-pci,drive=system"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let mut qmp = Qmp::connect(&socket, Duration::from_secs(10)).unwrap();
        let blocks = qmp.execute("query-block", json!({})).unwrap();
        let node = blocks
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["device"] == "system")
            .unwrap()["inserted"]["node-name"]
            .as_str()
            .unwrap()
            .to_owned();
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&overlay)
            .unwrap();
        std::fs::remove_file(&overlay).unwrap();
        assert!(
            qmp.snapshot_with_fd("missing-node", "failed-overlay", file.as_raw_fd())
                .is_err()
        );
        let fdsets = qmp.execute("query-fdsets", json!({})).unwrap();
        assert!(fdsets.as_array().unwrap().is_empty());
        qmp.snapshot_with_fd(&node, "pinned-overlay", file.as_raw_fd())
            .unwrap();
        let blocks = qmp.execute("query-block", json!({})).unwrap();
        let active = blocks
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["device"] == "system")
            .unwrap()["inserted"]["node-name"]
            .as_str()
            .unwrap();
        assert_eq!(active, "pinned-overlay");
    }

    fn serve(replies: &'static [&'static str]) -> (tempfile_dir::Dir, std::path::PathBuf) {
        let dir = tempfile_dir::Dir::new();
        let socket = dir.path().join("qmp");
        let listener = UnixListener::bind(&socket).unwrap();
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            writeln!(writer, r#"{{"QMP":{{"version":{{}},"capabilities":[]}}}}"#).unwrap();
            for reply in replies {
                let mut request = String::new();
                reader.read_line(&mut request).unwrap();
                let request: Value = serde_json::from_str(&request).unwrap();
                for line in reply.lines() {
                    let mut response: Value = serde_json::from_str(line).unwrap();
                    if response.get("event").is_none() {
                        response["id"] = request["id"].clone();
                    }
                    writeln!(writer, "{response}").unwrap();
                }
            }
        });
        (dir, socket)
    }

    #[test]
    fn events_are_skipped_and_the_command_result_is_returned() {
        let (_dir, socket) = serve(&[
            r#"{"return":{}}"#,
            "{\"event\":\"STOP\"}\n{\"return\":{\"ok\":1}}",
        ]);
        let mut qmp = Qmp::connect(&socket, Duration::from_secs(2)).unwrap();
        let reply = qmp.execute("stop", json!({})).unwrap();
        assert_eq!(reply["ok"], 1);
    }

    #[test]
    fn a_qmp_error_names_the_command_and_the_reason() {
        let (_dir, socket) = serve(&[
            r#"{"return":{}}"#,
            r#"{"error":{"class":"GenericError","desc":"Device 'x' not found"}}"#,
        ]);
        let mut qmp = Qmp::connect(&socket, Duration::from_secs(2)).unwrap();
        let error = qmp
            .execute("blockdev-snapshot-sync", json!({}))
            .unwrap_err();
        assert!(error.to_string().contains("blockdev-snapshot-sync"));
        assert!(error.to_string().contains("Device 'x' not found"));
    }
}
