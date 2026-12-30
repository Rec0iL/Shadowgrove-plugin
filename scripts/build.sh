#!/usr/bin/env bash
# Builds the Meshgrove plugin: target/plugin/shadowgrove.wasm
#
# Needs `rustup target add wasm32-wasip2` once. A distribution's Rust (Fedora's /usr/bin/cargo)
# often comes first in PATH and has no wasm targets, so rustup's stable toolchain is used.
set -euo pipefail
cd "$(dirname "$0")/.."
rustup=$(command -v rustup || echo "$HOME/.cargo/bin/rustup")
if [ -x "$rustup" ]; then
    PATH="$(dirname "$("$rustup" which --toolchain stable rustc)"):$PATH"
    export PATH RUSTUP_TOOLCHAIN=stable
fi
# A local checkout of the plugin API, while the Meshgrove version that has it is not released.
local_api=()
[ -f local-api.toml ] && local_api=(--config local-api.toml)
# No paths of this computer in a file that is handed on.
export RUSTFLAGS="--remap-path-prefix=$HOME=~"
cargo build ${local_api[@]+"${local_api[@]}"} --release --target wasm32-wasip2 --target-dir target/plugin
cp target/plugin/wasm32-wasip2/release/shadowgrove_plugin.wasm target/plugin/shadowgrove.wasm
ls -l target/plugin/shadowgrove.wasm
