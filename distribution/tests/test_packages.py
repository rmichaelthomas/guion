"""The pip and npm package builders, on a made-up release archive."""

import base64
import hashlib
import io
import json
import struct
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path

DISTRIBUTION = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(DISTRIBUTION))
from release_input import read_release  # noqa: E402

# A 64-bit Mach-O header with one LC_BUILD_VERSION command saying macOS 11.0.
MACHO = struct.pack("<8I", 0xFEEDFACF, 0x0100000C, 0, 2, 1, 24, 0, 0) + struct.pack(
    "<6I", 0x32, 24, 1, 11 << 16, 0, 0
)
APPLE_DOUBLE = bytes.fromhex("00051607") + b"\0" * 22


def make_archive(folder, extra=None, tamper=False):
    files = {
        "bin/guion": MACHO,
        "share/guion/LICENSE": b"licence\n",
        "share/guion/THIRD-PARTY-NOTICES.md": b"notices\n",
        "share/guion/stdlib/json.gu": b"# std:json\n",
    }
    manifest = {
        "release_id": "1.2.3-macos-aarch64-abc",
        "files": {name: hashlib.sha256(data).hexdigest() for name, data in files.items()},
    }
    files["share/guion/release-manifest.json"] = json.dumps(manifest).encode()
    if tamper:
        files["bin/guion"] = MACHO + b"!"
    files.update(extra or {})
    archive = folder / "guion-macos-aarch64.tar.gz"
    with tarfile.open(archive, "w:gz") as bundle:
        for name, data in files.items():
            member = tarfile.TarInfo(f"guion-macos-aarch64/{name}")
            member.size = len(data)
            bundle.addfile(member, io.BytesIO(data))
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    (folder / f"{archive.name}.sha256").write_text(f"{digest}  {archive.name}\n", encoding="utf-8")
    return archive


class PackageTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.folder = Path(self.temporary.name)

    def tearDown(self):
        self.temporary.cleanup()

    def build(self, script, archive):
        out = self.folder / "out"
        subprocess.run(
            [sys.executable, str(DISTRIBUTION / script), str(archive), "--out", str(out)],
            check=True,
            capture_output=True,
        )
        return out

    def test_an_archive_must_match_its_checksum_and_manifest(self):
        archive = make_archive(self.folder)
        self.assertEqual(read_release(archive).version, "1.2.3")
        archive.write_bytes(archive.read_bytes() + b"\0")
        with self.assertRaisesRegex(SystemExit, "checksum does not match"):
            read_release(archive)
        with self.assertRaisesRegex(SystemExit, "does not match the release manifest"):
            read_release(make_archive(self.folder, tamper=True))
        with self.assertRaisesRegex(SystemExit, "does not list"):
            read_release(make_archive(self.folder, extra={"share/guion/more": b"x"}))
        with self.assertRaisesRegex(SystemExit, "does not list"):
            read_release(make_archive(self.folder, extra={"share/guion/._LICENSE": b"not metadata"}))

    def test_apple_double_files_are_left_out(self):
        release = read_release(make_archive(self.folder, extra={"share/guion/._LICENSE": APPLE_DOUBLE}))
        self.assertNotIn("share/guion/._LICENSE", release.files)

    def test_wheel(self):
        out = self.build("pip/build_wheels.py", make_archive(self.folder))
        wheel = out / "guion-1.2.3-py3-none-macosx_11_0_arm64.whl"
        with zipfile.ZipFile(wheel) as bundle:
            names = bundle.namelist()
            script = bundle.getinfo("guion-1.2.3.data/scripts/guion")
            self.assertEqual(script.external_attr >> 16, 0o100755)
            self.assertIn("guion-1.2.3.data/data/share/guion/stdlib/json.gu", names)
            self.assertIn("guion-1.2.3.dist-info/licenses/THIRD-PARTY-NOTICES.md", names)
            record = bundle.read("guion-1.2.3.dist-info/RECORD").decode().splitlines()
            self.assertEqual([line.split(",")[0] for line in record], names)
            for line in record[:-1]:
                name, digest, size = line.split(",")
                data = bundle.read(name)
                encoded = base64.urlsafe_b64encode(hashlib.sha256(data).digest()).rstrip(b"=")
                self.assertEqual(digest, f"sha256={encoded.decode()}")
                self.assertEqual(int(size), len(data))

    def test_npm_packages(self):
        out = self.build("npm/build_packages.py", make_archive(self.folder))
        main = json.loads((out / "guion-lang/package.json").read_text(encoding="utf-8"))
        self.assertEqual(main["optionalDependencies"], {"guion-darwin-arm64": "1.2.3"})
        platform = json.loads((out / "guion-darwin-arm64/package.json").read_text(encoding="utf-8"))
        self.assertEqual((platform["os"], platform["cpu"], platform["version"]), (["darwin"], ["arm64"], "1.2.3"))
        self.assertTrue((out / "guion-darwin-arm64/bin/guion").stat().st_mode & 0o100)
        for package in ("guion-lang", "guion-darwin-arm64"):
            for notice in ("LICENSE", "THIRD-PARTY-NOTICES.md"):
                self.assertTrue((out / package / notice).is_file(), f"{package}/{notice}")
        self.assertTrue((out / "guion-darwin-arm64/share/guion/stdlib/json.gu").is_file())


if __name__ == "__main__":
    unittest.main()
