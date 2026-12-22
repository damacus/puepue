#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.swamp/puepue-target"
export CARGO_BUILD_BUILD_DIR="$PWD/.swamp/puepue-build"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
(
  cd extensions/puepue
  cargo fmt --check
  cargo clippy --locked --release --all-targets -- -D warnings
  cargo test --locked --release
  cargo build --locked --release
)
deno fmt --check --no-editorconfig --use-tabs --indent-width=4 extensions
deno lint extensions
deno check --frozen --node-modules-dir=none extensions/behaviors/puepue.ts
deno test --frozen --node-modules-dir=none -A extensions/puepue/
