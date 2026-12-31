#!/usr/bin/env python3
"""Turns build.sh's root filesystems into release archives, and back. Standard library only.

    python3 distribution/linux-static/archive.py pack OUT_DIR ARCHIVE_DIR
    python3 distribution/linux-static/archive.py unpack ARCHIVE_DIR OUT_DIR

`pack` writes guion-linux-musl-<arch>.tar.gz and its .sha256, laid out like the other release
archives, so get-guion.sh installs them the same way. `unpack` checks archives against their
checksums and release manifests and rebuilds the root filesystems the Dockerfile copies.
"""

import hashlib
import io
import json
import re
import sys
import tarfile
from pathlib import Path

DISTRIBUTION = Path(__file__).resolve().parents[1]
ROOT = DISTRIBUTION.parent
# Docker architecture -> release architecture.
ARCHES = {"arm64": "aarch64", "amd64": "x86_64"}


def workspace_version():
    text = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    return re.search(r'^version = "([^"]+)"', text, re.M)[1]


def pack(out, archives, version=None):
    version = version or workspace_version()
    archives.mkdir(parents=True, exist_ok=True)
    made = []
    for docker_arch, arch in ARCHES.items():
        local = out / f"rootfs-{docker_arch}" / "usr/local"
        if not local.is_dir():
            continue
        files = {
            path.relative_to(local).as_posix(): path.read_bytes()
            for path in sorted(local.rglob("*"))
            if path.is_file()
        }
        files["install.sh"] = (DISTRIBUTION / "install.sh").read_bytes()
        digests = {name: hashlib.sha256(data).hexdigest() for name, data in files.items()}
        files["share/guion/release-manifest.json"] = (
            json.dumps(
                {
                    "schema_version": 1,
                    "release_id": f"{version}-linux-musl-{arch}-{digests['bin/guion'][:12]}",
                    "target": f"{arch}-unknown-linux-musl",
                    "files": digests,
                },
                indent=2,
                sort_keys=True,
            )
            + "\n"
        ).encode()
        top = f"guion-linux-musl-{arch}"
        archive = archives / f"{top}.tar.gz"
        with tarfile.open(archive, "w:gz") as bundle:
            for name in sorted(files):
                member = tarfile.TarInfo(f"{top}/{name}")
                member.size = len(files[name])
                member.mode = 0o755 if name in ("bin/guion", "install.sh") else 0o644
                bundle.addfile(member, io.BytesIO(files[name]))
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        archive.with_name(f"{archive.name}.sha256").write_text(f"{digest}  {archive.name}\n", encoding="utf-8")
        made.append(archive)
    if not made:
        raise SystemExit(f"no root filesystem under {out}; run build.sh first")
    return made


def unpack(archives, out, version=None):
    for docker_arch, arch in ARCHES.items():
        top = f"guion-linux-musl-{arch}"
        archive = archives / f"{top}.tar.gz"
        checksum = archive.with_name(f"{archive.name}.sha256")
        if not archive.is_file() or not checksum.is_file():
            raise SystemExit(f"{archive.name} and its .sha256 are needed")
        data = archive.read_bytes()
        if hashlib.sha256(data).hexdigest() != checksum.read_text(encoding="utf-8").split()[0]:
            raise SystemExit(f"{archive.name}: checksum does not match")
        with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as bundle:
            files = {}
            for member in bundle:
                parts = member.name.split("/")
                if not member.isfile() or parts[0] != top or ".." in parts:
                    raise SystemExit(f"{archive.name}: unexpected entry {member.name}")
                files["/".join(parts[1:])] = bundle.extractfile(member).read()
        manifest = json.loads(files.pop("share/guion/release-manifest.json"))
        if set(manifest["files"]) != set(files) or any(
            hashlib.sha256(files[name]).hexdigest() != digest for name, digest in manifest["files"].items()
        ):
            raise SystemExit(f"{archive.name}: files do not match the release manifest")
        if version and not manifest["release_id"].startswith(f"{version}-"):
            raise SystemExit(f"{archive.name} is {manifest['release_id']}, not {version}")

        stage = out / f"rootfs-{docker_arch}"
        if stage.exists():
            raise SystemExit(f"{stage} already exists")
        for name, content in files.items():
            if name == "install.sh":
                continue
            path = stage / "usr/local" / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(content)
            path.chmod(0o755 if name == "bin/guion" else 0o644)
        for folder in ("tmp", "work"):
            (stage / folder).mkdir()
            (stage / folder).chmod(0o1777)


def main(arguments):
    if len(arguments) not in (3, 4) or arguments[0] not in ("pack", "unpack"):
        raise SystemExit("usage: archive.py pack OUT_DIR ARCHIVE_DIR | unpack ARCHIVE_DIR OUT_DIR [VERSION]")
    source, destination = Path(arguments[1]), Path(arguments[2])
    if arguments[0] == "pack":
        for archive in pack(source, destination):
            print(archive)
    else:
        unpack(source, destination, arguments[3] if len(arguments) == 4 else None)


if __name__ == "__main__":
    main(sys.argv[1:])
