#!/bin/sh
# Install the latest Guion release for macOS or Linux. A musl system (Alpine) gets the statically
# linked build, which releases after 0.17.0 carry; glibc systems get the Debian 12 build.
#
#   curl -fsSL https://raw.githubusercontent.com/rmichaelthomas/guion/main/distribution/get-guion.sh | sh
#   sh get-guion.sh [--version X.Y.Z] [--prefix DIR]
#
# It downloads the release archive for this machine and its .sha256 file, checks the checksum,
# and runs the archive's own install.sh (default prefix ~/.local). Nothing else is touched.
set -eu

version=latest
prefix=
while [ "$#" -gt 0 ]; do
  case "$1" in
    --version) version=$2; shift 2 ;;
    --prefix) prefix=$2; shift 2 ;;
    *) echo "usage: get-guion.sh [--version X.Y.Z] [--prefix DIR]" >&2; exit 2 ;;
  esac
done

# True when the C library is musl. glibc is asked first, so a glibc system that also has musl
# installed keeps the glibc build.
musl_system() {
  if getconf GNU_LIBC_VERSION >/dev/null 2>&1; then
    return 1
  fi
  case $(ldd --version 2>&1 || true) in
    *musl*) return 0 ;;
  esac
  for loader in /lib/ld-musl-*.so.1; do
    [ -e "$loader" ] && return 0
  done
  return 1
}

os=$(uname -s)
machine=$(uname -m)
case "$os-$machine" in
  Darwin-arm64) slug=macos-aarch64 ;;
  Darwin-x86_64) slug=macos-x86_64 ;;
  Linux-x86_64) slug=debian-x86_64 ;;
  Linux-aarch64|Linux-arm64) slug=debian-aarch64 ;;
  *) echo "no Guion build for $os $machine (Windows: download the .zip from the releases page)" >&2; exit 1 ;;
esac
case $slug in
  debian-*)
    if musl_system; then
      slug=linux-musl-${slug#debian-}
    fi
    ;;
esac

base=https://github.com/rmichaelthomas/guion/releases
if [ "$version" = latest ]; then
  url=$base/latest/download
else
  url=$base/download/v${version#v}
fi
archive=guion-$slug.tar.gz

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT HUP INT TERM
echo "Downloading $archive ($version)"
if ! curl -fsSL -o "$tmp/$archive" "$url/$archive"; then
  case $slug in
    linux-musl-*) echo "release $version has no build for musl systems; releases after 0.17.0 do" >&2 ;;
  esac
  exit 1
fi
curl -fsSL -o "$tmp/$archive.sha256" "$url/$archive.sha256"
(
  cd "$tmp"
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum -c "$archive.sha256"
  else
    shasum -a 256 -c "$archive.sha256"
  fi
)
tar -xzf "$tmp/$archive" -C "$tmp"

target=${prefix:-$HOME/.local}
# Re-running upgrades: remove the earlier copy this script installed, then install again.
if [ -d "$target/share/guion/guion-$slug" ]; then
  rm -rf "$target/share/guion/guion-$slug"
fi
sh "$tmp/guion-$slug/install.sh" "$target"
