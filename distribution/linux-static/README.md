# Static Linux binaries and a container image

`build.sh` cross-compiles `guion` for `aarch64-unknown-linux-musl` and `x86_64-unknown-linux-musl`, statically linked, so it needs no system C library. `Dockerfile` puts that binary and the standard library in an otherwise empty image. **Nothing here publishes an image.**

```sh
rustup target add aarch64-unknown-linux-musl x86_64-unknown-linux-musl
brew install zig cargo-zigbuild      # or: pip install ziglang; cargo install cargo-zigbuild --locked
cargo fetch --locked
sh distribution/linux-static/build.sh
cd distribution/linux-static
docker build --platform linux/arm64 -t guion .
docker run --rm -v "/path/to/hello.gu:/work/hello.gu:ro" guion run hello.gu
```

## What to know

- The image has no shell and no other programs, so `std:process` has nothing to run.
- HTTPS uses the root certificates built into the binary; the image holds no certificate files.
- It runs as user 65532. To let a program write into a mounted folder, run the container as the folder's owner with `--user`.
- These builds are not profile-guided, unlike the release packages, and their speed has not been measured. musl's memory allocator differs from glibc's.
- Checked on macOS by running the builds in containers: the ARM64 binary in Alpine 3.25 (run, test, package, verify-package) and in this image (run, doc, an HTTPS request); the x86_64 binary in Alpine under emulation (version and a run). No Linux host or x86_64 hardware has run them.
- Releases through 0.17.0 do not include them. From the next release, `archive.py pack` makes `guion-linux-musl-<arch>.tar.gz` archives, which `get-guion.sh` installs on a musl system and the publishing workflow puts in the image. `.github/workflows/linux-static.yml` builds them, started by hand or by the Linux release workflow; neither has been run with it.
