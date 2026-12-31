#!/bin/sh
# Release build with the start-up snapshot embedded. Usage: tools/build.sh [profile]
# Windows: run it in Git Bash.
set -e
cd "$(dirname "$0")/.."
# Libraries come from the usual cargo folder, or from .cargo-home in the project when that is there.
if [ -z "$CARGO_HOME" ] && [ -d .cargo-home ]; then export CARGO_HOME="$PWD/.cargo-home"; fi
P="${1:-release}"
[ -f crates/rl-engine/snapshot.bin ] || : > crates/rl-engine/snapshot.bin
cargo run --locked -q --profile "$P" -p rl-engine --example snapshot -- crates/rl-engine/snapshot.bin
cargo build --locked --profile "$P" -p rlight
