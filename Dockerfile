# syntax=docker/dockerfile:1

### Stage 1: build the Blender 5.2 `bpy` Python module from source.
# Compile the module from the same pinned source tag as the RNA schema, independent of
# external wheel availability. The toolchain (Ubuntu 24.04 + gcc-14 + Blender's
# authoritative Debian build-dep list) mirrors the proven
# `crates/blr_sys/tools/Dockerfile.blr` recipe.
FROM ubuntu:24.04 AS bpy-build
ENV DEBIAN_FRONTEND=noninteractive
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
RUN apt-get update && apt-get install -y --no-install-recommends \
      gcc-14 g++-14 \
      build-essential cmake ninja-build make git git-lfs python3 ca-certificates \
      libx11-dev libxxf86vm-dev libxcursor-dev libxi-dev libxrandr-dev \
      libxinerama-dev libxkbcommon-dev libwayland-dev libdecor-0-dev \
      wayland-protocols libdbus-1-dev libgl-dev libegl-dev \
      libsm6 libice6 \
    && rm -rf /var/lib/apt/lists/*
ENV CC=gcc-14 CXX=g++-14

# Pin the Blender source to the tag matching the RNA schema `blr_sys` is generated from
# (`crates/blr_sys/schema/rna_5_2.json`).
ARG BLENDER_TAG="v5.2.0"
WORKDIR /src
RUN git clone --depth 1 --branch "${BLENDER_TAG}" https://projects.blender.org/blender/blender.git
WORKDIR /src/blender
# `make update` fetches the precompiled library bundle (which includes Blender's own
# CPython 3.13) into `lib/linux_x64`; `make bpy` then configures the CMake build with
# `WITH_PYTHON_MODULE=ON` and produces the importable module tree under
# `../build_linux_bpy/bin`.
RUN make update
RUN make bpy

### Stage 2: Rust toolchain + the built `bpy`; compile and run both test suites.
FROM ubuntu:24.04 AS test
ENV DEBIAN_FRONTEND=noninteractive
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
# Build tooling + the runtime shared libraries a headless `bpy` dlopen's (the runtime
# counterparts of stage 1's `-dev` packages). NOTE: Ubuntu's own `python3` is 3.12 and is
# deliberately NOT used as the interpreter — Blender 5.2's `bpy` is compiled against its
# bundled CPython 3.13, which is embedded instead (copied from stage 1 below).
RUN apt-get update && apt-get install -y --no-install-recommends \
      build-essential ca-certificates curl \
      libx11-6 libxxf86vm1 libxcursor1 libxi6 libxrandr2 libxinerama1 \
      libxkbcommon0 libwayland-client0 libdecor-0-0 libdbus-1-3 \
      libgl1 libegl1 libsm6 libice6 \
    && rm -rf /var/lib/apt/lists/*

# Rust toolchain pinned to the workspace MSRV.
ARG RUST_VERSION="1.92"
RUN curl --proto "=https" --tlsv1.2 -sSfL https://sh.rustup.rs \
    | sh -s -- --no-modify-path -y --default-toolchain "${RUST_VERSION}" --profile default
ENV PATH="/root/.cargo/bin:${PATH}"

# --- Built Blender 5.2 `bpy` + its bundled CPython 3.13 (both from stage 1) ------------
# These two copy points mirror the repo's known-working `blr-bpy-builder` layout
# (documented in crates/blr_sys/tools/README.md): the importable package lives at
# `build_linux_bpy/bin`, and the interpreter it is compiled against lives at
# `<blender>/lib/linux_x64/python`. If a future Blender build changes this layout, these
# are the two lines to adjust.
COPY --from=bpy-build /src/build_linux_bpy/bin /opt/bpy
COPY --from=bpy-build /src/blender/lib/linux_x64/python /opt/python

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

WORKDIR /ws
COPY . /ws

# Pure-Rust suite: everything that does not need a live `bpy` (runtime tests are
# `#[ignore]`d). Exercises all features across the workspace.
RUN cargo test --workspace --all-targets --all-features

# Live suite: the `#[ignore]`d tests, one process per test (bpy is thread-bound; see the
# script header). Any failing test aborts the build.
RUN bash scripts/run_live_tests.sh

CMD ["bash"]
