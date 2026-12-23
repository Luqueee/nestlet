from nestlet import options_pb2 as _options_pb2
from google.protobuf.internal import containers as _containers
from google.protobuf import descriptor as _descriptor
from google.protobuf import message as _message
from collections.abc import Iterable as _Iterable
from typing import ClassVar as _ClassVar, Optional as _Optional

DESCRIPTOR: _descriptor.FileDescriptor

class NegotiateCapabilitiesRequest(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class NegotiateCapabilitiesResponse(_message.Message):
    __slots__ = ("system_disks", "bridge_network", "bridges", "default_bridge", "nat_network", "tcp_forward", "machine_process", "live_disk_capture", "memory_checkpoint", "volumes", "images", "host_id", "max_archive_bytes", "machine_lease_ms", "image_pull", "registries", "commit", "build", "build_networks", "max_context_bytes", "files", "max_file_bytes", "disk_snapshots")
    SYSTEM_DISKS_FIELD_NUMBER: _ClassVar[int]
    BRIDGE_NETWORK_FIELD_NUMBER: _ClassVar[int]
    BRIDGES_FIELD_NUMBER: _ClassVar[int]
    DEFAULT_BRIDGE_FIELD_NUMBER: _ClassVar[int]
    NAT_NETWORK_FIELD_NUMBER: _ClassVar[int]
    TCP_FORWARD_FIELD_NUMBER: _ClassVar[int]
    MACHINE_PROCESS_FIELD_NUMBER: _ClassVar[int]
    LIVE_DISK_CAPTURE_FIELD_NUMBER: _ClassVar[int]
    MEMORY_CHECKPOINT_FIELD_NUMBER: _ClassVar[int]
    VOLUMES_FIELD_NUMBER: _ClassVar[int]
    IMAGES_FIELD_NUMBER: _ClassVar[int]
    HOST_ID_FIELD_NUMBER: _ClassVar[int]
    MAX_ARCHIVE_BYTES_FIELD_NUMBER: _ClassVar[int]
    MACHINE_LEASE_MS_FIELD_NUMBER: _ClassVar[int]
    IMAGE_PULL_FIELD_NUMBER: _ClassVar[int]
    REGISTRIES_FIELD_NUMBER: _ClassVar[int]
    COMMIT_FIELD_NUMBER: _ClassVar[int]
    BUILD_FIELD_NUMBER: _ClassVar[int]
    BUILD_NETWORKS_FIELD_NUMBER: _ClassVar[int]
    MAX_CONTEXT_BYTES_FIELD_NUMBER: _ClassVar[int]
    FILES_FIELD_NUMBER: _ClassVar[int]
    MAX_FILE_BYTES_FIELD_NUMBER: _ClassVar[int]
    DISK_SNAPSHOTS_FIELD_NUMBER: _ClassVar[int]
    system_disks: bool
    bridge_network: bool
    bridges: _containers.RepeatedScalarFieldContainer[str]
    default_bridge: str
    nat_network: bool
    tcp_forward: bool
    machine_process: bool
    live_disk_capture: bool
    memory_checkpoint: bool
    volumes: bool
    images: bool
    host_id: str
    max_archive_bytes: int
    machine_lease_ms: int
    image_pull: bool
    registries: _containers.RepeatedScalarFieldContainer[str]
    commit: bool
    build: bool
    build_networks: _containers.RepeatedScalarFieldContainer[str]
    max_context_bytes: int
    files: bool
    max_file_bytes: int
    disk_snapshots: bool
    def __init__(self, system_disks: bool = ..., bridge_network: bool = ..., bridges: _Optional[_Iterable[str]] = ..., default_bridge: _Optional[str] = ..., nat_network: bool = ..., tcp_forward: bool = ..., machine_process: bool = ..., live_disk_capture: bool = ..., memory_checkpoint: bool = ..., volumes: bool = ..., images: bool = ..., host_id: _Optional[str] = ..., max_archive_bytes: _Optional[int] = ..., machine_lease_ms: _Optional[int] = ..., image_pull: bool = ..., registries: _Optional[_Iterable[str]] = ..., commit: bool = ..., build: bool = ..., build_networks: _Optional[_Iterable[str]] = ..., max_context_bytes: _Optional[int] = ..., files: bool = ..., max_file_bytes: _Optional[int] = ..., disk_snapshots: bool = ...) -> None: ...
