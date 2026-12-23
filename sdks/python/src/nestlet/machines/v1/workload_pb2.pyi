from google.api import field_info_pb2 as _field_info_pb2
from nestlet.machines.v1 import process_pb2 as _process_pb2
from nestlet import options_pb2 as _options_pb2
from google.protobuf.internal import containers as _containers
from google.protobuf.internal import enum_type_wrapper as _enum_type_wrapper
from google.protobuf import descriptor as _descriptor
from google.protobuf import message as _message
from collections.abc import Iterable as _Iterable, Mapping as _Mapping
from typing import ClassVar as _ClassVar, Optional as _Optional, Union as _Union

DESCRIPTOR: _descriptor.FileDescriptor

class OwnershipMode(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    OWNERSHIP_MODE_UNSPECIFIED: _ClassVar[OwnershipMode]
    OWNERSHIP_MODE_STREAM: _ClassVar[OwnershipMode]
    OWNERSHIP_MODE_LEASE: _ClassVar[OwnershipMode]
    OWNERSHIP_MODE_DETACHED: _ClassVar[OwnershipMode]

class WorkloadState(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    WORKLOAD_STATE_UNSPECIFIED: _ClassVar[WorkloadState]
    WORKLOAD_STATE_STARTING: _ClassVar[WorkloadState]
    WORKLOAD_STATE_RUNNING: _ClassVar[WorkloadState]
    WORKLOAD_STATE_EXITED: _ClassVar[WorkloadState]
    WORKLOAD_STATE_FAILED: _ClassVar[WorkloadState]
OWNERSHIP_MODE_UNSPECIFIED: OwnershipMode
OWNERSHIP_MODE_STREAM: OwnershipMode
OWNERSHIP_MODE_LEASE: OwnershipMode
OWNERSHIP_MODE_DETACHED: OwnershipMode
WORKLOAD_STATE_UNSPECIFIED: WorkloadState
WORKLOAD_STATE_STARTING: WorkloadState
WORKLOAD_STATE_RUNNING: WorkloadState
WORKLOAD_STATE_EXITED: WorkloadState
WORKLOAD_STATE_FAILED: WorkloadState

class WorkloadStatus(_message.Message):
    __slots__ = ("state", "exit", "failure", "cleanup_failure", "release_on_exit")
    STATE_FIELD_NUMBER: _ClassVar[int]
    EXIT_FIELD_NUMBER: _ClassVar[int]
    FAILURE_FIELD_NUMBER: _ClassVar[int]
    CLEANUP_FAILURE_FIELD_NUMBER: _ClassVar[int]
    RELEASE_ON_EXIT_FIELD_NUMBER: _ClassVar[int]
    state: WorkloadState
    exit: _process_pb2.ProcessExit
    failure: str
    cleanup_failure: str
    release_on_exit: bool
    def __init__(self, state: _Optional[_Union[WorkloadState, str]] = ..., exit: _Optional[_Union[_process_pb2.ProcessExit, _Mapping]] = ..., failure: _Optional[str] = ..., cleanup_failure: _Optional[str] = ..., release_on_exit: bool = ...) -> None: ...

class StartMachineWorkloadRequest(_message.Message):
    __slots__ = ("request_id", "machine_id", "image_default", "argv", "env", "cwd", "user", "release_on_exit")
    REQUEST_ID_FIELD_NUMBER: _ClassVar[int]
    MACHINE_ID_FIELD_NUMBER: _ClassVar[int]
    IMAGE_DEFAULT_FIELD_NUMBER: _ClassVar[int]
    ARGV_FIELD_NUMBER: _ClassVar[int]
    ENV_FIELD_NUMBER: _ClassVar[int]
    CWD_FIELD_NUMBER: _ClassVar[int]
    USER_FIELD_NUMBER: _ClassVar[int]
    RELEASE_ON_EXIT_FIELD_NUMBER: _ClassVar[int]
    request_id: str
    machine_id: str
    image_default: bool
    argv: _containers.RepeatedScalarFieldContainer[str]
    env: _containers.RepeatedCompositeFieldContainer[_process_pb2.ProcessEnv]
    cwd: str
    user: str
    release_on_exit: bool
    def __init__(self, request_id: _Optional[str] = ..., machine_id: _Optional[str] = ..., image_default: bool = ..., argv: _Optional[_Iterable[str]] = ..., env: _Optional[_Iterable[_Union[_process_pb2.ProcessEnv, _Mapping]]] = ..., cwd: _Optional[str] = ..., user: _Optional[str] = ..., release_on_exit: bool = ...) -> None: ...

class RenewMachineLeaseRequest(_message.Message):
    __slots__ = ("machine_id",)
    MACHINE_ID_FIELD_NUMBER: _ClassVar[int]
    machine_id: str
    def __init__(self, machine_id: _Optional[str] = ...) -> None: ...
