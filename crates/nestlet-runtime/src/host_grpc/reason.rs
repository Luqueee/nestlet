//! The one place where a failure of the machines service gets its gRPC status, its stable
//! reason and its structured details: a `google.rpc.ErrorInfo` in `grpc-status-details-bin`.
//!
//! Details name the operation's own things (a volume, a bridge, a registry) and nothing else:
//! never guest output, credentials or host paths. Messages are for people.

use std::{error::Error, fmt, io};

use prost::Message;
use tonic::{Code, Status};

pub(crate) use super::machines::wire::ErrorReason;

mod rpc {
    tonic::include_proto!("google.rpc");
}

const DOMAIN: &str = "nestlet.dev";
const ERROR_INFO: &str = "type.googleapis.com/google.rpc.ErrorInfo";

/// The wire form of a reason: the lowercase value name without its prefix, `volume_in_use`.
pub(crate) fn name(reason: ErrorReason) -> String {
    let full = reason.as_str_name();
    full.strip_prefix("ERROR_REASON_")
        .unwrap_or(full)
        .to_ascii_lowercase()
}

/// A failure with `code`, `reason` and `metadata`. Every status of the machines service is
/// built here.
pub(crate) fn status(
    code: Code,
    reason: ErrorReason,
    message: impl Into<String>,
    metadata: &[(&str, &str)],
) -> Status {
    let metadata = metadata
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect();
    encode(code, name(reason), message.into(), metadata)
}

fn encode(
    code: Code,
    reason: String,
    message: String,
    metadata: std::collections::HashMap<String, String>,
) -> Status {
    // SDKs hide the text of an internal failure, so the host's stderr is the only place it is kept.
    if code == Code::Internal {
        eprintln!("nestlet-host: internal: {message}");
    }
    let info = rpc::ErrorInfo {
        reason,
        domain: DOMAIN.to_owned(),
        metadata,
    };
    // The details carry the message too: a gRPC client that decodes `grpc-status-details-bin`
    // (grpc-go) takes its status from it and would otherwise lose the `grpc-message` text.
    let details = rpc::Status {
        code: code as i32,
        message: message.clone(),
        details: vec![prost_types::Any {
            type_url: ERROR_INFO.to_owned(),
            value: info.encode_to_vec(),
        }],
    };
    Status::with_details(code, message, details.encode_to_vec().into())
}

/// The `ErrorInfo` a status carries, if any.
fn info_of(status: &Status) -> Option<rpc::ErrorInfo> {
    let outer = rpc::Status::decode(status.details()).ok()?;
    rpc::ErrorInfo::decode(outer.details.first()?.value.as_slice()).ok()
}

/// `status` as it is, or with the generic reason of its code when it has none: the failures
/// that come from the transport (a broken or malformed request stream), not from a handler.
pub(crate) fn ensure(status: Status) -> Status {
    if info_of(&status).is_some() {
        return status;
    }
    let (code, message) = (status.code(), status.message().to_owned());
    self::status(code, generic(code), message, &[])
}

/// `status` with `note` added to its message and `key=value` to its metadata; its code and
/// reason stay. For a failure that happened while cleaning up after another.
pub(crate) fn amend(status: &Status, note: &str, key: &str, value: &str) -> Status {
    let info = info_of(status).unwrap_or_else(|| rpc::ErrorInfo {
        reason: name(generic(status.code())),
        ..Default::default()
    });
    let mut metadata = info.metadata;
    metadata.insert(key.to_owned(), value.to_owned());
    encode(
        status.code(),
        info.reason,
        format!("{}; {note}", status.message()),
        metadata,
    )
}

/// The reason of a failure that has none of its own: named after its gRPC status.
pub(crate) fn generic(code: Code) -> ErrorReason {
    match code {
        Code::InvalidArgument => ErrorReason::InvalidArgument,
        Code::NotFound => ErrorReason::NotFound,
        Code::AlreadyExists => ErrorReason::AlreadyExists,
        Code::FailedPrecondition => ErrorReason::FailedPrecondition,
        Code::ResourceExhausted => ErrorReason::ResourceExhausted,
        Code::DeadlineExceeded => ErrorReason::DeadlineExceeded,
        Code::Unavailable => ErrorReason::Unavailable,
        Code::Aborted => ErrorReason::Aborted,
        Code::Cancelled => ErrorReason::Cancelled,
        Code::PermissionDenied => ErrorReason::PermissionDenied,
        Code::Unimplemented => ErrorReason::Unimplemented,
        _ => ErrorReason::Internal,
    }
}

macro_rules! classes {
    ($($name:ident => $code:ident),* $(,)?) => {$(
        pub(crate) fn $name(message: impl Into<String>) -> Status {
            status(Code::$code, generic(Code::$code), message, &[])
        }
    )*};
}

classes! {
    invalid_argument => InvalidArgument,
    not_found => NotFound,
    already_exists => AlreadyExists,
    failed_precondition => FailedPrecondition,
    resource_exhausted => ResourceExhausted,
    unavailable => Unavailable,
    internal => Internal,
    aborted => Aborted,
    unimplemented => Unimplemented,
    cancelled => Cancelled,
}

/// A reason that travels inside an `io::Error` until a handler turns it into a status.
#[derive(Debug)]
struct Reasoned {
    reason: ErrorReason,
    message: String,
    metadata: Vec<(&'static str, String)>,
}

impl fmt::Display for Reasoned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for Reasoned {}

/// An `io::Error` of `kind` that becomes a failure with `reason` and `metadata`.
pub(crate) fn io_error(
    kind: io::ErrorKind,
    reason: ErrorReason,
    message: impl Into<String>,
    metadata: &[(&'static str, &str)],
) -> io::Error {
    io::Error::new(
        kind,
        Reasoned {
            reason,
            message: message.into(),
            metadata: metadata
                .iter()
                .map(|(key, value)| (*key, (*value).to_owned()))
                .collect(),
        },
    )
}

/// The reason an `io::Error` carries, if it was made by [`io_error`].
fn carried(error: &io::Error) -> Option<&Reasoned> {
    error.get_ref()?.downcast_ref::<Reasoned>()
}

/// The status of `error` with `code`: its own reason, or the generic one of the code.
pub(crate) fn from_io(code: Code, error: &io::Error) -> Status {
    match carried(error) {
        Some(carried) => {
            let metadata: Vec<(&str, &str)> = carried
                .metadata
                .iter()
                .map(|(key, value)| (*key, value.as_str()))
                .collect();
            status(code, carried.reason, carried.message.clone(), &metadata)
        }
        None => status(code, generic(code), error.to_string(), &[]),
    }
}

/// Like [`from_io`], but an error that carries no reason gets `reason` and `metadata`.
pub(crate) fn from_io_or(
    code: Code,
    reason: ErrorReason,
    metadata: &[(&str, &str)],
    error: &io::Error,
) -> Status {
    match carried(error) {
        Some(_) => from_io(code, error),
        None => status(code, reason, error.to_string(), metadata),
    }
}

/// What a test reads back: the status code, the reason and the metadata of a failure.
#[cfg(test)]
pub(crate) fn details(
    status: &Status,
) -> Option<(String, std::collections::BTreeMap<String, String>)> {
    let outer = rpc::Status::decode(status.details()).ok()?;
    let any = outer.details.first()?;
    let info = rpc::ErrorInfo::decode(any.value.as_slice()).ok()?;
    assert_eq!(any.type_url, ERROR_INFO);
    assert_eq!(info.domain, DOMAIN);
    assert_eq!(outer.code, status.code() as i32);
    Some((info.reason, info.metadata.into_iter().collect()))
}
