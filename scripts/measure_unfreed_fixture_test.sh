#!/usr/bin/env bash
# Parser and output-path regressions. No Blender, cargo build, or measurement runs.
set -euo pipefail
unset BASH_ENV ENV CDPATH

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
FIXTURE_ROOT=$(mktemp -d "${TMPDIR:-/tmp}/blr-measure-unfreed-fixture.XXXXXX")
trap 'rm -rf -- "$FIXTURE_ROOT"' EXIT
# shellcheck source=./scripts/measure_unfreed_output.lib.sh
source "${SCRIPT_DIR}/measure_unfreed_output.lib.sh"

# Every workload prints its exact completion marker after its core operation; a run without it
# did not complete, so a missing guarded-allocator report is not evidence of zero.
MARKER='PROBE_OK mode=fixture reps=1'
expect_parse() {
  local name=$1 expected_status=$2 expected=$3 input=$4 actual status
  if actual=$(printf '%s\n' "$input" | LC_ALL=C awk -v marker="$MARKER" -f "${SCRIPT_DIR}/measure_unfreed_parse.awk" 2>"${FIXTURE_ROOT}/${name}.stderr"); then
    status=0
  else
    status=$?
  fi
  [[ "$status" == "$expected_status" ]] || {
    printf '%s: expected parser status %s, got %s\n' "$name" "$expected_status" "$status" >&2
    return 1
  }
  [[ "$actual" == "$expected" ]] || {
    printf '%s: expected parser output <%s>, got <%s>\n' "$name" "$expected" "$actual" >&2
    return 1
  }
}

expect_parse normal 0 '12 1572864' "$MARKER"$'\n''Not freed memory blocks: 12, total unfreed memory 1.50 MB'
expect_parse error-prefix 0 '0 0' "$MARKER"$'\n''Error: Not freed memory blocks: 0, total unfreed memory 0 MB'
expect_parse completed-no-report 0 '0 0' "$MARKER"$'\n''ordinary process shutdown output'
expect_parse truncated 2 '' "$MARKER"$'\n''Error: Not freed memory blocks:'
expect_parse malformed 2 '' "$MARKER"$'\n''Not freed memory blocks: twelve, total unfreed memory 1.2 MB'

# A run that died before its completion marker has no report, which must not read as zero
# leaks. A report without the marker, or a different workload's marker, is not a completed run.
expect_died() {
  local name=$1 input=$2
  expect_parse "$name" 3 '' "$input"
  grep -Fq 'ERROR: workload completion marker missing' "${FIXTURE_ROOT}/${name}.stderr" || {
    printf '%s: parser did not report the missing completion marker\n' "$name" >&2
    cat "${FIXTURE_ROOT}/${name}.stderr" >&2
    return 1
  }
}
expect_died died-before-completion 'partial workload output before a crash'
expect_died died-empty-log ''
expect_died report-without-marker 'Not freed memory blocks: 12, total unfreed memory 1.50 MB'
expect_died other-workload-marker 'PROBE_OK mode=fixture reps=10'
if actual=$(printf '%s\n' "$MARKER" | LC_ALL=C awk -f "${SCRIPT_DIR}/measure_unfreed_parse.awk" 2>"${FIXTURE_ROOT}/no-marker-argument.stderr"); then
  printf 'parser without a completion marker argument unexpectedly succeeded: <%s>\n' "$actual" >&2
  exit 1
else
  status=$?
  [[ "$status" == 2 && -z "$actual" ]] || {
    printf 'parser without a completion marker argument: expected status 2, got %s <%s>\n' "$status" "$actual" >&2
    exit 1
  }
fi

# mawk parses decimal strings using the active decimal separator. Exercise the C-locale pin under
# a comma-decimal locale when both are installed, using mawk even if another awk is the default.
mawk_bin=$(type -P mawk || true)
comma_locale=''
if [[ -n "$mawk_bin" ]]; then
  while IFS= read -r candidate; do
    decimal_point=$(LC_ALL="$candidate" locale decimal_point 2>/dev/null || true)
    if [[ "$decimal_point" == ',' ]]; then
      comma_locale=$candidate
      break
    fi
  done < <(locale -a)
fi
if [[ -n "$mawk_bin" && -n "$comma_locale" ]]; then
  mawk_bin_dir="${FIXTURE_ROOT}/mawk-bin"
  mkdir -- "$mawk_bin_dir"
  ln -s -- "$mawk_bin" "${mawk_bin_dir}/awk"
  PATH="${mawk_bin_dir}:${PATH}" LC_ALL="$comma_locale" \
    expect_parse comma-decimal-locale 0 '12 1572864' \
      "$MARKER"$'\n''Not freed memory blocks: 12, total unfreed memory 1.50 MB'
  printf 'measurement comma-decimal regression: PASS (%s via mawk)\n' "$comma_locale"
else
  printf '%s\n' 'measurement comma-decimal regression: SKIP (no mawk and comma-decimal locale pair)'
fi

if printf '%s\n' "$MARKER" 'Not freed memory blocks: 1, total unfreed memory 1 MB' \
  'Not freed memory blocks: 1, total unfreed memory 1 MB' |
  LC_ALL=C awk -v marker="$MARKER" -f "${SCRIPT_DIR}/measure_unfreed_parse.awk" >"${FIXTURE_ROOT}/multiple.stdout" 2>"${FIXTURE_ROOT}/multiple.stderr"; then
  printf 'multiple reports unexpectedly parsed\n' >&2
  exit 1
else
  status=$?
  [[ "$status" == 2 && ! -s "${FIXTURE_ROOT}/multiple.stdout" ]]
fi

repo_root="${FIXTURE_ROOT}/repo"
mkdir -- "$repo_root"
invoked_file="${FIXTURE_ROOT}/fake-command-invoked"
fake_measurement() {
  local output
  output=$(blr_mem01_prepare_output "$repo_root" "$1") || return $?
  : >"$invoked_file"
  printf '%s\n' 'new fake evidence' >"${output}/probe.log"
}

# Existing output reproduces the old fixed-filename truncation hazard.
existing="${FIXTURE_ROOT}/existing"
mkdir -- "$existing"
printf '%s\n' 'caller evidence' >"${existing}/probe.log"
if fake_measurement "$existing"; then
  printf 'existing output was accepted\n' >&2
  exit 1
fi
[[ "$(<"${existing}/probe.log")" == 'caller evidence' && ! -e "$invoked_file" ]]

# A symlink output and a symlinked parent cannot redirect writes.
symlink_target="${FIXTURE_ROOT}/symlink-target"
symlink_output="${FIXTURE_ROOT}/symlink-output"
mkdir -- "$symlink_target"
printf '%s\n' 'symlink evidence' >"${symlink_target}/probe.log"
ln -s -- "$symlink_target" "$symlink_output"
if fake_measurement "$symlink_output"; then
  printf 'symlink output was accepted\n' >&2
  exit 1
fi
[[ -L "$symlink_output" && "$(<"${symlink_target}/probe.log")" == 'symlink evidence' ]]

repo_alias="${FIXTURE_ROOT}/repo-alias"
ln -s -- "$repo_root" "$repo_alias"
if fake_measurement "${repo_alias}/new-output"; then
  printf 'repository output through symlinked parent was accepted\n' >&2
  exit 1
fi
[[ ! -e "${repo_root}/new-output" && ! -e "$invoked_file" ]]
if fake_measurement "${repo_root}/new-output"; then
  printf 'repository output was accepted\n' >&2
  exit 1
fi
[[ ! -e "${repo_root}/new-output" ]]

# A fresh directory succeeds and the fake command leaves verifiable evidence.
safe_output="${FIXTURE_ROOT}/safe-output"
fake_measurement "$safe_output"
[[ -d "$safe_output" && -s "${safe_output}/probe.log" && -e "$invoked_file" ]]

# Lock preparation must seed the root lock, run metadata offline, reject registry
# drift and duplicate entries, preserve Cargo exit codes, and leave the root lock
# untouched. Both Cargo commands are mocked.
lock_root="${FIXTURE_ROOT}/root.lock"
lock_manifest="${FIXTURE_ROOT}/probe/Cargo.toml"
fake_bin="${FIXTURE_ROOT}/bin"
mkdir -p "$(dirname -- "$lock_manifest")" "$fake_bin"
cat >"$lock_root" <<'EOF'
version = 4

[[package]]
name = "root-dep"
version = "1.2.3"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "root-checksum"
EOF
cat >"$lock_manifest" <<EOF
[package]
name = "probe"
version = "0.0.0"
EOF
cat >"${fake_bin}/cargo" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
case "$1" in
  metadata)
    [[ "$2" == --offline && "$3" == --format-version && "$4" == 1 ]] || exit 90
    [[ "$5" == --manifest-path ]] || exit 91
    manifest=$6
    lock="$(dirname -- "$manifest")/Cargo.lock"
    case "${FAKE_CARGO_MODE:-ok}" in
      ok)
        cat >>"$lock" <<'LOCK'

[[package]]
name = "blr_mem_probe"
version = "0.0.0"
LOCK
        ;;
      drift)
        sed -i 's/root-checksum/drifted-checksum/' "$lock"
        ;;
      duplicate)
        cat >>"$lock" <<'LOCK'

[[package]]
name = "root-dep"
version = "1.2.3"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "root-checksum"
LOCK
        ;;
      metadata-fail)
        printf '%s\n' 'cargo metadata diagnostic preserved' >&2
        exit 37
        ;;
      *) exit 92 ;;
    esac
    printf '%s\n' 'metadata mocked' >>"${FAKE_CARGO_LOG}"
    ;;
  build)
    [[ "$2" == --locked && "$3" == --offline && "$4" == --manifest-path && -n "$5" ]] || exit 93
    if [[ "${FAKE_CARGO_MODE:-ok}" == build-fail ]]; then
      printf '%s\n' 'cargo build diagnostic preserved' >&2
      exit 37
    fi
    printf '%s\n' 'build mocked' >>"${FAKE_CARGO_LOG}"
    ;;
  *) exit 94 ;;
esac
EOF
chmod +x "${fake_bin}/cargo"
export FAKE_CARGO_LOG="${FIXTURE_ROOT}/cargo.log"
export PATH="${fake_bin}:${PATH}"
LOCK_PYTHON="${PYO3_PYTHON:-}"
if [[ -n "$LOCK_PYTHON" ]] && ! "$LOCK_PYTHON" -c 'import tomllib' >/dev/null 2>&1; then
  LOCK_PYTHON=""
fi
if [[ -z "$LOCK_PYTHON" ]]; then
  for candidate in python3.13 python3.12 python3.11; do
    if command -v "$candidate" >/dev/null 2>&1; then
      candidate_path=$(command -v "$candidate")
      if "$candidate_path" -c 'import tomllib' >/dev/null 2>&1; then
        LOCK_PYTHON=$candidate_path
        break
      fi
    fi
  done
fi
[[ -n "$LOCK_PYTHON" ]] || {
  printf 'no existing Python with tomllib available for lock fixtures\n' >&2
  exit 1
}
printf 'MEM-01 lock fixture Python: %s (%s)\n' "$LOCK_PYTHON" "$("$LOCK_PYTHON" --version 2>&1)"

cp -- "$lock_root" "${FIXTURE_ROOT}/root.before"
FAKE_CARGO_MODE=ok "$LOCK_PYTHON" "${SCRIPT_DIR}/measure_unfreed_lock.py" prepare "$lock_root" "$lock_manifest"
cmp -- "$lock_root" "${FIXTURE_ROOT}/root.before"
[[ -s "${FIXTURE_ROOT}/cargo.log" ]]
FAKE_CARGO_MODE=ok "$LOCK_PYTHON" "${SCRIPT_DIR}/measure_unfreed_lock.py" build "$lock_manifest"
[[ "$(<"${FIXTURE_ROOT}/cargo.log")" == $'metadata mocked\nbuild mocked' ]]

for failure_mode in drift duplicate; do
  cp -- "$lock_root" "${FIXTURE_ROOT}/root.before-${failure_mode}"
  rm -- "$(dirname -- "$lock_manifest")/Cargo.lock"
  if FAKE_CARGO_MODE="$failure_mode" "$LOCK_PYTHON" "${SCRIPT_DIR}/measure_unfreed_lock.py" prepare "$lock_root" "$lock_manifest"; then
    printf 'registry %s unexpectedly accepted\n' "$failure_mode" >&2
    exit 1
  fi
  cmp -- "$lock_root" "${FIXTURE_ROOT}/root.before-${failure_mode}"
done

rm -- "$(dirname -- "$lock_manifest")/Cargo.lock"
if FAKE_CARGO_MODE=metadata-fail "$LOCK_PYTHON" "${SCRIPT_DIR}/measure_unfreed_lock.py" prepare "$lock_root" "$lock_manifest"; then
  printf 'Cargo metadata failure unexpectedly succeeded\n' >&2
  exit 1
else
  status=$?
  [[ "$status" == 37 ]] || {
    printf 'Cargo metadata exit 37 was reported as %s\n' "$status" >&2
    exit 1
  }
fi
if FAKE_CARGO_MODE=build-fail "$LOCK_PYTHON" "${SCRIPT_DIR}/measure_unfreed_lock.py" build "$lock_manifest"; then
  printf 'Cargo build failure unexpectedly succeeded\n' >&2
  exit 1
else
  status=$?
  [[ "$status" == 37 ]] || {
    printf 'Cargo build exit 37 was reported as %s\n' "$status" >&2
    exit 1
  }
fi

# Exclusive seeding rejects pre-existing files and symlinks without following them.
seed_manifest="${FIXTURE_ROOT}/existing-lock/Cargo.toml"
mkdir -p "$(dirname -- "$seed_manifest")"
printf '%s\n' '[package]' 'name = "probe"' 'version = "0.0.0"' >"$seed_manifest"
printf '%s\n' 'preserve existing lock' >"$(dirname -- "$seed_manifest")/Cargo.lock"
if "$LOCK_PYTHON" "${SCRIPT_DIR}/measure_unfreed_lock.py" prepare "$lock_root" "$seed_manifest"; then
  printf 'pre-existing probe lock unexpectedly accepted\n' >&2
  exit 1
fi
[[ "$(<"$(dirname -- "$seed_manifest")/Cargo.lock")" == 'preserve existing lock' ]]

link_manifest="${FIXTURE_ROOT}/linked-lock/Cargo.toml"
mkdir -p "$(dirname -- "$link_manifest")"
printf '%s\n' '[package]' 'name = "probe"' 'version = "0.0.0"' >"$link_manifest"
link_target="${FIXTURE_ROOT}/lock-target"
printf '%s\n' 'preserve symlink target' >"$link_target"
ln -s -- "$link_target" "$(dirname -- "$link_manifest")/Cargo.lock"
if "$LOCK_PYTHON" "${SCRIPT_DIR}/measure_unfreed_lock.py" prepare "$lock_root" "$link_manifest"; then
  printf 'symlink probe lock unexpectedly accepted\n' >&2
  exit 1
fi
[[ -L "$(dirname -- "$link_manifest")/Cargo.lock" && "$(<"$link_target")" == 'preserve symlink target' ]]

printf '%s\n' 'measure_unfreed parser/path fixtures: PASS'
