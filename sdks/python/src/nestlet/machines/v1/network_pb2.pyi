import datetime

from google.protobuf import timestamp_pb2 as _timestamp_pb2
from nestlet import options_pb2 as _options_pb2
from google.protobuf.internal import containers as _containers
from google.protobuf.internal import enum_type_wrapper as _enum_type_wrapper
from google.protobuf import descriptor as _descriptor
from google.protobuf import message as _message
from collections.abc import Iterable as _Iterable, Mapping as _Mapping
from typing import ClassVar as _ClassVar, Optional as _Optional, Union as _Union

DESCRIPTOR: _descriptor.FileDescriptor

class NetworkStatus(_message.Message):
    __slots__ = ("state", "mode", "address", "prefix", "gateway", "dns", "mac", "detail", "observe_time")
    class State(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
        __slots__ = ()
        STATE_UNSPECIFIED: _ClassVar[NetworkStatus.State]
        STATE_CONFIGURING: _ClassVar[NetworkStatus.State]
        STATE_CONFIGURED: _ClassVar[NetworkStatus.State]
        STATE_LOST: _ClassVar[NetworkStatus.State]
        STATE_UNKNOWN: _ClassVar[NetworkStatus.State]
    STATE_UNSPECIFIED: NetworkStatus.State
    STATE_CONFIGURING: NetworkStatus.State
    STATE_CONFIGURED: NetworkStatus.State
    STATE_LOST: NetworkStatus.State
    STATE_UNKNOWN: NetworkStatus.State
    STATE_FIELD_NUMBER: _ClassVar[int]
    MODE_FIELD_NUMBER: _ClassVar[int]
    ADDRESS_FIELD_NUMBER: _ClassVar[int]
    PREFIX_FIELD_NUMBER: _ClassVar[int]
    GATEWAY_FIELD_NUMBER: _ClassVar[int]
    DNS_FIELD_NUMBER: _ClassVar[int]
    MAC_FIELD_NUMBER: _ClassVar[int]
    DETAIL_FIELD_NUMBER: _ClassVar[int]
    OBSERVE_TIME_FIELD_NUMBER: _ClassVar[int]
    state: NetworkStatus.State
    mode: str
    address: str
    prefix: int
    gateway: str
    dns: _containers.RepeatedScalarFieldContainer[str]
    mac: str
    detail: str
    observe_time: _timestamp_pb2.Timestamp
    def __init__(self, state: _Optional[_Union[NetworkStatus.State, str]] = ..., mode: _Optional[str] = ..., address: _Optional[str] = ..., prefix: _Optional[int] = ..., gateway: _Optional[str] = ..., dns: _Optional[_Iterable[str]] = ..., mac: _Optional[str] = ..., detail: _Optional[str] = ..., observe_time: _Optional[_Union[datetime.datetime, _timestamp_pb2.Timestamp, _Mapping]] = ...) -> None: ...

class BridgeNetwork(_message.Message):
    __slots__ = ("bridge", "dhcp", "static_ipv4")
    BRIDGE_FIELD_NUMBER: _ClassVar[int]
    DHCP_FIELD_NUMBER: _ClassVar[int]
    STATIC_IPV4_FIELD_NUMBER: _ClassVar[int]
    bridge: str
    dhcp: DhcpAddressing
    static_ipv4: StaticIpv4
    def __init__(self, bridge: _Optional[str] = ..., dhcp: _Optional[_Union[DhcpAddressing, _Mapping]] = ..., static_ipv4: _Optional[_Union[StaticIpv4, _Mapping]] = ...) -> None: ...

class DhcpAddressing(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class StaticIpv4(_message.Message):
    __slots__ = ("address", "gateway", "dns")
    ADDRESS_FIELD_NUMBER: _ClassVar[int]
    GATEWAY_FIELD_NUMBER: _ClassVar[int]
    DNS_FIELD_NUMBER: _ClassVar[int]
    address: str
    gateway: str
    dns: _containers.RepeatedScalarFieldContainer[str]
    def __init__(self, address: _Optional[str] = ..., gateway: _Optional[str] = ..., dns: _Optional[_Iterable[str]] = ...) -> None: ...

class TcpEndpoint(_message.Message):
    __slots__ = ("address", "port", "guest_tcp_port")
    ADDRESS_FIELD_NUMBER: _ClassVar[int]
    PORT_FIELD_NUMBER: _ClassVar[int]
    GUEST_TCP_PORT_FIELD_NUMBER: _ClassVar[int]
    address: str
    port: int
    guest_tcp_port: int
    def __init__(self, address: _Optional[str] = ..., port: _Optional[int] = ..., guest_tcp_port: _Optional[int] = ...) -> None: ...

class NatNetwork(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...
