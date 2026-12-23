"""A program that `test_embedded` kills: python -m tests.killed start|process|fork DATA_DIR"""

from __future__ import annotations

import asyncio
import os
import sys
import time

import nestlet


async def main(moment: str, data_dir: str) -> None:
    client = nestlet.connect(data_dir=data_dir)
    await client.capabilities()
    start = client.machines.start(image=os.environ["NESTLET_TEST_IMAGE"])
    if moment == "start":
        starting = asyncio.ensure_future(start)
        await asyncio.sleep(0.7)
        assert not starting.done()
    else:
        machine = await start
        await machine.spawn(["sleep", "600"])
    if moment == "fork" and os.fork() == 0:
        print(f"ready\n{os.getpid()}", flush=True)
        time.sleep(600)
    if moment != "fork":
        print("ready", flush=True)
    await asyncio.sleep(600)


asyncio.run(main(*sys.argv[1:]))
