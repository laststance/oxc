#!/bin/bash
# Runs cargo on a merge of upstream, in a container that sees neither a token nor `.git`.
#
# `merge-upstream.sh` calls it, and so does Claude in `laststance_follow_upstream.yml`. A build runs build scripts
# and macros of upstream. On the runner, they could read the token of Claude, or leave something behind that a later
# step starts. Here they can only change code that nothing outside of a container runs.
#   upstream-cargo.sh check -p oxlint
set -euo pipefail
cd "$(dirname "$0")/../.."

mkdir -p target/container
# The volume keeps the toolchain and the crates for the next call. The image comes without rustfmt
exec docker run --rm --interactive --user "$(id -u):$(id -g)" --env HOME=/tmp --env CARGO_TARGET_DIR=target/container --workdir /oxc \
  --volume "$PWD:/oxc:ro" --volume "$PWD/crates:/oxc/crates" --volume "$PWD/apps:/oxc/apps" --volume "$PWD/napi:/oxc/napi" \
  --volume "$PWD/tasks:/oxc/tasks" --volume "$PWD/Cargo.lock:/oxc/Cargo.lock" --volume "$PWD/target/container:/oxc/target/container" \
  --volume "$PWD/npm/oxlint/configuration_schema.json:/oxc/npm/oxlint/configuration_schema.json" \
  --volume laststance-upstream-rust:/usr/local \
  rust:1.101.0-bookworm@sha256:2c873f08f668851095c2df73442a1a3097ba696d5a3ad46b05b52b69cf6b2e19 \
  bash -c 'rustup component add rustfmt 2> /dev/null; exec cargo "$@"' cargo "$@"
