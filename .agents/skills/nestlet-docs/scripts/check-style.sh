#!/usr/bin/env bash
# Flags wording that makes docs read as machine-written. See references/style.md.
# Usage: check-style.sh FILE...   Exit status 1 when something is flagged.
# Hits are candidates, not verdicts: a technical use ("SSH key", "robust to packet loss") can stay.
set -euo pipefail

if [ "$#" -eq 0 ]; then
  echo "usage: $0 FILE..." >&2
  exit 2
fi

rules=(
  'stock word|\b(delve\w*|deep dive|seamless(ly)?|effortless(ly)?|robust|leverag\w*|utiliz\w*|comprehensive|crucial|pivotal|vital|streamlin\w*|empower\w*|unlock\w*|elevat\w*|supercharg\w*|enhanc\w*|foster\w*|showcas\w*|underscor\w*|tapestry|testament|landscape|ecosystem|realm|cutting-edge|game.?changer|powerful|blazing\w*|intuitive|journey)\b'
  'filler adverb|\b(simply|just|easily|obviously|clearly|basically|actually|really)\b'
  'connector|\b(additionally|moreover|furthermore|notably|importantly|ultimately)\b'
  'copula avoidance|\b(serves as|functions as|acts as|boasts)\b'
  'participle tail|, (ensuring|highlighting|allowing|enabling|providing|offering|underscoring|reflecting|making it)\b'
  'negative parallelism|\b(not (just|only|merely)|isn.t (just|only))\b'
  'narration|\b(it.s (important|worth) (to note|noting)|keep in mind|in this (section|guide|page|tutorial)|let.s (dive|explore|take a look|get started|begin)|now that you.ve|as (mentioned|noted) (above|earlier)|whether you.re|in today.s)\b'
  'summary|\b(in summary|in conclusion|to sum up|to summarize|overall,)'
  'vague authority|\b(best practice (suggests|is)|it is recommended|experts)\b'
  'time word|\b(currently|latest|coming soon|at the moment|going forward)\b'
  'politeness|\b(please|in order to)\b'
  'first person plural|\b(we|we.ll|we.re|we.ve|our|ours|us)\b'
  'enthusiasm|\b(congratulations|awesome|that.s it|voilà|happy coding)\b'
  'vague link text|\b(click here|this link|learn more)\b'
  'dash|[—–]'
  'emoji|[\x{1F300}-\x{1FAFF}\x{2600}-\x{27BF}]'
)

report=$(
  for rule in "${rules[@]}"; do
    name=${rule%%|*}
    # grep -o prints FILE:LINE:MATCH; insert the rule name before the match.
    grep -HnoiP -- "${rule#*|}" "$@" | sed -E "s/^([^:]*:[0-9]+):/\1: [$name] /" || true
  done | sort -t: -k1,1 -k2,2n
)

if [ -z "$report" ]; then
  echo "No flagged wording."
  exit 0
fi
echo "$report"
exit 1
