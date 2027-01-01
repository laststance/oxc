#!/bin/bash
# Lets `laststance_release.yml` publish every package without a token, after the first release is on npm.
#
# npm deletes such a setting when the workflow publishes nothing within 2 days, so start a release right after it.
# The first call asks for the second factor on npmjs.com. Choose to skip it for 5 minutes there, which covers all
# packages. https://docs.npmjs.com/cli/commands/npm-trust
#
# Usage: npm login, then npm/laststance-oxlint/trust-release-workflow.sh <folder> [--dry-run]
# The folder is the same as for `stage-first-release.sh`.
set -euo pipefail

folder="$1"
shift
for package in "$folder"/binding-* "$folder/oxlint"; do
  name=$(node -p "require('$(cd "$package" && pwd)/package.json').name")
  # A second run only does what is missing
  trusted=$(npm trust list "$name" --json 2>/dev/null || true)
  if [[ "$trusted" == *laststance_release.yml* ]]; then echo "$name has it" && continue; fi
  npm trust github "$name" --file laststance_release.yml --repository laststance/oxc --environment npm --allow-publish --yes "$@"
  sleep 2
done
