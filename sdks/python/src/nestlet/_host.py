"""Which host a client uses. Decided from arguments and variables alone, without touching either."""

from __future__ import annotations

import os
import re
from collections.abc import Sequence

from ._embedded import EmbeddedTransport
from ._errors import ConfigError
from ._files import local_path
from ._session import Session
from ._values import uint32


def select(
    socket_path: str | os.PathLike[str] | None = None,
    data_dir: str | os.PathLike[str] | None = None,
    image_cache_limit_mib: int | None = None,
    bridges: Sequence[str] = (),
) -> Session:
    if isinstance(bridges, (str, bytes)) or not isinstance(bridges, Sequence):
        raise ConfigError("bridges", "must be a sequence of bridge names")
    if any(
        not isinstance(name, str) or not re.fullmatch(r"[A-Za-z0-9_.-]{1,15}", name)
        for name in bridges
    ):
        raise ConfigError(
            "bridges", "names must be 1-15 ASCII letters, digits, underscores, dots or hyphens"
        )
    if len(set(bridges)) != len(bridges):
        raise ConfigError("bridges", "names must not be duplicated")
    if image_cache_limit_mib is not None and not uint32(
        "image_cache_limit_mib", image_cache_limit_mib
    ):
        raise ConfigError("image_cache_limit_mib", "must be positive")
    socket = _location("socket_path", socket_path, "NESTLET_SOCKET")
    if socket is not None and not os.path.isabs(socket):
        raise ConfigError("socket_path", "must be an absolute path")
    if socket is None or data_dir is not None or image_cache_limit_mib is not None or bridges:
        directory = _location("data_dir", data_dir, "NESTLET_DATA_DIR")
        if socket is not None:
            if data_dir is not None:
                field = "data_dir"
            elif image_cache_limit_mib is not None:
                field = "image_cache_limit_mib"
            else:
                field = "bridges"
            raise ConfigError(
                field, "applies to the embedded engine, but a host socket is selected"
            )
        return Session(
            EmbeddedTransport(
                "" if directory is None else os.path.abspath(directory),
                (image_cache_limit_mib or 0) << 20,
                tuple(bridges),
            )
        )
    from ._external import ExternalTransport  # grpc takes a while to import, and only this needs it

    return Session(ExternalTransport(socket))


def _location(field: str, value: str | os.PathLike[str] | None, variable: str) -> str | None:
    if value is not None:
        return local_path(field, value)
    found = os.environ.get(variable)
    if found is not None and not os.path.isabs(found):
        raise ConfigError(variable, "must be an absolute path")
    return found
