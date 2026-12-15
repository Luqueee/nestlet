#!/usr/bin/env bash
# Fixture test of scripts/check-api-reasons.sh: the repository passes, each kind of unexplained
# decision fails and is named.
set -Eeuo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
check="$root/scripts/check-api-reasons.sh"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

bash "$check" "$root"

fixture() { # name buf.yaml api-linter.yaml proto-directive
  mkdir -p "$tmp/$1/api"
  printf '%s\n' "$2" > "$tmp/$1/buf.yaml"
  printf '%s\n' "$3" > "$tmp/$1/api-linter.yaml"
  printf 'syntax = "proto3";\n%s\nmessage A {}\n' "$4" > "$tmp/$1/api/a.proto"
}
good_buf=$'lint:\n  except:\n    # reason\n    - X\n  ignore_only:\n    # reason\n    Y:\n      - a.proto'
good_linter=$'---\n# reason\n- disabled_rules:\n    - core::0127::http-annotation'
good_proto='// (-- api-linter: core::0192::has-comments=disabled
//     aip.dev/not-precedent: a reason. --)'
expect_fail() { # name needle
  if out=$(bash "$check" "$tmp/$1" 2>&1); then echo "FAIL: $1 passed" >&2; exit 1; fi
  grep -q -- "$2" <<<"$out" || { echo "FAIL: $1 did not name '$2': $out" >&2; exit 1; }
}

fixture ok "$good_buf" "$good_linter" "$good_proto"
bash "$check" "$tmp/ok"
fixture buf-except $'lint:\n  except:\n    - X' "$good_linter" ''
expect_fail buf-except 'buf.yaml:3'
fixture buf-ignore-only $'lint:\n  ignore_only:\n    Y:\n      - a.proto' "$good_linter" ''
expect_fail buf-ignore-only 'buf.yaml:3'
fixture buf-second $'lint:\n  except:\n    # reason\n    - X\n    - Z' "$good_linter" ''
expect_fail buf-second 'buf.yaml:5'
fixture linter "$good_buf" $'---\n- disabled_rules:\n    - core::0127::http-annotation' ''
expect_fail linter 'api-linter.yaml:2'
fixture directive "$good_buf" "$good_linter" '// (-- api-linter: core::0192::has-comments=disabled --)'
expect_fail directive 'a.proto:2'
echo 'check-api-reasons: ok'
