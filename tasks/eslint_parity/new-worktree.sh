#!/bin/bash
# Makes a separate checkout for one worker, with everything the comparison needs.
# Usage: tasks/eslint_parity/new-worktree.sh <name> [<branch> <commit to start from>]. Run it from the main checkout.
#   Without the last two, the branch is port/<name> and starts from the commit of the main checkout.
set -euo pipefail

name="$1"
root="$(cd "$(dirname "$0")/../.." && pwd)"
place="$(dirname "$root")/oxc-worktrees/$name"

git -C "$root" worktree add -q -b "${2:-port/$name}" "$place" "${3:-HEAD}"
tools="$place/tasks/eslint_parity"
# Workers only read these two
ln -s "$root/tasks/eslint_parity/originals" "$tools/originals"
ln -s "$root/tasks/eslint_parity/node_modules" "$tools/node_modules"
# `cp -c` shares disk blocks until a file changes, so each worker gets its own copy for free
mkdir -p "$tools/out"
cp -Rc "$root/tasks/eslint_parity/out/cases" "$root/tasks/eslint_parity/out/expected" "$tools/out/"
mkdir -p "$place/target"
cp -Rc "$root/target/debug" "$place/target/debug"
echo "$place"
