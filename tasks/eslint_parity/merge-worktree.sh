#!/bin/bash
# Merges a worker's branch, and rebuilds the rule lists that every branch changes.
# Usage: tasks/eslint_parity/merge-worktree.sh <name>. Run it from the main checkout.
set -euo pipefail

name="$1"
cd "$(dirname "$0")/../.."
export CARGO_NET_OFFLINE=true
cargo="$HOME/.cargo/bin/cargo"
generated=(
  crates/oxc_linter/src/generated
  crates/oxc_linter/src/eslint_parity/rules/mod.rs
  crates/oxc_linter/src/eslint_parity/utils/mod.rs
)

git merge --no-commit --no-ff "port/$name" || true
git checkout HEAD -- "${generated[@]}"
if git diff --name-only --diff-filter=U | grep -q .; then
  echo "conflicts left:" && git diff --name-only --diff-filter=U
  exit 1
fi
"$cargo" run -q -p oxc_linter_codegen
"$cargo" fmt --all
"$cargo" build -q -p eslint_parity
git add -A crates tasks
git commit -q -m "merge: ESLint parity rules from port/$name"
git log --oneline -1
