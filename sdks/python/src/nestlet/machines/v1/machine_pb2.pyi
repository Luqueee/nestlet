from google.api import field_info_pb2 as _field_info_pb2
from nestlet.machines.v1 import image_pb2 as _image_pb2
from nestlet.machines.v1 import network_pb2 as _network_pb2
from nestlet.machines.v1 import volume_pb2 as _volume_pb2
from nestlet.machines.v1 import workload_pb2 as _workload_pb2
from nestlet import options_pb2 as _options_pb2
from google.protobuf.internal import containers as _containers
from google.protobuf.internal import enum_type_wrapper as _enum_type_wrapper
from google.protobuf import descriptor as _descriptor
from google.protobuf import message as _message
from collections.abc import Iterable as _Iterable, Mapping as _Mapping
from typing import ClassVar as _ClassVar, Optional as _Optional, Union as _Union

DESCRIPTOR: _descriptor.FileDescriptor

class MachineState(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    MACHINE_STATE_UNSPECIFIED: _ClassVar[MachineState]
    MACHINE_STATE_RUNNING: _ClassVar[MachineState]
    MACHINE_STATE_STOPPED: _ClassVar[MachineState]
    MACHINE_STATE_DESTROYED: _ClassVar[MachineState]
    MACHINE_STATE_CLEANUP_FAILED: _ClassVar[MachineState]
MACHINE_STATE_UNSPECIFIED: MachineState
MACHINE_STATE_RUNNING: MachineState
MACHINE_STATE_STOPPED: MachineState
MACHINE_STATE_DESTROYED: MachineState
MACHINE_STATE_CLEANUP_FAILED: MachineState

class CreateMachineRequest(_message.Message):
    __slots__ = ("request_id", "name", "disk_id", "cpus", "memory_mib", "network", "nat", "start_timeout_ms", "mounts", "image", "network_timeout_ms", "guest_tcp_port", "ownership_mode", "snapshot", "snapshot_id")
    REQUEST_ID_FIELD_NUMBER: _ClassVar[int]
    NAME_FIELD_NUMBER: _ClassVar[int]
    DISK_ID_FIELD_NUMBER: _ClassVar[int]
    CPUS_FIELD_NUMBER: _ClassVar[int]
    MEMORY_MIB_FIELD_NUMBER: _ClassVar[int]
    NETWORK_FIELD_NUMBER: _ClassVar[int]
    NAT_FIELD_NUMBER: _ClassVar[int]
    START_TIMEOUT_MS_FIELD_NUMBER: _ClassVar[int]
    MOUNTS_FIELD_NUMBER: _ClassVar[int]
    IMAGE_FIELD_NUMBER: _ClassVar[int]
    NETWORK_TIMEOUT_MS_FIELD_NUMBER: _ClassVar[int]
    GUEST_TCP_PORT_FIELD_NUMBER: _ClassVar[int]
    OWNERSHIP_MODE_FIELD_NUMBER: _ClassVar[int]
    SNAPSHOT_FIELD_NUMBER: _ClassVar[int]
    SNAPSHOT_ID_FIELD_NUMBER: _ClassVar[int]
    request_id: str
    name: str
    disk_id: str
    cpus: int
    memory_mib: int
    network: _network_pb2.BridgeNetwork
    nat: _network_pb2.NatNetwork
    start_timeout_ms: int
    mounts: _containers.RepeatedCompositeFieldContainer[_volume_pb2.Mount]
    image: _image_pb2.ImageRef
    network_timeout_ms: int
    guest_tcp_port: int
    ownership_mode: _workload_pb2.OwnershipMode
    snapshot: str
    snapshot_id: str
    def __init__(self, request_id: _Optional[str] = ..., name: _Optional[str] = ..., disk_id: _Optional[str] = ..., cpus: _Optional[int] = ..., memory_mib: _Optional[int] = ..., network: _Optional[_Union[_network_pb2.BridgeNetwork, _Mapping]] = ..., nat: _Optional[_Union[_network_pb2.NatNetwork, _Mapping]] = ..., start_timeout_ms: _Optional[int] = ..., mounts: _Optional[_Iterable[_Union[_volume_pb2.Mount, _Mapping]]] = ..., image: _Optional[_Union[_image_pb2.ImageRef, _Mapping]] = ..., network_timeout_ms: _Optional[int] = ..., guest_tcp_port: _Optional[int] = ..., ownership_mode: _Optional[_Union[_workload_pb2.OwnershipMode, str]] = ..., snapshot: _Optional[str] = ..., snapshot_id: _Optional[str] = ...) -> None: ...

class GetMachineMetricsRequest(_message.Message):
    __slots__ = ("name",)
    NAME_FIELD_NUMBER: _ClassVar[int]
    name: str
    def __init__(self, name: _Optional[str] = ...) -> None: ...

class GetMachineMetricsResponse(_message.Message):
    __slots__ = ("cpu_percent", "memory_used_bytes", "memory_total_bytes", "uptime_ms")
    CPU_PERCENT_FIELD_NUMBER: _ClassVar[int]
    MEMORY_USED_BYTES_FIELD_NUMBER: _ClassVar[int]
    MEMORY_TOTAL_BYTES_FIELD_NUMBER: _ClassVar[int]
    UPTIME_MS_FIELD_NUMBER: _ClassVar[int]
    cpu_percent: float
    memory_used_bytes: int
    memory_total_bytes: int
    uptime_ms: int
    def __init__(self, cpu_percent: _Optional[float] = ..., memory_used_bytes: _Optional[int] = ..., memory_total_bytes: _Optional[int] = ..., uptime_ms: _Optional[int] = ...) -> None: ...

class GetMachineRequest(_message.Message):
    __slots__ = ("machine_id",)
    MACHINE_ID_FIELD_NUMBER: _ClassVar[int]
    machine_id: str
    def __init__(self, machine_id: _Optional[str] = ...) -> None: ...

class StopMachineRequest(_message.Message):
    __slots__ = ("machine_id",)
    MACHINE_ID_FIELD_NUMBER: _ClassVar[int]
    machine_id: str
    def __init__(self, machine_id: _Optional[str] = ...) -> None: ...

class OwnMachineRequest(_message.Message):
    __slots__ = ("machine_id",)
    MACHINE_ID_FIELD_NUMBER: _ClassVar[int]
    machine_id: str
    def __init__(self, machine_id: _Optional[str] = ...) -> None: ...

class DeleteMachineRequest(_message.Message):
    __slots__ = ("machine_id",)
    MACHINE_ID_FIELD_NUMBER: _ClassVar[int]
    machine_id: str
    def __init__(self, machine_id: _Optional[str] = ...) -> None: ...

class Machine(_message.Message):
    __slots__ = ("machine_id", "name", "disk_id", "state", "mac", "cleanup_failure", "mounts", "image_digest", "network", "forward", "workload", "ownership_mode", "lease_remaining_ms", "image_reference")
    MACHINE_ID_FIELD_NUMBER: _ClassVar[int]
    NAME_FIELD_NUMBER: _ClassVar[int]
    DISK_ID_FIELD_NUMBER: _ClassVar[int]
    STATE_FIELD_NUMBER: _ClassVar[int]
    MAC_FIELD_NUMBER: _ClassVar[int]
    CLEANUP_FAILURE_FIELD_NUMBER: _ClassVar[int]
    MOUNTS_FIELD_NUMBER: _ClassVar[int]
    IMAGE_DIGEST_FIELD_NUMBER: _ClassVar[int]
    NETWORK_FIELD_NUMBER: _ClassVar[int]
    FORWARD_FIELD_NUMBER: _ClassVar[int]
    WORKLOAD_FIELD_NUMBER: _ClassVar[int]
    OWNERSHIP_MODE_FIELD_NUMBER: _ClassVar[int]
    LEASE_REMAINING_MS_FIELD_NUMBER: _ClassVar[int]
    IMAGE_REFERENCE_FIELD_NUMBER: _ClassVar[int]
    machine_id: str
    name: str
    disk_id: str
    state: MachineState
    mac: str
    cleanup_failure: str
    mounts: _containers.RepeatedCompositeFieldContainer[_volume_pb2.Mount]
    image_digest: str
    network: _network_pb2.NetworkStatus
    forward: _network_pb2.TcpEndpoint
    workload: _workload_pb2.WorkloadStatus
    ownership_mode: _workload_pb2.OwnershipMode
    lease_remaining_ms: int
    image_reference: str
    def __init__(self, machine_id: _Optional[str] = ..., name: _Optional[str] = ..., disk_id: _Optional[str] = ..., state: _Optional[_Union[MachineState, str]] = ..., mac: _Optional[str] = ..., cleanup_failure: _Optional[str] = ..., mounts: _Optional[_Iterable[_Union[_volume_pb2.Mount, _Mapping]]] = ..., image_digest: _Optional[str] = ..., network: _Optional[_Union[_network_pb2.NetworkStatus, _Mapping]] = ..., forward: _Optional[_Union[_network_pb2.TcpEndpoint, _Mapping]] = ..., workload: _Optional[_Union[_workload_pb2.WorkloadStatus, _Mapping]] = ..., ownership_mode: _Optional[_Union[_workload_pb2.OwnershipMode, str]] = ..., lease_remaining_ms: _Optional[int] = ..., image_reference: _Optional[str] = ...) -> None: ...

class RestartMachineRequest(_message.Message):
    __slots__ = ("machine_id", "start_timeout_ms", "request_id")
    MACHINE_ID_FIELD_NUMBER: _ClassVar[int]
    START_TIMEOUT_MS_FIELD_NUMBER: _ClassVar[int]
    REQUEST_ID_FIELD_NUMBER: _ClassVar[int]
    machine_id: str
    start_timeout_ms: int
    request_id: str
    def __init__(self, machine_id: _Optional[str] = ..., start_timeout_ms: _Optional[int] = ..., request_id: _Optional[str] = ...) -> None: ...

class ForkMachineRequest(_message.Message):
    __slots__ = ("request_id", "source", "name", "cpus", "memory_mib", "network", "nat", "start_timeout_ms", "volume_mode", "ownership_mode")
    REQUEST_ID_FIELD_NUMBER: _ClassVar[int]
    SOURCE_FIELD_NUMBER: _ClassVar[int]
    NAME_FIELD_NUMBER: _ClassVar[int]
    CPUS_FIELD_NUMBER: _ClassVar[int]
    MEMORY_MIB_FIELD_NUMBER: _ClassVar[int]
    NETWORK_FIELD_NUMBER: _ClassVar[int]
    NAT_FIELD_NUMBER: _ClassVar[int]
    START_TIMEOUT_MS_FIELD_NUMBER: _ClassVar[int]
    VOLUME_MODE_FIELD_NUMBER: _ClassVar[int]
    OWNERSHIP_MODE_FIELD_NUMBER: _ClassVar[int]
    request_id: str
    source: str
    name: str
    cpus: int
    memory_mib: int
    network: _network_pb2.BridgeNetwork
    nat: _network_pb2.NatNetwork
    start_timeout_ms: int
    volume_mode: _volume_pb2.VolumeCheckpointMode
    ownership_mode: _workload_pb2.OwnershipMode
    def __init__(self, request_id: _Optional[str] = ..., source: _Optional[str] = ..., name: _Optional[str] = ..., cpus: _Optional[int] = ..., memory_mib: _Optional[int] = ..., network: _Optional[_Union[_network_pb2.BridgeNetwork, _Mapping]] = ..., nat: _Optional[_Union[_network_pb2.NatNetwork, _Mapping]] = ..., start_timeout_ms: _Optional[int] = ..., volume_mode: _Optional[_Union[_volume_pb2.VolumeCheckpointMode, str]] = ..., ownership_mode: _Optional[_Union[_workload_pb2.OwnershipMode, str]] = ...) -> None: ...
