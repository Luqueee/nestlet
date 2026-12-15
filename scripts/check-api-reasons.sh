#!/usr/bin/env bash
# Fails when a rule decision of the API checks has no written reason: an entry of
# `except`, `ignore`, `ignore_only` or `excludes` in buf.yaml, a top-level entry of
# api-linter.yaml, or an in-proto `(-- api-linter: ... --)` directive without
# `aip.dev/not-precedent:` text. A reason is a comment on the line above the entry
# (or after it on the same line). Usage: scripts/check-api-reasons.sh [root]
set -Eeuo pipefail
root=${1:-$(cd "$(dirname "$0")/.." && pwd)}
bad=0

# $1 file, $2 mode: buf (entries inside the rule lists) or linter (every `- ` at column 0)
yaml_entries() {
  [[ -f $1 ]] || { echo "$1: missing" >&2; bad=1; return; }
  awk -v file="$1" -v mode="$2" '
    function indent(s) { match(s, /^ */); return RLENGTH }
    function reason(i) { return prev ~ /^[ ]*#[ ]*[^ ]/ || $0 ~ /[ ]#[ ]*[^ ]/ }
    /^[ ]*(#.*)?$/ { prev = $0; next }
    {
      i = indent($0)
      if (mode == "linter") {
        if ($0 ~ /^- / && !reason()) { printf "%s:%d: entry without a reason comment: %s\n", file, NR, $0; bad = 1 }
      } else {
        if (sect != "" && i <= si) sect = ""
        if ($0 ~ /^[ ]*(except|ignore|ignore_only|excludes):[ ]*$/) {
          sect = $0; sub(/^[ ]*/, "", sect); sub(/:.*/, "", sect); si = i
        } else if (sect == "ignore_only" ? (i == si + 2 && $0 ~ /:[ ]*$/) : (sect != "" && $0 ~ /^[ ]*- /)) {
          if (!reason()) { printf "%s:%d: entry without a reason comment: %s\n", file, NR, $0; bad = 1 }
        }
      }
      prev = $0
    }
    END { exit bad }' "$1" || bad=1
}

yaml_entries "$root/buf.yaml" buf
yaml_entries "$root/api-linter.yaml" linter

while IFS= read -r -d '' proto; do
  perl -0777 -ne '
    while (/\(--\s*api-linter:(.*?)--\)/sg) {
      my ($body, $line) = ($1, 1 + (substr($_, 0, $-[0]) =~ tr/\n//));
      next if $body =~ /aip\.dev\/not-precedent:\s*\S/;
      print "$ARGV:$line: in-proto api-linter directive without `aip.dev/not-precedent:` reason\n"; $bad = 1;
    }
    END { exit $bad }' "$proto" || bad=1
done < <(find "$root/api" -name '*.proto' -print0)

exit "$bad"
