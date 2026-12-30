#!/bin/bash
# Brings a worker's checkout up to the shared harness.
# The tag `harness-stable` marks the newest commit of `laststance/oxlint` that passed every check.
# Run it in the worker's checkout with everything committed.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
export CARGO_NET_OFFLINE=true
cargo="$HOME/.cargo/bin/cargo"
# Untracked files count too, because `git add -A` below would put them in the merge commit
if [ -n "$(git status --porcelain)" ]; then echo "commit your work first" && exit 1; fi
shared=harness-stable
main="$(git worktree list --porcelain | sed -n '1s/^worktree //p')"

git merge --no-commit --no-ff "$shared" || true
# The harness, the linter core and the generator are the same for everyone. Only rules, their
# helpers, cases, snapshots and counterexamples belong to a worker.
git checkout "$shared" -- $(git ls-tree -r --name-only "$shared" -- tasks/eslint_parity tasks/linter_codegen crates/oxc_macros crates/oxc_linter/src/eslint_parity/case.rs crates/oxc_linter/src/eslint_parity/tests.rs crates/oxc_linter/src/eslint_parity/mod.rs crates/oxc_linter/src/rule.rs crates/oxc_linter/src/generated crates/oxc_linter/src/eslint_parity/rules/mod.rs crates/oxc_linter/src/eslint_parity/utils/mod.rs | grep -vE 'counterexamples/|not-supported')
if git diff --name-only --diff-filter=U | grep -q .; then
  echo "resolve these, then run cargo lintgen and commit:" && git diff --name-only --diff-filter=U
  exit 1
fi
"$cargo" run -q -p oxc_linter_codegen
nice -n 10 "$cargo" build -q -p eslint_parity
git add -A crates tasks
git commit -q -m "merge: take the shared harness"
cp -Rc "$main/tasks/eslint_parity/out/cases" "$main/tasks/eslint_parity/out/expected" tasks/eslint_parity/out/
# The copied results lack the counterexamples of this checkout
for file in tasks/eslint_parity/counterexamples/*.jsonl; do
  [ -e "$file" ] || continue
  name="$(basename "$file" .jsonl | sed 's/__/\//')"
  node -e 'for (const rule of new Set(require("node:fs").readFileSync(process.argv[1], "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line).rule))) console.log(rule)' "$file" |
    while read -r rule; do node tasks/eslint_parity/run-original.mjs "$name" --rule "$rule" 2>/tmp/take-harness.err || { cat /tmp/take-harness.err; exit 1; }; done
done
node tasks/eslint_parity/write-cases.mjs
node tasks/eslint_parity/compare.mjs --check | tail -30
