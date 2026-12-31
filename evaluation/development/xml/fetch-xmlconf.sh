#!/bin/sh
# Fetches the W3C XML Conformance Test Suite (xmlconf, the 2013-09-23 release) for the conformance
# test in crates/xml/tests/xmlconf.rs. The suite is git-ignored; this script puts it in
# evaluation/development/xml/xmlconf/ and checks its SHA-256.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
url=https://www.w3.org/XML/Test/xmlts20130923.tar.gz
sum=9b61db9f5dbffa545f4b8d78422167083a8568c59bd1129f94138f936cf6fc1f
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
curl -sSfL -o "$work/xmlts.tar.gz" "$url"
# Git Bash on Windows has sha256sum and no shasum; macOS has shasum and no sha256sum.
if command -v sha256sum >/dev/null 2>&1; then
  got=$(sha256sum "$work/xmlts.tar.gz" | cut -d' ' -f1)
else
  got=$(shasum -a 256 "$work/xmlts.tar.gz" | cut -d' ' -f1)
fi
if [ "$got" != "$sum" ]; then
  echo "xmlconf checksum mismatch: $got" >&2
  exit 1
fi
rm -rf "$here/xmlconf"
tar xzf "$work/xmlts.tar.gz" -C "$here"
echo "fetched xmlconf ($sum) into $here/xmlconf"
