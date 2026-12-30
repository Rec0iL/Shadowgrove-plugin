#!/usr/bin/env bash
# Everything to pass before a release: format, clippy natively and for wasm, the tests, the build.
# Natively and for wasm go side by side: each has a target folder of its own.
set -euo pipefail
cd "$(dirname "$0")/.."
rustup=$(command -v rustup || echo "$HOME/.cargo/bin/rustup")
if [ -x "$rustup" ]; then
    PATH="$(dirname "$("$rustup" which --toolchain stable rustc)"):$PATH"
    export PATH RUSTUP_TOOLCHAIN=stable
fi
local_api=()
[ -f local-api.toml ] && local_api=(--config local-api.toml)
cargo fmt --check
(
    cargo clippy ${local_api[@]+"${local_api[@]}"} --target wasm32-wasip2 --target-dir target/plugin -- -D warnings
    scripts/build.sh
) &
wasm=$!
cargo clippy ${local_api[@]+"${local_api[@]}"} --all-targets -- -D warnings
cargo test ${local_api[@]+"${local_api[@]}"}
wait "$wasm"
