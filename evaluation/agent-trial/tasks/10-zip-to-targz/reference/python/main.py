import io
import sys
import tarfile
import zipfile

source, output = sys.argv[1], sys.argv[2]
files = {}
with zipfile.ZipFile(source) as archive:
    for info in archive.infolist():
        if info.is_dir() or not info.filename.endswith(".txt"):
            continue
        text = archive.read(info).decode("utf-8")
        files[info.filename[: -len(".txt")] + ".upper.txt"] = text.upper().encode("utf-8")
manifest = "".join(f"{name} {len(files[name])}\n" for name in sorted(files))
count = len(files)
files["MANIFEST.txt"] = manifest.encode("utf-8")
with tarfile.open(output, "w:gz") as archive:
    for name in sorted(files):
        info = tarfile.TarInfo(name)
        info.size = len(files[name])
        archive.addfile(info, io.BytesIO(files[name]))
print(f"files={count}")
