"""The image catalog of a host, and building images."""

from __future__ import annotations

import asyncio
import os
import re
import stat
from builtins import list as List  # `Images.list` hides the name in its class
from collections.abc import AsyncIterator, Generator, Sequence

from ._aio import finish
from ._errors import RESOURCE_EXHAUSTED, ConfigError, invalid_reply, refused
from ._facade.build import BuiltImage, to_built_image
from ._facade.errors_reasons import ErrorKind
from ._facade.image import (
    Image,
    ImageDetail,
    PruneReport,
    RemoveReport,
    to_image,
    to_image_detail,
    to_prune_report,
    to_remove_report,
)
from ._files import chunks, exact_chunks, local_path, open_regular, size_of, write_new
from ._plans import ImagePlan
from ._session import Session, collected, operation
from ._values import MachineRef, image_ref, machine_ref, milliseconds, text
from .machines.v1 import build_pb2, image_pb2

_PULL_REFERENCE = re.compile(r"[^\x00-\x1f\x7f]{1,255}")
_MAX_DOCKERFILE = 1 << 20


class Images:
    """The images of a host."""

    def __init__(self, session: Session) -> None:
        self._session = session

    async def pull(self, reference: str, *, platform: str | None = None) -> Image:
        """Downloads an image from a registry and tags it with its reference."""
        if not isinstance(reference, str) or not _PULL_REFERENCE.fullmatch(reference):
            raise ConfigError("reference", "must be 1-255 characters without control characters")
        with operation("images.pull"):
            await self._session.require("images.pull", "image_pull")
            reply = await self._session.unary(
                "PullImage",
                image_pb2.PullImageRequest(reference=reference, platform=platform or ""),
                image_pb2.Image,
                2100,
            )
        return to_image(reply)

    async def load(self, path: str | os.PathLike[str], *, tag: str | None = None) -> Image:
        """Adds the image of an OCI layout tar, which the host verifies."""
        source = local_path("path", path)
        with await finish(asyncio.to_thread(open_regular, "path", source, links=True)) as file:
            capabilities = await self._session.require("images.load", "images")
            if size_of(file) > capabilities.max_archive_bytes:
                raise refused("images.load", ErrorKind.RESOURCE_EXHAUSTED, RESOURCE_EXHAUSTED)

            def parts() -> Generator[image_pb2.LoadImageRequest, None, None]:
                yield image_pb2.LoadImageRequest(header=image_pb2.LoadHeader(tag=tag or ""))
                for data in chunks(file):
                    yield image_pb2.LoadImageRequest(data=data)

            with operation("images.load"):
                reply = await self._session.upload("LoadImage", parts(), image_pb2.Image, 1800)
        return to_image(reply)

    async def save(self, image: Image | str, path: str | os.PathLike[str]) -> None:
        """Writes an image as an OCI layout tar to a new file, which appears once it is complete."""
        reference = image_ref("image", image)
        target = local_path("path", path)
        if await asyncio.to_thread(os.path.lexists, target):
            raise ConfigError("path", "already exists")
        request = image_pb2.SaveImageRequest(
            host_id=reference.host_id, reference=reference.reference
        )
        with operation("images.save"):
            await self._session.require("images.save", "images")
            async with self._session.download(
                "SaveImage", request, image_pb2.SaveImageResponse, 1800
            ) as replies:
                await write_new(target, _archive(replies))

    async def list(self) -> List[Image]:
        async def page(token: str) -> tuple[List[Image], str]:
            reply = await self._session.unary(
                "ListImages",
                image_pb2.ListImagesRequest(page_token=token),
                image_pb2.ListImagesResponse,
                5,
            )
            return [to_image(item) for item in reply.images], reply.next_page_token

        with operation("images.list"):
            await self._session.require("images.list", "images")
            return await collected(page)

    async def inspect(self, image: Image | str) -> ImageDetail:
        """The layers and configuration of an image."""
        reference = image_ref("image", image)
        request = image_pb2.InspectImageRequest(
            host_id=reference.host_id, reference=reference.reference
        )
        with operation("images.inspect"):
            await self._session.require("images.inspect", "images")
            reply = await self._session.unary(
                "InspectImage", request, image_pb2.InspectImageResponse, 5
            )
        return to_image_detail(reply)

    async def tag(self, image: Image | str, tag: str) -> Image:
        """Points a tag at an image; a tag that moves leaves its old image in place."""
        request = image_pb2.TagImageRequest(image=image_ref("image", image), tag=text("tag", tag))
        with operation("images.tag"):
            await self._session.require("images.tag", "images")
            reply = await self._session.unary("TagImage", request, image_pb2.Image, 120)
        return to_image(reply)

    async def remove(self, image: Image | str) -> RemoveReport:
        """Removes a tag; with an `Image` or a digest, the image and every tag on it."""
        reference = image_ref("image", image)
        request = image_pb2.RemoveImageRequest(
            host_id=reference.host_id, reference=reference.reference
        )
        with operation("images.remove"):
            await self._session.require("images.remove", "images")
            reply = await self._session.unary(
                "RemoveImage", request, image_pb2.RemoveImageResponse, 120
            )
        return to_remove_report(reply)

    async def prune(self) -> PruneReport:
        """Deletes the images without a tag that no machine uses."""
        with operation("images.prune"):
            await self._session.require("images.prune", "images")
            reply = await self._session.unary(
                "PruneImages", image_pb2.PruneImagesRequest(), image_pb2.PruneImagesResponse, 120
            )
        return to_prune_report(reply)

    async def commit(self, machine: MachineRef | str, tag: str) -> Image:
        """Publishes the disk of a stopped image machine as a new image."""
        request = image_pb2.PublishMachineImageRequest(
            machine_id=machine_ref("machine", machine), tag=text("tag", tag)
        )
        with operation("images.commit"):
            await self._session.require("images.commit", "commit", ErrorKind.UNSUPPORTED_CAPABILITY)
            reply = await self._session.unary("PublishMachineImage", request, image_pb2.Image, 600)
        return to_image(reply)

    async def build(
        self,
        plan: ImagePlan | None = None,
        *,
        tag: str,
        dockerfile: str | os.PathLike[str] | None = None,
        context: str | os.PathLike[str] | None = None,
        ignore: Sequence[str] = (),
        network: str | None = None,
        cache: bool = True,
        timeout: float | None = None,
    ) -> BuiltImage:
        """Builds a plan, or the Dockerfile at a path, in an isolated machine of the host.

        `context` is the directory files are copied from: for a Dockerfile its own by default, and
        required by a plan that copies. `ignore` adds patterns to the context's `.dockerignore`.
        """
        text("tag", tag)
        if (plan is None) == (dockerfile is None):
            raise ConfigError("dockerfile", "give either a plan or the path of a Dockerfile")
        if isinstance(ignore, str):
            raise ConfigError("ignore", "must be a sequence of patterns")
        timeout_ms = milliseconds("timeout", timeout)
        root = None if context is None else local_path("context", context)
        header = build_pb2.BuildHeader(
            tag=tag, network=network or "", no_cache=not cache, timeout_ms=timeout_ms
        )
        if dockerfile is not None:
            path = local_path("dockerfile", dockerfile)
            header.dockerfile = await finish(asyncio.to_thread(_dockerfile, path))
            root = root or os.path.dirname(path) or "."
        elif not isinstance(plan, ImagePlan):
            raise ConfigError("plan", "must come from Image.base")
        else:
            header.plan.base = plan._base
            header.plan.steps.extend(plan._steps)
            if not any(step.HasField("copy") for step in plan._steps):
                root = None
            elif root is None:
                raise ConfigError("context", "is required when the plan copies files")
        if root is not None:
            header.ignore.extend(await finish(asyncio.to_thread(_dockerignore, root)))
        header.ignore.extend(ignore)

        capabilities = await self._session.require(
            "images.build", "build", ErrorKind.UNSUPPORTED_CAPABILITY
        )
        if network and network not in capabilities.build_networks:
            raise ConfigError("network", "must be one of the host's build_networks")
        if plan is not None and plan._host_id not in (None, capabilities.host_id):
            raise ConfigError("base", "is an image of another host")
        with operation("images.build"):
            reply = await self._session.upload(
                "BuildImage",
                _build_parts(header, root),
                build_pb2.BuildImageResponse,
                (timeout_ms or 3_600_000) / 1000 + 120,
            )
        return to_built_image(reply)


async def _archive(replies: AsyncIterator[image_pb2.SaveImageResponse]) -> AsyncIterator[bytes]:
    async for reply in replies:
        if not reply.HasField("data"):
            raise invalid_reply("image archive")
        yield reply.data


def _dockerfile(path: str) -> str:
    with open_regular("dockerfile", path) as file:
        size = size_of(file)
        if not 0 < size <= _MAX_DOCKERFILE:
            raise ConfigError("dockerfile", "must be a non-empty file of up to 1 MiB")
        content = b"".join(exact_chunks("dockerfile", file, size))
    try:
        return content.decode()
    except UnicodeDecodeError:
        raise ConfigError("dockerfile", "must be UTF-8 text") from None


def _dockerignore(root: str) -> List[str]:
    if not os.path.isdir(root):
        raise ConfigError("context", "must be an existing directory")
    path = os.path.join(root, ".dockerignore")
    try:
        if not stat.S_ISREG(os.lstat(path).st_mode):
            return []
        with open(path, encoding="utf-8") as file:
            return file.read().split("\n")
    except FileNotFoundError:
        return []
    except (OSError, UnicodeDecodeError) as error:
        raise ConfigError("context", "cannot read .dockerignore") from error


def _build_parts(
    header: build_pb2.BuildHeader, root: str | None
) -> Generator[build_pb2.BuildImageRequest, None, None]:
    yield build_pb2.BuildImageRequest(header=header)
    if root is not None:
        yield from _context_parts(root, "")


def _context_parts(root: str, base: str) -> Generator[build_pb2.BuildImageRequest, None, None]:
    """Every directory, file and link below `base`, in byte order, a directory before its content.

    Links are sent as links; sockets, pipes and devices are skipped.
    """
    try:
        names = sorted(os.listdir(os.path.join(root, base)), key=os.fsencode)
    except OSError as error:
        raise _unreadable(base) from error
    for name in names:
        path = f"{base}/{name}" if base else name
        full = os.path.join(root, path)
        try:
            mode = os.lstat(full).st_mode
            target = os.readlink(full) if stat.S_ISLNK(mode) else ""
        except OSError as error:
            raise _unreadable(path) from error
        if stat.S_ISDIR(mode):
            yield _entry(path, build_pb2.BUILD_ENTRY_KIND_DIRECTORY, mode)
            yield from _context_parts(root, path)
        elif stat.S_ISLNK(mode):
            yield _entry(path, build_pb2.BUILD_ENTRY_KIND_SYMLINK, 0o777, link_target=target)
        elif stat.S_ISREG(mode):
            try:
                file = open_regular("context", full)
            except ConfigError as error:
                raise _unreadable(path) from error
            with file:
                found = os.fstat(file.fileno())
                yield _entry(
                    path, build_pb2.BUILD_ENTRY_KIND_FILE, found.st_mode, size=found.st_size
                )
                for data in exact_chunks("context", file, found.st_size):
                    yield build_pb2.BuildImageRequest(data=data)


def _entry(
    path: str,
    kind: build_pb2.BuildEntryKind,
    mode: int,
    *,
    size: int = 0,
    link_target: str = "",
) -> build_pb2.BuildImageRequest:
    try:
        entry = build_pb2.BuildEntry(
            path=path, kind=kind, mode=mode & 0o7777, size=size, link_target=link_target
        )
    except UnicodeEncodeError:
        raise ConfigError("context", f"{path!r} is not named in UTF-8") from None
    return build_pb2.BuildImageRequest(entry=entry)


def _unreadable(path: str) -> ConfigError:
    return ConfigError("context", f"cannot read {path or 'the directory'}")
