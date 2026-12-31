#!/usr/bin/env python3
"""Builds the `guion` npm packages from release archives. Standard library only; publishes nothing.

    python3 distribution/npm/build_packages.py guion-macos-aarch64.tar.gz --out DIR

Writes one package folder per archive (`guion-<os>-<cpu>`, holding the binary and share/guion)
and the `guion` package, whose launcher runs the one npm installed for the machine. Run
`npm pack` in each folder to make its tarball.
"""

import argparse
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from release_input import read_release  # noqa: E402

REPOSITORY = {"type": "git", "url": "git+https://github.com/rmichaelthomas/guion.git"}
NOTICES = ("LICENSE", "THIRD-PARTY-NOTICES.md")


def platform_name(release):
    return f"guion-{release.os}-{release.cpu}"


def write(folder, name, content, mode=0o644):
    path = folder / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(content)
    path.chmod(mode)


def write_json(folder, name, value):
    write(folder, name, (json.dumps(value, indent=2) + "\n").encode())


def build_platform(release, out):
    folder = out / platform_name(release)
    shared = release.shared()
    package = {
        "name": platform_name(release),
        "version": release.version,
        "description": f"The guion binary and standard library for {release.os} {release.cpu}",
        "license": "MIT",
        "repository": REPOSITORY,
        "os": [release.os],
        "cpu": [release.cpu],
    }
    if release.os == "linux":
        package["libc"] = ["glibc"]
    write_json(folder, "package.json", package)
    write(folder, f"bin/{release.binary_name}", release.binary, 0o755)
    for name, content in shared.items():
        write(folder, f"share/guion/{name}", content)
    for name in NOTICES:
        write(folder, name, shared[name])
    write(
        folder,
        "README.md",
        f"# {platform_name(release)}\n\nInstalled by the `guion-lang` package; not meant to be used by itself.\n".encode(),
    )
    return folder


def build_main(releases, out):
    # npm refuses the name `guion` as too similar to `luxon`; the command it installs is still `guion`.
    folder = out / "guion-lang"
    version = releases[0].version
    write_json(
        folder,
        "package.json",
        {
            "name": "guion-lang",
            "version": version,
            "description": "The Guion programming language: compiler, runtime and tools",
            "license": "MIT",
            "repository": REPOSITORY,
            "bin": {"guion": "bin/guion.js"},
            "engines": {"node": ">=18"},
            "optionalDependencies": {platform_name(release): version for release in releases},
        },
    )
    write(folder, "bin/guion.js", (HERE / "launcher.js").read_bytes(), 0o755)
    for name in NOTICES:
        write(folder, name, releases[0].shared()[name])
    write(folder, "README.md", (HERE / "package-README.md").read_bytes())
    return folder


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("archives", nargs="+", type=Path, help="release archives, each with its .sha256")
    parser.add_argument("--out", required=True, type=Path, help="folder for the packages")
    arguments = parser.parse_args()
    # The static musl archives are for get-guion.sh and the container image, not for these.
    releases = [read_release(archive) for archive in arguments.archives if "linux-musl" not in archive.name]
    if not releases:
        raise SystemExit("no release archive to build from")
    if len({release.version for release in releases}) > 1:
        raise SystemExit("the archives are not all of one version")
    if len({platform_name(release) for release in releases}) != len(releases):
        raise SystemExit("two archives are for the same platform")
    if arguments.out.exists() and any(arguments.out.iterdir()):
        raise SystemExit(f"{arguments.out} is not empty")
    for release in releases:
        print(build_platform(release, arguments.out))
    print(build_main(releases, arguments.out))


if __name__ == "__main__":
    main()
