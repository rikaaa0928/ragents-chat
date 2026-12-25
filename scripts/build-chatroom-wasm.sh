#!/bin/sh
set -eu

project_dir=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)

# Enforce line-limits.toml via standalone std-only build.rs (no workspace deps needed in CI)
tmp_checker=$(mktemp "${TMPDIR:-/tmp}/line_limits_check.XXXXXX")
trap 'rm -f "$tmp_checker"' EXIT
rustc --edition 2021 "$project_dir/crates/chatroom-server/build.rs" -o "$tmp_checker"
CARGO_MANIFEST_DIR="$project_dir/crates/chatroom-server" "$tmp_checker" >/dev/null

cargo build \
    --manifest-path "$project_dir/extensions/chatroom/Cargo.toml" \
    --target wasm32-wasip2 \
    --release

cargo build \
    --manifest-path "$project_dir/extensions/browser/Cargo.toml" \
    --target wasm32-wasip2 \
    --release

cargo build \
    --manifest-path "$project_dir/extensions/browser_interceptor/Cargo.toml" \
    --target wasm32-wasip2 \
    --release

echo "$project_dir/extensions/chatroom/target/wasm32-wasip2/release/ragent_chatroom_extension.wasm"
echo "$project_dir/extensions/browser/target/wasm32-wasip2/release/ragent_browser_extension.wasm"
echo "$project_dir/extensions/browser_interceptor/target/wasm32-wasip2/release/ragent_browser_interceptor.wasm"
