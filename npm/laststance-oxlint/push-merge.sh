#!/bin/bash
# Pushes a finished merge to `upstream/<tag>`, where the checks and `take-merge.sh` find it. Prints its commit.
#
# `laststance_follow_upstream.yml` runs it in a job of its own, because it can write to the repository. The merge
# comes as a bundle from a job without that right. Nothing of it runs here, Git only compares it. Claude can have
# made it, and its own word is not proof. If the merge accepted more new differences from ESLint than CLAUDE.md allows,
# it pushes the branch and fails.
#   push-merge.sh <tag> <bundle>
set -euo pipefail

tag="$1"
git fetch --quiet "$2" HEAD
commit=$(git rev-parse FETCH_HEAD)
# `merge-upstream.sh` writes the lists in both again, and a test compares them with the linter
lists=(.github/README.md npm/laststance-oxlint/README.md)
refuse() {
  echo "::error::$1" >&2
  exit 1
}

if [ "$(git rev-parse --quiet --verify "$commit^2")" != "$(git rev-parse "$tag^{commit}")" ]; then refuse "the commit is no merge of $tag"; fi
if ! git merge-base --is-ancestor "$commit^1" HEAD; then refuse "the merge is not based on this branch"; fi
# Or output would differ from `oxlint`
git diff --exit-code "$tag" "$commit" -- crates/oxc_linter/src/rules crates/oxc_linter/src/rules.rs >&2 || refuse "the merge changed rules of upstream"
# The list of cases that differ because of a core crate, and the cases and snapshots of the rules that run one
core=()
while IFS= read -r file; do core+=("$file"); done < <(node tasks/eslint_parity/core-differences.mjs --files)
# What runs with a token, what tells an agent how to merge, and what the checks compare with
git diff --exit-code "$commit^1" "$commit" -- .github CLAUDE.md crates/oxc_linter/src/eslint_parity/AGENTS.md npm/laststance-oxlint .agents/skills/laststance-oxlint .claude/skills/laststance-oxlint \
  ':!npm/laststance-oxlint/version.json' "${lists[@]/#/:!}" \
  crates/oxc_linter/src/eslint_parity/cases crates/oxc_linter/src/eslint_parity/snapshots \
  tasks/eslint_parity ':!tasks/eslint_parity/src' ':!tasks/eslint_parity/fuzz' ':!tasks/eslint_parity/Cargo.toml' "${core[@]/#/:!}" >&2 || refuse "the merge changed files that it has to leave alone"
# A recorded case may only go into the list, and never change or come back out of it
added=$(git diff --numstat "$commit^1" "$commit" -- "${core[@]}" ':!*.snap' ':!*.json' | awk '{ sum += $1 } END { print sum + 0 }')
if [ "$added" != 0 ]; then refuse "the merge changed a recorded case"; fi
list=tasks/eslint_parity/core-differences.json
growth=0
grown=$(node tasks/eslint_parity/core-differences.mjs --growth "$(git show "$commit^1:$list")" "$(git show "$commit:$list")") || growth=$?
if [ "$growth" != 0 ] && [ "$growth" != 3 ]; then refuse "the merge changed the list of accepted cases"; fi

around_lists() { git show "$1" | sed -e '/<!-- rules:start/,/<!-- rules:end/d' -e '/<!-- differences:start/,/<!-- differences:end/d'; }
for readme in "${lists[@]}"; do
  diff <(around_lists "$commit^1:$readme") <(around_lists "$commit:$readme") >&2 || refuse "the merge changed $readme outside of the lists"
done

# An attempt before this one can have left the branch
git push --quiet --force origin "$commit:refs/heads/upstream/$tag"
# The branch is there for the owner to look at, and the issue of the workflow gets the numbers
if [ "$growth" = 3 ]; then
  { echo "reason<<END_OF_REASON" && echo "$grown" && echo END_OF_REASON; } >> "${GITHUB_OUTPUT:-/dev/null}"
  echo "$grown" >&2
  refuse "too many recorded cases have another answer, and CLAUDE.md leaves that to the owner"
fi
echo "$commit"
