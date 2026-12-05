#!/bin/sh
# Fetches the third-party JSON corpora used by the equivalence and speed checks.
# JSONTestSuite and the small nativejson-benchmark files are committed; canada.json and
# citm_catalog.json are over 1 MB and are fetched here (they are git-ignored).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
nativejson_commit=478d5727c2a4048e835a29c65adecc7d795360d5
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
git clone --quiet https://github.com/miloyip/nativejson-benchmark.git "$work/nativejson"
git -C "$work/nativejson" checkout --quiet "$nativejson_commit"
mkdir -p "$here/corpus/nativejson-benchmark/data"
cp "$work/nativejson/data/canada.json" "$work/nativejson/data/citm_catalog.json" "$here/corpus/nativejson-benchmark/data/"
echo "fetched canada.json and citm_catalog.json at $nativejson_commit"
