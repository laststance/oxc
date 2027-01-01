#!/bin/bash
# Puts the first release of every package on npm as a staged version, which nobody can install yet.
#
# Trusted publishing only works for a package that npm has already, so a person has to publish the first
# versions. `npm stage publish` asks for no second factor. The owner then approves all packages in one go on
# npmjs.com, the bindings together with the main package, so nobody can install one without the other.
# https://docs.npmjs.com/staged-publishing
#
# Usage: npm login, then npm/laststance-oxlint/stage-first-release.sh <folder> [--dry-run]
# The folder is the artifact `npm-packages` of a run of `laststance_release.yml` whose checks passed.
set -euo pipefail

folder="$1"
shift
packages=("$folder"/binding-* "$folder/oxlint")
expected=$(node -p "require('$(cd "$(dirname "$0")/../.." && pwd)/npm/oxlint/package.json').napi.targets.length + 1")
if [ "${#packages[@]}" -ne "$expected" ]; then echo "expected $expected packages, found ${#packages[@]}" >&2 && exit 1; fi

for package in "${packages[@]}"; do
  name=$(node -p "require('$(cd "$package" && pwd)/package.json').name")
  version=$(node -p "require('$(cd "$package" && pwd)/package.json').version")
  if [ "$(npm view "$name@$version" version 2>/dev/null)" = "$version" ]; then echo "$name@$version is on npm" && continue; fi
  echo "staging $name@$version"
  (cd "$package" && npm stage publish --access public "$@")
done
