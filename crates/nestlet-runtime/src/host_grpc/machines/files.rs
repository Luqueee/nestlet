//! Files of a running machine, read and written through the guest agent.

use std::io;
use std::time::Duration;

use nestlet_protocol::v3::{
    Capability, FileData, ProcessRoot, ReadFileRequest, WriteFileHeader, WriteFileInput,
    control_client::ControlClient, write_file_input::Input,
};
use tonic::{Code, Status};

use super::reason::{self, ErrorReason};
use super::{Caller, DEFAULT_FILE, FILE_CHUNK, Inner, MAX_FILE, status_of, wire};
use crate::control::GuestSession;

/// Bounds one whole transfer, so a guest that stops answering cannot hold the machine.
const TRANSFER: Duration = Duration::from_secs(120);

fn io_error(status: Status) -> io::Error {
    let kind = match status.code() {
        Code::NotFound => io::ErrorKind::NotFound,
        Code::PermissionDenied => io::ErrorKind::PermissionDenied,
        Code::InvalidArgument => io::ErrorKind::InvalidInput,
        Code::ResourceExhausted => io::ErrorKind::FileTooLarge,
        Code::Unimplemented | Code::FailedPrecondition => io::ErrorKind::Unsupported,
        Code::Unavailable | Code::Aborted | Code::Cancelled => io::ErrorKind::ConnectionAborted,
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, status.message().to_owned())
}

fn prepare(session: &GuestSession, workspace: bool) -> io::Result<i32> {
    if !session.supports(Capability::Files) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "the guest agent has no file access; rebuild the system disk with a current agent",
        ));
    }
    Ok(if workspace {
        ProcessRoot::Workspace
    } else {
        ProcessRoot::Guest
    } as i32)
}

fn timed_out() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "the file transfer timed out")
}

pub(super) fn read(
    session: &GuestSession,
    workspace: bool,
    path: &str,
    max: u64,
) -> io::Result<Vec<u8>> {
    let root = prepare(session, workspace)?;
    let request = ReadFileRequest {
        root,
        path: path.to_owned(),
        max_bytes: max,
    };
    let channel = session.channel.clone();
    session.runtime.block_on(async move {
        tokio::time::timeout(TRANSFER, async move {
            let mut stream = ControlClient::new(channel)
                .read_file(request)
                .await
                .map_err(io_error)?
                .into_inner();
            let mut bytes = Vec::new();
            while let Some(FileData { data }) = stream.message().await.map_err(io_error)? {
                if (bytes.len() + data.len()) as u64 > max {
                    return Err(io::Error::new(
                        io::ErrorKind::FileTooLarge,
                        format!("the file exceeds {max} bytes"),
                    ));
                }
                bytes.extend_from_slice(&data);
            }
            Ok(bytes)
        })
        .await
        .map_err(|_| timed_out())?
    })
}

pub(super) fn write(
    session: &GuestSession,
    workspace: bool,
    path: &str,
    mode: u32,
    data: Vec<u8>,
) -> io::Result<u64> {
    let root = prepare(session, workspace)?;
    let header = WriteFileInput {
        input: Some(Input::Header(WriteFileHeader {
            root,
            path: path.to_owned(),
            mode,
            max_bytes: MAX_FILE,
        })),
    };
    let channel = session.channel.clone();
    session.runtime.block_on(async move {
        tokio::time::timeout(TRANSFER, async move {
            // Each chunk is copied only when it is sent.
            let chunks = data.len().div_ceil(FILE_CHUNK);
            let messages = std::iter::once(header).chain((0..chunks).map(move |index| {
                let start = index * FILE_CHUNK;
                WriteFileInput {
                    input: Some(Input::Data(
                        data[start..(start + FILE_CHUNK).min(data.len())].to_vec(),
                    )),
                }
            }));
            ControlClient::new(channel)
                .write_file(tokio_stream::iter(messages))
                .await
                .map(|response| response.into_inner().size_bytes)
                .map_err(io_error)
        })
        .await
        .map_err(|_| timed_out())?
    })
}

/// What the guest agent said about a file, as the reason of the failure; anything else is the
/// generic failure of its kind.
pub(super) fn file_status(error: io::Error) -> Status {
    let (code, reason, text) = match error.kind() {
        io::ErrorKind::NotFound => (
            Code::NotFound,
            ErrorReason::FileNotFound,
            format!("file not found: {error}"),
        ),
        io::ErrorKind::PermissionDenied => (
            Code::PermissionDenied,
            ErrorReason::PathEscape,
            error.to_string(),
        ),
        io::ErrorKind::FileTooLarge => (
            Code::ResourceExhausted,
            ErrorReason::FileTooLarge,
            error.to_string(),
        ),
        _ => return status_of(error),
    };
    reason::status(code, reason, text, &[])
}

fn checked_path(path: &str) -> Result<(), Status> {
    if !path.starts_with('/') || path.len() > 4096 || path.contains('\0') {
        return Err(reason::invalid_argument(
            "path must be absolute, at most 4096 bytes and free of NUL",
        ));
    }
    Ok(())
}

impl Inner {
    pub(super) fn read_file(
        &self,
        caller: Caller,
        request: wire::DownloadMachineFileRequest,
    ) -> Result<Vec<u8>, Status> {
        checked_path(&request.path)?;
        let max = match request.max_bytes {
            0 => DEFAULT_FILE,
            n if n > MAX_FILE => {
                return Err(reason::invalid_argument(format!(
                    "max_bytes exceeds {MAX_FILE}"
                )));
            }
            n => n,
        };
        let slot = self.slot(&request.machine_id, caller)?;
        let mut owned = slot.resources.lock().unwrap();
        slot.reconcile(&mut owned)?;
        let instance = owned
            .instance
            .as_ref()
            .expect("a running machine has its instance");
        instance.read_file(&request.path, max).map_err(file_status)
    }

    pub(super) fn write_file(
        &self,
        caller: Caller,
        header: wire::WriteFileHeader,
        data: Vec<u8>,
    ) -> Result<wire::UploadMachineFileResponse, Status> {
        checked_path(&header.path)?;
        if header.mode & !0o7777 != 0 {
            return Err(reason::invalid_argument("invalid file mode"));
        }
        let slot = self.slot(&header.machine_id, caller)?;
        let mut owned = slot.resources.lock().unwrap();
        slot.reconcile(&mut owned)?;
        let instance = owned
            .instance
            .as_ref()
            .expect("a running machine has its instance");
        let size_bytes = instance
            .write_file(&header.path, header.mode, data)
            .map_err(file_status)?;
        Ok(wire::UploadMachineFileResponse { size_bytes })
    }
}
