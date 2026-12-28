#!/bin/sh
# The changelog of a release, as markdown on stdout: what users notice between two refs, by the titles of the
# merged pull requests (feat, fix, perf and breaking changes, `!`). Used by guest-assets.yml and sdk-release.yml.
# usage: GH_REPO=owner/repo changelog.sh <previous tag> <tag>
set -eu
previous=$1
head=$2
changes=$(gh api --paginate "repos/$GH_REPO/compare/$previous...$head" --jq '.commits[].commit.message
  | split("\n")[0] | select(test("^((feat|fix|perf)(\\([^)]*\\))?!?|[a-z]+(\\([^)]*\\))?!): ")) | "- " + .')
printf '## Changes since %s\n\n%s\n\n' "$previous" "${changes:-No changes that users notice.}"
echo "All the commits: https://github.com/$GH_REPO/compare/$previous...$head"
