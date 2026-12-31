import io
import sys
import tarfile
import zipfile


def entry_name(info):
    """Return the entry's path, recovering UTF-8 names stored without the UTF-8 flag."""
    if info.flag_bits & 0x800:
        return info.filename
    try:
        return info.filename.encode("cp437").decode("utf-8")
    except UnicodeError:
        return info.filename


def add(tar, name, data):
    member = tarfile.TarInfo(name)
    member.size = len(data)
    tar.addfile(member, io.BytesIO(data))


def main():
    source, target = sys.argv[1:3]
    converted = {}
    with zipfile.ZipFile(source) as archive:
        for info in archive.infolist():
            name = entry_name(info)
            if info.is_dir() or not name.endswith(".txt"):
                continue
            text = archive.read(info).decode("utf-8")
            converted[name[:-len(".txt")] + ".upper.txt"] = text.upper().encode("utf-8")

    paths = sorted(converted)
    manifest = "".join(f"{path} {len(converted[path])}\n" for path in paths)

    with tarfile.open(target, "w:gz") as tar:
        for path in paths:
            add(tar, path, converted[path])
        add(tar, "MANIFEST.txt", manifest.encode("utf-8"))

    print(f"files={len(paths)}")


if __name__ == "__main__":
    main()
