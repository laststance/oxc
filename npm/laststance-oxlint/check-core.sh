#!/bin/bash
# Fails when a crate that Oxlint is built on differs from the upstream release that this fork is on, see CLAUDE.md.
#
# `merge-upstream.sh` runs it on each merge, and `laststance_checks.yml` on each commit.
#   check-core.sh         names the files that differ
#   check-core.sh --take  takes the files of upstream instead
set -euo pipefail
cd "$(dirname "$0")/../.."

# `oxc_macros` needs to know our plugins, and the last two are crates of ours
core=(crates napi ':!crates/oxc_linter' ':!crates/oxc_macros' ':!crates/oxc_type_aware' ':!crates/unicode-id-start')

tag="oxlint_v$(node -p "require('./npm/laststance-oxlint/version.json').upstream")"
if ! git rev-parse -q --verify "refs/tags/$tag" > /dev/null; then
  # A clone on GitHub has one commit and no tags. Any other clone would lose its history with a depth
  depth=()
  if [ "$(git rev-parse --is-shallow-repository)" = true ]; then depth=(--depth=1); fi
  git fetch --quiet ${depth[@]+"${depth[@]}"} https://github.com/oxc-project/oxc.git "refs/tags/$tag:refs/tags/$tag"
fi

if [ "${1:-}" = "--take" ]; then
  git restore --source="$tag" --staged --worktree -- "${core[@]}"
elif ! git diff --quiet "$tag" -- "${core[@]}"; then
  echo "these files of the core differ from $tag, and CLAUDE.md says why they must not:"
  git diff --name-only "$tag" -- "${core[@]}"
  echo "take the ones of upstream with: npm/laststance-oxlint/check-core.sh --take"
  exit 1
fi
