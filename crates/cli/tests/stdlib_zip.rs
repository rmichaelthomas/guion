//! `std:zip` and the compressed and pax forms of `std:tar` (artifact format 99).
//!
//! Archives that an outside implementation made, or must be able to read, come from `python3`
//! (`zipfile`, `tarfile`) and from the system `zip`, `unzip` and `tar`. Windows has no `zip`, so
//! there the two archives Info-ZIP makes for these tests come from `fixtures/zip`.

use std::path::PathBuf;
use std::process::{Command, Output};

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("guion-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("root")).unwrap();
        Scratch(dir)
    }
    fn root(&self) -> PathBuf {
        self.0.join("root")
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(scratch: &Scratch, source: &str) -> Output {
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
    let root = scratch.root();
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "--file-root", root.to_str().unwrap(), "main.gu"])
        .current_dir(&scratch.0)
        .output()
        .expect("guion starts")
}

fn ok(output: &Output) -> String {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn python(script: &str, args: &[&str]) -> String {
    let output = Command::new("python3")
        .args(["-X", "utf8", "-I", "-c", script])
        .args(args)
        .output()
        .expect("python3 starts");
    assert!(
        output.status.success(),
        "python3 failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Archives `file` in `root` with Info-ZIP's `zip`, or takes the archive it made of the same file.
fn info_zip(root: &std::path::Path, archive: &str, options: &[&str], file: &str, made: &[u8]) {
    if cfg!(windows) {
        std::fs::write(root.join(archive), made).unwrap();
        return;
    }
    let status = Command::new("/usr/bin/zip")
        .current_dir(root)
        .arg("-q")
        .args(options)
        .args([archive, file])
        .status()
        .expect("zip starts");
    assert!(status.success());
}

const HEAD: &str = "import \"std:compress\"\nimport \"std:zip\"\nimport \"std:tar\"\nimport \"std:types\"\nimport \"std:encoding\"\nimport \"std:text\"\n\n";

fn program(body: &str) -> String {
    format!("{HEAD}fn main() -> Int:\n{body}    return 0\n")
}

fn make_tree(root: &std::path::Path) {
    std::fs::create_dir_all(root.join("tree/sub")).unwrap();
    std::fs::write(root.join("tree/a.txt"), "hello\n").unwrap();
    std::fs::write(root.join("tree/sub/big.bin"), vec![7u8; 300_000]).unwrap();
    std::fs::write(root.join("tree/sub/caf\u{e9}.txt"), "unicode").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            root.join("tree/a.txt"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
}

#[test]
fn zip_written_by_guion_is_read_by_python_and_unzip() {
    let scratch = Scratch::new("zip-write");
    let root = scratch.root();
    make_tree(&root);
    let source = program(
        "    for level in [0, 1, 6, 9]:\n        match zip_write(\"tree\", \"out\" + int_to_text(level) + \".zip\", level):\n            Ok(n):\n                print(int_to_text(n))\n            Err(p):\n                print(p.code)\n    match zip_write(\"tree\", \"bad.zip\", 10):\n        Ok(n):\n            print(\"unexpected\")\n        Err(p):\n            print(p.code)\n",
    );
    let out = ok(&run(&scratch, &source));
    assert_eq!(out.matches('4').count(), 4, "{out}");
    assert!(out.contains("E_COMPRESS_ARGUMENT"), "{out}");
    for level in [0, 1, 6, 9] {
        let archive = root.join(format!("out{level}.zip"));
        let shown = python(
            "import zipfile,sys\nz=zipfile.ZipFile(sys.argv[1])\nassert z.testzip() is None\nprint(sorted((i.filename,i.file_size,oct(i.external_attr>>16)) for i in z.infolist()))\nassert z.read('a.txt')==b'hello\\n'\nassert z.read('sub/big.bin')==b'\\x07'*300000\nassert z.read('sub/caf\\u00e9.txt')==b'unicode'",
            &[archive.to_str().unwrap()],
        );
        assert!(
            shown.contains(if cfg!(windows) {
                "'a.txt', 6, '0o100644'"
            } else {
                "'a.txt', 6, '0o100755'"
            }),
            "{shown}"
        );
        // Windows has no `unzip`; its `tar` is bsdtar, which reads and checks a zip archive.
        let mut second_reader = if cfg!(windows) {
            let mut tar = Command::new("tar");
            tar.arg("-tf");
            tar
        } else {
            let mut unzip = Command::new("unzip");
            unzip.arg("-t");
            unzip
        };
        let read = second_reader
            .arg(archive.to_str().unwrap())
            .output()
            .unwrap();
        assert!(read.status.success(), "{read:?}");
    }
    // The same tree, the same bytes.
    let again = program("    unwrap(zip_write(\"tree\", \"again.zip\", 6))\n");
    ok(&run(&scratch, &again));
    assert_eq!(
        std::fs::read(root.join("out6.zip")).unwrap(),
        std::fs::read(root.join("again.zip")).unwrap()
    );
    assert!(
        std::fs::metadata(root.join("out6.zip")).unwrap().len()
            < std::fs::metadata(root.join("out0.zip")).unwrap().len()
    );
}

#[test]
fn zip_read_from_python_and_the_zip_tool_extracts_and_reads_entries() {
    let scratch = Scratch::new("zip-read");
    let root = scratch.root();
    python(
        r#"
import zipfile, sys, io
r = sys.argv[1]
data = bytes(range(256)) * 400
with zipfile.ZipFile(r + '/py-deflate.zip', 'w', zipfile.ZIP_DEFLATED) as z:
    z.writestr('a.txt', 'hello')
    z.writestr('d/', '')
    z.writestr('d/big.bin', data)
    z.writestr('caf\u00e9.txt', 'unicode')
with zipfile.ZipFile(r + '/py-stored.zip', 'w', zipfile.ZIP_STORED) as z:
    z.writestr('a.txt', 'hello')
with zipfile.ZipFile(r + '/py-zip64.zip', 'w', zipfile.ZIP_DEFLATED) as z:
    with z.open('a.txt', 'w', force_zip64=True) as f:
        f.write(b'zip64 hello')
class Unseekable(io.RawIOBase):
    def __init__(self): self.b = io.BytesIO()
    def writable(self): return True
    def write(self, d): return self.b.write(d)
u = Unseekable()
with zipfile.ZipFile(u, 'w', zipfile.ZIP_DEFLATED) as z:
    z.writestr('streamed.txt', 'with a data descriptor' * 50)
open(r + '/py-descriptor.zip', 'wb').write(u.b.getvalue())
with zipfile.ZipFile(r + '/py-bzip2.zip', 'w', zipfile.ZIP_BZIP2) as z:
    z.writestr('a.txt', 'hello' * 100)
with zipfile.ZipFile(r + '/py-lzma.zip', 'w', zipfile.ZIP_LZMA) as z:
    z.writestr('a.txt', 'hello' * 100)
"#,
        &[root.to_str().unwrap()],
    );
    // The `zip` tool: encrypted entries and a symbolic link.
    std::fs::write(root.join("secret.txt"), "top secret text").unwrap();
    info_zip(
        &root,
        "enc.zip",
        &["-P", "hunter2"],
        "secret.txt",
        include_bytes!("fixtures/zip/encrypted.zip"),
    );
    let source = program(
        r#"    for name in ["py-deflate.zip", "py-stored.zip", "py-zip64.zip", "py-descriptor.zip"]:
        match zip_extract(name, "x-" + name):
            Ok(n):
                print(name + " " + int_to_text(n))
            Err(p):
                print(name + " " + p.code)
    match zip_read_entry("py-deflate.zip", "d/big.bin", 1000000):
        Ok(b):
            print(int_to_text(len(b)) + " " + int_to_text(crc32(b)))
        Err(p):
            print(p.code)
    match zip_read_entry("py-deflate.zip", "d/big.bin", 10):
        Ok(b):
            print("unexpected")
        Err(p):
            print("limit " + p.code)
    match zip_read_entry("py-deflate.zip", "missing", 10):
        Ok(b):
            print("unexpected")
        Err(p):
            print("missing " + p.code)
    for name in ["py-bzip2.zip", "py-lzma.zip"]:
        match zip_read_entry(name, "a.txt", 1000):
            Ok(b):
                print(name + " " + int_to_text(len(b)) + " " + int_to_text(crc32(b)))
            Err(p):
                print(name + " " + p.code + " " + p.message)
    match zip_read_entry("enc.zip", "secret.txt", 1000):
        Ok(b):
            print("unexpected")
        Err(p):
            print("nopass " + p.code)
    match zip_read_entry_password("enc.zip", "secret.txt", 1000, "wrong"):
        Ok(b):
            print("unexpected")
        Err(p):
            print("wrong " + p.code)
    match zip_read_entry_password("enc.zip", "secret.txt", 1000, "hunter2"):
        Ok(b):
            print(text_from_bytes_lossy(b))
        Err(p):
            print(p.code)
    match zip_list("enc.zip"):
        Ok(es):
            print(es[0].name + " " + int_to_text(len(es)))
            if es[0].encrypted:
                print("encrypted")
        Err(p):
            print(p.code)
"#,
    );
    let out = ok(&run(&scratch, &source));
    assert!(!out.contains("unexpected"), "{out}");
    for expected in [
        "py-deflate.zip 4",
        "py-stored.zip 1",
        "py-zip64.zip 1",
        "py-descriptor.zip 1",
        "102400 ",
        "limit E_COMPRESS_LIMIT",
        "missing E_ZIP_NOT_FOUND",
        "py-bzip2.zip 500 ",
        "py-lzma.zip 500 ",
        "nopass E_ZIP_PASSWORD",
        "wrong E_ZIP_PASSWORD",
        "top secret text",
        "secret.txt 1",
        "encrypted",
    ] {
        assert!(out.contains(expected), "{expected} missing from {out}");
    }
    assert_eq!(
        std::fs::read_to_string(root.join("x-py-deflate.zip/caf\u{e9}.txt")).unwrap(),
        "unicode"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("x-py-zip64.zip/a.txt")).unwrap(),
        "zip64 hello"
    );
}

#[test]
fn zip_extract_refuses_paths_and_links_that_escape_and_bombs() {
    let scratch = Scratch::new("zip-escape");
    let root = scratch.root();
    python(
        r#"
import zipfile, sys, struct
r = sys.argv[1]
def make(name, entries):
    with zipfile.ZipFile(r + '/' + name, 'w') as z:
        for e in entries:
            z.writestr(*e)
def link(name, target):
    i = zipfile.ZipInfo(name)
    i.create_system = 3
    i.external_attr = (0o120777 << 16)
    return (i, target)
make('dotdot.zip', [('fine.txt', 'x'), ('../evil.txt', 'x')])
make('dotdot-mid.zip', [('a/../../evil.txt', 'x')])
make('absolute.zip', [('/tmp/guion-zip-absolute-evil.txt', 'x')])
# `ZipInfo` itself turns a backslash into a slash on Windows.
backslash = zipfile.ZipInfo('a.txt')
backslash.filename = 'a\\b.txt'
make('backslash.zip', [(backslash, 'x')])
make('symlink-up.zip', [link('l', '../outside')])
make('symlink-abs.zip', [link('l', '/etc')])
make('safe-link.zip', [('real.txt', 'real'), link('alias', 'real.txt')])
# A bomb: the directory declares 10 bytes, the data holds a megabyte.
with zipfile.ZipFile(r + '/bomb-source.zip', 'w', zipfile.ZIP_DEFLATED) as z:
    z.writestr('big.txt', b'a' * 1000000)
raw = bytearray(open(r + '/bomb-source.zip', 'rb').read())
cd = raw.rfind(b'PK\x01\x02')
struct.pack_into('<I', raw, cd + 24, 10)
open(r + '/bomb-declared.zip', 'wb').write(raw)
lh = raw.find(b'PK\x03\x04')
struct.pack_into('<I', raw, lh + 22, 10)
open(r + '/bomb-both.zip', 'wb').write(raw)
# A bad CRC.
raw = bytearray(open(r + '/bomb-source.zip', 'rb').read())
struct.pack_into('<I', raw, raw.rfind(b'PK\x01\x02') + 16, 12345)
open(r + '/bad-crc.zip', 'wb').write(raw)
open(r + '/junk.zip', 'wb').write(b'not a zip archive at all, just text')
"#,
        &[root.to_str().unwrap()],
    );
    let source = program(
        r#"    for name in ["dotdot.zip", "dotdot-mid.zip", "absolute.zip", "backslash.zip", "symlink-up.zip", "symlink-abs.zip"]:
        match zip_extract(name, "dest-" + name):
            Ok(count):
                print("unexpected ok")
            Err(problem):
                print(name + " " + problem.code)
    print(text_join(unwrap(zip_list("dotdot.zip")).map_names(), ","))
    match zip_extract("safe-link.zip", "safe"):
        Ok(n):
            print("safe " + int_to_text(n))
        Err(p):
            print("safe " + p.code)
    match zip_read_entry("bomb-declared.zip", "big.txt", 5000000):
        Ok(b):
            print("unexpected ok")
        Err(p):
            print("declared " + p.code)
    match zip_read_entry("bomb-both.zip", "big.txt", 5000000):
        Ok(b):
            print("unexpected ok")
        Err(p):
            print("both " + p.code)
    match zip_read_entry("bad-crc.zip", "big.txt", 5000000):
        Ok(b):
            print("unexpected ok")
        Err(p):
            print("crc " + p.code)
    match zip_list("junk.zip"):
        Ok(b):
            print("unexpected ok")
        Err(p):
            print("junk " + p.code)
"#
        .replace(
            "text_join(unwrap(zip_list(\"dotdot.zip\")).map_names(), \",\")",
            "int_to_text(len(unwrap(zip_list(\"dotdot.zip\"))))",
        )
        .as_str(),
    );
    let out = ok(&run(&scratch, &source));
    assert!(!out.contains("unexpected"), "{out}");
    for name in [
        "dotdot.zip",
        "dotdot-mid.zip",
        "absolute.zip",
        "backslash.zip",
        "symlink-up.zip",
        "symlink-abs.zip",
    ] {
        assert!(out.contains(&format!("{name} E_ZIP_PATH")), "{name}: {out}");
    }
    assert!(out.contains("safe 2"), "{out}");
    assert!(out.contains("declared E_ZIP_FORMAT"), "{out}");
    assert!(
        out.contains("both E_COMPRESS_LIMIT") || out.contains("both E_ZIP_FORMAT"),
        "{out}"
    );
    assert!(out.contains("crc E_ZIP_CRC"), "{out}");
    assert!(out.contains("junk E_ZIP_FORMAT"), "{out}");
    assert!(!root.join("evil.txt").exists());
    assert!(!scratch.0.join("evil.txt").exists());
    assert!(!std::path::Path::new("/tmp/guion-zip-absolute-evil.txt").exists());
    // A refused archive writes nothing: names are checked before anything is extracted.
    assert!(!root.join("dest-dotdot.zip/fine.txt").exists());
}

#[test]
fn zip_bytes_forms_pack_list_read_and_extract() {
    let scratch = Scratch::new("zip-bytes");
    let root = scratch.root();
    let source = program(
        r#"    let entries = [ZipInput("a.txt", bytes_from_text("alpha"), 0, 0, ""), ZipInput("dir/", bytes_from_text(""), 0, 0, ""), ZipInput("dir/b.txt", bytes_from_text("beta beta beta beta"), 493, 1700000000, "")]
    let packed = unwrap(zip_pack(entries, 6))
    let listed = unwrap(zip_list_bytes(packed))
    print(int_to_text(len(listed)) + " " + listed[2].name + " " + int_to_text(listed[2].mode) + " " + int_to_text(listed[2].modified) + " " + listed[1].kind)
    print(text_from_bytes_lossy(unwrap(zip_read_entry_bytes(packed, "dir/b.txt", 100))))
    print(int_to_text(unwrap(zip_extract_bytes(packed, "out"))))
    unwrap(write_bytes("mem.zip", packed))
    match zip_pack([ZipInput("../x", bytes_from_text("x"), 0, 0, "")], 6):
        Ok(b):
            print("unexpected")
        Err(p):
            print(p.code)
    match zip_write_entries("w.zip", entries, 9):
        Ok(n):
            print(int_to_text(n))
        Err(p):
            print(p.code)
"#,
    );
    let out = ok(&run(&scratch, &source));
    assert!(!out.contains("unexpected"), "{out}");
    assert!(
        out.contains("3 dir/b.txt 493 1700000000 directory"),
        "{out}"
    );
    assert!(out.contains("beta beta beta beta"), "{out}");
    assert!(out.contains("E_ZIP_PATH"), "{out}");
    assert_eq!(
        std::fs::read_to_string(root.join("out/dir/b.txt")).unwrap(),
        "beta beta beta beta"
    );
    for name in ["mem.zip", "w.zip"] {
        let shown = python(
            "import zipfile,sys\nz=zipfile.ZipFile(sys.argv[1])\nassert z.testzip() is None\nprint(z.namelist())",
            &[root.join(name).to_str().unwrap()],
        );
        assert!(shown.contains("['a.txt', 'dir/', 'dir/b.txt']"), "{shown}");
    }
}

#[test]
fn tar_reads_pax_and_gnu_archives_and_writes_compressed_ones() {
    let scratch = Scratch::new("tar-formats");
    let root = scratch.root();
    make_tree(&root);
    let long = "d".repeat(120);
    python(
        r#"
import tarfile, io, sys
r = sys.argv[1]
long = sys.argv[2]
def make(name, fmt, **kw):
    t = tarfile.open(r + '/' + name, 'w', format=fmt, **kw)
    for n, d in [(long + '/' + long + '/file.txt', b'deep'), ('short.txt', b'short'), ('/'.join(['x' * 100] * 3), b'very long name')]:
        i = tarfile.TarInfo(n)
        i.size = len(d)
        i.mtime = 1700000000.25
        t.addfile(i, io.BytesIO(d))
    t.close()
make('pax.tar', tarfile.PAX_FORMAT)
make('gnu.tar', tarfile.GNU_FORMAT)
"#,
        &[root.to_str().unwrap(), &long],
    );
    let source = program(
        r#"    for name in ["pax.tar", "gnu.tar"]:
        match tar_read(name, "x-" + name):
            Ok(n):
                print(name + " " + int_to_text(n))
            Err(p):
                print(name + " " + p.code + " " + p.message)
    for codec in ["gzip", "zstd", "brotli", "bzip2", "xz", "none"]:
        let archive = "t-" + codec + ".tar"
        match tar_write_compressed("tree", archive, codec, -1):
            Ok(n):
                print(codec + " wrote " + int_to_text(n))
            Err(p):
                print(codec + " " + p.code)
        match tar_read_compressed(archive, "r-" + codec, codec):
            Ok(n):
                print(codec + " read " + int_to_text(n))
            Err(p):
                print(codec + " " + p.code)
        match tar_list_compressed(archive, codec):
            Ok(ns):
                print(codec + " " + int_to_text(len(ns)))
            Err(p):
                print(codec + " " + p.code)
    match tar_read_compressed("t-zstd.tar", "r-auto", "auto"):
        Ok(n):
            print("auto " + int_to_text(n))
        Err(p):
            print("auto " + p.code)
    match tar_write_compressed("tree", "bad.tar", "lzma", 1):
        Ok(n):
            print("unexpected")
        Err(p):
            print("bad " + p.code)
"#,
    );
    let out = ok(&run(&scratch, &source));
    assert!(!out.contains("unexpected"), "{out}");
    for expected in [
        "pax.tar 3",
        "gnu.tar 3",
        "gzip wrote 4",
        "gzip read 4",
        "zstd wrote 4",
        "zstd read 4",
        "brotli wrote 4",
        "brotli read 4",
        "bzip2 wrote 4",
        "bzip2 read 4",
        "xz wrote 4",
        "xz read 4",
        "none wrote 4",
        "auto 4",
        "bad E_COMPRESS_ARGUMENT",
    ] {
        assert!(out.contains(expected), "{expected} missing from {out}");
    }
    assert_eq!(
        std::fs::read(root.join(format!("x-pax.tar/{long}/{long}/file.txt"))).unwrap(),
        b"deep"
    );
    assert_eq!(
        std::fs::read(root.join(format!("x-gnu.tar/{}", vec!["x".repeat(100); 3].join("/"))))
            .unwrap(),
        b"very long name"
    );
    for codec in ["gzip", "zstd", "brotli", "bzip2", "xz", "none"] {
        let extracted = root.join(format!("r-{codec}"));
        assert_eq!(std::fs::read(extracted.join("a.txt")).unwrap(), b"hello\n");
        assert_eq!(
            std::fs::read(extracted.join("sub/big.bin")).unwrap().len(),
            300_000
        );
    }
    // Other tools read what Guion wrote.
    let shown = python(
        "import tarfile,sys\nt=tarfile.open(sys.argv[1])\nprint([m.name for m in t])\nassert t.extractfile('a.txt').read()==b'hello\\n'",
        &[root.join("t-gzip.tar").to_str().unwrap()],
    );
    assert!(shown.contains("sub/big.bin"), "{shown}");
    let listed = Command::new("tar")
        .args(["tf", root.join("t-none.tar").to_str().unwrap()])
        .output()
        .unwrap();
    assert!(listed.status.success());
    // A long name travels in a pax header and comes back.
    let source = program(&format!(
        "    unwrap(fs_make_dir(\"longtree/{long}\"))\n    unwrap(write_text(\"longtree/{long}/{long}.txt\", \"x\"))\n    print(int_to_text(unwrap(tar_write(\"longtree\", \"long.tar\"))))\n    print(text_join(unwrap(tar_list(\"long.tar\")), \",\"))\n"
    ).replace("\n    unwrap(fs_make_dir", "\n    unwrap(fs_make_dir"));
    let source = source.replace(
        "import \"std:text\"",
        "import \"std:text\"\nimport \"std:fs\"",
    );
    let out = ok(&run(&scratch, &source));
    assert!(out.contains(&format!("{long}/{long}.txt")), "{out}");
}

#[test]
fn zip_and_tar_refuse_entries_below_links_and_links_that_climb_before_any_write() {
    let scratch = Scratch::new("below-links");
    let root = scratch.root();
    std::fs::create_dir_all(root.join("victim")).unwrap();
    let victim = root.join("victim");
    python(
        r#"
import zipfile, tarfile, io, sys
r = sys.argv[1]
def zlink(name, target):
    i = zipfile.ZipInfo(name)
    i.create_system = 3
    i.external_attr = (0o120777 << 16)
    return (i, target)
# a link to a directory, then an entry below it; a link that climbs; a link below a link
for name, entries in {
    'below.zip': [('first.txt', 'x'), zlink('d', 'sub'), ('d/payload.txt', 'x')],
    'climb.zip': [('first.txt', 'x'), zlink('l', 'a/../..')],
    'chain.zip': [('first.txt', 'x'), zlink('a', 'b'), zlink('a/c', 'e')],
    'through.zip': [zlink('d', 'missing/dir'), ('d/x.txt', 'x')],
}.items():
    with zipfile.ZipFile(r + '/' + name, 'w') as z:
        for e in entries:
            z.writestr(*e)
def tlink(t, name, target):
    i = tarfile.TarInfo(name)
    i.type = tarfile.SYMTYPE
    i.linkname = target
    t.addfile(i)
for name, links in {
    'below.tar': [('d', 'sub', 'dir')],
    'climb.tar': [('l', 'a/../..', None)],
}.items():
    with tarfile.open(r + '/' + name, 'w', format=tarfile.GNU_FORMAT) as t:
        i = tarfile.TarInfo('first.txt'); i.size = 1; t.addfile(i, io.BytesIO(b'x'))
        for n, target, extra in links:
            tlink(t, n, target)
        if name == 'below.tar':
            i = tarfile.TarInfo('d/payload.txt'); i.size = 1; t.addfile(i, io.BytesIO(b'x'))
"#,
        &[root.to_str().unwrap()],
    );
    let source = program(
        r#"    for name in ["below.zip", "climb.zip", "chain.zip", "through.zip"]:
        match zip_extract(name, "z-" + name):
            Ok(n):
                print("unexpected ok " + name)
            Err(p):
                print(name + " " + p.code)
    for name in ["below.tar", "climb.tar"]:
        match tar_read(name, "t-" + name):
            Ok(n):
                print("unexpected ok " + name)
            Err(p):
                print(name + " " + p.code)
"#,
    );
    let out = ok(&run(&scratch, &source));
    assert!(!out.contains("unexpected"), "{out}");
    for name in ["below.zip", "climb.zip", "chain.zip", "through.zip"] {
        assert!(out.contains(&format!("{name} E_ZIP_PATH")), "{name}: {out}");
    }
    for name in ["below.tar", "climb.tar"] {
        assert!(
            out.contains(&format!("{name} E_TAR_UNSAFE_PATH")),
            "{name}: {out}"
        );
    }
    // The zip is refused whole, before anything is written; the tar is refused at the entry.
    for name in ["below.zip", "climb.zip", "chain.zip", "through.zip"] {
        assert!(!root.join(format!("z-{name}")).join("first.txt").exists());
    }
    assert!(!root.join("t-below.tar/d/payload.txt").exists());
    assert!(std::fs::read_dir(&victim).unwrap().next().is_none());
}

#[test]
fn zip_names_from_info_zip_are_read_as_utf8_and_a_unicode_path_field_wins() {
    let scratch = Scratch::new("zip-names");
    let root = scratch.root();
    std::fs::write(root.join("caf\u{e9}.txt"), "x").unwrap();
    info_zip(
        &root,
        "info.zip",
        &[],
        "caf\u{e9}.txt",
        include_bytes!("fixtures/zip/utf8-name.zip"),
    );
    python(
        r#"
import zipfile, struct, zlib, sys
r = sys.argv[1]
header = b'cafe.txt'
body = 'café.txt'.encode()
extra = struct.pack('<HHBL', 0x7075, 5 + len(body), 1, zlib.crc32(header)) + body
with zipfile.ZipFile(r + '/field.zip', 'w') as z:
    i = zipfile.ZipInfo('cafe.txt')
    i.create_system = 0
    i.extra = extra
    z.writestr(i, 'x')
"#,
        &[root.to_str().unwrap()],
    );
    let source = program(
        r#"    for name in ["info.zip", "field.zip"]:
        match zip_extract(name, "out-" + name):
            Ok(n):
                print(name + " " + int_to_text(n))
            Err(p):
                print(name + " " + p.code)
"#,
    );
    let out = ok(&run(&scratch, &source));
    assert!(
        out.contains("info.zip 1") && out.contains("field.zip 1"),
        "{out}"
    );
    assert!(root.join("out-info.zip/caf\u{e9}.txt").exists());
    assert!(root.join("out-field.zip/caf\u{e9}.txt").exists());
}

#[test]
fn zip_comments_are_read_and_written_in_both_directions() {
    let scratch = Scratch::new("zip-comments");
    let root = scratch.root();
    python(
        r#"
import zipfile, struct, zlib, sys
r = sys.argv[1]
def unix(name):
    i = zipfile.ZipInfo(name)
    i.create_system = 3
    return i
with zipfile.ZipFile(r + '/py.zip', 'w') as z:
    z.writestr(unix('a.txt'), 'a')
    z.filelist[-1].comment = b'first comment'
    z.writestr(unix('b.txt'), 'b')
    z.filelist[-1].comment = 'café 中文'.encode()
    z.writestr(unix('c.txt'), 'c')
    z.comment = 'archive é comment'.encode()
# a 0x6375 field beside CP437 bytes on a DOS-made entry
comment = 'café'.encode()
raw = b'cafe'
extra = struct.pack('<HHBL', 0x6375, 5 + len(comment), 1, zlib.crc32(raw)) + comment
with zipfile.ZipFile(r + '/field.zip', 'w') as z:
    i = zipfile.ZipInfo('f.txt')
    i.create_system = 0
    i.extra = extra
    i.comment = raw
    z.writestr(i, 'f')
"#,
        &[root.to_str().unwrap()],
    );
    let source = program(
        r#"    for name in ["py.zip", "field.zip"]:
        match zip_list(name):
            Ok(entries):
                for e in entries:
                    print(name + " " + e.name + "=" + e.comment)
            Err(p):
                print(name + " " + p.code)
        match zip_comment(name):
            Ok(c):
                print(name + " archive=" + c)
            Err(p):
                print(name + " " + p.code)
    let inputs = [ZipInput("x.txt", bytes_from_text("x"), 0, 0, "entry x"), ZipInput("y/", bytes_from_text(""), 0, 0, ""), ZipInput("y/z.txt", bytes_from_text("zzz"), 0, 0, "z é")]
    unwrap(zip_write_entries_comment("mine.zip", inputs, 6, "whole é archive"))
    match zip_comment_bytes(unwrap(zip_pack_comment(inputs, 0, "packed"))):
        Ok(c):
            print("packed=" + c)
        Err(p):
            print(p.code)
    print("plain=" + unwrap(zip_comment_bytes(unwrap(zip_pack(inputs, 6)))) + "|")
    unwrap(zip_write_comment("tree", "tree.zip", 6, "tree comment"))
"#,
    );
    make_tree(&root);
    let out = ok(&run(&scratch, &source));
    assert!(out.contains("py.zip a.txt=first comment"), "{out}");
    assert!(
        out.contains("py.zip b.txt=caf\u{e9} \u{4e2d}\u{6587}"),
        "{out}"
    );
    assert!(out.contains("py.zip c.txt=\n"), "{out}");
    assert!(
        out.contains("py.zip archive=archive \u{e9} comment"),
        "{out}"
    );
    assert!(out.contains("field.zip f.txt=caf\u{e9}"), "{out}");
    assert!(out.contains("packed=packed"), "{out}");
    assert!(out.contains("plain=|"), "{out}");
    let seen = python(
        r#"
import zipfile, sys
r = sys.argv[1]
z = zipfile.ZipFile(r + '/mine.zip')
print(z.comment.decode())
print([(i.filename, i.comment.decode()) for i in z.infolist()])
print(zipfile.ZipFile(r + '/tree.zip').comment.decode(), zipfile.ZipFile(r + '/tree.zip').testzip())
"#,
        &[root.to_str().unwrap()],
    );
    assert!(seen.contains("whole \u{e9} archive"), "{seen}");
    assert!(
        seen.contains("('x.txt', 'entry x'), ('y/', ''), ('y/z.txt', 'z \u{e9}')"),
        "{seen}"
    );
    assert!(seen.contains("tree comment None"), "{seen}");
    // Python has read the archive comment above. `unzip` is a second reader where there is one;
    // Windows has none, and its `tar` does not show an archive comment.
    #[cfg(not(windows))]
    {
        let unzip = Command::new("unzip")
            .args(["-z", root.join("mine.zip").to_str().unwrap()])
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&unzip.stdout).contains("whole"));
    }
}

#[test]
fn zip_writes_bzip2_and_lzma_entries_and_tar_bzip2_xz_are_read_by_other_tools() {
    let scratch = Scratch::new("zip-methods");
    let root = scratch.root();
    make_tree(&root);
    let source = program(
        r#"    for method in ["deflate", "bzip2", "lzma"]:
        match zip_write_method("tree", method + ".zip", method, -1, "note"):
            Ok(n):
                print(method + " " + int_to_text(n))
            Err(p):
                print(method + " " + p.code)
    match zip_write_method("tree", "bad.zip", "zstd", 1, ""):
        Ok(n):
            print("unexpected")
        Err(p):
            print("bad " + p.code)
    match zip_write_method("tree", "bad.zip", "bzip2", 0, ""):
        Ok(n):
            print("unexpected")
        Err(p):
            print("level " + p.code)
    let entries = [ZipInput("m.txt", bytes_from_text("memory memory memory"), 420, 315532800, "")]
    let packed = unwrap(zip_pack_method(entries, "lzma", 9, ""))
    match zip_read_entry_bytes(packed, "m.txt", 100):
        Ok(b):
            print(text_from_bytes_lossy(b))
        Err(p):
            print(p.code)
    match zip_read_entry("bzip2.zip", "sub/big.bin", 400000):
        Ok(b):
            print(int_to_text(len(b)))
        Err(p):
            print(p.code)
    match zip_extract("lzma.zip", "x-lzma"):
        Ok(n):
            print("extracted " + int_to_text(n))
        Err(p):
            print(p.code)
"#,
    );
    let out = ok(&run(&scratch, &source));
    assert!(!out.contains("unexpected"), "{out}");
    for expected in [
        "deflate 4",
        "bzip2 4",
        "lzma 4",
        "bad E_COMPRESS_ARGUMENT",
        "level E_COMPRESS_ARGUMENT",
        "memory memory memory",
        "300000",
        "extracted 4",
    ] {
        assert!(out.contains(expected), "{expected} missing from {out}");
    }
    assert_eq!(
        std::fs::read(root.join("x-lzma/sub/big.bin"))
            .unwrap()
            .len(),
        300_000
    );
    for name in ["bzip2.zip", "lzma.zip"] {
        let shown = python(
            "import zipfile,sys\nz=zipfile.ZipFile(sys.argv[1])\nassert z.testzip() is None\nassert z.read('a.txt')==b'hello\\n'\nassert z.read('sub/big.bin')==b'\\x07'*300000\nprint(sorted({i.compress_type for i in z.infolist() if not i.is_dir()}), z.comment)",
            &[root.join(name).to_str().unwrap()],
        );
        assert!(shown.contains("note"), "{shown}");
    }
    // macOS's unzip stops at PK 4.5 (no bzip2 or lzma); bsdtar reads both.
    for name in ["bzip2.zip", "lzma.zip"] {
        // The `tar` of Windows is bsdtar.
        let t = Command::new(if cfg!(windows) { "tar" } else { "bsdtar" })
            .args(["-xOf", root.join(name).to_str().unwrap(), "a.txt"])
            .output()
            .unwrap_or_else(|e| panic!("bsdtar (libarchive) is needed to read {name}: {e}"));
        assert_eq!(t.stdout, b"hello\n", "{name}: {t:?}");
    }
    // Other tools read the tar.bz2 and tar.xz Guion writes.
    let source = program(
        "    unwrap(tar_write_compressed(\"tree\", \"t.tar.bz2\", \"bzip2\", 5))\n    unwrap(tar_write_compressed(\"tree\", \"t.tar.xz\", \"xz\", 16))\n",
    );
    ok(&run(&scratch, &source));
    for name in ["t.tar.bz2", "t.tar.xz"] {
        let listed = Command::new("tar")
            .args(["tf", root.join(name).to_str().unwrap()])
            .output()
            .unwrap();
        assert!(listed.status.success(), "{name}: {listed:?}");
        let shown = python(
            "import tarfile,sys\nt=tarfile.open(sys.argv[1])\nassert t.extractfile('a.txt').read()==b'hello\\n'\nprint(len(t.getnames()))",
            &[root.join(name).to_str().unwrap()],
        );
        assert!(shown.contains('4'), "{shown}");
    }
}
