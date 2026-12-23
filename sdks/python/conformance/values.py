"""The value forms and matchers of `api/conformance/README.md`. Nothing here needs the SDK."""

from __future__ import annotations

import dataclasses
import re
import secrets
import tempfile
from collections.abc import Callable, Mapping
from datetime import UTC, datetime
from pathlib import Path
from typing import Any


class Failure(Exception):
    """Something a scenario requires does not hold."""


def describe(error: BaseException) -> str:
    if isinstance(error, BaseExceptionGroup):
        return "; ".join(describe(one) for one in error.exceptions)
    return str(error) if isinstance(error, Failure) else f"{type(error).__name__}: {error}"


@dataclasses.dataclass
class Scope:
    """What the steps of a scenario share."""

    scratch: Path
    files: Path
    fixtures: Mapping[str, str]
    variables: dict[str, Any] = dataclasses.field(default_factory=dict)
    unique: dict[str, str] = dataclasses.field(default_factory=dict)
    where: str = "setup"


def snake(name: str) -> str:
    """`imageDigest` as `image_digest`, `memoryMiB` as `memory_mib`."""
    return re.sub("[A-Z]", lambda capital: "_" + capital[0].lower(), name.replace("MiB", "Mib"))


def pick(value: Any, path: str) -> Any:
    """Follows a dotted path of neutral names; None where it leads nowhere."""
    for key in path.split(".") if path not in ("", ".") else ():
        if key == "length" and isinstance(value, (str, bytes, list, tuple)):
            value = len(value)
        elif isinstance(value, Mapping):
            value = value.get(key)
        elif isinstance(value, (list, tuple)):
            value = value[int(key)] if key.isdecimal() and int(key) < len(value) else None
        else:
            value = getattr(value, snake(key), None)
    if isinstance(value, datetime):
        moment = value.astimezone(UTC).isoformat(timespec="milliseconds")
        return moment.replace("+00:00", "Z")
    return value


def same(actual: Any, wanted: Any) -> bool:
    """Deep equality of a result and a literal; an absent field of a result is no field."""
    if isinstance(actual, bool) or isinstance(wanted, bool):
        return actual is wanted
    if isinstance(wanted, Mapping) and dataclasses.is_dataclass(actual):
        fields = {field.name: getattr(actual, field.name) for field in dataclasses.fields(actual)}
        actual = {name: value for name, value in fields.items() if value is not None}
        wanted = {snake(name): value for name, value in wanted.items()}
    if isinstance(wanted, Mapping) and isinstance(actual, Mapping):
        return actual.keys() == wanted.keys() and all(
            same(actual[name], wanted[name]) for name in wanted
        )
    if isinstance(wanted, (list, tuple)) and isinstance(actual, (list, tuple)):
        return len(actual) == len(wanted) and all(map(same, actual, wanted))
    return bool(actual == wanted)


def _variable(path: str, scope: Scope) -> Any:
    root, _, rest = path.partition(".")
    if root not in scope.variables:
        raise Failure(f"$var {root} was never captured")
    return pick(scope.variables[root], rest)


def _fixture(name: str, scope: Scope) -> str:
    if name not in scope.fixtures:
        raise Failure(f"fixture {name} is not provided")
    return scope.fixtures[name]


def _tree(entries: Mapping[str, Any], scope: Scope) -> str:
    root = Path(tempfile.mkdtemp(prefix="tree-", dir=scope.scratch))
    for name, entry in entries.items():
        file = root / name
        file.parent.mkdir(parents=True, exist_ok=True)
        if isinstance(entry, str):
            file.write_text(entry, encoding="utf-8")
        else:
            file.symlink_to(entry["link"])
    return str(root)


FORMS: dict[str, Callable[[Any, Scope], Any]] = {
    "$var": _variable,
    "$add": lambda terms, _: sum(terms),
    "$unique": lambda prefix, scope: scope.unique.setdefault(
        prefix, f"{prefix}-{secrets.token_hex(4)}"
    ),
    "$fixture": _fixture,
    "$file": lambda name, scope: str(scope.files / name),
    "$scratch": lambda name, scope: str(scope.scratch / name),
    "$tree": _tree,
    "$bytes": lambda shape, _: (bytes(range(256)) * (shape["length"] // 256 + 1))[
        : shape["length"]
    ],
}


def resolve(value: Any, scope: Scope) -> Any:
    """Replaces the value forms inside `value`."""
    if isinstance(value, list):
        return [resolve(item, scope) for item in value]
    if isinstance(value, dict):
        if len(value) == 1 and (key := next(iter(value))) in FORMS:
            return FORMS[key](resolve(value[key], scope), scope)
        return {name: resolve(item, scope) for name, item in value.items()}
    return value


def _text(value: Any) -> Any:
    return value.decode("utf-8", "replace") if isinstance(value, bytes) else value


def _matches(actual: Any, pattern: str) -> bool:
    # In Python alone `$` also matches before a final newline.
    exact = re.sub(r"(\\.)|\$", lambda found: found[1] or r"\Z", pattern)
    text = _text(actual)
    return isinstance(text, str) and re.search(exact, text, re.ASCII) is not None


def _greater(actual: Any, bound: Any) -> bool:
    return isinstance(actual, (int, float)) and actual > bound


MATCHERS: dict[str, Callable[[Any, Any], bool]] = {
    "$ne": lambda actual, wanted: not same(actual, wanted),
    "$gt": _greater,
    "$length": lambda actual, wanted: same(pick(actual, "length"), wanted),
    "$matches": _matches,
    "$text": lambda actual, wanted: same(_text(actual), wanted),
    "$exists": lambda actual, wanted: (actual is not None) is wanted,
}


def _shown(value: Any) -> str:
    return f"{len(value)} bytes {value[:60]!r}" if isinstance(value, bytes) else repr(value)


def mismatch(actual: Any, matcher: Any, scope: Scope) -> str | None:
    """Why `actual` does not meet `matcher`, or None."""
    if isinstance(matcher, dict) and len(matcher) == 1:
        [(key, raw)] = matcher.items()
        if key.startswith("$") and key not in FORMS:
            if key not in MATCHERS:
                return f"unknown matcher {key}"
            wanted = resolve(raw, scope)
            if MATCHERS[key](actual, wanted):
                return None
            return f"{_shown(actual)} fails {key} {_shown(wanted)}"
    wanted = resolve(matcher, scope)
    return None if same(actual, wanted) else f"{_shown(actual)} is not {_shown(wanted)}"
