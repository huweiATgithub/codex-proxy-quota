#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

target=x86_64-unknown-linux-gnu
binary=target/$target/release/codex-proxy-quota
# 避免发布包在 Rust 错误位置中携带构建者的本地目录
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$PWD=/plugin"
cargo build --locked --release --target "$target"
"${CPR_PLUGIN:-cpr-plugin}" package --manifest plugin.json --binary "$binary" \
    --target "$target" --output-dir dist/packages
python3 tests/package.py "$binary" "$target"
