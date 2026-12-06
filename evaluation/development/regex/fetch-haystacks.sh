#!/bin/sh
# Fetches rebar's haystacks at the pinned commit into rebar-data/ (ignored by git, 121 MB) and
# checks every file against haystacks.sha256. The benchmark definitions themselves are vendored
# under vendor/rebar/.
set -eu
cd "$(dirname "$0")"
COMMIT=463d00f31887e84c38467805b9e3122c314b9521
if [ ! -d rebar-data/haystacks ]; then
    mkdir -p rebar-data
    rm -rf rebar-data/src
    git clone --quiet https://github.com/BurntSushi/rebar rebar-data/src
    git -C rebar-data/src checkout --quiet "$COMMIT"
    cp -R rebar-data/src/benchmarks/haystacks rebar-data/haystacks
    rm -rf rebar-data/src
fi
(cd rebar-data && shasum -a 256 -c ../haystacks.sha256 --quiet)
echo "haystacks verified"
