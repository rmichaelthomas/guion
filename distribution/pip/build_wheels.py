#!/usr/bin/env python3
"""Builds `guion` wheels from release archives. Standard library only; publishes nothing.

    python3 distribution/pip/build_wheels.py guion-macos-aarch64.tar.gz --out DIR

Each archive needs its `.sha256` file beside it. A wheel puts the binary in the environment's
scripts folder and the release's share/guion files at <prefix>/share/guion, which is where the
binary looks for its standard library.
"""

import argparse
import base64
import hashlib
import re
import struct
import sys
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from release_input import read_release  # noqa: E402

LC_BUILD_VERSION = 0x32
LC_VERSION_MIN_MACOSX = 0x24
MACHO_64 = 0xFEEDFACF


def macos_minimum(binary):
    """The oldest macOS a 64-bit Mach-O binary says it runs on."""
    magic, _cpu, _sub, _type, commands = struct.unpack_from("<5I", binary)
    if magic != MACHO_64:
        raise SystemExit("the macOS binary is not a 64-bit Mach-O file")
    offset = 32
    for _ in range(commands):
        command, size = struct.unpack_from("<2I", binary, offset)
        if command in (LC_BUILD_VERSION, LC_VERSION_MIN_MACOSX):
            field = offset + (12 if command == LC_BUILD_VERSION else 8)
            version = struct.unpack_from("<I", binary, field)[0]
            return version >> 16, (version >> 8) & 0xFF
        offset += size
    raise SystemExit("the macOS binary states no minimum version")


def glibc_minimum(binary):
    """The newest glibc 2.x symbol version the binary names."""
    minors = [int(found) for found in re.findall(rb"GLIBC_2\.(\d+)", binary)]
    if not minors:
        raise SystemExit("the Linux binary names no glibc version")
    return max(minors)


def platform_tag(release):
    if release.os == "darwin":
        major, minor = macos_minimum(release.binary)
        if major >= 11:
            minor = 0
        return f"macosx_{major}_{minor}_{'arm64' if release.cpu == 'arm64' else 'x86_64'}"
    if release.os == "linux":
        machine = "aarch64" if release.cpu == "arm64" else "x86_64"
        return f"manylinux_2_{glibc_minimum(release.binary)}_{machine}"
    return "win_amd64"


def metadata(release, readme):
    return "\n".join(
        [
            "Metadata-Version: 2.4",
            "Name: guion",
            f"Version: {release.version}",
            "Summary: The Guion programming language: compiler, runtime and tools",
            "License-Expression: MIT",
            "License-File: LICENSE",
            "License-File: THIRD-PARTY-NOTICES.md",
            "Project-URL: Source, https://github.com/rmichaelthomas/guion",
            "Description-Content-Type: text/markdown",
            "",
            readme,
        ]
    )


README = """# Guion

The `guion` command: compiler, runtime and tools for the Guion programming language, which is
pre-1.0. This package holds the binary and standard library from a Guion release; nothing is
downloaded when it runs.

See <https://github.com/rmichaelthomas/guion>.
"""


def build_wheel(release, out):
    version = release.version
    tag = f"py3-none-{platform_tag(release)}"
    info = f"guion-{version}.dist-info"
    data = f"guion-{version}.data"
    shared = release.shared()

    entries = [(f"{data}/scripts/{release.binary_name}", release.binary, 0o755)]
    entries += [(f"{data}/data/share/guion/{name}", shared[name], 0o644) for name in sorted(shared)]
    entries += [
        (f"{info}/METADATA", metadata(release, README).encode(), 0o644),
        (
            f"{info}/WHEEL",
            f"Wheel-Version: 1.0\nGenerator: guion build_wheels\nRoot-Is-Purelib: false\nTag: {tag}\n".encode(),
            0o644,
        ),
        (f"{info}/licenses/LICENSE", shared["LICENSE"], 0o644),
        (f"{info}/licenses/THIRD-PARTY-NOTICES.md", shared["THIRD-PARTY-NOTICES.md"], 0o644),
    ]

    record = []
    for name, content, _mode in entries:
        if "," in name or '"' in name:
            raise SystemExit(f"a file name RECORD cannot hold unquoted: {name}")
        digest = base64.urlsafe_b64encode(hashlib.sha256(content).digest()).rstrip(b"=").decode()
        record.append(f"{name},sha256={digest},{len(content)}")
    record.append(f"{info}/RECORD,,")
    entries.append((f"{info}/RECORD", ("\n".join(record) + "\n").encode(), 0o644))

    out.mkdir(parents=True, exist_ok=True)
    wheel = out / f"guion-{version}-{tag}.whl"
    with zipfile.ZipFile(wheel, "w") as bundle:
        for name, content, mode in entries:
            # A fixed time, so the same archive gives the same wheel.
            entry = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            entry.external_attr = (0o100000 | mode) << 16
            entry.create_system = 3
            bundle.writestr(entry, content, compress_type=zipfile.ZIP_DEFLATED)
    return wheel


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("archives", nargs="+", type=Path, help="release archives, each with its .sha256")
    parser.add_argument("--out", required=True, type=Path, help="folder for the wheels")
    arguments = parser.parse_args()
    # The static musl archives are for get-guion.sh and the container image, not for these.
    releases = [read_release(archive) for archive in arguments.archives if "linux-musl" not in archive.name]
    if not releases:
        raise SystemExit("no release archive to build from")
    if len({release.version for release in releases}) > 1:
        raise SystemExit("the archives are not all of one version")
    for release in releases:
        print(build_wheel(release, arguments.out))


if __name__ == "__main__":
    main()
