#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUNDLE_WASM_DIR="${ROOT_DIR}/bundle/wasm"
BUNDLE_REG_CHATROOM="${ROOT_DIR}/bundle/registry/chatroom"
BUNDLE_REG_DEFAULT="${ROOT_DIR}/bundle/registry/default"
REGISTRY_BASE_URL="${REGISTRY_BASE_URL:-/etc/ragents/registry}"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --base-url)
      REGISTRY_BASE_URL="${2:?--base-url requires a value}"
      shift 2
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

mkdir -p "${BUNDLE_WASM_DIR}"

# 1. Build chatroom & browser WASM extensions + emit portable relative-URL static registry
"${ROOT_DIR}/scripts/build-chatroom-wasm.sh"
cp "${ROOT_DIR}/extensions/chatroom/target/wasm32-wasip2/release/ragent_chatroom_extension.wasm" "${BUNDLE_WASM_DIR}/"
cp "${ROOT_DIR}/extensions/browser/target/wasm32-wasip2/release/ragent_browser_extension.wasm" "${BUNDLE_WASM_DIR}/"
cp "${ROOT_DIR}/extensions/browser_interceptor/target/wasm32-wasip2/release/ragent_browser_interceptor.wasm" "${BUNDLE_WASM_DIR}/"

python3 "${ROOT_DIR}/scripts/publish-ext-registry.py" \
  --extensions-root "${ROOT_DIR}/extensions" \
  --out-dir "${BUNDLE_REG_CHATROOM}" \
  --base-url "${REGISTRY_BASE_URL%/}/chatroom" \
  --relative-urls

# 2. Copy standard ragents WASM extensions & registry if available in sibling ../ragents or RAGENTS_SRC_DIR
RAGENTS_DIR="${RAGENTS_SRC_DIR:-${ROOT_DIR}/../ragents}"
if [ -d "${RAGENTS_DIR}/extensions" ]; then
  ALL_BUILT=1
  for ext in authn shell file_editor image_viewer agents_md skills compaction session_history permissions; do
    wasm_file="${RAGENTS_DIR}/extensions/${ext}/target/wasm32-wasip2/release/ragent_${ext}_extension.wasm"
    if [ -f "${wasm_file}" ]; then
      cp "${wasm_file}" "${BUNDLE_WASM_DIR}/"
    else
      ALL_BUILT=0
    fi
  done
  if [ "${ALL_BUILT}" = "1" ] && [ -f "${RAGENTS_DIR}/extensions/ragents-repo.toml" ]; then
    python3 "${RAGENTS_DIR}/scripts/publish-ext-registry.py" \
      --extensions-root "${RAGENTS_DIR}/extensions" \
      --out-dir "${BUNDLE_REG_DEFAULT}" \
      --base-url "${REGISTRY_BASE_URL%/}/default" \
      --relative-urls
  fi
fi

echo "Prepared bundle WASM extensions in ${BUNDLE_WASM_DIR}:"
ls -lh "${BUNDLE_WASM_DIR}"
