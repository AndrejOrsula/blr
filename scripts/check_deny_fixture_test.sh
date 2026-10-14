#!/usr/bin/env bash
# Focused argument/forwarding fixtures for the strict cargo-deny oracle.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
tmp="$(mktemp -d)"
trap 'rm -rf "${tmp}"' EXIT

fake_deny="${tmp}/cargo-deny"
cat >"${fake_deny}" <<'FAKE_DENY'
#!/usr/bin/env bash
set -euo pipefail
if [[ ${1:-} == --version ]]; then
  echo 'cargo-deny 0.20.2'
  exit 0
fi
printf '%s\n' "$@" >"${BLR_CHECK_DENY_TEST_LOG:?}"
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

run_checker() {
  env -u CI -u CARGO_HOME \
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
  if ! rg -Fq -- "${expected}" "${output}"; then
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
  if ! rg -Fq -- "${expected}" "${output}"; then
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

echo "cargo-deny argument fixtures: PASS"
