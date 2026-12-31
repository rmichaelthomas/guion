# npm packages of `guion` (`guion-lang` on npm)

`build_packages.py` turns Guion release archives into a `guion` package and one package per platform (`guion-darwin-arm64`, `guion-darwin-x64`, `guion-linux-arm64`, `guion-linux-x64`, `guion-win32-x64`), which `guion` lists as optional dependencies. npm installs the one that matches; a launcher in `guion` runs its binary. **Nothing here publishes; the packages are not on npm.**

## Build

```sh
python3 distribution/npm/build_packages.py archives/guion-*.tar.gz archives/guion-*.zip --out packages
mkdir tarballs
for folder in packages/*; do npm pack "./$folder" --pack-destination tarballs; done
```

Give every platform in one run: `guion-lang`, the package people install, depends on exactly the platforms it was built with. An archive is refused unless it matches its `.sha256` file and every file in it matches the release manifest. The version comes from the manifest, and each package carries the release's `LICENSE` and `THIRD-PARTY-NOTICES.md`.

## Check

See [`../pip/README.md`](../pip/README.md#check); the same two commands cover both kinds of package.

## Before publishing

- Publish the platform packages before `guion-lang`.
- On Windows, the package has been built but not installed or run; on Linux, likewise.
