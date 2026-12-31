"""`describe` lists the archive's regular files; `verify` compares with the expected list."""

import json
import sys
import tarfile
from pathlib import Path


def describe(folder):
    files = {}
    with tarfile.open(Path(folder, "output.tar.gz"), "r:gz") as archive:
        for member in archive.getmembers():
            if member.isfile():
                files[member.name.removeprefix("./")] = archive.extractfile(member).read().decode("utf-8", "replace")
    return json.dumps(files, ensure_ascii=False, sort_keys=True) + "\n"


if sys.argv[1] == "describe":
    sys.stdout.write(describe(sys.argv[2]))
else:
    want = Path(sys.argv[3], "artifact.json").read_text(encoding="utf-8")
    got = describe(sys.argv[2])
    if got != want:
        sys.exit(f"output.tar.gz differs: got {got[:300]} expected {want[:300]}")
