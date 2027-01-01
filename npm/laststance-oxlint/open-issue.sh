#!/bin/bash
# Opens an issue about a release or a weekly run that failed, or comments on the one that is open already.
#
# `laststance_follow_upstream.yml`, `laststance_release.yml` and `laststance_report_weekly.yml` run it.
# `find-release.sh` looks for the title "<tag> was not published".
#   open-issue.sh <title> <body>
set -euo pipefail

title="$1"
body="$2"
issues=$(gh issue list --repo "$GITHUB_REPOSITORY" --state open --limit 1000 --json number,title)
number=$(jq -r --arg title "$title" 'map(select(.title == $title))[0].number // empty' <<< "$issues")
if [ -n "$number" ]; then
  gh issue comment "$number" --repo "$GITHUB_REPOSITORY" --body "$body"
else
  gh issue create --repo "$GITHUB_REPOSITORY" --title "$title" --body "$body"
fi
