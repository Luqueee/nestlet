from nestlet import options_pb2 as _options_pb2
from google.protobuf.internal import enum_type_wrapper as _enum_type_wrapper
from google.protobuf import descriptor as _descriptor
from google.protobuf import message as _message
from typing import ClassVar as _ClassVar, Optional as _Optional

DESCRIPTOR: _descriptor.FileDescriptor

class VolumeCheckpointMode(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    VOLUME_CHECKPOINT_MODE_UNSPECIFIED: _ClassVar[VolumeCheckpointMode]
    VOLUME_CHECKPOINT_MODE_SHARED: _ClassVar[VolumeCheckpointMode]
    VOLUME_CHECKPOINT_MODE_COPY: _ClassVar[VolumeCheckpointMode]
VOLUME_CHECKPOINT_MODE_UNSPECIFIED: VolumeCheckpointMode
VOLUME_CHECKPOINT_MODE_SHARED: VolumeCheckpointMode
VOLUME_CHECKPOINT_MODE_COPY: VolumeCheckpointMode

class CreateVolumeRequest(_message.Message):
    __slots__ = ("name", "path")
    NAME_FIELD_NUMBER: _ClassVar[int]
    PATH_FIELD_NUMBER: _ClassVar[int]
    name: str
    path: str
    def __init__(self, name: _Optional[str] = ..., path: _Optional[str] = ...) -> None: ...

class GetVolumeRequest(_message.Message):
    __slots__ = ("name", "id")
    NAME_FIELD_NUMBER: _ClassVar[int]
    ID_FIELD_NUMBER: _ClassVar[int]
    name: str
    id: str
    def __init__(self, name: _Optional[str] = ..., id: _Optional[str] = ...) -> None: ...

class DeleteVolumeRequest(_message.Message):
    __slots__ = ("name", "id")
    NAME_FIELD_NUMBER: _ClassVar[int]
    ID_FIELD_NUMBER: _ClassVar[int]
    name: str
    id: str
    def __init__(self, name: _Optional[str] = ..., id: _Optional[str] = ...) -> None: ...

class Volume(_message.Message):
    __slots__ = ("name", "mounted", "id", "path")
    NAME_FIELD_NUMBER: _ClassVar[int]
    MOUNTED_FIELD_NUMBER: _ClassVar[int]
    ID_FIELD_NUMBER: _ClassVar[int]
    PATH_FIELD_NUMBER: _ClassVar[int]
    name: str
    mounted: bool
    id: str
    path: str
    def __init__(self, name: _Optional[str] = ..., mounted: bool = ..., id: _Optional[str] = ..., path: _Optional[str] = ...) -> None: ...

class Mount(_message.Message):
    __slots__ = ("volume", "volume_id", "path", "read_only", "guest_uid", "guest_gid")
    VOLUME_FIELD_NUMBER: _ClassVar[int]
    VOLUME_ID_FIELD_NUMBER: _ClassVar[int]
    PATH_FIELD_NUMBER: _ClassVar[int]
    READ_ONLY_FIELD_NUMBER: _ClassVar[int]
    GUEST_UID_FIELD_NUMBER: _ClassVar[int]
    GUEST_GID_FIELD_NUMBER: _ClassVar[int]
    volume: str
    volume_id: str
    path: str
    read_only: bool
    guest_uid: int
    guest_gid: int
    def __init__(self, volume: _Optional[str] = ..., volume_id: _Optional[str] = ..., path: _Optional[str] = ..., read_only: bool = ..., guest_uid: _Optional[int] = ..., guest_gid: _Optional[int] = ...) -> None: ...
