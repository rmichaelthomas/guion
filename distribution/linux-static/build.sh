#!/bin/sh
# Builds statically linked Linux (musl) guion binaries for ARM64 and x86_64, each in a root
# filesystem tree the Dockerfile here copies. Cross-compiles with zig; publishes nothing.
#
#   sh distribution/linux-static/build.sh [OUTPUT_DIR]      default: distribution/linux-static/out
#
# Needs zig, cargo-zigbuild and `rustup target add aarch64-unknown-linux-musl
# x86_64-unknown-linux-musl`, and the dependencies already fetched (`cargo fetch --locked`).
# GUION_ARCHES="aarch64" builds one.
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
OUT=${1:-"$ROOT/distribution/linux-static/out"}
mkdir -p "$OUT"
OUT=$(CDPATH= cd -- "$OUT" && pwd)
BUILD_DIR=${CARGO_TARGET_DIR:-"$ROOT/target"}

# The binary carries musl's C library and LLVM's unwinder, so their notices go with it.
ZIG_LIB=$(zig env | sed -n 's/.*lib_dir"\{0,1\} *[:=] *"\([^"]*\)".*/\1/p')
MUSL_NOTICE="$ZIG_LIB/libc/musl/COPYRIGHT"
UNWIND_NOTICE="$ZIG_LIB/libunwind/LICENSE.TXT"
for notice in "$MUSL_NOTICE" "$UNWIND_NOTICE"; do
  [ -f "$notice" ] || { echo "missing notice file: $notice" >&2; exit 1; }
done

cd "$ROOT"
for arch in ${GUION_ARCHES:-aarch64 x86_64}; do
  target=$arch-unknown-linux-musl
  case $arch in
    aarch64) docker_arch=arm64 ;;
    x86_64) docker_arch=amd64 ;;
    *) echo "unknown architecture: $arch" >&2; exit 2 ;;
  esac
  CARGO_TARGET_DIR="$BUILD_DIR" cargo zigbuild --release --locked -p guion-cli --target "$target"

  stage="$OUT/rootfs-$docker_arch"
  rm -rf "$stage"
  share="$stage/usr/local/share/guion"
  mkdir -p "$stage/usr/local/bin" "$share/licenses/native" "$stage/tmp" "$stage/work"
  chmod 1777 "$stage/tmp" "$stage/work"
  cp "$BUILD_DIR/$target/release/guion" "$stage/usr/local/bin/guion"
  chmod 755 "$stage/usr/local/bin/guion"
  cp -R "$ROOT/language/stdlib" "$share/stdlib"
  cp "$ROOT/LICENSE" "$ROOT/THIRD-PARTY-NOTICES.md" "$share/"
  cp "$ROOT/distribution/native-components.lock.json" "$share/"
  mkdir -p "$share/docs/agents"
  cp "$ROOT/docs/agents/guion-core.md" "$ROOT/docs/agents/guion-reference.md" "$share/docs/agents/"
  cp "$ROOT/distribution/licenses/UPSTREAM-NOTICES.md" "$share/licenses/native/"
  cp "$MUSL_NOTICE" "$share/licenses/native/musl-COPYRIGHT.txt"
  cp "$UNWIND_NOTICE" "$share/licenses/native/libunwind-LICENSE.txt"
  python3 "$ROOT/distribution/collect-rust-licenses.py" "$share/licenses/rust" "$target"
  echo "staged $stage"
done
