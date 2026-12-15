#!/usr/bin/env bash
# Run the real-host conformance suite through both SDKs, split into N shards per SDK, every shard
# in its own sandbox (scripts/real-sandbox.sh), and report the combined result.
#
#   scripts/real-conformance.sh [shards]      default 3
#
# Needs the lab environment of the real tests (see api/conformance/README.md), a built
# nestlet-host (NESTLET_HOST_BIN), `npm run build` done in sdks/typescript, and Go. The sandboxes
# share the lab store read-only (overlay) and each starts its own QEMU processes: with N shards
# per SDK that is up to 2N guests at once, so mind the memory. Exit status is 1 when any scenario
# failed or a shard did not report.
set -uo pipefail
shards=${1:-3}
repo=$(cd "$(dirname "$0")/.." && pwd)
out=$(mktemp -d /tmp/real-conf.XXXXXX)
start=$(date +%s)
pids=()
for i in $(seq 1 "$shards"); do
  (cd "$repo/sdks/typescript" && "$repo/scripts/real-sandbox.sh" \
    node test/conformance/run.mjs --host real --shard "$i/$shards" --report "$out/ts-$i.json" >"$out/ts-$i.log" 2>&1) &
  pids+=($!)
  (cd "$repo/sdks/go" && "$repo/scripts/real-sandbox.sh" \
    go run ./conformance --host real --shard "$i/$shards" --report "$out/go-$i.json" >"$out/go-$i.log" 2>&1) &
  pids+=($!)
done
for pid in "${pids[@]}"; do wait "$pid" || true; done
status=0
for sdk in ts go; do
  passed=0; failed=0; skipped=0; reported=0
  for i in $(seq 1 "$shards"); do
    file=$out/$sdk-$i.json
    if [[ ! -s $file ]]; then echo "$sdk shard $i: no report (see $out/$sdk-$i.log)" >&2; status=1; continue; fi
    reported=$((reported + 1))
    passed=$((passed + $(jq '[.outcomes[] | select(.status == "passed")] | length' "$file")))
    failed=$((failed + $(jq '[.outcomes[] | select(.status == "failed")] | length' "$file")))
    skipped=$((skipped + $(jq '[.outcomes[] | select(.status == "skipped")] | length' "$file")))
    jq -r '.outcomes[] | select(.status == "failed") | "FAILED  \(.id): \(.reason)"' "$file"
  done
  echo "$sdk: $passed passed, $failed failed, $skipped skipped ($reported of $shards shards reported)"
  [[ $failed -eq 0 ]] || status=1
done
echo "wall time $(( $(date +%s) - start )) s; logs in $out"
exit $status
