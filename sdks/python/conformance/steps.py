"""Runs the steps of a scenario: calls, what must follow them, retries and background calls."""

from __future__ import annotations

import asyncio
import contextlib
from collections.abc import Awaitable, Callable, Mapping, Sequence
from functools import partial
from typing import TYPE_CHECKING, Any

from .values import Failure, Scope, describe, mismatch, pick, resolve

if TYPE_CHECKING:
    from nestlet import Client

    from .hosts import Host
    from .operations import Operation

Step = dict[str, Any]


def _prepare(
    client: Client, table: Mapping[str, Operation], step: Step, scope: Scope
) -> Callable[[], Awaitable[Any]]:
    """The call of a step, with all it reads from the scenario's variables resolved."""
    operation = table.get(step["call"])
    if operation is None:
        raise Failure(f"the Python runner does not map {step['call']}")
    on = None
    if "on" in step:
        if step["on"] not in scope.variables:
            raise Failure(f"{step['on']} was not captured")
        on = scope.variables[step["on"]]
    return partial(operation, client, resolve(step.get("args", {}), scope), on)


def _check_error(wanted: Mapping[str, Any], error: Exception, scope: Scope) -> None:
    reason = getattr(error, "reason", None)
    if reason is None:
        from nestlet import UnsupportedHostError

        if not isinstance(error, UnsupportedHostError):
            raise Failure(f"failed without a reason: {describe(error)}") from error
        reason = "unimplemented"
    if reason != wanted["reason"]:
        raise Failure(
            f"failed with {reason} ({describe(error)}), expected {wanted['reason']}"
        ) from error
    if "detail" in wanted:
        detail = getattr(error, "detail", None) or ""
        if why := mismatch(detail, wanted["detail"], scope):
            raise Failure(f"detail: {why}") from error
    metadata = getattr(error, "metadata", {})
    for key, matcher in wanted.get("metadata", {}).items():
        if key not in metadata:
            raise Failure(f"metadata {key} is missing") from error
        if why := mismatch(metadata[key], matcher, scope):
            raise Failure(f"metadata {key}: {why}") from error


async def _judge(step: Step, call: Awaitable[Any], scope: Scope) -> None:
    """Checks how a call ends against the step's `expect` or `error`, and captures its result."""
    wanted = step.get("error")
    try:
        result = await call
    except Exception as error:
        if wanted is not None:
            return _check_error(wanted, error, scope)
        reason = getattr(error, "reason", None) or "an unknown reason"
        metadata = dict(getattr(error, "metadata", {})) or ""
        raise Failure(f"failed with {reason}: {describe(error)} {metadata}".rstrip()) from error
    if wanted is not None:
        raise Failure(f"succeeded, expected {wanted['reason']}")
    if "capture" in step:
        scope.variables[step["capture"]] = result
    wrong = [
        f"{path}: {why}"
        for path, matcher in step.get("expect", {}).items()
        if (why := mismatch(pick(result, path), matcher, scope))
    ]
    if wrong:
        raise Failure("; ".join(wrong))


async def _called(call: Callable[[], Awaitable[Any]]) -> Any:
    """Makes a refusal raised before there is anything to await part of the call."""
    return await call()


async def attempt(client: Client, table: Mapping[str, Operation], step: Step, scope: Scope) -> None:
    """Runs a step, repeating it while its `retry` allows; the last failure is the one reported."""
    now = asyncio.get_running_loop().time
    began = now()
    while True:
        try:
            return await _judge(step, _called(_prepare(client, table, step, scope)), scope)
        except Failure:
            if "retry" not in step:
                raise
            if now() >= began + resolve(step["retry"]["withinMs"], scope) / 1000:
                raise
        await asyncio.sleep(0.2)


class _Background:
    """A call in progress, bounded from its start and judged where the scenario awaits it."""

    def __init__(self, step: Step, call: Callable[[], Awaitable[Any]]) -> None:
        self._step = step
        self._limit = asyncio.timeout(step["background"]["withinMs"] / 1000)
        self.task = asyncio.create_task(self._bounded(call))

    async def _bounded(self, call: Callable[[], Awaitable[Any]]) -> Any:
        async with self._limit:
            return await call()

    async def finish(self, scope: Scope) -> None:
        """Judges the call, which has ended."""
        if self._limit.expired():
            self.task.exception()  # retrieved, so asyncio does not report it as lost
            background = self._step["background"]
            raise Failure(
                f"background {background['name']} did not end within {background['withinMs']} ms"
            )
        await _judge(self._step, self.task, scope)


async def run_steps(
    host: Host, table: Mapping[str, Operation], steps: Sequence[Step], scope: Scope
) -> None:
    """Calls still in background at the end are cancelled and waited for, so none outlives its
    host; one never awaited fails a scenario that otherwise passed."""
    client = host.client
    connected: list[Client] = []
    background: dict[str, _Background] = {}
    failure: Failure | None = None
    try:
        for number, step in enumerate(steps, 1):
            call = step.get("call")
            scope.where = f"step {number} ({call or 'await ' + step['await']})"
            if "await" in step:
                if step["await"] not in background:
                    raise Failure(f"nothing is in background as {step['await']}")
                awaited = background[step["await"]]
                await asyncio.wait([awaited.task])
                del background[step["await"]]
                await awaited.finish(scope)
            elif "background" in step:
                started = _Background(step, _prepare(client, table, step, scope))
                background[step["background"]["name"]] = started
                await asyncio.sleep(0)  # the call begins before the next step does
            elif call == "client.close":
                await client.close()
            elif call == "client.connect":
                client = host.connect()
                connected.append(client)
            elif call == "host.restart":
                client = await host.restart()
                connected.append(client)
            else:
                await attempt(client, table, step, scope)
    except Exception as error:
        failure = Failure(f"{scope.where}: {describe(error)}")
        failure.__cause__ = error
    finally:
        for left in background.values():
            left.task.cancel()
        await asyncio.gather(*(left.task for left in background.values()), return_exceptions=True)
        for one in connected:
            with contextlib.suppress(Exception):
                await one.close()
    names = ", ".join(sorted(background))
    if failure is not None:
        raise Failure(f"{failure} (cancelled in background: {names})") if names else failure
    if names:
        raise Failure(f"background {names} was never awaited")
