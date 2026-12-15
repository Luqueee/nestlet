//! A minimal QMP client: one short-lived connection per command sequence.
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub(super) struct Qmp {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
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
        stream.set_read_timeout(Some(left))?;
        stream.set_write_timeout(Some(left))?;
        let mut qmp = Self {
            reader: BufReader::new(stream.try_clone()?),
            writer: stream,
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

    fn read(&mut self) -> io::Result<Value> {
        let mut line = String::new();
        if self.reader.read_line(&mut line)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        serde_json::from_str(&line).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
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

    /// Run one command and return its `return` value; asynchronous events are skipped.
    pub(super) fn execute(&mut self, command: &str, arguments: Value) -> io::Result<Value> {
        let request = json!({ "execute": command, "arguments": arguments });
        writeln!(self.writer, "{request}")?;
        loop {
            let reply = self.read()?;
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
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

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
                writeln!(writer, "{reply}").unwrap();
            }
        });
        (dir, socket)
    }

    mod tempfile_dir {
        use std::path::{Path, PathBuf};
        pub(super) struct Dir(PathBuf);
        impl Dir {
            pub(super) fn new() -> Self {
                let path = std::env::temp_dir().join(format!(
                    "nestlet-qmp-{}-{:?}",
                    std::process::id(),
                    std::thread::current().id()
                ));
                std::fs::create_dir_all(&path).unwrap();
                Self(path)
            }
            pub(super) fn path(&self) -> &Path {
                &self.0
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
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
