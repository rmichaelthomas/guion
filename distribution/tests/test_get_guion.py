"""get-guion.sh picks the archive for the system, and the musl archives install with it.

The system commands it asks are replaced by stand-ins, so this needs no Linux and no network.
"""

import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

DISTRIBUTION = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(DISTRIBUTION / "linux-static"))
import archive  # noqa: E402


@unittest.skipIf(os.name == "nt", "a POSIX shell script")
class GetGuionTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.folder = Path(self.temporary.name)
        self.bin = self.folder / "stand-ins"
        self.bin.mkdir()

    def tearDown(self):
        self.temporary.cleanup()

    def stand_in(self, name, body):
        path = self.bin / name
        path.write_text(f"#!/bin/sh\n{body}\n", encoding="utf-8")
        path.chmod(0o755)

    def system(self, machine, getconf, ldd):
        self.stand_in("uname", f'case $1 in -s) echo Linux ;; *) echo {machine} ;; esac')
        self.stand_in("getconf", getconf)
        self.stand_in("ldd", ldd)

    def get(self):
        environment = dict(os.environ, PATH=f"{self.bin}{os.pathsep}{os.environ['PATH']}")
        return subprocess.run(
            ["sh", str(DISTRIBUTION / "get-guion.sh"), "--prefix", str(self.folder / "prefix")],
            env=environment,
            capture_output=True,
            text=True,
        )

    def test_the_archive_follows_the_c_library(self):
        # A download that fails ends the script, after it has said what it asked for.
        self.stand_in("curl", "exit 22")
        glibc = ("echo 'glibc 2.36'", "echo 'ldd (Debian GLIBC 2.36) 2.36'")
        musl = ("exit 1", "echo 'musl libc (aarch64)' >&2; exit 1")
        for machine, probes, expected in (
            ("x86_64", glibc, "guion-debian-x86_64.tar.gz"),
            ("aarch64", glibc, "guion-debian-aarch64.tar.gz"),
            ("x86_64", musl, "guion-linux-musl-x86_64.tar.gz"),
            ("arm64", musl, "guion-linux-musl-aarch64.tar.gz"),
        ):
            with self.subTest(expected=expected):
                self.system(machine, *probes)
                result = self.get()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(f"Downloading {expected}", result.stdout)
                self.assertEqual("releases after 0.17.0" in result.stderr, "musl" in expected)

    def test_a_musl_archive_installs(self):
        out = self.folder / "out"
        local = out / "rootfs-amd64/usr/local"
        (local / "bin").mkdir(parents=True)
        (local / "share/guion").mkdir(parents=True)
        (local / "bin/guion").write_text("#!/bin/sh\necho stand-in guion\n", encoding="utf-8")
        (local / "share/guion/LICENSE").write_text("licence\n", encoding="utf-8")
        archives = self.folder / "archives"
        archive.pack(out, archives, version="1.2.3")

        self.system("x86_64", "exit 1", "echo 'musl libc (x86_64)' >&2; exit 1")
        # curl -fsSL -o DESTINATION URL, served from the folder of archives.
        self.stand_in("curl", f'cp "{archives}/$(basename "$4")" "$3"')
        result = self.get()
        self.assertEqual(result.returncode, 0, result.stderr)
        command = self.folder / "prefix/bin/guion"
        self.assertEqual(subprocess.check_output([str(command)], text=True), "stand-in guion\n")

    def test_archives_unpack_to_the_image_folders(self):
        out = self.folder / "out"
        for arch in ("amd64", "arm64"):
            local = out / f"rootfs-{arch}/usr/local/bin"
            local.mkdir(parents=True)
            (local / "guion").write_bytes(arch.encode())
        archives = self.folder / "archives"
        archive.pack(out, archives, version="1.2.3")

        with self.assertRaisesRegex(SystemExit, "not 9.9.9"):
            archive.unpack(archives, self.folder / "other", version="9.9.9")
        image = self.folder / "image"
        archive.unpack(archives, image, version="1.2.3")
        self.assertEqual((image / "rootfs-arm64/usr/local/bin/guion").read_bytes(), b"arm64")
        self.assertTrue(os.access(image / "rootfs-amd64/usr/local/bin/guion", os.X_OK))
        self.assertTrue((image / "rootfs-amd64/tmp").is_dir())
        shutil.rmtree(image)
        first = archives / "guion-linux-musl-aarch64.tar.gz"
        first.write_bytes(first.read_bytes() + b"\0")
        with self.assertRaisesRegex(SystemExit, "checksum"):
            archive.unpack(archives, image)


if __name__ == "__main__":
    unittest.main()
