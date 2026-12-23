import datetime

from google.api import field_info_pb2 as _field_info_pb2
from google.protobuf import timestamp_pb2 as _timestamp_pb2
from nestlet.machines.v1 import machine_pb2 as _machine_pb2
from nestlet.machines.v1 import volume_pb2 as _volume_pb2
from nestlet import options_pb2 as _options_pb2
from google.protobuf.internal import containers as _containers
from google.protobuf.internal import enum_type_wrapper as _enum_type_wrapper
from google.protobuf import descriptor as _descriptor
from google.protobuf import message as _message
from collections.abc import Iterable as _Iterable, Mapping as _Mapping
from typing import ClassVar as _ClassVar, Optional as _Optional, Union as _Union

DESCRIPTOR: _descriptor.FileDescriptor

class SnapshotKind(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    SNAPSHOT_KIND_UNSPECIFIED: _ClassVar[SnapshotKind]
    SNAPSHOT_KIND_DISK: _ClassVar[SnapshotKind]
    SNAPSHOT_KIND_MEMORY: _ClassVar[SnapshotKind]
SNAPSHOT_KIND_UNSPECIFIED: SnapshotKind
SNAPSHOT_KIND_DISK: SnapshotKind
SNAPSHOT_KIND_MEMORY: SnapshotKind

class CreateSnapshotRequest(_message.Message):
    __slots__ = ("request_id", "source", "name", "timeout_ms", "volume_mode", "kind")
    REQUEST_ID_FIELD_NUMBER: _ClassVar[int]
    SOURCE_FIELD_NUMBER: _ClassVar[int]
    NAME_FIELD_NUMBER: _ClassVar[int]
    TIMEOUT_MS_FIELD_NUMBER: _ClassVar[int]
    VOLUME_MODE_FIELD_NUMBER: _ClassVar[int]
    KIND_FIELD_NUMBER: _ClassVar[int]
    request_id: str
    source: str
    name: str
    timeout_ms: int
    volume_mode: _volume_pb2.VolumeCheckpointMode
    kind: SnapshotKind
    def __init__(self, request_id: _Optional[str] = ..., source: _Optional[str] = ..., name: _Optional[str] = ..., timeout_ms: _Optional[int] = ..., volume_mode: _Optional[_Union[_volume_pb2.VolumeCheckpointMode, str]] = ..., kind: _Optional[_Union[SnapshotKind, str]] = ...) -> None: ...

class GetSnapshotRequest(_message.Message):
    __slots__ = ("name", "id")
    NAME_FIELD_NUMBER: _ClassVar[int]
    ID_FIELD_NUMBER: _ClassVar[int]
    name: str
    id: str
    def __init__(self, name: _Optional[str] = ..., id: _Optional[str] = ...) -> None: ...

class ListSnapshotsRequest(_message.Message):
    __slots__ = ("page_size", "page_token")
    PAGE_SIZE_FIELD_NUMBER: _ClassVar[int]
    PAGE_TOKEN_FIELD_NUMBER: _ClassVar[int]
    page_size: int
    page_token: str
    def __init__(self, page_size: _Optional[int] = ..., page_token: _Optional[str] = ...) -> None: ...

class ListSnapshotsResponse(_message.Message):
    __slots__ = ("snapshots", "next_page_token")
    SNAPSHOTS_FIELD_NUMBER: _ClassVar[int]
    NEXT_PAGE_TOKEN_FIELD_NUMBER: _ClassVar[int]
    snapshots: _containers.RepeatedCompositeFieldContainer[Snapshot]
    next_page_token: str
    def __init__(self, snapshots: _Optional[_Iterable[_Union[Snapshot, _Mapping]]] = ..., next_page_token: _Optional[str] = ...) -> None: ...

class DeleteSnapshotRequest(_message.Message):
    __slots__ = ("name", "id")
    NAME_FIELD_NUMBER: _ClassVar[int]
    ID_FIELD_NUMBER: _ClassVar[int]
    name: str
    id: str
    def __init__(self, name: _Optional[str] = ..., id: _Optional[str] = ...) -> None: ...

class Fact(_message.Message):
    __slots__ = ("property", "value")
    PROPERTY_FIELD_NUMBER: _ClassVar[int]
    VALUE_FIELD_NUMBER: _ClassVar[int]
    property: str
    value: str
    def __init__(self, property: _Optional[str] = ..., value: _Optional[str] = ...) -> None: ...

class Snapshot(_message.Message):
    __slots__ = ("name", "source_machine_id", "disk_id", "create_time", "cpus", "memory_mib", "compatibility", "contains_memory", "id", "size_bytes", "image_digest", "image_reference")
    NAME_FIELD_NUMBER: _ClassVar[int]
    SOURCE_MACHINE_ID_FIELD_NUMBER: _ClassVar[int]
    DISK_ID_FIELD_NUMBER: _ClassVar[int]
    CREATE_TIME_FIELD_NUMBER: _ClassVar[int]
    CPUS_FIELD_NUMBER: _ClassVar[int]
    MEMORY_MIB_FIELD_NUMBER: _ClassVar[int]
    COMPATIBILITY_FIELD_NUMBER: _ClassVar[int]
    CONTAINS_MEMORY_FIELD_NUMBER: _ClassVar[int]
    ID_FIELD_NUMBER: _ClassVar[int]
    SIZE_BYTES_FIELD_NUMBER: _ClassVar[int]
    IMAGE_DIGEST_FIELD_NUMBER: _ClassVar[int]
    IMAGE_REFERENCE_FIELD_NUMBER: _ClassVar[int]
    name: str
    source_machine_id: str
    disk_id: str
    create_time: _timestamp_pb2.Timestamp
    cpus: int
    memory_mib: int
    compatibility: _containers.RepeatedCompositeFieldContainer[Fact]
    contains_memory: bool
    id: str
    size_bytes: int
    image_digest: str
    image_reference: str
    def __init__(self, name: _Optional[str] = ..., source_machine_id: _Optional[str] = ..., disk_id: _Optional[str] = ..., create_time: _Optional[_Union[datetime.datetime, _timestamp_pb2.Timestamp, _Mapping]] = ..., cpus: _Optional[int] = ..., memory_mib: _Optional[int] = ..., compatibility: _Optional[_Iterable[_Union[Fact, _Mapping]]] = ..., contains_memory: bool = ..., id: _Optional[str] = ..., size_bytes: _Optional[int] = ..., image_digest: _Optional[str] = ..., image_reference: _Optional[str] = ...) -> None: ...

class RestoreSnapshotRequest(_message.Message):
    __slots__ = ("request_id", "snapshot", "name", "start_timeout_ms", "snapshot_id")
    REQUEST_ID_FIELD_NUMBER: _ClassVar[int]
    SNAPSHOT_FIELD_NUMBER: _ClassVar[int]
    NAME_FIELD_NUMBER: _ClassVar[int]
    START_TIMEOUT_MS_FIELD_NUMBER: _ClassVar[int]
    SNAPSHOT_ID_FIELD_NUMBER: _ClassVar[int]
    request_id: str
    snapshot: str
    name: str
    start_timeout_ms: int
    snapshot_id: str
    def __init__(self, request_id: _Optional[str] = ..., snapshot: _Optional[str] = ..., name: _Optional[str] = ..., start_timeout_ms: _Optional[int] = ..., snapshot_id: _Optional[str] = ...) -> None: ...

class RestoreSnapshotResponse(_message.Message):
    __slots__ = ("machine", "clock_refreshed", "shared_identity")
    MACHINE_FIELD_NUMBER: _ClassVar[int]
    CLOCK_REFRESHED_FIELD_NUMBER: _ClassVar[int]
    SHARED_IDENTITY_FIELD_NUMBER: _ClassVar[int]
    machine: _machine_pb2.Machine
    clock_refreshed: bool
    shared_identity: _containers.RepeatedScalarFieldContainer[str]
    def __init__(self, machine: _Optional[_Union[_machine_pb2.Machine, _Mapping]] = ..., clock_refreshed: bool = ..., shared_identity: _Optional[_Iterable[str]] = ...) -> None: ...
