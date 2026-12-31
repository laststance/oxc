#!/bin/bash
# Moves the branch of this fork to a merge that passed every check, then starts the release.
#
# `laststance_follow_upstream.yml` runs it. A second run after a failure continues where the first stopped.
#   take-merge.sh <tag> <commit> <branch>
set -euo pipefail

tag="$1"
commit="$2"
branch="$3"
git fetch --quiet origin "refs/heads/$branch"
if git merge-base --is-ancestor "$commit" FETCH_HEAD; then
  echo "$branch has the merge already"
elif git merge-base --is-ancestor FETCH_HEAD "$commit"; then
  git push origin "$commit:refs/heads/$branch"
else
  # Nobody checked the merge together with the new commits, so the next scheduled run merges again
  echo "::warning::$branch moved on during the checks. The next run tries $tag again."
  exit 0
fi
# If the branch moves on before the release starts, the release has the new commits too, and checks what it publishes
gh workflow run laststance_release.yml --repo "$GITHUB_REPOSITORY" --ref "$branch" -f publish=true
