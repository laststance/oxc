#!/bin/bash
# Prints the upstream tag that this fork takes next, or nothing.
#
# `laststance_follow_upstream.yml` runs it every three hours.
#   find-release.sh        the newest `oxlint_v*` release, if it is newer than ours and did not fail before
#   find-release.sh <tag>  that tag, unless the fork has it already
set -euo pipefail
cd "$(dirname "$0")/../.."

current=$(node -p "require('./npm/laststance-oxlint/version.json').upstream")
if [ -n "${1:-}" ]; then
  # A run by hand can wait for a scheduled one that takes the same tag
  if [ "$1" = "oxlint_v$current" ]; then echo "already at $current" >&2; else echo "$1"; fi
  exit 0
fi

tag=$(gh api 'repos/oxc-project/oxc/releases?per_page=50' --jq '[.[] | select(.draft or .prerelease | not) | .tag_name | select(startswith("oxlint_v"))][0] // ""')
# Upstream releases Oxlint every week, so an empty answer means that the tag names changed
if [ -z "$tag" ]; then echo "no oxlint_v* among the newest 50 releases of upstream" >&2 && exit 1; fi

newest=$(printf '%s\n%s\n' "$current" "${tag#oxlint_v}" | sort -V | tail -1)
if [ "$newest" = "$current" ]; then echo "already at $current" >&2 && exit 0; fi

# A failed attempt leaves this issue. Without the check, every run would pay for the same failure again
issues=$(gh issue list --repo "$GITHUB_REPOSITORY" --state open --limit 1000 --json title --jq '.[].title')
if grep -Fxq "$tag was not published" <<< "$issues"; then echo "$tag failed before, close its issue to try again" >&2 && exit 0; fi
echo "$tag"
