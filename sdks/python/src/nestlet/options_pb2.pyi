from google.protobuf import descriptor_pb2 as _descriptor_pb2
from google.protobuf.internal import containers as _containers
from google.protobuf import descriptor as _descriptor
from google.protobuf import message as _message
from collections.abc import Iterable as _Iterable, Mapping as _Mapping
from typing import ClassVar as _ClassVar, Optional as _Optional, Union as _Union

DESCRIPTOR: _descriptor.FileDescriptor
HANDLE_FIELD_NUMBER: _ClassVar[int]
handle: _descriptor.FieldDescriptor
MODEL_FIELD_NUMBER: _ClassVar[int]
model: _descriptor.FieldDescriptor
ENUM_MODEL_FIELD_NUMBER: _ClassVar[int]
enum_model: _descriptor.FieldDescriptor
FIELD_FIELD_NUMBER: _ClassVar[int]
field: _descriptor.FieldDescriptor
ERROR_KIND_FIELD_NUMBER: _ClassVar[int]
error_kind: _descriptor.FieldDescriptor

class HandleOptions(_message.Message):
    __slots__ = ("kind", "id_field", "name_field")
    KIND_FIELD_NUMBER: _ClassVar[int]
    ID_FIELD_FIELD_NUMBER: _ClassVar[int]
    NAME_FIELD_FIELD_NUMBER: _ClassVar[int]
    kind: str
    id_field: str
    name_field: str
    def __init__(self, kind: _Optional[str] = ..., id_field: _Optional[str] = ..., name_field: _Optional[str] = ...) -> None: ...

class ValidateOptions(_message.Message):
    __slots__ = ("required", "pattern", "values")
    REQUIRED_FIELD_NUMBER: _ClassVar[int]
    PATTERN_FIELD_NUMBER: _ClassVar[int]
    VALUES_FIELD_NUMBER: _ClassVar[int]
    required: bool
    pattern: str
    values: _containers.RepeatedScalarFieldContainer[str]
    def __init__(self, required: bool = ..., pattern: _Optional[str] = ..., values: _Optional[_Iterable[str]] = ...) -> None: ...

class FieldOptions(_message.Message):
    __slots__ = ("validate", "internal", "public_name", "repr", "omit_empty")
    VALIDATE_FIELD_NUMBER: _ClassVar[int]
    INTERNAL_FIELD_NUMBER: _ClassVar[int]
    PUBLIC_NAME_FIELD_NUMBER: _ClassVar[int]
    REPR_FIELD_NUMBER: _ClassVar[int]
    OMIT_EMPTY_FIELD_NUMBER: _ClassVar[int]
    validate: ValidateOptions
    internal: str
    public_name: str
    repr: str
    omit_empty: bool
    def __init__(self, validate: _Optional[_Union[ValidateOptions, _Mapping]] = ..., internal: _Optional[str] = ..., public_name: _Optional[str] = ..., repr: _Optional[str] = ..., omit_empty: bool = ...) -> None: ...

class ModelOptions(_message.Message):
    __slots__ = ("name", "invalid", "kind", "expect", "gate", "flatten")
    NAME_FIELD_NUMBER: _ClassVar[int]
    INVALID_FIELD_NUMBER: _ClassVar[int]
    KIND_FIELD_NUMBER: _ClassVar[int]
    EXPECT_FIELD_NUMBER: _ClassVar[int]
    GATE_FIELD_NUMBER: _ClassVar[int]
    FLATTEN_FIELD_NUMBER: _ClassVar[int]
    name: str
    invalid: str
    kind: str
    expect: str
    gate: StateGate
    flatten: str
    def __init__(self, name: _Optional[str] = ..., invalid: _Optional[str] = ..., kind: _Optional[str] = ..., expect: _Optional[str] = ..., gate: _Optional[_Union[StateGate, _Mapping]] = ..., flatten: _Optional[str] = ...) -> None: ...

class StateGate(_message.Message):
    __slots__ = ("state_field", "state", "requires", "otherwise", "fields")
    STATE_FIELD_FIELD_NUMBER: _ClassVar[int]
    STATE_FIELD_NUMBER: _ClassVar[int]
    REQUIRES_FIELD_NUMBER: _ClassVar[int]
    OTHERWISE_FIELD_NUMBER: _ClassVar[int]
    FIELDS_FIELD_NUMBER: _ClassVar[int]
    state_field: str
    state: str
    requires: str
    otherwise: str
    fields: _containers.RepeatedScalarFieldContainer[str]
    def __init__(self, state_field: _Optional[str] = ..., state: _Optional[str] = ..., requires: _Optional[str] = ..., otherwise: _Optional[str] = ..., fields: _Optional[_Iterable[str]] = ...) -> None: ...
