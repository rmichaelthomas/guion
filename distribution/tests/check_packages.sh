#!/bin/sh
# Builds the wheel and npm packages from a release archive for this machine, installs both into
# temporary folders and runs a program from each. Publishes nothing. Needs python3, uv and npm.
#
#   sh distribution/tests/check_packages.sh guion-macos-aarch64.tar.gz
set -eu
[ "$#" -eq 1 ] || { echo "usage: check_packages.sh <release archive>" >&2; exit 2; }
archive=$(CDPATH= cd -- "$(dirname -- "$1")" && pwd)/$(basename -- "$1")
distribution=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT HUP INT TERM
unset GUION_STDLIB_ROOT

python3 "$distribution/pip/build_wheels.py" "$archive" --out "$work/wheels"
uv venv -q "$work/venv"
uv pip install -q --offline --python "$work/venv/bin/python" "$work"/wheels/*.whl
cd "$work"
"$work/venv/bin/guion" --version
"$work/venv/bin/guion" new from-pip >/dev/null
"$work/venv/bin/guion" run from-pip
# An import of the standard library shows it was found.
"$work/venv/bin/guion" doc std:json | head -1

python3 "$distribution/npm/build_packages.py" "$archive" --out "$work/packages"
mkdir "$work/tarballs"
for folder in "$work"/packages/*; do
  npm pack --silent --cache "$work/npm-cache" --pack-destination "$work/tarballs" "$folder"
done
mkdir "$work/project"
cd "$work/project"
npm install --offline --no-audit --no-fund --cache "$work/npm-cache" "$work"/tarballs/*.tgz
npx --offline --cache "$work/npm-cache" guion --version
npx --offline --cache "$work/npm-cache" guion new from-npm >/dev/null
npx --offline --cache "$work/npm-cache" guion run from-npm
npx --offline --cache "$work/npm-cache" guion doc std:json | head -1
echo "both kinds of package installed and ran"
