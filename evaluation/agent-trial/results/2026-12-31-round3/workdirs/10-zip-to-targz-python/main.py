import io
import sys
import tarfile
import zipfile


def add(tar, name, data):
    info = tarfile.TarInfo(name)
    info.size = len(data)
    info.mode = 0o644
    tar.addfile(info, io.BytesIO(data))


def main():
    source, target = sys.argv[1:3]
    converted = {}
    with zipfile.ZipFile(source) as archive:
        for entry in archive.infolist():
            name = entry.filename
            if entry.is_dir() or not name.endswith(".txt"):
                continue
            text = archive.read(entry).decode("utf-8")
            converted[name[: -len(".txt")] + ".upper.txt"] = text.upper().encode("utf-8")

    paths = sorted(converted)
    manifest = "".join(f"{path} {len(converted[path])}\n" for path in paths)

    with tarfile.open(target, "w:gz") as tar:
        for path in paths:
            add(tar, path, converted[path])
        add(tar, "MANIFEST.txt", manifest.encode("utf-8"))

    print(f"files={len(paths)}")


if __name__ == "__main__":
    main()
