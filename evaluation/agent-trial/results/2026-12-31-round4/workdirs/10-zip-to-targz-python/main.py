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
    member.mode = 0o644
    tar.addfile(member, io.BytesIO(data))


def main():
    source, target = sys.argv[1:3]
    files = {}
    with zipfile.ZipFile(source) as archive:
        for info in archive.infolist():
            name = entry_name(info)
            if info.is_dir() or not name.endswith(".txt"):
                continue
            text = archive.read(info).decode("utf-8")
            files[name[: -len(".txt")] + ".upper.txt"] = text.upper().encode("utf-8")

    manifest = "".join(f"{name} {len(files[name])}\n" for name in sorted(files))
    with tarfile.open(target, "w:gz") as tar:
        for name in sorted(files):
            add(tar, name, files[name])
        add(tar, "MANIFEST.txt", manifest.encode("utf-8"))

    print(f"files={len(files)}")


if __name__ == "__main__":
    main()
