from nestlet.machines.v1 import image_pb2 as _image_pb2
from nestlet import options_pb2 as _options_pb2
from google.protobuf.internal import containers as _containers
from google.protobuf.internal import enum_type_wrapper as _enum_type_wrapper
from google.protobuf import descriptor as _descriptor
from google.protobuf import message as _message
from collections.abc import Iterable as _Iterable, Mapping as _Mapping
from typing import ClassVar as _ClassVar, Optional as _Optional, Union as _Union

DESCRIPTOR: _descriptor.FileDescriptor

class BuildEntryKind(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    BUILD_ENTRY_KIND_UNSPECIFIED: _ClassVar[BuildEntryKind]
    BUILD_ENTRY_KIND_FILE: _ClassVar[BuildEntryKind]
    BUILD_ENTRY_KIND_DIRECTORY: _ClassVar[BuildEntryKind]
    BUILD_ENTRY_KIND_SYMLINK: _ClassVar[BuildEntryKind]
BUILD_ENTRY_KIND_UNSPECIFIED: BuildEntryKind
BUILD_ENTRY_KIND_FILE: BuildEntryKind
BUILD_ENTRY_KIND_DIRECTORY: BuildEntryKind
BUILD_ENTRY_KIND_SYMLINK: BuildEntryKind

class BuildImageRequest(_message.Message):
    __slots__ = ("header", "entry", "data")
    HEADER_FIELD_NUMBER: _ClassVar[int]
    ENTRY_FIELD_NUMBER: _ClassVar[int]
    DATA_FIELD_NUMBER: _ClassVar[int]
    header: BuildHeader
    entry: BuildEntry
    data: bytes
    def __init__(self, header: _Optional[_Union[BuildHeader, _Mapping]] = ..., entry: _Optional[_Union[BuildEntry, _Mapping]] = ..., data: _Optional[bytes] = ...) -> None: ...

class BuildHeader(_message.Message):
    __slots__ = ("tag", "dockerfile", "plan", "network", "no_cache", "timeout_ms", "ignore")
    TAG_FIELD_NUMBER: _ClassVar[int]
    DOCKERFILE_FIELD_NUMBER: _ClassVar[int]
    PLAN_FIELD_NUMBER: _ClassVar[int]
    NETWORK_FIELD_NUMBER: _ClassVar[int]
    NO_CACHE_FIELD_NUMBER: _ClassVar[int]
    TIMEOUT_MS_FIELD_NUMBER: _ClassVar[int]
    IGNORE_FIELD_NUMBER: _ClassVar[int]
    tag: str
    dockerfile: str
    plan: BuildPlan
    network: str
    no_cache: bool
    timeout_ms: int
    ignore: _containers.RepeatedScalarFieldContainer[str]
    def __init__(self, tag: _Optional[str] = ..., dockerfile: _Optional[str] = ..., plan: _Optional[_Union[BuildPlan, _Mapping]] = ..., network: _Optional[str] = ..., no_cache: bool = ..., timeout_ms: _Optional[int] = ..., ignore: _Optional[_Iterable[str]] = ...) -> None: ...

class BuildPlan(_message.Message):
    __slots__ = ("base", "steps", "args")
    BASE_FIELD_NUMBER: _ClassVar[int]
    STEPS_FIELD_NUMBER: _ClassVar[int]
    ARGS_FIELD_NUMBER: _ClassVar[int]
    base: str
    steps: _containers.RepeatedCompositeFieldContainer[BuildStep]
    args: _containers.RepeatedCompositeFieldContainer[BuildVar]
    def __init__(self, base: _Optional[str] = ..., steps: _Optional[_Iterable[_Union[BuildStep, _Mapping]]] = ..., args: _Optional[_Iterable[_Union[BuildVar, _Mapping]]] = ...) -> None: ...

class BuildStep(_message.Message):
    __slots__ = ("run", "copy", "env", "workdir", "user", "entrypoint", "command", "labels")
    RUN_FIELD_NUMBER: _ClassVar[int]
    COPY_FIELD_NUMBER: _ClassVar[int]
    ENV_FIELD_NUMBER: _ClassVar[int]
    WORKDIR_FIELD_NUMBER: _ClassVar[int]
    USER_FIELD_NUMBER: _ClassVar[int]
    ENTRYPOINT_FIELD_NUMBER: _ClassVar[int]
    COMMAND_FIELD_NUMBER: _ClassVar[int]
    LABELS_FIELD_NUMBER: _ClassVar[int]
    run: BuildRun
    copy: BuildCopy
    env: BuildVars
    workdir: str
    user: str
    entrypoint: BuildExec
    command: BuildExec
    labels: BuildVars
    def __init__(self, run: _Optional[_Union[BuildRun, _Mapping]] = ..., copy: _Optional[_Union[BuildCopy, _Mapping]] = ..., env: _Optional[_Union[BuildVars, _Mapping]] = ..., workdir: _Optional[str] = ..., user: _Optional[str] = ..., entrypoint: _Optional[_Union[BuildExec, _Mapping]] = ..., command: _Optional[_Union[BuildExec, _Mapping]] = ..., labels: _Optional[_Union[BuildVars, _Mapping]] = ...) -> None: ...

class BuildRun(_message.Message):
    __slots__ = ("shell", "exec")
    SHELL_FIELD_NUMBER: _ClassVar[int]
    EXEC_FIELD_NUMBER: _ClassVar[int]
    shell: str
    exec: BuildExec
    def __init__(self, shell: _Optional[str] = ..., exec: _Optional[_Union[BuildExec, _Mapping]] = ...) -> None: ...

class BuildExec(_message.Message):
    __slots__ = ("argv",)
    ARGV_FIELD_NUMBER: _ClassVar[int]
    argv: _containers.RepeatedScalarFieldContainer[str]
    def __init__(self, argv: _Optional[_Iterable[str]] = ...) -> None: ...

class BuildCopy(_message.Message):
    __slots__ = ("source", "destination")
    SOURCE_FIELD_NUMBER: _ClassVar[int]
    DESTINATION_FIELD_NUMBER: _ClassVar[int]
    source: str
    destination: str
    def __init__(self, source: _Optional[str] = ..., destination: _Optional[str] = ...) -> None: ...

class BuildVars(_message.Message):
    __slots__ = ("vars",)
    VARS_FIELD_NUMBER: _ClassVar[int]
    vars: _containers.RepeatedCompositeFieldContainer[BuildVar]
    def __init__(self, vars: _Optional[_Iterable[_Union[BuildVar, _Mapping]]] = ...) -> None: ...

class BuildVar(_message.Message):
    __slots__ = ("name", "value")
    NAME_FIELD_NUMBER: _ClassVar[int]
    VALUE_FIELD_NUMBER: _ClassVar[int]
    name: str
    value: str
    def __init__(self, name: _Optional[str] = ..., value: _Optional[str] = ...) -> None: ...

class BuildEntry(_message.Message):
    __slots__ = ("path", "kind", "mode", "size", "link_target")
    PATH_FIELD_NUMBER: _ClassVar[int]
    KIND_FIELD_NUMBER: _ClassVar[int]
    MODE_FIELD_NUMBER: _ClassVar[int]
    SIZE_FIELD_NUMBER: _ClassVar[int]
    LINK_TARGET_FIELD_NUMBER: _ClassVar[int]
    path: str
    kind: BuildEntryKind
    mode: int
    size: int
    link_target: str
    def __init__(self, path: _Optional[str] = ..., kind: _Optional[_Union[BuildEntryKind, str]] = ..., mode: _Optional[int] = ..., size: _Optional[int] = ..., link_target: _Optional[str] = ...) -> None: ...

class BuildImageResponse(_message.Message):
    __slots__ = ("image", "network", "cached_steps", "total_steps")
    IMAGE_FIELD_NUMBER: _ClassVar[int]
    NETWORK_FIELD_NUMBER: _ClassVar[int]
    CACHED_STEPS_FIELD_NUMBER: _ClassVar[int]
    TOTAL_STEPS_FIELD_NUMBER: _ClassVar[int]
    image: _image_pb2.Image
    network: str
    cached_steps: int
    total_steps: int
    def __init__(self, image: _Optional[_Union[_image_pb2.Image, _Mapping]] = ..., network: _Optional[str] = ..., cached_steps: _Optional[int] = ..., total_steps: _Optional[int] = ...) -> None: ...
