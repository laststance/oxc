#!/bin/bash
# Merges an upstream release into the current branch.
#
# `laststance_follow_upstream.yml` runs it for each new `oxlint_v*` tag.
#   merge-upstream.sh <tag>    starts the merge, exit code 2 means conflicts or a broken build are left
#   merge-upstream.sh --finish checks that nothing is left and commits
#
# The merge can hold anything, so cargo runs in a container, see `upstream-cargo.sh`.
set -euo pipefail
cd "$(dirname "$0")/../.."
cargo=npm/laststance-oxlint/upstream-cargo.sh

# What runs on GitHub with a token, and what tells an agent how to merge, stays as it is here. GitHub also refuses a
# push from Actions that changes a workflow
ours=(.github CLAUDE.md crates/oxc_linter/src/eslint_parity/AGENTS.md npm/laststance-oxlint .agents/skills/laststance-oxlint
  .claude/skills/laststance-oxlint ':!npm/laststance-oxlint/version.json')
# Both hold the rules that Oxlint lacks, and the known differences. `push-merge.sh` checks that nothing else in them changed
lists=(.github/README.md npm/laststance-oxlint/README.md)

generated=(
  crates/oxc_linter/src/generated
  crates/oxc_linter/src/eslint_parity/rules/mod.rs
  crates/oxc_linter/src/eslint_parity/utils/mod.rs
  npm/oxlint/configuration_schema.json
  tasks/website_linter/src/snapshots
)

# Git keeps a plugin twice that both sides have. The script that writes the whole file needs an npm package, which is
# missing here. The checks run that one and compare
write_plugin_names() {
  node -e '
    const { readFileSync, writeFileSync } = require("node:fs");
    const file = "apps/oxlint/src-js/package/config.generated.ts";
    const names = require("./npm/oxlint/configuration_schema.json").definitions.LintPluginOptionsSchema.enum;
    const union = names.map((name) => "\n  | " + JSON.stringify(name)).join("");
    writeFileSync(file, readFileSync(file, "utf8").replace(/(?<=type LintPluginOptionsSchema =)[^;]+/, () => union));
  '
}

regenerate_and_build() {
  # `set -e` does nothing in a function that is called with `||`
  "$cargo" run -q -p oxc_linter_codegen &&
    "$cargo" fmt --all &&
    "$cargo" check -q -p oxlint -p oxc_linter -p eslint_parity --all-targets &&
    "$cargo" run -q -p website_linter schema-json &&
    write_plugin_names &&
    "$cargo" --config 'env.INSTA_UPDATE="always"' test -q -p website_linter &&
    # The rule search and the lists in both READMEs say which rules Oxlint has
    "$cargo" run -q -p website_linter rule-data > target/rule-data.jsonl &&
    node npm/laststance-oxlint/refresh-rule-data.mjs target/rule-data.jsonl &&
    node npm/laststance-oxlint/write-rule-list.mjs
}

# A rule that runs the formatter or the React Compiler of upstream can answer some recorded cases in another way after a
# release. CLAUDE.md accepts that, so those cases move into a list, and only theirs. `push-merge.sh` checks that
accept_core_differences() {
  # Bash forgets `-e` in `$( )`
  set -e
  local core=tasks/eslint_parity/core-differences.mjs
  "$cargo" build -q -p eslint_parity --bin eslint_parity
  node "$core" --input > target/core-cases.jsonl
  "$cargo" run -q -p eslint_parity --bin eslint_parity < target/core-cases.jsonl > target/core-answers.jsonl
  node "$core" --take target/core-answers.jsonl
  # The snapshots of these rules lose the same cases
  # shellcheck disable=SC2046
  "$cargo" --config 'env.INSTA_UPDATE="always"' test -q -p oxc_linter --lib -- $(node "$core" --tests) >&2
}

if [ "$1" != "--finish" ]; then
  tag="$1"
  # `zdiff3` also shows what a conflicting place was before both sides changed it
  git -c merge.conflictStyle=zdiff3 merge --no-commit --no-ff "$tag" || true
  if ! git rev-parse -q --verify MERGE_HEAD > /dev/null; then echo "git could not start a merge of $tag" && exit 1; fi
  # This also drops new files
  git restore --source=HEAD --staged --worktree -- "${ours[@]}"
  # These files come out of the source, so their conflicts mean nothing
  for path in "${generated[@]}"; do
    git checkout HEAD -- "$path" 2>/dev/null || true
  done
  if [ -n "$(git ls-files --unmerged Cargo.lock)" ]; then git checkout --theirs Cargo.lock; git add Cargo.lock; fi
  node -e '
    const { writeFileSync } = require("node:fs");
    writeFileSync("npm/laststance-oxlint/version.json", JSON.stringify({ upstream: process.argv[1].replace("oxlint_v", ""), revision: 0 }, null, 2) + "\n");
  ' "$tag"
  npm/laststance-oxlint/check-core.sh --take
  if [ -n "$(git diff --name-only --diff-filter=U)" ]; then exit 2; fi
  regenerate_and_build || exit 2
fi

if [ -n "$(git diff --name-only --diff-filter=U)" ]; then
  echo "files with conflicts are left:" && git diff --name-only --diff-filter=U
  exit 1
fi
# Test files hold such markers on purpose, so only a file that differs from both sides counts
left=""
while IFS= read -r file; do
  if ! git diff --quiet HEAD -- "$file" && ! git diff --quiet MERGE_HEAD -- "$file"; then left+="$file"$'\n'; fi
done < <(git grep -lE '^(<<<<<<<|>>>>>>>) ' -- crates apps npm tasks)
if [ -n "$left" ]; then printf 'conflict markers are left:\n%s' "$left" && exit 1; fi
changed=$(git status --porcelain -- "${ours[@]}" "${lists[@]/#/:!}")
if [ -n "$changed" ]; then
  echo "these are not part of a merge, take them back with: git restore --source=HEAD --staged --worktree -- <file>"
  echo "$changed" && exit 1
fi
regenerate_and_build
upstream=$(node -p "require('./npm/laststance-oxlint/version.json').upstream")
# The merge must not change upstream rules, or output would differ from `oxlint`
if ! git diff --quiet "oxlint_v$upstream" -- crates/oxc_linter/src/rules crates/oxc_linter/src/rules.rs; then
  echo "crates/oxc_linter/src/rules differs from oxlint_v$upstream, take its files with:"
  echo "git restore --source=oxlint_v$upstream --staged --worktree -- crates/oxc_linter/src/rules crates/oxc_linter/src/rules.rs" && exit 1
fi
accepted=""
if ! git diff --quiet HEAD -- crates ':!crates/oxc_linter' || ! git diff --cached --quiet HEAD -- crates ':!crates/oxc_linter'; then
  accepted=$(accept_core_differences)
  echo "$accepted"
  # Both READMEs name a rule that differs now
  node npm/laststance-oxlint/write-rule-list.mjs
fi
git add -A
npm/laststance-oxlint/check-core.sh
git commit -q -m "chore: merge upstream oxlint_v$upstream" ${accepted:+-m "$accepted"}
git log --oneline -1
