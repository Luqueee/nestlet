"""`python -m conformance --host fake|real|engine`: runs the scenarios and writes the report.

The exit status is nonzero when a scenario failed or the run could not start.
"""

from __future__ import annotations

import argparse
import asyncio
import json
import sys
from collections import Counter
from collections.abc import Sequence
from datetime import UTC, datetime
from functools import partial
from pathlib import Path

from .hosts import ROOT, Starter, host_binary, host_version, start_engine, start_fake, start_real
from .scenarios import EXECUTIONS, Outcome, Scenario, execution, load, outcome_of
from .values import Failure


def _shard(text: str) -> tuple[int, int]:
    index, _, count = text.partition("/")
    if not (index.isdecimal() and count.isdecimal() and 1 <= int(index) <= int(count)):
        raise argparse.ArgumentTypeError("needs I/N with 1 <= I <= N")
    return int(index), int(count)


def _arguments() -> argparse.Namespace:
    parser = argparse.ArgumentParser(prog="python -m conformance")
    parser.add_argument(
        "--host",
        required=True,
        choices=EXECUTIONS,
        help="host kind; real needs QEMU/KVM and the NESTLET_* variables of the real tests",
    )
    parser.add_argument("--report", type=Path, help="where to write the JSON report")
    parser.add_argument(
        "--only",
        "--filter",
        default="",
        metavar="TEXT",
        help="run the scenarios whose id contains this text",
    )
    parser.add_argument("--id", help="run only the scenario with exactly this id")
    parser.add_argument(
        "--shard",
        type=_shard,
        default=(1, 1),
        metavar="I/N",
        help="run every Nth of the selected scenarios, starting at the I-th",
    )
    parser.add_argument(
        "--conformance",
        type=Path,
        default=ROOT / "api/conformance",
        help="the api/conformance directory",
    )
    return parser.parse_args()


def _starter(kind: str) -> Starter:
    if kind == "fake":
        binary = host_binary()
        return partial(start_fake, binary, host_version(binary))
    return start_real if kind == "real" else start_engine


def _summary(kind: str, outcomes: Sequence[Outcome], report: Path) -> str:
    counts = Counter(outcome["status"] for outcome in outcomes)
    causes = Counter(outcome["cause"] for outcome in outcomes if outcome["status"] == "skipped")
    by = ", ".join(sorted(f"{count} by {cause}" for cause, count in causes.items()))
    lines = [
        f"\nconformance (python) on a {kind} host ({', '.join(EXECUTIONS[kind])}):"
        f" {counts['passed']} passed, {counts['failed']} failed, {counts['skipped']} skipped"
        + (f" ({by})" if by else "")
    ]
    notes = [f"  {outcome['id']} {note}" for outcome in outcomes for note in outcome["notes"]]
    if notes:
        lines += ["scenario notes:", *notes]
    return "\n".join([*lines, f"report: {report}"])


async def _run(
    scenarios: Sequence[Scenario], kind: str, files: Path, start: Starter
) -> list[Outcome]:
    outcomes = []
    for scenario in scenarios:
        outcome = await outcome_of(scenario, kind, files, start)
        outcomes.append(outcome)
        reason = f": {outcome['reason']}" if "reason" in outcome else ""
        print(f"{outcome['status'].upper():<7} {outcome['id']}{reason}", flush=True)
    return outcomes


def main() -> int:
    options = _arguments()
    kind: str = options.host
    started = datetime.now(UTC).isoformat().replace("+00:00", "Z")
    index, count = options.shard
    try:
        start = _starter(kind)
        selected = [
            scenario
            for scenario in load(options.conformance)
            if options.only in scenario["id"] and options.id in (None, scenario["id"])
        ][index - 1 :: count]
    except Failure as error:
        print(error, file=sys.stderr)
        return 1
    outcomes = asyncio.run(_run(selected, kind, options.conformance, start))
    report: Path = options.report or Path(f"conformance-report.{kind}.json")
    body = {
        "host": kind,
        "execution": execution(kind),
        "sdk": "python",
        "startedAt": started,
        "outcomes": outcomes,
    }
    report.parent.mkdir(parents=True, exist_ok=True)
    report.write_text(json.dumps(body, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(_summary(kind, outcomes, report))
    return 1 if any(outcome["status"] == "failed" for outcome in outcomes) else 0


if __name__ == "__main__":
    sys.exit(main())
