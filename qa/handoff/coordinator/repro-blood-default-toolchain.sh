#!/bin/sh
# owner: coordinator
# crate/module: crates/blood + blood/workspace.blood
# Reproduction (from worktree root, default Blood on this host is 0.0.30):
#   unset BLOOD_TOOLCHAIN
#   cargo check --workspace --all-targets --locked
# Expected: workspace pin 0.0.30 builds with the default host compiler.
set -eu
cd "$(dirname "$0")/../../.."
unset BLOOD_TOOLCHAIN || true
cargo check --workspace --all-targets --locked
