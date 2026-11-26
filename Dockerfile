# syntax=docker/dockerfile:1@sha256:572cebbc2b15e6f84c077742952674889cb63cd5e9b80abdffcbe587b6f19183
# check=skip=FromPlatformFlagConstDisallowed
# Blender's `linux_x64` library is amd64-only.
#
# Snapshot dates and exact apt pins are shared with `crates/blr_sys/tools/Dockerfile.blr` and
# `.docker/Dockerfile.wheel`; `tooling_contract.rs` records all three. Dependabot updates only image
# digests; `snapshot-security` detects superseded security packages. To re-pin, choose an exact
# import time, resolve every stage's full package set across all three recipes, update the contract,
# run its test, and build every stage. Each final image checks its CA bundle and replaces Python's
# certifi bundles with it.

### Stage 1: build the Blender 5.3 `bpy` Python module from source.
# Build `bpy` from the RNA schema's pinned source tag, independent of wheel availability. Ubuntu
# 26.10, gcc-14 and Blender's Debian build-dep list match the proven `Dockerfile.blr` recipe.
# hadolint ignore=DL3029
FROM --platform=linux/amd64 ubuntu:26.10@sha256:29ac5e68db830ab61b7d77c1ffdb78c73f0631de88a5d77bf4399868f64f38dd AS bpy-build
ENV DEBIAN_FRONTEND=noninteractive
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
# The base has no CA bundle. Bootstrap it from the signed HTTP archive's immutable `stonking`
# pocket; apt's keyring protects the package. The HTTPS snapshot serves later fetches and upgrades
# the bootstrap package to its pinned version.
RUN set -eux; \
    test "$(dpkg --print-architecture)" = amd64; \
    rm -f /etc/apt/sources.list /etc/apt/sources.list.d/*.sources; \
    printf '%s\n' \
      'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] http://archive.ubuntu.com/ubuntu stonking main restricted universe multiverse' \
      > /etc/apt/sources.list.d/blr-ubuntu-ca-bootstrap.list \
    && apt-get update -o Acquire::Retries=8 -o Acquire::AllowInsecureRepositories=false \
      -o Acquire::AllowDowngradeToInsecureRepositories=false \
    && apt-get install -o Acquire::Retries=8 -y --no-install-recommends \
      ca-certificates=20260816 \
    && update-ca-certificates \
    && rm -f /etc/apt/sources.list.d/blr-ubuntu-ca-bootstrap.list \
    && printf '%s\n' \
      'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://snapshot.ubuntu.com/ubuntu/20261124T184909Z stonking main restricted universe multiverse' \
      'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://snapshot.ubuntu.com/ubuntu/20261124T184909Z stonking-updates main restricted universe multiverse' \
      'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://snapshot.ubuntu.com/ubuntu/20261124T184909Z stonking-security main restricted universe multiverse' \
      > /etc/apt/sources.list.d/blr-ubuntu-snapshot.list \
    && apt-get update -o Acquire::Retries=8 -o Acquire::AllowInsecureRepositories=false \
      -o Acquire::AllowDowngradeToInsecureRepositories=false \
    && apt-get install -o Acquire::Retries=8 -y --no-install-recommends \
      gcc-14=14.4.0-2ubuntu1 g++-14=14.4.0-2ubuntu1 \
      build-essential=12.12ubuntu5 cmake=4.3.4-1ubuntu1 ninja-build=1.13.2-1 \
      make=4.4.1-3 git=1:2.55.0-1ubuntu1.1 git-lfs=3.8.0-1 \
      python3=3.14.7-3 ca-certificates=20260816ubuntu0.26.10.2 \
      openssl=4.0.3-1ubuntu1 \
      libx11-dev=2:1.8.13-1 libxxf86vm-dev=1:1.1.4-2 \
      libxcursor-dev=1:1.2.3-1build1 libxi-dev=2:1.8.2-2 \
      libxrandr-dev=2:1.5.4-1build1 libxinerama-dev=2:1.1.4-3build2 \
      libxkbcommon-dev=1.13.1-1 libwayland-dev=1.26.0-1 \
      libdecor-0-dev=0.2.5-1 wayland-protocols=1.49-1 \
      libdbus-1-dev=1.16.2-5ubuntu2 libgl-dev=1.7.0-3 \
      libegl-dev=1.7.0-3 libsm6=2:1.2.6-1build1 libice6=2:1.1.1-1build1 \
    && apt-get clean \
    && rm -rf /var/lib/apt/lists/*
# The trust store must not carry `emSign ECC Root CA - G3`, distrusted after the eMudhra
# compromise (LP #2171507, GHSA-6q48-6c7w-9gw2); reject it by
# fingerprint and subject.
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

# Pin Blender to the tag matching `blr_sys`'s RNA schema; commits below pin source and `linux_x64`.
WORKDIR /src
RUN git clone --depth 1 --branch v5.3.0 https://projects.blender.org/blender/blender.git
WORKDIR /src/blender
RUN test "$(git rev-parse HEAD)" = "02f0899d78e374b63e7181d9061e1f7ab03419cc"
# `make update` fetches the library bundle, including CPython 3.13; `make bpy` creates the module
# under `../build_linux_bpy/bin`. Git LFS 3.4.1 requires both object and pointer checks.
# hadolint ignore=DL3003
RUN make update \
    && test "$(git -C lib/linux_x64 rev-parse HEAD)" = "e92f1a54a92c774fbeb0cf51c4652bc510d9a50a" \
    && (cd lib/linux_x64 && git lfs fsck --objects --pointers)
RUN make bpy

### Stage 2: Rust toolchain + the built `bpy`; compile and run both test suites.
# hadolint ignore=DL3029
FROM --platform=linux/amd64 ubuntu:26.10@sha256:29ac5e68db830ab61b7d77c1ffdb78c73f0631de88a5d77bf4399868f64f38dd AS test
ENV DEBIAN_FRONTEND=noninteractive
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
# Install build tools and the shared libraries loaded by headless `bpy`. Use Blender's bundled
# CPython 3.13, not Ubuntu's 3.14.
# The pinned Ubuntu base has no CA bundle. Bootstrap the CA package from the signed HTTP archive's
# `stonking` release pocket; apt's keyring verifies it. The HTTPS snapshot serves later fetches and
# upgrades the bootstrap package to its pinned version.
RUN set -eux; \
    test "$(dpkg --print-architecture)" = amd64; \
    rm -f /etc/apt/sources.list /etc/apt/sources.list.d/*.sources; \
    printf '%s\n' \
      'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] http://archive.ubuntu.com/ubuntu stonking main restricted universe multiverse' \
      > /etc/apt/sources.list.d/blr-ubuntu-ca-bootstrap.list \
    && apt-get update -o Acquire::Retries=8 -o Acquire::AllowInsecureRepositories=false \
      -o Acquire::AllowDowngradeToInsecureRepositories=false \
    && apt-get install -o Acquire::Retries=8 -y --no-install-recommends \
      ca-certificates=20260816 \
    && update-ca-certificates \
    && rm -f /etc/apt/sources.list.d/blr-ubuntu-ca-bootstrap.list \
    && printf '%s\n' \
      'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://snapshot.ubuntu.com/ubuntu/20261124T184909Z stonking main restricted universe multiverse' \
      'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://snapshot.ubuntu.com/ubuntu/20261124T184909Z stonking-updates main restricted universe multiverse' \
      'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://snapshot.ubuntu.com/ubuntu/20261124T184909Z stonking-security main restricted universe multiverse' \
      > /etc/apt/sources.list.d/blr-ubuntu-snapshot.list \
    && apt-get update -o Acquire::Retries=8 -o Acquire::AllowInsecureRepositories=false \
      -o Acquire::AllowDowngradeToInsecureRepositories=false \
    && apt-get install -o Acquire::Retries=8 -y --no-install-recommends \
      build-essential=12.12ubuntu5 ca-certificates=20260816ubuntu0.26.10.2 \
      git=1:2.55.0-1ubuntu1.1 \
      curl=8.20.0-2ubuntu11.1 openssl=4.0.3-1ubuntu1 \
      libx11-6=2:1.8.13-1 libxxf86vm1=1:1.1.4-2 \
      libxcursor1=1:1.2.3-1build1 libxi6=2:1.8.2-2 \
      libxrandr2=2:1.5.4-1build1 libxinerama1=2:1.1.4-3build2 \
      libxkbcommon0=1.13.1-1 libwayland-client0=1.26.0-1 \
      libdecor-0-0=0.2.5-1 libdbus-1-3=1.16.2-5ubuntu2 \
      libgl1=1.7.0-3 libegl1=1.7.0-3 \
      libsm6=2:1.2.6-1build1 libice6=2:1.1.1-1build1 \
    && apt-get clean \
    && rm -rf /var/lib/apt/lists/*
# The trust store must not carry `emSign ECC Root CA - G3`, distrusted after the eMudhra
# compromise (LP #2171507, GHSA-6q48-6c7w-9gw2); reject it by
# fingerprint and subject.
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

# Install the workspace MSRV in a shared prefix readable by the final `blr` user; verify the
# downloaded installer checksum before execution.
ENV CARGO_HOME="/opt/cargo" RUSTUP_HOME="/opt/rustup" PATH="/opt/cargo/bin:${PATH}"
RUN set -eux; \
    mkdir -p "${CARGO_HOME}" "${RUSTUP_HOME}"; \
    rustup_tmp="$(mktemp -d)"; \
    trap 'rm -rf "${rustup_tmp}"' EXIT; \
    curl --proto "=https" --tlsv1.2 --fail --silent --show-error --location \
      --output "${rustup_tmp}/rustup-init" \
      "https://static.rust-lang.org/rustup/archive/1.29.3/x86_64-unknown-linux-gnu/rustup-init"; \
    printf '%s  %s\n' \
      "b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55" \
      "${rustup_tmp}/rustup-init" | sha256sum --check --status; \
    chmod 0755 "${rustup_tmp}/rustup-init"; \
    "${rustup_tmp}/rustup-init" --no-modify-path -y --default-toolchain "1.92.0" --profile default; \
    rustc --version | grep -F "rustc 1.92.0 "; \
    rm -rf "${rustup_tmp}"; \
    trap - EXIT
# --- Blender 5.3 `bpy` and bundled CPython 3.13 from stage 1 ---------------------------
# These paths match the qualified `blr-bpy-builder` layout documented in
# `crates/blr_sys/tools/README.md`.
COPY --from=bpy-build /src/build_linux_bpy/bin /opt/bpy
COPY --from=bpy-build /src/blender/lib/linux_x64/python /opt/python
# Python's certifi bundles, including pip's vendored copy, are trust stores of their own. Replace
# them with the checked system bundle because they still trust the distrusted G3 root.
RUN set -eu; \
    bundles="$(find /opt/python -path '*/certifi/cacert.pem' -type f)"; \
    test -n "${bundles}"; \
    for bundle in ${bundles}; do \
      install -m 0644 /etc/ssl/certs/ca-certificates.crt "${bundle}"; \
      cmp -s /etc/ssl/certs/ca-certificates.crt "${bundle}"; \
    done

# Embedding contract (`crates/{blr_sys,blr}/build.rs`): `abi3-py310` hosts Blender's CPython 3.13
# without `auto-initialize`. Its relocated static `libpython3.13.a` has stale `sysconfig` paths,
# so `BLR_SYS_PYLIB_DIR` selects the archive. The non-PIC archive needs non-PIE executables and
# `--export-dynamic` for Python C-extension symbols. Cargo link args do not propagate to
# dependents, so both crates configure their own unit and integration test binaries. If pyo3
# cannot configure the relocated interpreter, provide `PYO3_CONFIG_FILE`; adjust the COPY paths
# if Blender's qualified layout changes.
ENV PYO3_PYTHON="/opt/python/bin/python3.13" \
    PYTHONHOME="/opt/python" \
    PYTHONPATH="/opt/bpy" \
    LD_LIBRARY_PATH="/opt/python/lib" \
    BLR_SYS_PYLIB_DIR="/opt/python/lib" \
    BLR_SYS_EMBED_NOPIE="1" \
    RUSTFLAGS="-L native=/opt/python/lib" \
    # Generated crate debug info exhausted hosted-runner disk (workflow 30690882618); tests do
    # not need Rust debug symbols.
    CARGO_PROFILE_DEV_DEBUG="0" \
    CARGO_PROFILE_TEST_DEBUG="0"

## Run as non-root. Default to 1000:1000; devcontainers can pass host IDs so workspace binds stay
## owned by the developer.
ARG BLR_UID=1000
ARG BLR_GID=1000
# The shared group keeps the workspace writable; the sticky bit protects the root-owned metadata
# proof from replacement by the image user.
#
# hadolint treats this Bash stage as POSIX sh despite `SHELL` above; keep the Bash regex guard.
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
# Copy build inputs only; repository metadata stays outside the image.
COPY --chown=${BLR_UID}:${BLR_GID} Cargo.toml Cargo.lock README.md /workspace/
COPY --chown=${BLR_UID}:${BLR_GID} crates /workspace/crates
COPY --chown=${BLR_UID}:${BLR_GID} scripts/run_live_tests.sh scripts/collect_live_tests.sh scripts/live_quarantine.lib.sh scripts/live_runner.lib.sh scripts/live_quarantine.txt scripts/live_test_baseline.txt scripts/live_runner_fixture_test.sh scripts/perf_samples.py /workspace/scripts/
COPY --chown=${BLR_UID}:${BLR_GID} scripts/quarantine/mantaflow_fluid_crash.py /workspace/scripts/quarantine/
# Root-owned, read-only marker proves the preceding COPY came from the Docker build context.
RUN printf '%s\n' 'blr repository metadata excluded marker v1' > /workspace/.blr-repository-meta-excluded \
    && chown root:root /workspace/.blr-repository-meta-excluded \
    && chmod 0444 /workspace/.blr-repository-meta-excluded
# `DL3066` is intentional: devcontainers pass host IDs through the build args to preserve
# bind-mount ownership.
# hadolint ignore=DL3066
USER blr

# Run non-live tests across all workspace targets and features.
RUN cargo test --locked --workspace --all-targets --all-features

# Run ignored live tests in separate processes because `bpy` is thread-bound.
RUN bash scripts/run_live_tests.sh

CMD ["bash"]
