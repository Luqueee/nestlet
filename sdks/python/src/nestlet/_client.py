"""The client of a host."""

from __future__ import annotations

import os
from collections.abc import Sequence

from ._aio import Resource
from ._facade.capabilities import HostCapabilities
from ._host import select
from ._images import Images
from ._machines import Machines
from ._resources import Disks, Snapshots, Volumes
from ._session import Session


class Client(Resource):
    """One host, made by `connect`. Closing it destroys the machines it still owns.

    It belongs to the event loop and the process that first used it.
    """

    def __init__(self, session: Session) -> None:
        self._session = session
        self.machines = Machines(session)
        self.images = Images(session)
        self.volumes = Volumes(session)
        self.snapshots = Snapshots(session)
        self.disks = Disks(session)

    async def capabilities(self) -> HostCapabilities:
        """What the host offers."""
        return await self._session.capabilities()

    async def close(self) -> None:
        """Ends every operation, destroys the machines and closes the host. Safe to repeat."""
        await self._session.close()

    async def _end(self) -> None:
        await self.close()


def connect(
    *,
    socket_path: str | os.PathLike[str] | None = None,
    data_dir: str | os.PathLike[str] | None = None,
    image_cache_limit_mib: int | None = None,
    bridges: Sequence[str] = (),
) -> Client:
    """Makes a client. Nothing is opened until its first operation.

    By default machines run in the engine inside this process. `socket_path`, or `NESTLET_SOCKET`,
    selects a host that is already running instead. `data_dir`, or `NESTLET_DATA_DIR`, and
    `image_cache_limit_mib` and the bridge allowlist are for the embedded engine only.
    """
    return Client(select(socket_path, data_dir, image_cache_limit_mib, bridges))
