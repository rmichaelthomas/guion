# Python wheels of `guion`

`build_wheels.py` turns Guion release archives into wheels named `guion`, one per platform, so that `pip install guion` or `uvx guion` can install the binary and its standard library. The wheels contain no Python code, and nothing is downloaded when `guion` runs. **Nothing here publishes; the wheels are not on PyPI.**

## Build

```sh
gh release download vX.Y.Z --repo rmichaelthomas/guion --pattern 'guion-*.tar.gz*' --pattern 'guion-*.zip*' --dir archives
python3 distribution/pip/build_wheels.py archives/guion-*.tar.gz archives/guion-*.zip --out wheels
```

An archive is refused unless it matches its `.sha256` file and every file in it matches the release manifest. The version comes from the manifest. The wheel carries the release's `LICENSE`, `THIRD-PARTY-NOTICES.md` and dependency licences.

The platform tag is read from the binary: the minimum macOS from its load commands, and the newest glibc symbol version it names for Linux. The Linux tags have not been checked with `auditwheel`.

## Check

```sh
python3 -m unittest discover -s distribution/tests -p 'test_packages.py'
sh distribution/tests/check_packages.sh guion-macos-aarch64.tar.gz
```

The first tests the builders on a made-up archive. The second builds from a real archive for the machine it runs on, installs the wheel and the npm packages into temporary folders and runs a program.

## Before publishing

- Release 0.17.0's binary looks for its standard library beside the path it was started from. It works through `pip install` and `uvx`, but not through a link to it, which `uv tool install` and `pipx` make. Releases after 0.17.0 follow the link.
- Windows and Linux wheels have been built but not installed or run.
