#!/bin/bash
# Merges an upstream release into the current branch.
#
# `laststance_follow_upstream.yml` runs it for each new `oxlint_v*` tag.
#   merge-upstream.sh <tag>    starts the merge, exit code 2 means conflicts or a broken build are left
#   merge-upstream.sh --finish checks that nothing is left and commits
set -euo pipefail
cd "$(dirname "$0")/../.."

generated=(
  crates/oxc_linter/src/generated
  crates/oxc_linter/src/eslint_parity/rules/mod.rs
  crates/oxc_linter/src/eslint_parity/utils/mod.rs
)

regenerate_and_build() {
  cargo run -q -p oxc_linter_codegen
  cargo fmt --all
  cargo check -q -p oxlint -p eslint_parity --all-targets
}

if [ "$1" != "--finish" ]; then
  tag="$1"
  git merge --no-commit --no-ff "$tag" || true
  # These files come out of the source, so their conflicts mean nothing
  for path in "${generated[@]}"; do
    git checkout HEAD -- "$path" 2>/dev/null || true
  done
  if git ls-files --unmerged Cargo.lock | grep -q .; then git checkout --theirs Cargo.lock; git add Cargo.lock; fi
  node -e '
    const { writeFileSync } = require("node:fs");
    writeFileSync("npm/laststance-oxlint/version.json", JSON.stringify({ upstream: process.argv[1].replace("oxlint_v", ""), revision: 0 }, null, 2) + "\n");
  ' "$tag"
  if git diff --name-only --diff-filter=U | grep -q .; then exit 2; fi
  regenerate_and_build || exit 2
fi

if git diff --name-only --diff-filter=U | grep -q .; then
  echo "files with conflicts are left:" && git diff --name-only --diff-filter=U
  exit 1
fi
if git grep -nE '^(<<<<<<<|>>>>>>>) ' -- crates apps npm tasks ':!tasks/coverage' ':!*/fixtures/*' ':!*.md'; then
  echo "conflict markers are left" && exit 1
fi
regenerate_and_build
upstream=$(node -p "require('./npm/laststance-oxlint/version.json').upstream")
# The merge must not change upstream rules, or output would differ from `oxlint`
if ! git diff --quiet "oxlint_v$upstream" -- crates/oxc_linter/src/rules crates/oxc_linter/src/rules.rs; then
  echo "crates/oxc_linter/src/rules differs from oxlint_v$upstream" && exit 1
fi
git add -A
git commit -q -m "chore: merge upstream oxlint_v$upstream"
git log --oneline -1
