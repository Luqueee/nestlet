"""The exceptions of the SDK, and how a failed call becomes one of them."""

from __future__ import annotations

import re
from collections.abc import Mapping

from google.protobuf.message import DecodeError
from google.rpc import error_details_pb2, status_pb2

from ._facade.errors_reasons import ERROR_REASON_KINDS, ErrorKind

UNIMPLEMENTED = 12
FAILED_PRECONDITION = 9
DEADLINE_EXCEEDED = 4
RESOURCE_EXHAUSTED = 8
INTERNAL = 13
UNAVAILABLE = 14

_CODE_KINDS = {
    3: ErrorKind.INVALID_ARGUMENT,
    4: ErrorKind.DEADLINE_EXCEEDED,
    5: ErrorKind.NOT_FOUND,
    6: ErrorKind.ALREADY_EXISTS,
    8: ErrorKind.RESOURCE_EXHAUSTED,
    9: ErrorKind.FAILED_PRECONDITION,
    14: ErrorKind.UNAVAILABLE,
}
_PROPERTY = re.compile(r"[a-z0-9-]+")
_MAX_DETAIL = 64 * 1024
_CONTROL = re.compile(r"[\x00-\x08\x0b-\x1f\x7f-\x9f]")
EXPOSED = frozenset({"images.build", "images.commit"})
"""Operations whose failures carry the host's own diagnostics."""


class NestletError(Exception):
    """The base of every exception this package raises on purpose."""


class ConfigError(NestletError, ValueError):
    """An argument or environment variable is wrong. Raised before anything is sent."""

    kind = ErrorKind.INVALID_ARGUMENT
    reason = "invalid_argument"

    def __init__(self, field: str, problem: str) -> None:
        super().__init__(field, problem)
        self.field = field
        self.problem = problem

    def __str__(self) -> str:
        return f"invalid {self.field}: {self.problem}"


class EngineError(NestletError):
    """The embedded engine is missing, was modified, or cannot start on this machine."""


class UnsupportedHostError(NestletError):
    """The host does not serve machines, or is too old for the operation."""


class ProtocolError(NestletError):
    """The host sent a reply this package cannot read."""


class OperationError(NestletError):
    """The engine or host refused or failed an operation.

    The host's own text is only in `detail`, and only for image builds and commits, where it is the
    unsanitized output of the failing step and can contain secrets, and for a network timeout.
    """

    operation: str
    """The method that failed, such as `start` or `images.pull`."""
    code: int
    """The gRPC status code."""
    kind: ErrorKind
    """What happened; what a program should branch on."""
    reason: str | None
    """The host's stable reason, such as `volume_in_use`; None when it gave none."""
    metadata: Mapping[str, str]
    """The host's structured details, such as the name of the volume. Can include caller input."""
    property: str | None
    """The host property that changed, when `kind` is `incompatible-snapshot`."""
    detail: str | None

    def __init__(
        self,
        operation: str,
        code: int,
        *,
        kind: ErrorKind | None = None,
        reason: str | None = None,
        metadata: Mapping[str, str] | None = None,
        detail: str | None = None,
    ) -> None:
        self.operation = operation
        self.code = code
        self.kind = kind or _CODE_KINDS.get(code, ErrorKind.INTERNAL)
        self.reason = reason
        self.metadata = dict(metadata or {})
        self.detail = detail
        changed = self.metadata.get("property", "")
        self.property = (
            changed
            if self.kind is ErrorKind.INCOMPATIBLE_SNAPSHOT and _PROPERTY.fullmatch(changed)
            else None
        )
        super().__init__(operation, code)

    def __str__(self) -> str:
        text = f"{self.operation} failed: {self.kind} (gRPC {self.code})"
        image = self.metadata.get("image")  # an old host does not name it
        if image and self.kind is ErrorKind.REGISTRY_DENIED:
            return f"{text}: {image} does not exist or the host has no access to it"
        if image and self.kind is ErrorKind.IMAGE_NOT_FOUND_IN_REGISTRY:
            return f"{text}: {image} does not exist"
        return text


class RpcError(Exception):
    """A call ended with a gRPC status. Internal: `failure` gives it its public form."""

    def __init__(self, code: int, message: str = "", details: bytes = b"") -> None:
        super().__init__(f"gRPC {code}")
        self.code = code
        self.message = message
        self.details = details


def invalid_reply(what: str) -> ProtocolError:
    return ProtocolError(f"the host sent an invalid {what} reply")


def closed() -> NestletError:
    return NestletError("the client is closed")


def refused(operation: str, kind: ErrorKind, code: int = FAILED_PRECONDITION) -> OperationError:
    """A refusal this package makes with what the host said it can do."""
    return OperationError(operation, code, kind=kind, reason=kind.replace("-", "_"))


def failure(operation: str, error: RpcError) -> NestletError:
    if error.code == UNIMPLEMENTED:
        return UnsupportedHostError(f"the host does not support {operation}")
    reason, metadata = _error_info(error)
    kind = ERROR_REASON_KINDS.get(reason) if reason else None
    exposed = operation in EXPOSED or kind is ErrorKind.NETWORK_TIMEOUT
    return OperationError(
        operation,
        error.code,
        kind=kind,
        reason=reason,
        metadata=metadata,
        detail=_CONTROL.sub("\ufffd", error.message[:_MAX_DETAIL]) if exposed else None,
    )


def _error_info(error: RpcError) -> tuple[str | None, Mapping[str, str]]:
    """The `google.rpc.ErrorInfo` of a failure; an old host sends none."""
    status = status_pb2.Status()
    info = error_details_pb2.ErrorInfo()
    try:
        status.ParseFromString(error.details)
        for detail in status.details:
            if detail.Unpack(info):
                break
    except DecodeError:
        return None, {}
    return info.reason or None, dict(info.metadata)
