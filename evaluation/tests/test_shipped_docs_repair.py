"""Check an extracted Guion release archive: its docs, its manifest and the typo-repair flow.

Extract a release archive (`guion-<target>.tar.gz` or `.zip`) outside the source checkout and
point `GUION_INSTALL_ROOT` at the extracted folder, the one that holds `bin/` and `share/`:

    GUION_INSTALL_ROOT=/tmp/x/guion-macos-aarch64 \
    python3 -m unittest evaluation/tests/test_shipped_docs_repair.py

`GUION_BINARY` names the binary to run (default `bin/guion`, or `bin/guion.exe` when only that
exists). When the binary cannot run on this machine (a Windows archive on a Mac), the checks that
run it are skipped and the static checks still run; set `GUION_VERSION` (for example `0.12.0`) so
the manifest's `release_id` can still be compared with the version the archive should carry.
Without GUION_INSTALL_ROOT every test is skipped.
"""

from pathlib import Path
import hashlib
import json
import os
import re
import subprocess
import tempfile
import unittest


_ROOT_TEXT = os.environ.get("GUION_INSTALL_ROOT")
INSTALL_ROOT = Path(_ROOT_TEXT) if _ROOT_TEXT else Path(".")
SHARE = INSTALL_ROOT / "share" / "guion"


def _find_binary():
    named = os.environ.get("GUION_BINARY")
    if named:
        return Path(named)
    for name in ("bin/guion", "bin/guion.exe"):
        if (INSTALL_ROOT / name).is_file():
            return INSTALL_ROOT / name
    return INSTALL_ROOT / "bin" / "guion"


GUION = _find_binary()
CLEAN_ENV = {key: value for key, value in os.environ.items() if key != "GUION_STDLIB_ROOT"}


def _version_line():
    """The binary's `--version` output, or None when it cannot run here."""
    try:
        done = subprocess.run(
            [str(GUION), "--version"],
            capture_output=True,
            text=True,
            timeout=30,
            env=CLEAN_ENV,
        )
    except (OSError, subprocess.SubprocessError):
        return None
    return done.stdout.strip() if done.returncode == 0 else None


VERSION_LINE = _version_line() if _ROOT_TEXT and GUION.is_file() else None


def _run(arguments, cwd):
    return subprocess.run(
        [str(GUION), *arguments],
        cwd=cwd,
        text=True,
        capture_output=True,
        check=False,
        timeout=60,
        env=CLEAN_ENV,
    )


class InstalledArchive(unittest.TestCase):
    def setUp(self):
        if not _ROOT_TEXT:
            self.skipTest("GUION_INSTALL_ROOT names no extracted release archive")

    def needs_runnable_binary(self):
        if VERSION_LINE is None:
            self.skipTest(f"{GUION} does not run on this machine")


class ShippedDocsRepair(InstalledArchive):
    def test_machine_diagnostic_and_shipped_host_docs_repair_a_program(self):
        self.needs_runnable_binary()
        reference = SHARE / "docs/reference.md"
        host_api = SHARE / "language/host-api.md"
        self.assertTrue(reference.is_file(), f"shipped reference missing: {reference}")
        self.assertTrue(host_api.is_file(), f"shipped host API missing: {host_api}")
        self.assertIn("check", reference.read_text(encoding="utf-8"))
        self.assertIn("print(value: Any) -> Unit", host_api.read_text(encoding="utf-8"))

        with tempfile.TemporaryDirectory(prefix="guion shipped docs repair ") as temp:
            project = Path(temp) / "repair sample"
            project.mkdir()
            source = project / "main.gu"
            source.write_text(
                'fn main() -> Unit:\n    prnit("repaired")\n\n'
                "fn test_example() -> Unit:\n    assert(2 + 2 == 4)\n",
                encoding="utf-8",
            )
            broken = _run(["check", str(source), "--json"], temp)
            self.assertEqual(broken.returncode, 1, broken.stderr)
            report = json.loads(broken.stdout)
            self.assertEqual(report["kind"], "guion_diagnostic")
            self.assertEqual(report["diagnostic"]["code"], "E_NAME_UNKNOWN")
            self.assertEqual(report["diagnostic"]["line"], 2)
            self.assertIn("print", report["diagnostic"]["suggestions"])

            # The suggestion names the host API's documented output function; apply it.
            source.write_text(
                source.read_text(encoding="utf-8").replace("prnit(", "print("),
                encoding="utf-8",
            )
            checked = _run(["check", str(source), "--json"], temp)
            self.assertEqual(checked.returncode, 0, checked.stdout + checked.stderr)
            self.assertEqual(json.loads(checked.stdout)["kind"], "guion_check_report")

            run = _run(["run", "--json", str(source)], temp)
            self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
            run_report = json.loads(run.stdout)
            self.assertEqual(run_report["kind"], "guion_run_report")
            self.assertEqual(run_report["program_stdout"], "repaired\n")

            tests = _run(["test", str(source), "--json"], temp)
            self.assertEqual(tests.returncode, 0, tests.stdout + tests.stderr)
            test_report = json.loads(tests.stdout)
            self.assertEqual(test_report["kind"], "guion_test_report")
            self.assertEqual(test_report["summary"]["passed"], 1)

    def test_a_source_free_artifact_runs(self):
        self.needs_runnable_binary()
        with tempfile.TemporaryDirectory(prefix="guion shipped artifact ") as temp:
            source = Path(temp) / "shout.gu"
            artifact = Path(temp) / "shout.guc"
            source.write_text(
                'import "std:text"\n\n'
                "fn main() -> Unit:\n"
                '    print(text_upper("artifact ok"))\n',
                encoding="utf-8",
            )
            built = _run(["build", str(source), "-o", str(artifact)], temp)
            self.assertEqual(built.returncode, 0, built.stdout + built.stderr)
            self.assertRegex(built.stdout, r"artifact format \d+")
            source.unlink()
            run = _run(["run", str(artifact)], temp)
            self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
            self.assertEqual(run.stdout, "ARTIFACT OK\n")


class ShippedFiles(InstalledArchive):
    def test_compatibility_guide_formats_match_reference_and_binary(self):
        guide = SHARE / "docs/compatibility-and-migrations.md"
        self.assertTrue(guide.is_file(), f"compatibility guide missing: {guide}")
        text = guide.read_text(encoding="utf-8")
        # The first entry that states a range is the newest one.
        supported = re.search(r"reads formats 14 through (\d+) and writes (\d+)", text)
        reference = (SHARE / "docs/reference.md").read_text(encoding="utf-8")
        current = re.search(r"The current format is (\d+)", reference)
        self.assertIsNotNone(supported, "compatibility guide must state the reader and writer formats")
        self.assertIsNotNone(current, "reference must state the current artifact format")
        self.assertEqual(supported.group(1), supported.group(2))
        self.assertEqual(supported.group(2), current.group(1))
        if VERSION_LINE is not None:
            self.assertIn(f"artifact format {current.group(1)}", VERSION_LINE)

    def test_readme_says_the_core_commands_do_not_require_python(self):
        readme = SHARE / "README.md"
        self.assertTrue(readme.is_file(), f"shipped README missing: {readme}")
        text = readme.read_text(encoding="utf-8")
        self.assertIn("The core commands do not require Python", text)
        self.assertIn("release manifest", text)
        self.assertIn("licenses/", text)

    def test_language_docs_and_licenses_are_shipped(self):
        for name in (
            "language/spec.md",
            "language/host-api.md",
            "artifact-format.md",
            "LICENSE",
            "THIRD-PARTY-NOTICES.md",
            "native-components.lock.json",
            "licenses/RUST-DEPENDENCIES.md",
            "licenses/native/UPSTREAM-NOTICES.md",
            "licenses/native/libical-LGPL-2.1.txt",
        ):
            self.assertTrue((SHARE / name).is_file(), f"shipped file missing: share/guion/{name}")
        licenses = SHARE / "licenses/rust"
        self.assertTrue(licenses.is_dir(), "Rust dependency licenses are missing")
        self.assertGreater(len(list(licenses.glob("*/*"))), 0, "no Rust dependency license texts")
        self.assertTrue((SHARE / "stdlib").is_dir(), "the standard library is missing")

    def test_release_manifest_matches_the_files_and_the_binary(self):
        manifest_path = SHARE / "release-manifest.json"
        self.assertTrue(manifest_path.is_file(), f"release manifest missing: {manifest_path}")
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        self.assertIs(manifest["python_or_uv_required"], False)
        files = manifest["files"]
        self.assertTrue(files, "release manifest lists no files")
        for relative, digest in files.items():
            path = INSTALL_ROOT / relative
            self.assertTrue(path.is_file(), f"manifest file missing from the archive: {relative}")
            self.assertEqual(hashlib.sha256(path.read_bytes()).hexdigest(), digest, relative)
        shipped = {
            path.relative_to(INSTALL_ROOT).as_posix()
            for path in INSTALL_ROOT.rglob("*")
            if path.is_file()
        }
        unlisted = shipped - set(files) - {"share/guion/release-manifest.json"}
        self.assertFalse(
            unlisted,
            f"files in the archive that the manifest does not list: {sorted(unlisted)[:5]}",
        )
        binary = GUION.relative_to(INSTALL_ROOT).as_posix() if GUION.is_relative_to(INSTALL_ROOT) else None
        if binary:
            self.assertEqual(manifest["runtime_binary_sha256"], files[binary])
        if VERSION_LINE:
            version = re.match(r"guion (\S+) ", VERSION_LINE).group(1)
        else:
            version = os.environ.get("GUION_VERSION")
        if version is None:
            self.skipTest("the binary cannot run here and GUION_VERSION is not set")
        self.assertTrue(
            manifest["release_id"].startswith(f"{version}-"),
            f"release_id {manifest['release_id']!r} does not start with the binary's version {version}",
        )


if __name__ == "__main__":
    unittest.main()
