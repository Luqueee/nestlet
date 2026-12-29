"""The hosts a scenario runs on: one fresh host each, gone with everything it wrote afterwards."""

from __future__ import annotations

import asyncio
import contextlib
import json
import os
import shutil
import signal
import socket
import subprocess
import tempfile
from collections.abc import Awaitable, Callable, Mapping
from pathlib import Path
from typing import TYPE_CHECKING, Any

from .values import Failure, describe

if TYPE_CHECKING:
    from nestlet import Client

ROOT = Path(__file__).resolve().parents[3]

_LAB_VARIABLES = (
    "NESTLET_HOST_BIN",
    "XDG_DATA_HOME",
    "NESTLET_CACHE_DIR",
    "NESTLET_SYSTEM_DISK_STORE",
    "NESTLET_SYSTEM_DISK_ID",
    "NESTLET_OVMF_CODE",
    "NESTLET_OVMF_VARS",
)


class Host:
    """`directory` is private to the host and goes with it."""

    client: Client
    socket = ""

    def __init__(self, directory: Path, fixtures: dict[str, str]) -> None:
        self.directory = directory
        self.fixtures = fixtures
        self._restarted = False

    def connect(self) -> Client:
        """Another client of this host."""
        raise NotImplementedError

    async def restart(self) -> Client:
        raise Failure("host.restart needs a real host")

    async def end(self) -> None:
        """Ends what the client does not: the process or the environment of the host."""
        raise NotImplementedError

    async def stop(self) -> list[str]:
        """Ends the client and the host whatever fails on the way, and says what failed."""
        failures = []
        try:
            await self.client.close()
        except Exception as error:
            # It may own machines the earlier host destroyed, and cannot confirm their cleanup.
            if not self._restarted:
                failures.append(f"closing the client: {describe(error)}")
        try:
            await self.end()
        except Exception as error:
            failures.append(describe(error))
        try:
            shutil.rmtree(self.directory)
        except OSError as error:
            failures.append(describe(error))
        return failures


class DaemonHost(Host):
    """A `nestletd` with a configuration of its own, started again on it by `restart`."""

    def __init__(
        self,
        directory: Path,
        fixtures: dict[str, str],
        *,
        executable: str,
        config: Mapping[str, Any],
        data_home: str,
        restartable: bool = False,
    ) -> None:
        super().__init__(directory, fixtures)
        self.socket = str(directory / "host.sock")
        self._config = directory / "host.json"
        self._config.write_text(json.dumps({"socket": self.socket, **config}))
        self._executable = executable
        self._data_home = data_home
        self._restartable = restartable
        self._process: asyncio.subprocess.Process | None = None

    def connect(self) -> Client:
        import nestlet

        return nestlet.connect(socket_path=self.socket)

    async def launch(self) -> None:
        process = self._process = await asyncio.create_subprocess_exec(
            self._executable,
            str(self._config),
            env={**os.environ, "XDG_DATA_HOME": self._data_home},
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            process_group=0,  # a guest runner the host starts goes with it
        )
        try:
            deadline = asyncio.get_running_loop().time() + 20
            while not self._listening():
                if process.returncode is not None:
                    raise Failure("nestletd exited during startup")
                if asyncio.get_running_loop().time() > deadline:
                    raise Failure("nestletd did not create its socket")
                await asyncio.sleep(0.05)
        except BaseException:
            with contextlib.suppress(Failure):
                await self.end()
            raise

    def _listening(self) -> bool:
        with socket.socket(socket.AF_UNIX) as probe:
            return probe.connect_ex(self.socket) == 0

    async def restart(self) -> Client:
        if not self._restartable:
            return await super().restart()
        await self.end()
        self._restarted = True
        with contextlib.suppress(FileNotFoundError):  # a clean exit removes it
            os.unlink(self.socket)
        await self.launch()
        return self.connect()

    async def end(self) -> None:
        """Requires a clean exit on SIGTERM, in which the host stops its machines."""
        process, self._process = self._process, None
        if process is None:
            return
        try:
            if process.returncode is not None:
                raise Failure(f"nestletd had already exited with status {process.returncode}")
            _signal_group(process.pid, signal.SIGTERM)
            try:
                async with asyncio.timeout(10):
                    status = await process.wait()
            except TimeoutError:
                raise Failure("nestletd did not exit within 10 s of SIGTERM") from None
            if status != 0:
                raise Failure(f"nestletd did not exit with status 0 but {status}")
        finally:
            _signal_group(process.pid, signal.SIGKILL)  # whatever the host left running
            await process.wait()


def _signal_group(group: int, number: signal.Signals) -> None:
    with contextlib.suppress(ProcessLookupError):
        os.killpg(group, number)


async def _launched(host: DaemonHost) -> Host:
    try:
        await host.launch()
        host.client = host.connect()
    except BaseException:
        with contextlib.suppress(Failure):
            await host.end()
        shutil.rmtree(host.directory)
        raise
    return host


def host_binary() -> str:
    binary = os.environ.get("NESTLET_HOST_BIN") or str(ROOT / "target/debug/nestletd")
    if not Path(binary).exists():
        raise Failure(
            f"nestletd not found at {binary}: build it (cargo build -p nestlet-runtime"
            " --bin nestletd) or set NESTLET_HOST_BIN"
        )
    return binary


def host_version(binary: str) -> str:
    """The version of a host binary, which names its `guest/<version>` directory."""
    output = subprocess.run([binary, "--version"], check=True, capture_output=True, text=True)
    [_, version] = output.stdout.split()
    return version


def start_fake(binary: str, version: str, system: Mapping[str, Any]) -> Awaitable[Host]:
    """A host over placeholder guest files, with a stand-in for QEMU that exits at once: nothing
    boots, so it serves only what the host decides alone."""
    directory = Path(tempfile.mkdtemp(prefix="nh-"))
    guest = directory / "data/nestlet/guest" / version
    guest.mkdir(parents=True)
    firmware = {"code": directory / "ovmf-code", "vars_template": directory / "ovmf-vars"}
    assets = ("kernel", "initramfs.cpio.gz", "boot.qcow2", "blank.qcow2", "qboot.rom")
    for file in (*(guest / name for name in assets), *firmware.values()):
        file.write_text("x")
    (directory / "cache").mkdir()
    tool = directory / "tool"
    tool.write_text("#!/bin/sh\nexit 1\n")
    tool.chmod(0o755)
    config = {
        "backend": {"kind": "qemu", "qemu": str(tool), "qemu_img": str(tool)},
        "cache_dir": str(directory / "cache"),
        "store": str(directory / "system-disks"),
        "firmware": {name: str(file) for name, file in firmware.items()},
        "bridges": ["br0"],
        "nat": True,
        "lease_ms": 1000,
        **system,
    }
    data_home = str(directory / "data")
    return _launched(
        DaemonHost(directory, {}, executable=binary, config=config, data_home=data_home)
    )


async def start_real(system: Mapping[str, Any]) -> Host:
    """A host of the lab of the real tests. A scenario with `faults` runs the host built with
    fault injection."""
    env = os.environ
    missing = [name for name in _LAB_VARIABLES if not env.get(name)]
    if missing:
        raise Failure(f'the real host needs {", ".join(missing)} (README, "Real-host tests")')
    # The lease and capacity values are left to the host's defaults on purpose: this run is the
    # end-to-end check that a host with none of them starts.
    config: dict[str, Any] = {
        "backend": {"kind": "qemu"},
        "cache_dir": env["NESTLET_CACHE_DIR"],
        "store": env["NESTLET_SYSTEM_DISK_STORE"],
        "firmware": {"code": env["NESTLET_OVMF_CODE"], "vars_template": env["NESTLET_OVMF_VARS"]},
        "max_machines": 4,
        "nat": True,
    }
    if disk := env.get("NESTLET_BUILD_DISK_ID"):
        config["build"] = {"disk_id": disk, "memory_mib": 2048}
    config.update(system)
    fixtures = {
        "system_disk": env["NESTLET_SYSTEM_DISK_ID"],
        "oci_archive": env.get("NESTLET_OCI_ARCHIVE", ""),
        "fault_host": env.get("NESTLET_FAULT_HOST_BIN", ""),
    }
    return await _launched(
        DaemonHost(
            Path(tempfile.mkdtemp(prefix="nestlet-")),
            fixtures,
            executable=fixtures["fault_host"] if "faults" in config else env["NESTLET_HOST_BIN"],
            config=config,
            data_home=env["XDG_DATA_HOME"],
            restartable=True,
        )
    )


class EngineHost(Host):
    """The embedded engine, in an environment with no tools, no installation and nothing kept."""

    def __init__(self, directory: Path, fixtures: dict[str, str]) -> None:
        super().__init__(directory, fixtures)
        self._environment = dict(os.environ)
        for name, private in {
            "PATH": "path",
            "HOME": "home",
            "XDG_RUNTIME_DIR": "run",
            "XDG_DATA_HOME": "data",
            "XDG_STATE_HOME": "state",
            "XDG_CACHE_HOME": "cache",
        }.items():
            (directory / private).mkdir(mode=0o700)
            os.environ[name] = str(directory / private)
        # Either would take `connect()` away from a private engine.
        os.environ.pop("NESTLET_SOCKET", None)
        os.environ.pop("NESTLET_DATA_DIR", None)

    def connect(self) -> Client:
        import nestlet

        return nestlet.connect()

    async def end(self) -> None:
        os.environ.clear()
        os.environ.update(self._environment)


async def start_engine(_system: Mapping[str, Any]) -> Host:
    fixtures = {
        "oci_archive": os.environ.get("NESTLET_OCI_ARCHIVE", ""),
        "system_disk_image": os.environ.get("NESTLET_TEST_SYSTEM_DISK", ""),
    }
    host = EngineHost(Path(tempfile.mkdtemp(prefix="ne-")), fixtures)
    try:
        host.client = host.connect()
    except BaseException:
        await host.end()
        shutil.rmtree(host.directory)
        raise
    return host


Starter = Callable[[Mapping[str, Any]], Awaitable[Host]]
