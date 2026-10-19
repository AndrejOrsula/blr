#!/usr/bin/env bash
set -euo pipefail

TOOLS_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$TOOLS_DIR/activate-emsdk.sh"

temporary="$(mktemp -d "${TMPDIR:-/tmp}/blr-emsdk-cache-fixture.XXXXXX")"
trap 'rm -rf -- "$temporary"' EXIT
sdk="$temporary/sdk"
private_cache="$temporary/private-cache"
sdk_cache="$sdk/upstream/emscripten/cache"
sdk_config="$sdk/.emscripten"
bin="$temporary/bin"
mkdir -p "$sdk/upstream/emscripten" "$sdk_cache" "$private_cache" "$bin"
: > "$sdk_config"

cat > "$sdk/emsdk_env.sh" <<'SH'
export EM_CACHE="${BLR_FIXTURE_WRONG_CACHE:?}"
export EM_CONFIG="${BLR_FIXTURE_WRONG_CONFIG:?}"
touch "${BLR_FIXTURE_ACTIVATED:?}"
export PATH="${BLR_FIXTURE_BIN:?}:$PATH"
SH
cat > "$bin/em-config" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
[[ "${1:-}" = CACHE || "${1:-}" = EM_CONFIG ]] || exit 2
if [[ "${BLR_FIXTURE_MISMATCH:-0}" = 1 ]]; then
  printf '%s\n' "${BLR_FIXTURE_WRONG_CACHE:?}"
elif [[ "$1" = EM_CONFIG ]]; then
  printf '%s\n' "${EM_CONFIG:?}"
else
  printf '%s\n' "${EM_CACHE:?}"
fi
SH
chmod +x "$bin/em-config"
export BLR_FIXTURE_BIN="$bin"
export BLR_FIXTURE_ACTIVATED="$temporary/activated"
export BLR_FIXTURE_WRONG_CACHE="$sdk_cache"
export BLR_FIXTURE_WRONG_CONFIG="$temporary/wrong-config"

unset EM_CACHE
if blr_activate_emsdk "$sdk" >/dev/null 2>&1; then
  printf 'missing isolated cache was accepted\n' >&2
  exit 1
fi
[[ ! -e "$BLR_FIXTURE_ACTIVATED" ]]
printf 'MISSING_CACHE_REJECTED_BEFORE_ACTIVATION\n'

if blr_activate_emsdk "$sdk" "$sdk_cache" >/dev/null 2>&1; then
  printf 'SDK cache was accepted as isolated cache\n' >&2
  exit 1
fi
[[ ! -e "$BLR_FIXTURE_ACTIVATED" ]]
printf 'SDK_CACHE_REJECTED_BEFORE_ACTIVATION\n'

blr_activate_emsdk "$sdk" "$private_cache" >/dev/null
[[ "$EM_CACHE" = "$private_cache" && "$BLR_EFFECTIVE_EM_CACHE" = "$private_cache" ]]
[[ "$(em-config EM_CONFIG)" = "$sdk_config" ]]
printf 'FAKE_EMSDK_CACHE_RESTORED_OK\n'

export EM_CACHE="$private_cache"
blr_activate_emsdk "$sdk" >/dev/null
[[ "$EM_CACHE" = "$private_cache" && "$BLR_EFFECTIVE_EM_CACHE" = "$private_cache" ]]
[[ "$(em-config EM_CONFIG)" = "$sdk_config" ]]
printf 'CALLER_EM_CACHE_PRESERVED_OK\n'

export BLR_FIXTURE_MISMATCH=1
export BLR_FIXTURE_WRONG_CACHE="$sdk_cache"
if blr_activate_emsdk "$sdk" "$private_cache" >/dev/null 2>&1; then
  printf 'fake em-config mismatch was accepted\n' >&2
  exit 1
fi
printf 'FAKE_EMSDK_CACHE_MISMATCH_REJECTED\n'
