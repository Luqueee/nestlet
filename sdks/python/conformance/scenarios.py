"""Loads the scenarios, decides which ones a host can run, and runs them to an outcome."""

from __future__ import annotations

import asyncio
import json
import os
import secrets
import tempfile
import time
from pathlib import Path
from typing import TYPE_CHECKING, Any

from .operations import operations
from .steps import run_steps
from .values import Failure, Scope, describe

if TYPE_CHECKING:
    from .hosts import Host, Starter

Scenario = dict[str, Any]
Outcome = dict[str, Any]

EXECUTIONS = {
    "fake": ("external", "unix-socket", "explicit-socket", "fake"),
    "real": ("external", "unix-socket", "explicit-socket", "real"),
    "engine": ("embedded", "in-process", "private-runtime", "embedded"),
}

# fmt: off
_SCENARIO_FIELDS = {"id", "title", "verifies", "requires", "host", "fixtures", "setup", "steps"}
_STEP_FIELDS = {
    "call", "on", "args", "capture", "expect", "error", "retry", "background", "await", "note",
}
# fmt: on
_SCENARIO_SECONDS = 120


def load(directory: Path) -> list[Scenario]:
    """Every scenario, in the order of the files; a field the format does not know is an error."""
    files = sorted((directory / "scenarios").glob("*.json"))
    if not files:
        raise Failure(f"no scenarios in {directory}")
    scenarios: list[Scenario] = []
    for file in files:
        for scenario in json.loads(file.read_text(encoding="utf-8"))["scenarios"]:
            unknown = scenario.keys() - _SCENARIO_FIELDS
            for step in scenario["steps"]:
                unknown |= step.keys() - _STEP_FIELDS
            if unknown:
                raise Failure(f"{file}: {scenario['id']}: unknown {', '.join(sorted(unknown))}")
            scenarios.append(scenario)
    return scenarios


def execution(kind: str) -> dict[str, str]:
    return dict(zip(("mode", "transport", "connection", "host"), EXECUTIONS[kind], strict=True))


def _system(scenario: Scenario) -> dict[str, Any]:
    system: dict[str, Any] = scenario.get("setup", {}).get("system", {})
    return system


def _skipped(cause: str, reason: str) -> Outcome:
    return {"status": "skipped", "cause": cause, "reason": reason}


def _embedded_limitation(scenario: Scenario) -> str | None:
    hosts = scenario["host"]
    if "real" not in hosts and "engine" not in hosts:
        return f"the scenario runs on {' and '.join(hosts)} hosts, not embedded"
    steps = scenario["steps"]
    text = json.dumps(steps, separators=(",", ":"))
    if '"call":"host.restart"' in text or '"call":"client.connect"' in text:
        return "embedded clients have independent volatile runtimes, not a shared persistent host"
    for step in steps:
        detached = step.get("call") == "start" and step.get("args", {}).get("detached") is True
        if detached and "error" not in step:
            return "embedded machines cannot outlive their runtime"
    system = _system(scenario)
    if unsupported := sorted(system.keys() - {"max_machines"}):
        return f"embedded runtime cannot apply host configuration: {', '.join(unsupported)}"
    if "max_machines" in system and '"resource_exhausted"' in text:
        return "embedded runtime does not expose the requested max_machines limit"
    return None


def _excluded(scenario: Scenario, kind: str) -> Outcome | None:
    """Why the scenario is skipped before any host starts, or None."""
    if kind == "engine" and (limitation := _embedded_limitation(scenario)):
        return _skipped("execution mode", limitation)
    if "fault_host" in scenario.get("fixtures", ()) and (
        kind != "real" or not os.environ.get("NESTLET_FAULT_HOST_BIN")
    ):
        reason = f"the {kind} host provides no fault_host (set NESTLET_FAULT_HOST_BIN)"
        return _skipped("fixture", reason)
    if kind != "engine" and kind not in scenario["host"]:
        hosts = " and ".join(scenario["host"])
        return _skipped("host kind", f"the scenario runs on {hosts} hosts, not {kind}")
    return None


def _missing_fixture(scenario: Scenario, kind: str, host: Host) -> Outcome | None:
    for name in scenario.get("fixtures", ()):
        if not host.fixtures.get(name):
            reason = f"the {kind} host provides no {name}"
            if kind == "engine" and name in ("system_disk", "system_disk_image"):
                reason += " (set NESTLET_TEST_SYSTEM_DISK)"
            return _skipped("fixture", reason)
    return None


async def _run_on(host: Host, scenario: Scenario, kind: str, scope: Scope) -> Outcome:
    imports_disk = kind == "engine" and "system_disk" in scenario.get("fixtures", ())
    if imports_disk:
        host.fixtures["system_disk"] = host.fixtures["system_disk_image"]
    if absent := _missing_fixture(scenario, kind, host):
        return absent
    if imports_disk:
        disk = await host.client.disks.import_file(
            host.fixtures["system_disk_image"],
            id=f"conformance-{secrets.token_hex(8)}",
            role="system",
        )
        host.fixtures["system_disk"] = disk.id
    capabilities = await host.client.capabilities()
    for name in scenario.get("requires", ()):
        if not hasattr(capabilities, name):
            raise Failure(f"unknown capability {name}")
        if not getattr(capabilities, name):
            return _skipped("capability", f"the host does not report {name}")
    await run_steps(host, operations(host.socket, scope.scratch), scenario["steps"], scope)
    notes = []
    if kind == "engine" and "max_machines" in _system(scenario):
        limit = _system(scenario)["max_machines"]
        notes.append(f"embedded runtime uses its own capacity, not setup.max_machines={limit}")
    return {"status": "passed", "notes": notes}


async def _bounded(host: Host, scenario: Scenario, kind: str, files: Path) -> Outcome:
    with tempfile.TemporaryDirectory(prefix="nc-scratch-") as scratch:
        scope = Scope(Path(scratch), files / "fixtures", host.fixtures)
        limit = asyncio.timeout(_SCENARIO_SECONDS)
        try:
            async with limit:
                return await _run_on(host, scenario, kind, scope)
        except TimeoutError:
            if not limit.expired():
                raise
            raise Failure(f"{scope.where}: still running after {_SCENARIO_SECONDS} s") from None


async def _execute(scenario: Scenario, kind: str, files: Path, start: Starter) -> Outcome:
    host = await start(_system(scenario))
    failures = []
    outcome: Outcome = {}
    try:
        outcome = await _bounded(host, scenario, kind, files)
    except Exception as error:
        failures.append(describe(error))
    finally:
        failures += await host.stop()
    return {"status": "failed", "reason": "\n".join(failures)} if failures else outcome


async def outcome_of(scenario: Scenario, kind: str, files: Path, start: Starter) -> Outcome:
    """Runs one scenario on a host of its own. Its failure is an outcome, never an exception."""
    began = time.monotonic()
    result = _excluded(scenario, kind)
    if result is None:
        try:
            result = await _execute(scenario, kind, files, start)
        except Exception as error:
            result = {"status": "failed", "reason": describe(error)}
    return {
        "id": scenario["id"],
        "title": scenario["title"],
        "verifies": scenario["verifies"],
        "host": kind,
        "execution": execution(kind),
        "notes": [],
        **result,
        "durationMs": int((time.monotonic() - began) * 1000),
    }
