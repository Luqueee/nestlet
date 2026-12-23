from google.api import field_info_pb2 as _field_info_pb2
from nestlet import options_pb2 as _options_pb2
from google.protobuf import descriptor as _descriptor
from google.protobuf import message as _message
from typing import ClassVar as _ClassVar, Optional as _Optional

DESCRIPTOR: _descriptor.FileDescriptor

class GetDiskRequest(_message.Message):
    __slots__ = ("disk_id",)
    DISK_ID_FIELD_NUMBER: _ClassVar[int]
    disk_id: str
    def __init__(self, disk_id: _Optional[str] = ...) -> None: ...

class Disk(_message.Message):
    __slots__ = ("disk_id", "parent_id", "digest")
    DISK_ID_FIELD_NUMBER: _ClassVar[int]
    PARENT_ID_FIELD_NUMBER: _ClassVar[int]
    DIGEST_FIELD_NUMBER: _ClassVar[int]
    disk_id: str
    parent_id: str
    digest: str
    def __init__(self, disk_id: _Optional[str] = ..., parent_id: _Optional[str] = ..., digest: _Optional[str] = ...) -> None: ...

class SealMachineRequest(_message.Message):
    __slots__ = ("machine_id", "disk_id", "timeout_ms", "request_id")
    MACHINE_ID_FIELD_NUMBER: _ClassVar[int]
    DISK_ID_FIELD_NUMBER: _ClassVar[int]
    TIMEOUT_MS_FIELD_NUMBER: _ClassVar[int]
    REQUEST_ID_FIELD_NUMBER: _ClassVar[int]
    machine_id: str
    disk_id: str
    timeout_ms: int
    request_id: str
    def __init__(self, machine_id: _Optional[str] = ..., disk_id: _Optional[str] = ..., timeout_ms: _Optional[int] = ..., request_id: _Optional[str] = ...) -> None: ...
