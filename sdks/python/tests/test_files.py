"""What the SDK reads and writes on the caller's side: files, archives and build contexts."""

from __future__ import annotations

import os
import tracemalloc
from collections.abc import AsyncIterator
from pathlib import Path
from typing import Any

from google.protobuf.message import Message

from nestlet import ConfigError, Image, ProtocolError
from nestlet._images import _build_parts
from nestlet.machines.v1 import build_pb2, files_pb2, image_pb2, snapshot_pb2, volume_pb2

from .fake import HostCase, Requests, image, reply

KIND = build_pb2.BuildEntryKind


class MachineFiles(HostCase):
    async def test_write_and_read(self) -> None:
        owned = await self.client.machines.start(image="alpine")
        self.host.on["UploadMachineFile"] = reply(files_pb2.UploadMachineFileResponse())
        data = os.urandom(3 << 20)
        await owned.files.write("/a", data, mode=0o600)
        await owned.files.write("/b", "ñ")
        first, second = [sent for name, sent in self.host.calls if name == "UploadMachineFile"]
        self.assertEqual(first[0].header.path, "/a")
        self.assertEqual(first[0].header.mode, 0o600)
        self.assertEqual(b"".join(message.data for message in first[1:]), data)
        self.assertEqual(second[1].data, "ñ".encode())

        async def content(requests: Requests, context: Any) -> AsyncIterator[Message]:
            for part in (b"ab", b"c"):
                yield files_pb2.DownloadMachineFileResponse(data=part)

        self.host.on["DownloadMachineFile"] = content
        self.assertEqual(await owned.files.read("/a"), b"abc")

    async def test_an_upload_streams_the_file(self) -> None:
        owned = await self.client.machines.start(image="alpine")
        received = 0

        async def count(requests: Requests, context: Any) -> AsyncIterator[Message]:
            nonlocal received
            async for request in requests:
                received += len(request.data)
                request.Clear()
            yield files_pb2.UploadMachineFileResponse()

        self.host.on["UploadMachineFile"] = count
        source = self.directory / "source"
        with open(source, "wb") as file:
            file.truncate(48 << 20)
        tracemalloc.start()
        try:
            await owned.files.upload(source, "/big")
            _, peak = tracemalloc.get_traced_memory()
        finally:
            tracemalloc.stop()
        self.assertEqual(received, 48 << 20)
        self.assertLess(peak, 24 << 20)

    async def test_a_link_is_not_uploaded(self) -> None:
        owned = await self.client.machines.start(image="alpine")
        link = self.directory / "link"
        link.symlink_to(self.directory)
        for source in (link, self.directory, self.directory / "missing"):
            with self.assertRaises(ConfigError):
                await owned.files.upload(source, "/big")
        self.assertNotIn("UploadMachineFile", self.host.methods())


class Archives(HostCase):
    async def test_save_writes_a_whole_file_or_none(self) -> None:
        complete = True

        async def archive(requests: Requests, context: Any) -> AsyncIterator[Message]:
            yield image_pb2.SaveImageResponse(data=b"tar")
            yield image_pb2.SaveImageResponse(data=b"ball")
            if not complete:
                raise RuntimeError("the host failed")

        self.host.on["SaveImage"] = archive
        target = self.directory / "image.tar"
        await self.client.images.save("alpine", target)
        self.assertEqual(target.read_bytes(), b"tarball")
        with self.assertRaisesRegex(ConfigError, "already exists"):
            await self.client.images.save("alpine", target)
        self.assertEqual(target.read_bytes(), b"tarball")

        complete = False
        before = sorted(os.listdir(self.directory))
        with self.assertRaises(Exception):  # noqa: B017
            await self.client.images.save("alpine", self.directory / "other.tar")
        self.assertEqual(sorted(os.listdir(self.directory)), before)

    async def test_lists_follow_their_pages(self) -> None:
        async def pages(requests: Requests, context: Any) -> AsyncIterator[Message]:
            request = await anext(requests)
            following = {"": "2", "2": ""}[request.page_token]
            yield image_pb2.ListImagesResponse(images=[image()], next_page_token=following)

        async def loop(requests: Requests, context: Any) -> AsyncIterator[Message]:
            yield snapshot_pb2.ListSnapshotsResponse(next_page_token="same")

        self.host.on["ListImages"] = pages
        self.host.on["ListSnapshots"] = loop
        self.assertEqual(len(await self.client.images.list()), 2)
        with self.assertRaises(ProtocolError):
            await self.client.snapshots.list()

    async def test_disks_are_imported_into_the_engine_only(self) -> None:
        disk = self.directory / "disk.qcow2"
        disk.write_bytes(b"disk")
        self.host.on["CreateVolume"] = reply(volume_pb2.Volume(id="v1", name="data", path="/x"))
        with self.assertRaisesRegex(ConfigError, "embedded"):
            await self.client.disks.import_file(disk, id="d1", role="system")
        await self.client.volumes.create("data")
        self.assertEqual(self.host.methods(), ["CreateVolume"])


class Contexts(HostCase):
    def parts(self, root: Path) -> list[build_pb2.BuildImageRequest]:
        return list(_build_parts(build_pb2.BuildHeader(tag="t"), str(root)))[1:]

    async def test_order_links_and_special_files(self) -> None:
        root = self.directory / "context"
        for name, body in {"b.txt": "bee", "a/z.txt": "zed", "a/B": "upper"}.items():
            (root / name).parent.mkdir(parents=True, exist_ok=True)
            (root / name).write_text(body)
        (root / "a/link").symlink_to("../outside")
        os.mkfifo(root / "pipe")
        kinds: dict[str, KIND] = {}
        data: dict[str, bytes] = {}
        for part in self.parts(root):
            if part.HasField("entry"):
                kinds[part.entry.path], last = part.entry.kind, part.entry.path
            else:
                data[last] = data.get(last, b"") + part.data
        # Byte order, a directory before what it holds, and no FIFO.
        self.assertEqual(list(kinds), ["a", "a/B", "a/link", "a/z.txt", "b.txt"])
        self.assertEqual(kinds["a"], build_pb2.BUILD_ENTRY_KIND_DIRECTORY)
        self.assertEqual(kinds["a/link"], build_pb2.BUILD_ENTRY_KIND_SYMLINK)
        self.assertEqual(data, {"a/B": b"upper", "a/z.txt": b"zed", "b.txt": b"bee"})

    async def test_a_file_that_changes_while_it_is_sent(self) -> None:
        file = self.directory / "f"
        for size in (2, 9):
            file.write_text("12345")
            parts = _build_parts(build_pb2.BuildHeader(), str(self.directory))
            for part in parts:
                if part.entry.path == "f":
                    break
            os.truncate(file, size)
            with self.assertRaisesRegex(ConfigError, "changed size"):
                list(parts)

    async def test_builds(self) -> None:
        root = self.directory / "context"
        root.mkdir()
        (root / "Dockerfile").write_text("FROM alpine\n")
        (root / ".dockerignore").write_text("*.log\n!keep.log")
        self.host.on["BuildImage"] = reply(build_pb2.BuildImageResponse(image=image("mine:1")))
        built = await self.client.images.build(
            dockerfile=root / "Dockerfile", tag="mine:1", ignore=["*.tmp"], cache=False
        )
        self.assertEqual(built.tags, ("mine:1",))
        plan = Image.base("alpine").run("apk add git").run(["echo", "hi"]).env({"K": "v"})
        await self.client.images.build(plan.copy("Dockerfile", "/f"), tag="mine:2", context=root)
        await self.client.images.build(plan, tag="mine:3", context=root)
        first, second, third = [sent for name, sent in self.host.calls if name == "BuildImage"]
        self.assertEqual(first[0].header.dockerfile, "FROM alpine\n")
        self.assertEqual(list(first[0].header.ignore), ["*.log", "!keep.log", "*.tmp"])
        self.assertTrue(first[0].header.no_cache)
        self.assertEqual(len(second[0].header.plan.steps), 4)
        self.assertGreater(len(second), 1)
        self.assertEqual(len(third), 1)  # nothing is copied, so nothing is sent

        with self.assertRaises(ConfigError) as caught:
            await self.client.images.build(plan.copy("a", "/a"), tag="mine:4")
        self.assertEqual(caught.exception.field, "context")
        with self.assertRaises(ConfigError):
            await self.client.images.build(plan, tag="mine:4", dockerfile=root / "Dockerfile")
