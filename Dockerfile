# syntax=docker/dockerfile:1@sha256:ecfaec9ed6d810b56388c508f4121597bfbba70d41a6dfeee4d8cad5f295fc32
# check=skip=FromPlatformFlagConstDisallowed
# Blender's linux_x64 library is amd64-only; keep the explicit platform pin.
#
# Re-pinning the apt snapshots. The Ubuntu snapshot date and its exact apt versions are shared by
# this file and `crates/blr_sys/tools/Dockerfile.blr`; the Debian snapshot and its versions live in
# `.docker/Dockerfile.wheel`; `crates/blr/tests/tooling_contract.rs` pins all of them
# (`UBUNTU_SNAPSHOT`, `DEBIAN_SNAPSHOT` and the package strings). Dependabot moves only the base
# image digests, so a security upload reaches the images only through the advisory
# `snapshot-security` job, which fails when a newer `-security` pocket supersedes a pinned
# version. To adopt one:
#   1. Pick a snapshot that serves the fixed versions in every pocket the stages use; prefer an
#      exact import time over a round one, since the CDN can serve a run that is still importing.
#   2. Move the date and every superseded exact pin together in all three Dockerfiles, resolving
#      each stage's full pinned set with `apt-get install -s` at that snapshot.
#   3. Update the constants and package strings in `tooling_contract.rs`; run
#      `cargo test -p blr --test tooling_contract`.
#   4. Build every stage. Each final stage fails if the CA bundle still trusts a distrusted root
#      (the G3 check below), and the images overwrite every `certifi/cacert.pem` with that bundle.

### Stage 1: build the Blender 5.2 `bpy` Python module from source.
# Compile the module from the same pinned source tag as the RNA schema, independent of
# external wheel availability. The toolchain (Ubuntu 24.04 + gcc-14 + Blender's
# authoritative Debian build-dep list) mirrors the proven
# `crates/blr_sys/tools/Dockerfile.blr` recipe.
# hadolint ignore=DL3029
FROM --platform=linux/amd64 ubuntu:24.04@sha256:68ee22004a9109b44973313b02ff7b1de250f1de0f5ecb628d73f579aaff33ac AS bpy-build
ENV DEBIAN_FRONTEND=noninteractive
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
# The pinned Ubuntu base has no CA bundle. Bootstrap the CA package from the signed HTTP archive's
# `noble` release pocket, whose versions never change, so only the TLS connection to the fixed
# HTTPS snapshot relies on it; apt's keyring check protects package integrity. The snapshot then
# serves every remaining package fetch and upgrades both bootstrap packages to its pinned versions.
RUN set -eux; \
    test "$(dpkg --print-architecture)" = amd64; \
    rm -f /etc/apt/sources.list /etc/apt/sources.list.d/*.sources; \
    printf '%s\n' \
      'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] http://archive.ubuntu.com/ubuntu noble main restricted universe multiverse' \
      > /etc/apt/sources.list.d/blr-ubuntu-ca-bootstrap.list \
    && apt-get update -o Acquire::Retries=8 -o Acquire::AllowInsecureRepositories=false \
      -o Acquire::AllowDowngradeToInsecureRepositories=false \
    && apt-get install -o Acquire::Retries=8 -y --no-install-recommends \
      ca-certificates=20240203 \
    && update-ca-certificates \
    && rm -f /etc/apt/sources.list.d/blr-ubuntu-ca-bootstrap.list \
    && printf '%s\n' \
      'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://snapshot.ubuntu.com/ubuntu/20261108T000000Z noble main restricted universe multiverse' \
      'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://snapshot.ubuntu.com/ubuntu/20261108T000000Z noble-updates main restricted universe multiverse' \
      'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://snapshot.ubuntu.com/ubuntu/20261108T000000Z noble-security main restricted universe multiverse' \
      > /etc/apt/sources.list.d/blr-ubuntu-snapshot.list \
    && apt-get update -o Acquire::Retries=8 -o Acquire::AllowInsecureRepositories=false \
      -o Acquire::AllowDowngradeToInsecureRepositories=false \
    && apt-get install -o Acquire::Retries=8 -y --no-install-recommends \
      gcc-14=14.2.0-4ubuntu2~24.04.1 g++-14=14.2.0-4ubuntu2~24.04.1 \
      build-essential=12.10ubuntu1 cmake=3.28.3-1build7 ninja-build=1.11.1-2 \
      make=4.3-4.1build2 git=1:2.43.0-1ubuntu7.4 git-lfs=3.4.1-1ubuntu0.4 \
      python3=3.12.3-0ubuntu2.1 ca-certificates=20260816ubuntu0.24.04.2 \
      openssl=3.0.13-0ubuntu3.16 \
      libx11-dev=2:1.8.7-1ubuntu0.1 libxxf86vm-dev=1:1.1.4-1build4 \
      libxcursor-dev=1:1.2.1-1build1 libxi-dev=2:1.8.1-1build1 \
      libxrandr-dev=2:1.5.2-2build1 libxinerama-dev=2:1.1.4-3build1 \
      libxkbcommon-dev=1.6.0-1build1 libwayland-dev=1.22.0-2.1build1 \
      libdecor-0-dev=0.2.2-1build2 wayland-protocols=1.45-1~ubuntu0.24.04.2 \
      libdbus-1-dev=1.14.10-4ubuntu4.1 libgl-dev=1.7.0-1build1 \
      libegl-dev=1.7.0-1build1 libsm6=2:1.2.3-1build3 libice6=2:1.0.10-1build3 \
    && apt-get clean \
    && rm -rf /var/lib/apt/lists/*
# The trust store must not carry `emSign ECC Root CA - G3`, distrusted after eight eMudhra
# intermediate keys were compromised (LP #2171507, GHSA-6q48-6c7w-9gw2). Every bundled
# certificate is checked by its SHA-256 fingerprint and subject.
RUN set -eu; \
    certs="$(mktemp -d)"; \
    csplit --quiet --elide-empty-files --prefix="${certs}/" --suffix-format='%03d.pem' \
      /etc/ssl/certs/ca-certificates.crt '/^-----BEGIN CERTIFICATE-----$/' '{*}'; \
    for cert in "${certs}"/*.pem; do \
      fingerprint="$(openssl x509 -in "${cert}" -outform DER | sha256sum)"; \
      subject="$(openssl x509 -in "${cert}" -noout -subject)"; \
      printf '%s %s\n' "${fingerprint%% *}" "${subject}"; \
    done > "${certs}/index"; \
    test "$(wc -l < "${certs}/index")" -gt 0; \
    test "$(wc -l < "${certs}/index")" -eq "$(grep -c -x -e '-----BEGIN CERTIFICATE-----' /etc/ssl/certs/ca-certificates.crt)"; \
    test "$(grep -c -F -e 86a1ecba089c4a8d3bbe2734c612ba341d813e043cf9e8a862cd5c57a36bbe6b -e 'emSign ECC Root CA - G3' "${certs}/index")" -eq 0 \
      || { echo 'CA bundle still trusts emSign ECC Root CA - G3' >&2; exit 1; }; \
    rm -rf "${certs}"
ENV CC=gcc-14 CXX=g++-14

# Pin the Blender source to the tag matching the RNA schema `blr_sys` is generated from
# (`crates/blr_sys/schema/rna_5_2.json`).
# Blender source and its post-update linux_x64 library are pinned by commit below.
WORKDIR /src
RUN git clone --depth 1 --branch v5.2.2 https://projects.blender.org/blender/blender.git
WORKDIR /src/blender
RUN test "$(git rev-parse HEAD)" = "d13f752e3b9c4f8c261cda552b1021f8bcc0382c"
# `make update` fetches the precompiled library bundle (which includes Blender's own
# CPython 3.13) into `lib/linux_x64`; `make bpy` then configures the CMake build with
# `WITH_PYTHON_MODULE=ON` and produces the importable module tree under
# `../build_linux_bpy/bin`.
# Git LFS 3.4.1 exposes separate object and pointer checks; both are required here.
# hadolint ignore=DL3003
RUN make update \
    && test "$(git -C lib/linux_x64 rev-parse HEAD)" = "ecbd06cf6d2a4aa6b00a61ffb479fc81b17aba08" \
    && (cd lib/linux_x64 && git lfs fsck --objects --pointers)
RUN make bpy

### Stage 2: Rust toolchain + the built `bpy`; compile and run both test suites.
# hadolint ignore=DL3029
FROM --platform=linux/amd64 ubuntu:24.04@sha256:68ee22004a9109b44973313b02ff7b1de250f1de0f5ecb628d73f579aaff33ac AS test
ENV DEBIAN_FRONTEND=noninteractive
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
# Build tooling + the runtime shared libraries a headless `bpy` dlopen's (the runtime
# counterparts of stage 1's `-dev` packages). NOTE: Ubuntu's own `python3` is 3.12 and is
# deliberately NOT used as the interpreter — Blender 5.2's `bpy` is compiled against its
# bundled CPython 3.13, which is embedded instead (copied from stage 1 below).
# The pinned Ubuntu base has no CA bundle. Bootstrap the CA package from the signed HTTP archive's
# `noble` release pocket, whose versions never change, so only the TLS connection to the fixed
# HTTPS snapshot relies on it; apt's keyring check protects package integrity. The snapshot then
# serves every remaining package fetch and upgrades both bootstrap packages to its pinned versions.
RUN set -eux; \
    test "$(dpkg --print-architecture)" = amd64; \
    rm -f /etc/apt/sources.list /etc/apt/sources.list.d/*.sources; \
    printf '%s\n' \
      'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] http://archive.ubuntu.com/ubuntu noble main restricted universe multiverse' \
      > /etc/apt/sources.list.d/blr-ubuntu-ca-bootstrap.list \
    && apt-get update -o Acquire::Retries=8 -o Acquire::AllowInsecureRepositories=false \
      -o Acquire::AllowDowngradeToInsecureRepositories=false \
    && apt-get install -o Acquire::Retries=8 -y --no-install-recommends \
      ca-certificates=20240203 \
    && update-ca-certificates \
    && rm -f /etc/apt/sources.list.d/blr-ubuntu-ca-bootstrap.list \
    && printf '%s\n' \
      'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://snapshot.ubuntu.com/ubuntu/20261108T000000Z noble main restricted universe multiverse' \
      'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://snapshot.ubuntu.com/ubuntu/20261108T000000Z noble-updates main restricted universe multiverse' \
      'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://snapshot.ubuntu.com/ubuntu/20261108T000000Z noble-security main restricted universe multiverse' \
      > /etc/apt/sources.list.d/blr-ubuntu-snapshot.list \
    && apt-get update -o Acquire::Retries=8 -o Acquire::AllowInsecureRepositories=false \
      -o Acquire::AllowDowngradeToInsecureRepositories=false \
    && apt-get install -o Acquire::Retries=8 -y --no-install-recommends \
      build-essential=12.10ubuntu1 ca-certificates=20260816ubuntu0.24.04.2 \
      git=1:2.43.0-1ubuntu7.4 \
      curl=8.5.0-2ubuntu10.16 openssl=3.0.13-0ubuntu3.16 \
      libx11-6=2:1.8.7-1ubuntu0.1 libxxf86vm1=1:1.1.4-1build4 \
      libxcursor1=1:1.2.1-1build1 libxi6=2:1.8.1-1build1 \
      libxrandr2=2:1.5.2-2build1 libxinerama1=2:1.1.4-3build1 \
      libxkbcommon0=1.6.0-1build1 libwayland-client0=1.22.0-2.1build1 \
      libdecor-0-0=0.2.2-1build2 libdbus-1-3=1.14.10-4ubuntu4.1 \
      libgl1=1.7.0-1build1 libegl1=1.7.0-1build1 \
      libsm6=2:1.2.3-1build3 libice6=2:1.0.10-1build3 \
    && apt-get clean \
    && rm -rf /var/lib/apt/lists/*
# The trust store must not carry `emSign ECC Root CA - G3`, distrusted after eight eMudhra
# intermediate keys were compromised (LP #2171507, GHSA-6q48-6c7w-9gw2). Every bundled
# certificate is checked by its SHA-256 fingerprint and subject.
RUN set -eu; \
    certs="$(mktemp -d)"; \
    csplit --quiet --elide-empty-files --prefix="${certs}/" --suffix-format='%03d.pem' \
      /etc/ssl/certs/ca-certificates.crt '/^-----BEGIN CERTIFICATE-----$/' '{*}'; \
    for cert in "${certs}"/*.pem; do \
      fingerprint="$(openssl x509 -in "${cert}" -outform DER | sha256sum)"; \
      subject="$(openssl x509 -in "${cert}" -noout -subject)"; \
      printf '%s %s\n' "${fingerprint%% *}" "${subject}"; \
    done > "${certs}/index"; \
    test "$(wc -l < "${certs}/index")" -gt 0; \
    test "$(wc -l < "${certs}/index")" -eq "$(grep -c -x -e '-----BEGIN CERTIFICATE-----' /etc/ssl/certs/ca-certificates.crt)"; \
    test "$(grep -c -F -e 86a1ecba089c4a8d3bbe2734c612ba341d813e043cf9e8a862cd5c57a36bbe6b -e 'emSign ECC Root CA - G3' "${certs}/index")" -eq 0 \
      || { echo 'CA bundle still trusts emSign ECC Root CA - G3' >&2; exit 1; }; \
    rm -rf "${certs}"

# Rust toolchain pinned to the workspace MSRV. Keep the toolchain in a non-root-readable
# shared prefix so the final image can run its tests as the fixed `blr` user. Download
# the installer to a temporary directory, verify its release checksum, then execute the
# verified artifact.
ENV CARGO_HOME="/opt/cargo" RUSTUP_HOME="/opt/rustup" PATH="/opt/cargo/bin:${PATH}"
RUN set -eux; \
    mkdir -p "${CARGO_HOME}" "${RUSTUP_HOME}"; \
    rustup_tmp="$(mktemp -d)"; \
    trap 'rm -rf "${rustup_tmp}"' EXIT; \
    curl --proto "=https" --tlsv1.2 --fail --silent --show-error --location \
      --output "${rustup_tmp}/rustup-init" \
      "https://static.rust-lang.org/rustup/archive/1.29.1/x86_64-unknown-linux-gnu/rustup-init"; \
    printf '%s  %s\n' \
      "dda7234360b7f578ca8b0ddcb80145646fa61a67c1720a5abc7051b35c9fcb71" \
      "${rustup_tmp}/rustup-init" | sha256sum --check --status; \
    chmod 0755 "${rustup_tmp}/rustup-init"; \
    "${rustup_tmp}/rustup-init" --no-modify-path -y --default-toolchain "1.92.0" --profile default; \
    rustc --version | grep -F "rustc 1.92.0 "; \
    rm -rf "${rustup_tmp}"; \
    trap - EXIT
# --- Built Blender 5.2 `bpy` + its bundled CPython 3.13 (both from stage 1) ------------
# These two copy points mirror the repo's known-working `blr-bpy-builder` layout
# (documented in crates/blr_sys/tools/README.md): the importable package lives at
# `build_linux_bpy/bin`, and the interpreter it is compiled against lives at
# `<blender>/lib/linux_x64/python`. If a future Blender build changes this layout, these
# are the two lines to adjust.
COPY --from=bpy-build /src/build_linux_bpy/bin /opt/bpy
COPY --from=bpy-build /src/blender/lib/linux_x64/python /opt/python
# Python's certifi bundles, pip's vendored copy included, are trust stores of their own, and
# Blender's bundled certifi 2025.4.26 still trusts `emSign ECC Root CA - G3`. Replace each with
# the system bundle checked above.
RUN set -eu; \
    bundles="$(find /opt/python -path '*/certifi/cacert.pem' -type f)"; \
    test -n "${bundles}"; \
    for bundle in ${bundles}; do \
      install -m 0644 /etc/ssl/certs/ca-certificates.crt "${bundle}"; \
      cmp -s /etc/ssl/certs/ca-certificates.crt "${bundle}"; \
    done

# Embedding contract (see crates/blr_sys/build.rs and crates/blr/build.rs): `blr` builds pyo3 as
# `abi3-py310` without `auto-initialize`, so it can host Blender's bundled CPython 3.13
# (3.13 >= 3.10). Blender ships a *static*, relocated `libpython3.13.a` whose baked-in
# `sysconfig` paths are stale, so the build scripts point the linker at the real archive
# directory (`BLR_SYS_PYLIB_DIR`). `BLR_SYS_EMBED_NOPIE=1` emits `-no-pie`/`--export-dynamic`
# via `cargo:rustc-link-arg` (the All form — covering each crate's `--lib` unit-test harness
# AND its integration tests), which Cargo does NOT propagate to dependents — so BOTH crates
# carry a build script: `crates/blr_sys/build.rs` for its own tests (e.g. `runtime_bpy`) and
# `crates/blr/build.rs` for `blr`'s test binaries, so every test executable links non-PIE against
# the non-PIC static `libpython3.13.a` (R_X86_64_32 relocations). NOTE: the full from-source
# Blender build and the embedded live suite are first exercised by this CI image; if pyo3
# cannot auto-configure from the relocated interpreter, supply a hand-written
# `PYO3_CONFIG_FILE`, and if the built `bpy`/interpreter layout differs from the two COPY
# lines above, adjust those paths.
ENV PYO3_PYTHON="/opt/python/bin/python3.13" \
    PYTHONHOME="/opt/python" \
    PYTHONPATH="/opt/bpy" \
    LD_LIBRARY_PATH="/opt/python/lib" \
    BLR_SYS_PYLIB_DIR="/opt/python/lib" \
    BLR_SYS_EMBED_NOPIE="1" \
    RUSTFLAGS="-L native=/opt/python/lib" \
    # Debug info for the 6.5 MB generated crate dominates the target directory and has cost a
    # hosted CI runner its remaining disk (`ld terminated with signal 7 [Bus error]`, Docker
    # workflow run 30690882618). Nothing in the image debugs Rust; the suites only need to run.
    CARGO_PROFILE_DEV_DEBUG="0" \
    CARGO_PROFILE_TEST_DEBUG="0"

## The image's default account is deliberately non-root. The defaults retain the
## conventional 1000:1000 identity, while devcontainer builds can supply the host
## UID/GID so a read/write workspace bind remains owned by the invoking developer.
ARG BLR_UID=1000
ARG BLR_GID=1000
# Keep the workspace writable through its blr group while sticky ownership protects
# the root-created metadata proof from deletion or replacement by the image user.
#
# SC3010 ("In POSIX sh, [[ ]] is undefined") is a false positive here: this stage
# sets SHELL to /bin/bash above, so `[[ ]]` and `=~` are the shell that actually
# runs. hadolint does not carry the SHELL directive into its shellcheck dialect,
# so it lints the line as `sh`. Suppressed rather than rewritten -- turning a
# working bash regex guard into POSIX would be changing correct code to satisfy a
# check that is wrong about which shell it is reading.
# hadolint ignore=SC3010
RUN set -eux; \
    [[ "${BLR_UID}" =~ ^[1-9][0-9]*$ ]]; \
    [[ "${BLR_GID}" =~ ^[1-9][0-9]*$ ]]; \
    existing_group="$(getent group "${BLR_GID}" | cut -d: -f1 || true)"; \
    if getent group blr >/dev/null; then \
        test "$(getent group blr | cut -d: -f3)" = "${BLR_GID}"; \
    elif [[ -n "${existing_group}" ]]; then \
        [[ "${existing_group}" = ubuntu ]] || { \
            echo "requested BLR_GID=${BLR_GID} conflicts with group ${existing_group}" >&2; \
            exit 1; \
        }; \
        groupmod --new-name blr ubuntu; \
    else \
        groupadd --gid "${BLR_GID}" blr; \
    fi; \
    existing_user="$(getent passwd "${BLR_UID}" | cut -d: -f1 || true)"; \
    if getent passwd blr >/dev/null; then \
        test "$(getent passwd blr | cut -d: -f3)" = "${BLR_UID}"; \
        usermod --gid "${BLR_GID}" blr; \
    elif [[ -n "${existing_user}" ]]; then \
        [[ "${existing_user}" = ubuntu ]] || { \
            echo "requested BLR_UID=${BLR_UID} conflicts with user ${existing_user}" >&2; \
            exit 1; \
        }; \
        usermod --login blr --home /home/blr --move-home --gid "${BLR_GID}" ubuntu; \
    else \
        useradd --uid "${BLR_UID}" --gid "${BLR_GID}" --create-home --shell /bin/bash blr; \
    fi; \
    test "$(id -u blr)" = "${BLR_UID}"; \
    test "$(id -g blr)" = "${BLR_GID}"; \
    install -d -m 1775 -o root -g "${BLR_GID}" /workspace; \
    chown -R "${BLR_UID}:${BLR_GID}" /opt/cargo /opt/rustup
ENV HOME="/home/blr"
WORKDIR /workspace
# Copy only build inputs. Repository metadata, wrappers, and the Dockerfile itself
# stay outside the image even if a future context rule accidentally broadens.
COPY --chown=${BLR_UID}:${BLR_GID} Cargo.toml Cargo.lock README.md /workspace/
COPY --chown=${BLR_UID}:${BLR_GID} crates /workspace/crates
COPY --chown=${BLR_UID}:${BLR_GID} scripts/run_live_tests.sh scripts/collect_live_tests.sh scripts/live_quarantine.lib.sh scripts/live_runner.lib.sh scripts/live_quarantine.txt scripts/live_test_baseline.txt scripts/live_runner_fixture_test.sh scripts/perf_samples.py /workspace/scripts/
COPY --chown=${BLR_UID}:${BLR_GID} scripts/quarantine/mantaflow_fluid_crash.py /workspace/scripts/quarantine/
# This marker is a positive, non-ambient proof that the preceding COPY came from the
# Docker build context. It is deliberately root-owned and read-only to the image user.
RUN printf '%s\n' 'blr repository metadata excluded marker v1' > /workspace/.blr-repository-meta-excluded \
    && chown root:root /workspace/.blr-repository-meta-excluded \
    && chmod 0444 /workspace/.blr-repository-meta-excluded
# DL3066 ("Non-numeric user-id may not be resolvable by host system") is
# deliberate. This image creates `blr` with a build-arg UID/GID precisely so a
# devcontainer can supply the host's ids and keep a bind mount owned by the
# invoking developer; naming the user is what makes that indirection work, and
# hardcoding a number here would defeat the ARGs above.
# hadolint ignore=DL3066
USER blr

# Pure-Rust suite: everything that does not need a live `bpy` (runtime tests are
# `#[ignore]`d). Exercises all features across the workspace.
RUN cargo test --locked --workspace --all-targets --all-features

# Live suite: the `#[ignore]`d tests, one process per test (bpy is thread-bound; see the
# script header). Any failing test aborts the build.
RUN bash scripts/run_live_tests.sh

CMD ["bash"]
