#!/usr/bin/env python3
"""Capture what the compiler and the --json reports produce for every tracked Guion program.

For each .gu file (and each project directory with a guion.toml) this builds an artifact and runs
check, lint and inspect with --json, then records the exit code and a SHA-256 of every output and
of the artifact bytes. Run it with the binary built before the JSON engine switch and again with
the binary built after; the two output files must be identical.

    python3 capture_outputs.py --binary target/release/guion --out before.tsv
"""
import argparse
import hashlib
import json
import os
import subprocess
import sys
import tempfile

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", "..", ".."))


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()[:16] + ":" + str(len(data))


SCRATCH = b""


VOLATILE = ("nanosecond", "elapsed", "duration", "_ms", "millisecond", "seconds", "timestamp")


def steady(value):
    """A run report carries timings and a package report carries a hash of the guion binary
    itself; a run report also says whether the compile cache hit; all differ between two builds of the same source, so drop them before hashing."""
    if isinstance(value, dict):
        return {
            key: steady(inner)
            for key, inner in value.items()
            if not any(word in key for word in VOLATILE) and key not in ("package_metadata_sha256", "source_cache")
        }
    if isinstance(value, list):
        return [steady(inner) for inner in value]
    return value


def run(binary, args, cwd):
    try:
        result = subprocess.run(
            [binary] + args, cwd=cwd, capture_output=True, timeout=20, stdin=subprocess.DEVNULL
        )
    except subprocess.TimeoutExpired:
        return -1, "timeout", "timeout"
    out = result.stdout.replace(SCRATCH, b"<scratch>") if SCRATCH else result.stdout
    err = result.stderr.replace(SCRATCH, b"<scratch>") if SCRATCH else result.stderr
    if args and args[0] in ("run", "package", "test"):
        try:
            out = json.dumps(steady(json.loads(out)), sort_keys=True).encode()
        except ValueError:
            pass
    return result.returncode, sha(out), sha(err)


def dirty(paths):
    """The paths git reports as modified or untracked under `paths`."""
    out = subprocess.run(
        ["git", "status", "--porcelain", "-z", "--untracked-files=all", "--"] + paths,
        cwd=ROOT, capture_output=True, check=True,
    ).stdout.decode()
    return {entry[3:] for entry in out.split("\0") if entry}


def tracked(patterns):
    out = subprocess.run(
        ["git", "ls-files", "-z"] + patterns, cwd=ROOT, capture_output=True, check=True
    ).stdout
    return sorted(p for p in out.decode().split("\0") if p)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", required=True)
    parser.add_argument("--out", required=True)
    args = parser.parse_args()
    binary = os.path.abspath(args.binary)
    sources = [p for p in tracked(["*.gu"]) if not p.startswith("language/self_host/")]
    projects = sorted({os.path.dirname(p) for p in tracked(["*guion.toml"])
                       if not p.startswith("language/self_host/")})
    lines = []
    global SCRATCH
    before_dirty = dirty(projects) if projects else set()
    with tempfile.TemporaryDirectory() as scratch:
        SCRATCH = scratch.encode()
        for index, target in enumerate(sources + projects):
            artifact = os.path.join(scratch, f"{index}.gub")
            cwd = ROOT
            build = run(binary, ["build", target, "-o", artifact], cwd)
            digest = sha(open(artifact, "rb").read()) if os.path.exists(artifact) else "-"
            row = [target, "build", str(build[0]), build[1], build[2], digest]
            lines.append("\t".join(row))
            commands = [
                ["check", "--json", target],
                ["lint", "--json", target],
                ["doc", "--json", target],
                ["run", "--json", "--sealed", "--no-prompt", target],
                ["test", "--json", target],
            ]
            if target in projects:
                package_dir = os.path.join(scratch, f"{index}-package")
                commands.append(["package", "--json", target, "--output", package_dir])
                commands.append(["inspect", "--json", "--grants", target])
            for command in commands:
                code, out, err = run(binary, command, cwd)
                lines.append("\t".join([target, command[0], str(code), out, err]))
            if os.path.exists(artifact):
                code, out, err = run(binary, ["inspect", "--json", artifact], cwd)
                lines.append("\t".join([target, "inspect", str(code), out, err]))
                os.remove(artifact)
    # Building a project can update its manifest or lock file; put those back.
    for path in sorted(dirty(projects) - before_dirty) if projects else []:
        full = os.path.join(ROOT, path)
        tracked_now = subprocess.run(
            ["git", "ls-files", "--error-unmatch", path], cwd=ROOT, capture_output=True
        ).returncode == 0
        if tracked_now:
            subprocess.run(["git", "checkout", "--", path], cwd=ROOT, check=True)
        elif os.path.isfile(full):
            os.remove(full)
    with open(args.out, "w") as handle:
        handle.write("\n".join(lines) + "\n")
    print(f"{len(lines)} records written to {args.out}")


if __name__ == "__main__":
    sys.exit(main())
