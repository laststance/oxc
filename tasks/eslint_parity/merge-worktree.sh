#!/bin/bash
# Merges a worker's branch, checks it, and commits only if everything holds.
# Usage: tasks/eslint_parity/merge-worktree.sh <name>. Run it from the main checkout.
#   --continue finishes after you resolved conflicts by hand.
set -euo pipefail

name="$1"
cd "$(dirname "$0")/../.."
export CARGO_NET_OFFLINE=true
cargo="$HOME/.cargo/bin/cargo"

if [ "${2:-}" != "--continue" ]; then
  if [ -n "$(git status --porcelain)" ]; then echo "commit first" && exit 1; fi
  git merge --no-commit --no-ff "port/$name" >/dev/null || true
  # Generated files are written again below
  mine=(crates/oxc_linter/src/generated crates/oxc_linter/src/eslint_parity/{rules,utils}/mod.rs website/laststance/generated)
  git ls-tree -r --name-only HEAD -- "${mine[@]}" |
    grep -vE 'counterexamples/|not-supported' | xargs git checkout HEAD --
  # Recorded cases and snapshots are written again below, so either side will do
  git diff --name-only --diff-filter=U |
    grep -E 'eslint_parity/(cases|snapshots)/' | xargs -I{} sh -c 'git checkout --theirs -- "{}" && git add -- "{}"' || true
fi
# Git leaves a file that a person resolved without markers in this list
for file in $(git diff --name-only --diff-filter=U); do grep -qE '^(<<<<<<<|>>>>>>>) ' "$file" || git add -- "$file"; done
# Helpers that got another name while branches still used the old one. It also deletes the old files,
# which are a conflict if the branch changed them, and lists what a person has to look at
renamed=true
node tasks/eslint_parity/rename-helpers.mjs || renamed=false
for file in $(git diff --name-only --diff-filter=U); do [ -e "$file" ] || git rm -q --cached -- "$file"; done
if git diff --name-only --diff-filter=U | grep -q .; then
  echo "resolve by hand, then run this again with --continue:"
  git diff --name-only --diff-filter=U
  exit 1
fi
if [ "$renamed" = false ]; then
  echo "look at the places after \"by hand\" above, then run this again with --continue"
  exit 1
fi

"$cargo" run -q -p oxc_linter_codegen >/dev/null
"$cargo" fmt --all
nice -n 2 "$cargo" build -q -p eslint_parity -p website_linter
cd tasks/eslint_parity
# The branch brings counterexamples, and their expected results are not in `out/` yet
for file in counterexamples/*.jsonl; do
  package="$(basename "$file" .jsonl | sed 's/__/\//')"
  if ! git diff --quiet HEAD -- "$file"; then node run-original.mjs "$package" 2>/dev/null; fi
done
node write-cases.mjs
# Two branches can add inputs for the same port of a library
for file in library-ports/*.kept.jsonl; do
  if ! git diff --quiet HEAD -- "$file"; then node library-ports.mjs "$(basename "$file" .kept.jsonl)" --write | tail -1; fi
done
node compare.mjs --check | tail -12
# The docs must not name a difference that is gone
node check-not-supported.mjs 2>/dev/null | tail -20
# The site does not deploy when a rule has no page
node rule-data.mjs | tail -1
cd ../..
node npm/laststance-oxlint/write-rule-list.mjs
node npm/laststance-oxlint/collect-licenses.mjs
# These hold the name of every plugin
./target/debug/website_linter schema-json
node apps/oxlint/scripts/generate-config-types.ts >/dev/null
INSTA_UPDATE=always nice -n 2 "$cargo" test -q -p website_linter 2>&1 | tail -2
INSTA_UPDATE=always nice -n 2 "$cargo" test -q -p oxc_linter --lib 2>&1 | tail -4
git add -A crates tasks website/laststance/generated apps npm .github/README.md ESLINT-RULES-LICENSE TSRS-LICENSE Cargo.toml Cargo.lock
git commit -q -m "merge: ESLint parity rules from port/$name"
git log --oneline -1
