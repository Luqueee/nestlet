"""Plans of images, networks and mounts: immutable values that do nothing until they are used."""

from __future__ import annotations

from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field, replace
from typing import TYPE_CHECKING, Literal

from ._errors import ConfigError
from .machines.v1.build_pb2 import BuildCopy, BuildExec, BuildRun, BuildStep, BuildVar, BuildVars
from .machines.v1.network_pb2 import BridgeNetwork, DhcpAddressing, NatNetwork, StaticIpv4

if TYPE_CHECKING:
    from ._facade.image import Image
    from ._facade.volume import Volume


def command_parts(field: str, command: str | Sequence[str]) -> tuple[list[str], str]:
    """The literal arguments of a program, or a line for the guest's shell."""
    if isinstance(command, str):
        if command:
            return [], command
    elif isinstance(command, Sequence) and not isinstance(command, bytes):
        argv = list(command)
        if argv and all(isinstance(part, str) for part in argv):
            return argv, ""
    raise ConfigError(field, "must be a non-empty command line or sequence of strings")


class ImageBase:
    """What an `Image` adds to its data."""

    __slots__ = ()

    @staticmethod
    def base(image: Image | str) -> ImagePlan:
        """Starts the plan of a new image on `image`, or on a tag or digest."""
        from ._facade.image import Image

        if isinstance(image, Image):
            return ImagePlan(image.digest, image.host_id)
        if not isinstance(image, str) or not image:
            raise ConfigError("base", "must be an Image or a tag or digest")
        return ImagePlan(image)


@dataclass(frozen=True, slots=True)
class ImagePlan:
    """An image described by a base and the steps on it; make one with `Image.base`.

    Every method returns a new plan. Nothing is read or sent until `client.images.build`.
    """

    _base: str
    _host_id: str | None = None
    _steps: tuple[BuildStep, ...] = field(default=(), repr=False)

    def _add(self, step: BuildStep) -> ImagePlan:
        return replace(self, _steps=(*self._steps, step))

    def run(self, command: str | Sequence[str]) -> ImagePlan:
        """Runs a shell command line, or one program with its literal arguments."""
        argv, shell = command_parts("run", command)
        return self._add(
            BuildStep(run=BuildRun(exec=BuildExec(argv=argv)) if argv else BuildRun(shell=shell))
        )

    def env(self, vars: Mapping[str, str]) -> ImagePlan:
        """Sets environment variables."""
        entries = [BuildVar(name=name, value=vars[name]) for name in sorted(vars)]
        return self._add(BuildStep(env=BuildVars(vars=entries)))

    def workdir(self, path: str) -> ImagePlan:
        """Sets the working directory."""
        return self._add(BuildStep(workdir=path))

    def copy(self, source: str, destination: str) -> ImagePlan:
        """Copies `source`, relative to the build context, to `destination` in the image."""
        return self._add(BuildStep(copy=BuildCopy(source=source, destination=destination)))


@dataclass(frozen=True, slots=True)
class NetworkPlan:
    """How a machine attaches to a network; make one with `Network`.

    The addressing is only requested: `machine.network` reports what the guest confirmed.
    """

    mode: Literal["dhcp", "static", "nat"]
    bridge: str | None = None
    address: str | None = None
    gateway: str | None = None
    dns: tuple[str, ...] = ()


class Network:
    """Makes network plans. The host validates bridges and addresses."""

    @staticmethod
    def dhcp(bridge: str | None = None) -> NetworkPlan:
        """An address from the DHCP service of a host bridge, by default the host's default one."""
        return NetworkPlan("dhcp", bridge)

    @staticmethod
    def static(
        address: str, gateway: str, *, dns: Sequence[str] = (), bridge: str | None = None
    ) -> NetworkPlan:
        """A fixed IPv4 address in CIDR form on a host bridge."""
        return NetworkPlan("static", bridge, address, gateway, tuple(dns))

    @staticmethod
    def nat() -> NetworkPlan:
        """User-mode NAT: the guest reaches the outside, nothing reaches the guest.

        Only offered when the host's capabilities say so; it is never a fallback.
        """
        return NetworkPlan("nat")


def network_parts(
    plan: NetworkPlan | Literal["dhcp"] | None,
) -> tuple[BridgeNetwork | None, NatNetwork | None]:
    """The `network` and `nat` of a request."""
    if plan is None:
        return None, None
    if plan == "dhcp":
        plan = Network.dhcp()
    if not isinstance(plan, NetworkPlan):
        raise ConfigError("network", 'must be a plan from Network or "dhcp"')
    if plan.mode == "nat":
        return None, NatNetwork()
    if plan.mode == "dhcp":
        return BridgeNetwork(bridge=plan.bridge or "", dhcp=DhcpAddressing()), None
    addressing = StaticIpv4(address=plan.address or "", gateway=plan.gateway or "", dns=plan.dns)
    return BridgeNetwork(bridge=plan.bridge or "", static_ipv4=addressing), None


@dataclass(frozen=True, slots=True)
class Mount:
    """A directory volume at a path of the guest. Any number of machines can mount one volume."""

    volume: Volume | str
    path: str
    read_only: bool = False
    guest_uid: int = 0
    guest_gid: int = 0
