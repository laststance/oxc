#!/bin/bash
# Checks the shared harness, then lets workers take it.
# Run it in the main checkout after a change to the harness, with everything committed.
# Never move the tag by hand. Broken commits reached the workers twice that way.
set -euo pipefail

cd "$(dirname "$0")/../.."
export CARGO_NET_OFFLINE=true
cargo="$HOME/.cargo/bin/cargo"
if ! git diff --quiet HEAD; then echo "commit first" && exit 1; fi
if git grep -nE '^(<<<<<<<|>>>>>>>) ' -- crates tasks ':!tasks/coverage' ':!*/fixtures/*' ':!*.md'; then echo "conflict markers are left" && exit 1; fi

for script in tasks/eslint_parity/*.mjs tasks/eslint_parity/*.cjs; do node --check "$script"; done
"$cargo" run -q -p oxc_linter_codegen
nice -n 5 "$cargo" build -q -p eslint_parity
cd tasks/eslint_parity
# Pass --data-is-fresh when a run just made the data and only Rust changed since
if [ "${1:-}" != "--data-is-fresh" ]; then
  node record-tests.mjs | { ! grep -E 'lost cases [1-9]'; }
  node run-original.mjs 2>/dev/null >/dev/null
fi
node check-expected.mjs | tail -1
node write-cases.mjs
node compare.mjs --check | tail -1
node property.mjs eslint rest-spread-spacing --cases 2000 | tail -1
cd ../..
nice -n 5 "$cargo" test -q -p oxc_linter --lib
# Recorded cases and snapshots have to be committed too
git diff --exit-code --stat
git tag -f harness-stable
