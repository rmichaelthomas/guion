"""Reads a Guion release archive for the pip and npm package builders.

An archive is accepted only when it matches its published `.sha256` file and every file matches
the hash its own release-manifest.json records. Standard library only.
"""

import hashlib
import io
import json
import re
import tarfile
import zipfile
from pathlib import Path, PurePosixPath

# Release archive slug -> (operating system, CPU) as this module names them.
TARGETS = {
    "macos-aarch64": ("darwin", "arm64"),
    "macos-x86_64": ("darwin", "x64"),
    "debian-aarch64": ("linux", "arm64"),
    "debian-x86_64": ("linux", "x64"),
    "windows-x86_64": ("win32", "x64"),
}


class Release:
    """One verified release: its version, platform and files."""

    def __init__(self, slug, version, files, revision):
        self.slug = slug
        self.version = version
        self.files = files  # path inside the archive's top folder -> bytes
        self.revision = revision
        self.os, self.cpu = TARGETS[slug]
        self.binary_name = "guion.exe" if self.os == "win32" else "guion"
        self.binary = files[f"bin/{self.binary_name}"]

    def shared(self):
        """The files under share/guion, keyed by their path inside it."""
        prefix = "share/guion/"
        return {name[len(prefix):]: data for name, data in self.files.items() if name.startswith(prefix)}


def expected_digest(archive, checksum):
    """The SHA-256 a checksum file records for the archive."""
    for line in checksum.read_text(encoding="utf-8").splitlines():
        parts = line.split()
        if len(parts) == 2 and parts[1].lstrip("*") == archive.name:
            return parts[0].lower()
    raise SystemExit(f"{checksum} has no checksum for {archive.name}")


def _members(archive, data):
    if archive.name.endswith(".zip"):
        with zipfile.ZipFile(io.BytesIO(data)) as bundle:
            for info in bundle.infolist():
                if not info.is_dir():
                    yield info.filename, bundle.read(info)
        return
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as bundle:
        for member in bundle:
            if member.isdir():
                continue
            if not member.isfile():
                raise SystemExit(f"{archive.name}: {member.name} is not a regular file")
            yield member.name, bundle.extractfile(member).read()


def drop_apple_double(files):
    """Removes the `._` metadata files macOS tar stores beside others (release 0.17.0 has them).

    Only a file that is AppleDouble data and sits beside the file it describes is removed.
    """
    for name in list(files):
        folder, slash, base = name.rpartition("/")
        if (
            base.startswith("._")
            and f"{folder}{slash}{base[2:]}" in files
            and files[name][:4] == bytes.fromhex("00051607")
        ):
            del files[name]


def read_release(archive, checksum=None):
    """Verifies and reads `archive`, a `guion-<platform>.tar.gz` or `.zip`."""
    archive = Path(archive)
    match = re.fullmatch(r"guion-(.+?)\.(tar\.gz|zip)", archive.name)
    if not match or match[1] not in TARGETS:
        raise SystemExit(f"{archive.name}: not a Guion release archive name")
    slug = match[1]
    checksum = Path(checksum) if checksum else archive.with_name(archive.name + ".sha256")
    data = archive.read_bytes()
    if hashlib.sha256(data).hexdigest() != expected_digest(archive, checksum):
        raise SystemExit(f"{archive.name}: checksum does not match {checksum.name}")

    files = {}
    for name, content in _members(archive, data):
        path = PurePosixPath(name.replace("\\", "/"))
        if path.is_absolute() or ".." in path.parts or path.parts[0] != f"guion-{slug}":
            raise SystemExit(f"{archive.name}: unexpected path {name}")
        files[path.relative_to(f"guion-{slug}").as_posix()] = content
    drop_apple_double(files)

    manifest = json.loads(files["share/guion/release-manifest.json"])
    for name, digest in manifest["files"].items():
        if hashlib.sha256(files.get(name, b"")).hexdigest() != digest:
            raise SystemExit(f"{archive.name}: {name} does not match the release manifest")
    unlisted = set(files) - set(manifest["files"]) - {"share/guion/release-manifest.json"}
    if unlisted:
        raise SystemExit(f"{archive.name}: files the manifest does not list: {sorted(unlisted)}")
    for required in ("share/guion/LICENSE", "share/guion/THIRD-PARTY-NOTICES.md"):
        if required not in files:
            raise SystemExit(f"{archive.name}: {required} is missing")
    return Release(slug, manifest_version(manifest), files, manifest.get("source_revision"))


def manifest_version(manifest):
    """The version at the start of the manifest's `release_id` (`0.17.0-macos-aarch64-...`)."""
    identity = str(manifest.get("release_id", ""))
    match = re.match(r"(\d+\.\d+\.\d+)-", identity)
    if not match:
        raise SystemExit(f"the release manifest names no plain version: {identity!r}")
    return match[1]
