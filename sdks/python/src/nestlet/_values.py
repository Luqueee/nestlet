"""Checks of what callers pass in, made before anything is sent."""

from __future__ import annotations

import math
import re
from collections.abc import Mapping
from typing import Literal

from ._errors import ConfigError
from ._facade.image import Image
from ._facade.snapshot import Snapshot
from ._facade.system_disk import SystemDisk
from ._facade.volume import Volume, VolumeCheckpointMode
from .machines.v1 import volume_pb2
from .machines.v1.image_pb2 import ImageRef
from .machines.v1.process_pb2 import ProcessEnv

_UINT32 = (1 << 32) - 1
_UINT64 = (1 << 64) - 1
_UNITS = {
    "B": 1,
    "KB": 1000,
    "MB": 1000**2,
    "GB": 1000**3,
    "TB": 1000**4,
    "KiB": 1 << 10,
    "MiB": 1 << 20,
    "GiB": 1 << 30,
    "TiB": 1 << 40,
}
_SIZE = re.compile(r"([0-9]+)(?:\.([0-9]+))?(B|[KMGT]i?B)?")


class MachineRef:
    """A machine that can be named by its handle."""

    __slots__ = ()

    @property
    def id(self) -> str:
        raise NotImplementedError


def text(field: str, value: str) -> str:
    if not isinstance(value, str) or not value:
        raise ConfigError(field, "must be a non-empty string")
    return value


def _unsigned(field: str, value: int, maximum: int) -> int:
    if not isinstance(value, int) or isinstance(value, bool) or not 0 <= value <= maximum:
        raise ConfigError(field, f"must be an integer from 0 to {maximum}")
    return value


def uint32(field: str, value: int | None) -> int | None:
    return None if value is None else _unsigned(field, value, _UINT32)


def uint64(field: str, value: int | None) -> int | None:
    return None if value is None else _unsigned(field, value, _UINT64)


def milliseconds(field: str, seconds: float | None) -> int:
    """A duration for the wire, where 0 selects the default."""
    if seconds is None:
        return 0
    if isinstance(seconds, bool) or not isinstance(seconds, (int, float)):
        raise ConfigError(field, "must be a number of seconds")
    if not 0 < seconds * 1000 <= _UINT32:
        raise ConfigError(field, "must be a positive number of seconds, up to 49 days")
    return math.ceil(seconds * 1000)


def mebibytes(memory: str | None, memory_mib: int | None) -> int | None:
    """The memory of a machine, rounded up to whole MiB."""
    if memory is None:
        return uint32("memory_mib", memory_mib)
    if memory_mib is not None:
        raise ConfigError("memory", "cannot be combined with memory_mib")
    match = _SIZE.fullmatch(memory) if isinstance(memory, str) else None
    if match is None:
        raise ConfigError("memory", 'must be a size like "512MiB" or "2GB"')
    whole, fraction, unit = match[1], match[2] or "", match[3] or "B"
    size, rest = divmod(int(whole + fraction) * _UNITS[unit], 10 ** len(fraction))
    if rest:
        raise ConfigError("memory", "must be a whole number of bytes")
    if not size:
        raise ConfigError("memory", "must be positive")
    mib: int = -(-size // (1 << 20))
    if mib > _UINT32:
        raise ConfigError("memory", "is too large")
    return mib


def image_ref(field: str, image: Image | str) -> ImageRef:
    """A handle is pinned to its host and digest."""
    if isinstance(image, Image):
        return ImageRef(host_id=image.host_id, reference=image.digest)
    if isinstance(image, str) and image:
        return ImageRef(reference=image)
    raise ConfigError(field, "must be an Image or a tag or digest")


def volume_ref(field: str, volume: Volume | str) -> tuple[str, str]:
    """The name and id; a handle is pinned to the id it was issued for."""
    if isinstance(volume, Volume):
        return volume.name, volume.id
    if isinstance(volume, str) and volume:
        return volume, ""
    raise ConfigError(field, "must be a Volume or its name")


def snapshot_ref(field: str, snapshot: Snapshot | str) -> tuple[str, str]:
    """The name and id; a handle is pinned to the id it was issued for."""
    if isinstance(snapshot, Snapshot):
        return snapshot.name, snapshot.id
    if isinstance(snapshot, str) and snapshot:
        return snapshot, ""
    raise ConfigError(field, "must be a Snapshot or its name")


def disk_ref(field: str, disk: SystemDisk | str) -> str:
    if isinstance(disk, SystemDisk):
        return disk.id
    if isinstance(disk, str) and disk:
        return disk
    raise ConfigError(field, "must be a SystemDisk or its id")


def machine_ref(field: str, machine: MachineRef | str) -> str:
    if isinstance(machine, MachineRef):
        return machine.id
    if isinstance(machine, str) and machine:
        return machine
    raise ConfigError(field, "must be a machine, its id or its name")


def checkpoint_mode(
    mode: VolumeCheckpointMode | Literal["shared", "copy"] | None,
) -> volume_pb2.VolumeCheckpointMode:
    if mode is None:
        return volume_pb2.VOLUME_CHECKPOINT_MODE_UNSPECIFIED
    if mode == "shared":
        return volume_pb2.VOLUME_CHECKPOINT_MODE_SHARED
    if mode == "copy":
        return volume_pb2.VOLUME_CHECKPOINT_MODE_COPY
    raise ConfigError("volume_mode", 'must be "shared" or "copy"')


def environment(env: Mapping[str, str] | None) -> list[ProcessEnv]:
    return [ProcessEnv(key=key, value=value) for key, value in (env or {}).items()]
