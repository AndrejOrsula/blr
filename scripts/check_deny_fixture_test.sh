#!/usr/bin/env bash
# Focused argument/forwarding fixtures for the strict cargo-deny oracle.
set -euo pipefail
# The fake's output mode defaults to pass; an inherited mode would change the default cases.
unset BASH_ENV ENV CDPATH BLR_CHECK_DENY_TEST_OUTPUT

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
tmp="$(mktemp -d)"
trap 'rm -rf "${tmp}"' EXIT

fake_deny="${tmp}/cargo-deny"
cat >"${fake_deny}" <<'FAKE_DENY'
#!/usr/bin/env bash
set -euo pipefail
if [[ ${1:-} == --version ]]; then
  echo 'cargo-deny 0.22.0'
  exit 0
fi
printf '%s\n' "$@" >"${BLR_CHECK_DENY_TEST_LOG:?}"
if [[ -n ${BLR_CHECK_DENY_TEST_ENV_LOG:-} ]]; then
  printf '%s\n' "${CARGO_HOME:-}" >"${BLR_CHECK_DENY_TEST_ENV_LOG}"
fi
# cargo-deny runs `cargo metadata` in the gate's environment; replay that call so an
# ancestor `.cargo/config.toml` the gate cannot see is exercised for real.
if [[ -n ${BLR_CHECK_DENY_TEST_METADATA:-} ]]; then
  cargo metadata --format-version 1 --offline \
    --manifest-path "${BLR_CHECK_DENY_TEST_METADATA}" >/dev/null
fi
case "${BLR_CHECK_DENY_TEST_OUTPUT:-pass}" in
  pass)
    echo 'advisories ok, bans ok, licenses ok, sources ok'
    ;;
  missing-verdict)
    echo 'advisories ok, bans ok, licenses ok'
    ;;
  parse-warning)
    echo 'WARN unknown toml table in advisory record'
    echo 'advisories ok, bans ok, licenses ok, sources ok'
    ;;
  *)
    echo "unexpected fixture output mode: ${BLR_CHECK_DENY_TEST_OUTPUT}" >&2
    exit 2
    ;;
esac
FAKE_DENY
chmod +x "${fake_deny}"
printf '[package]\nname = "outside-fixture"\nversion = "0.0.0"\nedition = "2024"\n' >"${tmp}/Cargo.toml"

# The default case resolves `$HOME/.cargo`; a private HOME keeps it hermetic, since a
# fresh ARM64 runner container has no ~/.cargo.
mkdir -p "${tmp}/home/.cargo"
run_checker() {
  env -u CI -u CARGO_HOME HOME="${tmp}/home" \
    BLR_CHECK_DENY_TEST_BIN="${fake_deny}" \
    BLR_CHECK_DENY_TEST_ONLY=1 \
    BLR_CHECK_DENY_TEST_LOG="${tmp}/deny-args.txt" \
    BLR_CHECK_DENY_TEST_OUTPUT="${BLR_CHECK_DENY_TEST_OUTPUT:-pass}" \
    bash "${REPO_ROOT}/scripts/check_deny.sh" "$@"
}

run_checker
python3 - "${tmp}/deny-args.txt" <<'PY'
from pathlib import Path
import sys

actual = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
expected = ["--color", "never", "check", "advisories", "bans", "licenses", "sources"]
if actual != expected:
    raise SystemExit(f"default invocation changed: {actual!r}")
PY

run_checker --manifest-path web/bridge/Cargo.toml
python3 - "${tmp}/deny-args.txt" "${REPO_ROOT}" <<'PY'
from pathlib import Path
import sys

actual = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
root = Path(sys.argv[2])
expected = [
    "--color", "never",
    "--manifest-path", str(root / "web/bridge/Cargo.toml"),
    "--config", str(root / "deny.toml"),
    "check", "advisories", "bans", "licenses", "sources",
]
if actual != expected:
    raise SystemExit(f"standalone invocation was not forwarded with root policy: {actual!r}")
PY

expect_oracle_failure() {
  local label="$1" expected="$2" output="${tmp}/oracle-failure.txt"
  shift 2
  if BLR_CHECK_DENY_TEST_OUTPUT="${label}" run_checker --manifest-path web/bridge/Cargo.toml "$@" >"${output}" 2>&1; then
    echo "FAIL: standalone ${label} oracle fixture unexpectedly passed" >&2
    exit 1
  fi
  if ! grep -Fq -- "${expected}" "${output}"; then
    echo "FAIL: standalone ${label} oracle fixture did not report '${expected}'" >&2
    cat "${output}" >&2
    exit 1
  fi
}

expect_oracle_failure "missing-verdict" "missing 'sources ok' verdict despite exit 0"
expect_oracle_failure "parse-warning" "parser/database failure text present despite exit 0"

expect_invalid() {
  local label="$1" expected="$2"
  shift 2
  rm -f "${tmp}/deny-args.txt"
  local output="${tmp}/invalid.txt"
  if run_checker "$@" >"${output}" 2>&1; then
    echo "FAIL: ${label} unexpectedly passed" >&2
    exit 1
  fi
  if ! grep -Fq -- "${expected}" "${output}"; then
    echo "FAIL: ${label} did not report '${expected}'" >&2
    cat "${output}" >&2
    exit 1
  fi
  if [[ -e "${tmp}/deny-args.txt" ]]; then
    echo "FAIL: ${label} reached cargo-deny before validation" >&2
    exit 1
  fi
}

expect_invalid "missing manifest value" "--manifest-path requires a Cargo.toml path" --manifest-path
expect_invalid "non-manifest path" "--manifest-path must name Cargo.toml" --manifest-path scripts/check_deny.sh
expect_invalid "manifest outside checkout" "must resolve to a file inside" --manifest-path "${tmp}/Cargo.toml"
expect_invalid "unknown option" "unknown argument: --other" --other
expect_invalid "missing cargo home value" "--cargo-home requires a directory" --cargo-home
expect_invalid "duplicate cargo home" "duplicate --cargo-home" --cargo-home "${tmp}" --cargo-home "${tmp}"
expect_invalid "cargo home with injected binary" "--cargo-home cannot be combined with BLR_CHECK_DENY_TEST_BIN" --cargo-home "${tmp}"

# `--cargo-home` exercises the real resolution path, so these runs inject nothing and
# restrict PATH to the system directories (a developer's own cargo-deny must not shadow).
home_a="${tmp}/cargo-home-a"
home_b="${tmp}/cargo-home-b"
mkdir -p "${home_a}/bin" "${home_b}/bin"
cp "${fake_deny}" "${home_a}/bin/cargo-deny"
ln -s "${home_a}" "${tmp}/cargo-home-link"

run_selected() {
  local ambient="$1"
  shift
  local cargo_home_env=(-u CARGO_HOME)
  [[ -z "${ambient}" ]] || cargo_home_env=(CARGO_HOME="${ambient}")
  env -u CI -u BLR_CHECK_DENY_TEST_BIN -u BLR_CHECK_DENY_TEST_ONLY "${cargo_home_env[@]}" \
    PATH=/usr/bin:/bin \
    BLR_CHECK_DENY_TEST_LOG="${tmp}/deny-args.txt" \
    BLR_CHECK_DENY_TEST_ENV_LOG="${tmp}/deny-env.txt" \
    bash "${REPO_ROOT}/scripts/check_deny.sh" "$@"
}

expect_selected() {
  local label="$1"
  shift
  rm -f "${tmp}/deny-args.txt" "${tmp}/deny-env.txt"
  if ! "$@" >"${tmp}/selected.txt" 2>&1; then
    echo "FAIL: ${label} did not pass" >&2
    cat "${tmp}/selected.txt" >&2
    exit 1
  fi
  if [[ "$(cat "${tmp}/deny-env.txt")" != "$(cd -- "${home_a}" && pwd -P)" ]]; then
    echo "FAIL: ${label} did not export the selected Cargo home to cargo-deny" >&2
    exit 1
  fi
}

expect_selected "selected cargo home" run_selected "" --cargo-home "${home_a}"
expect_selected "agreeing ambient CARGO_HOME" run_selected "${tmp}/cargo-home-link" --cargo-home "${home_a}"

# A runner work tree below the operator's home inherits that home's Cargo config,
# including a `rustc-wrapper` that is absent from the gate's narrowed PATH. The gate runs
# Cargo from the checkout, so model the inherited layer with the selected home's own
# config, which Cargo always loads, naming a wrapper that exists nowhere. The gate must
# still pass, and so must a wrapper exported by the caller.
# A real Cargo home carries the toolchain proxies the gate's PATH resolves.
for tool in cargo rustc; do
  tool_bin="$(command -v "${tool}")" || {
    echo "FAIL: the rustc-wrapper fixture needs ${tool} on PATH" >&2
    exit 1
  }
  ln -s "${tool_bin}" "${home_a}/bin/${tool}"
done
printf '[build]\nrustc-wrapper = "blr-absent-rustc-wrapper"\n' >"${home_a}/config.toml"
mkdir -p "${tmp}/metadata-project/src"
printf '[package]\nname = "metadata-fixture"\nversion = "0.0.0"\nedition = "2024"\n\n[workspace]\n' \
  >"${tmp}/metadata-project/Cargo.toml"
: >"${tmp}/metadata-project/src/lib.rs"
# $1 is the rustc wrapper the caller exports (empty: none), so each case is isolated
# from the wrapper of whoever runs this fixture.
run_metadata() {
  local wrapper="$1"
  shift
  (
    unset RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER
    [[ -z "${wrapper}" ]] || export RUSTC_WRAPPER="${wrapper}" RUSTC_WORKSPACE_WRAPPER="${wrapper}"
    BLR_CHECK_DENY_TEST_METADATA="${tmp}/metadata-project/Cargo.toml" run_selected "" "$@"
  )
}
expect_selected "Cargo config rustc-wrapper" run_metadata "" --cargo-home "${home_a}"
expect_selected "ambient rustc wrappers" run_metadata blr-absent-rustc-wrapper --cargo-home "${home_a}"
rm "${home_a}/config.toml" "${home_a}/bin/cargo" "${home_a}/bin/rustc"

expect_rejected() {
  local label="$1" expected="$2"
  shift 2
  rm -f "${tmp}/deny-args.txt"
  if "$@" >"${tmp}/rejected.txt" 2>&1; then
    echo "FAIL: ${label} unexpectedly passed" >&2
    exit 1
  fi
  if ! grep -Fq -- "${expected}" "${tmp}/rejected.txt"; then
    echo "FAIL: ${label} did not report '${expected}'" >&2
    cat "${tmp}/rejected.txt" >&2
    exit 1
  fi
  if [[ -e "${tmp}/deny-args.txt" ]]; then
    echo "FAIL: ${label} reached cargo-deny" >&2
    exit 1
  fi
}

expect_rejected "disagreeing ambient CARGO_HOME" "disagrees with --cargo-home" \
  run_selected "${home_b}" --cargo-home "${home_a}"
expect_rejected "cargo home is not a directory" "--cargo-home is not a directory" \
  run_selected "" --cargo-home "${tmp}/absent"
expect_rejected "selected home without cargo-deny" "exact cargo-deny executable is missing" \
  run_selected "" --cargo-home "${home_b}"
ln -s "${home_a}/bin/cargo-deny" "${home_b}/bin/cargo-deny"
expect_rejected "cargo-deny resolving outside the selected home" "resolves outside the approved cargo home bin directory" \
  run_selected "" --cargo-home "${home_b}"

echo "cargo-deny argument fixtures: PASS"
