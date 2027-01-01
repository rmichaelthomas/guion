"""python3 -I fuzz.py GUION KIND SECONDS SEED [FILE ...]

Runs one parser on mutated samples: no program may stop, and none may use more than 1.5 GB.
KIND is imap, smtp, mbox, vcard, calendar, html, rtf or pst. The files are the samples for pst, those in
pst/ if none is named; the other kinds have their own. An Outlook file's pages and blocks are changed after they are unscrambled and
get right checksums again, so that a change reaches the code behind the checks; a third of the
files are damaged without that.

python3 -I fuzz.py GUION damage 0 0 FILE prints what becomes of one file damaged in known places."""
import base64, glob, json, os, random, re, shutil, struct, subprocess, sys, tempfile, time, zlib
WINDOWS = os.name == "nt"
if WINDOWS: import ctypes
else: import resource
sys.stdout.reconfigure(encoding="utf-8", newline="\n")
guion, kind, seconds, seed = os.path.abspath(sys.argv[1]), sys.argv[2], float(sys.argv[3]), int(sys.argv[4])
here = os.path.dirname(os.path.abspath(__file__)); R = random.Random(seed)
NUMBERS = [0, 1, 2, 3, 4, 5, 7, 8, 15, 16, 31, 32, 63, 64, 127, 128, 255]
def crc(b): return zlib.crc32(b, 0xFFFFFFFF) ^ 0xFFFFFFFF
def change(b, words, times=None):
    b = bytearray(b)
    for _ in range(times or R.choice([1, 1, 2, 3, 6, 12])):
        k = R.randrange(8); at = R.randrange(len(b) + 1)
        if k == 0 and b: b[at % len(b)] = R.choice(NUMBERS)
        elif k == 1 and b: b[at % len(b)] ^= 1 << R.randrange(8)
        elif k == 2: del b[at:at + R.choice([1, 2, 8, 100])]
        elif k == 3: b[at:at] = R.choice(words)
        elif k == 4 and b: s = R.randrange(len(b)); b[at:at] = b[s:s + R.choice([1, 10, 200, 2000])]
        elif k == 5: b[at:at] = bytes(R.randrange(256) for _ in range(R.choice([1, 3, 20])))
        elif k == 6: b[at:at] = R.choice(words) * R.choice([2, 50, 2000])
        elif k == 7 and R.random() < .2: del b[at:]
    return bytes(b)
class Pst:
    def __init__(s, path):
        s.d = d = open(path, "rb").read(); s.v = struct.unpack_from("<H", d, 10)[0]; s.wide = s.v >= 23; s.big = s.v >= 36
        text = open(os.path.join(here, "../../../language/stdlib/pst.gu")).read()
        s.dec = bytes(int(x) for x in re.search(r"PS_DECODE = \[([^]]*)\]", text).group(1).split(",")); e = bytearray(256)
        for i, c in enumerate(s.dec): e[c] = i
        s.enc = bytes(e); s.crypt = d[513] if s.wide else d[461]; s.q = "<Q" if s.wide else "<I"; s.w = 8 if s.wide else 4
        s.pages, s.blocks = [], []
        at = (224, 240) if s.wide else (188, 196)
        for a in at: s.walk(struct.unpack_from(s.q, d, a)[0], a == at[1])
    def walk(s, ib, blocks):
        size = 4096 if s.big else 512; p = s.d[ib:ib + size]
        if s.big: n, w, l = struct.unpack_from("<H", p, 4056)[0], p[4060], p[4061]
        else: o = 488 if s.wide else 496; n, w, l = p[o], p[o + 2], p[o + 3]
        s.pages.append((ib, n * w, w))
        for i in range(n):
            if l: s.walk(struct.unpack_from(s.q, p, i * w + 2 * s.w)[0], blocks)
            elif blocks:
                bid, at = struct.unpack_from(s.q, p, i * w)[0], struct.unpack_from(s.q, p, i * w + s.w)[0]
                s.blocks.append((bid, at, struct.unpack_from("<H", p, i * w + 2 * s.w)[0]))
    def fix(s, d, at, tail, body):
        c = struct.pack("<I", crc(bytes(d[at:at + body]))); o = at + tail + (4 if s.wide else 8); d[o:o + 4] = c
    def number(s, b):
        k = R.randrange(5); w = R.choice([1, 2, 4, 4, 8]); at = R.randrange(max(1, len(b)))
        if R.random() < .7: at -= at % min(w, 4)
        if at + w > len(b): return
        if k == 0: b[at:at + w] = R.choice(NUMBERS).to_bytes(w, "little")
        elif k == 1: b[at:at + w] = b"\xff" * w
        elif k == 2: o = R.randrange(max(1, len(b) - w + 1)); b[at:at + w] = b[o:o + w]
        elif k == 3: b[at] ^= 1 << R.randrange(8)
        else: b[at:at + w] = ((int.from_bytes(b[at:at + w], "little") + R.choice([-8, -4, -1, 1, 4, 8, 32, 256])) % (1 << 8 * w)).to_bytes(w, "little")
    def mutant(s):
        d = bytearray(s.d)
        if R.random() < .33:
            for _ in range(R.choice([1, 3, 30])): d[R.randrange(len(d))] = R.randrange(256)
            return bytes(d[:R.randrange(len(d))] if R.random() < .3 else d)
        for _ in range(R.choice([1, 1, 2, 4, 10])):
            if R.random() < .25:
                ib, used, w = R.choice(s.pages); size = 4096 if s.big else 512; tail = 4072 if s.big else 496 if s.wide else 500
                b = bytearray(d[ib:ib + size])
                if R.random() < .3: b[:tail] = bytes(R.choice([lambda: b[:tail], lambda: s.d[(o := R.choice(s.pages)[0]):o + tail]])())
                part = b[:tail]
                for _ in range(R.choice([1, 2, 4])): s.number(part)
                b[:tail] = part; d[ib:ib + size] = b; s.fix(d, ib, tail, tail)
            else:
                bid, at, cb = R.choice(s.blocks)
                if not cb: continue
                b = bytes(d[at:at + cb]); secret = s.crypt == 1 and not bid & 2
                if secret: b = b.translate(s.dec)
                b = bytearray(b)
                for _ in range(R.choice([1, 2, 4, 8])): s.number(b)
                b = bytes(b)
                if secret: b = b.translate(s.enc)
                d[at:at + cb] = b
                unit, tr = (512, 24) if s.big else (64, 16) if s.wide else (64, 12)
                s.fix(d, at, (cb + tr + unit - 1) // unit * unit - tr, cb)
        return bytes(d)
if kind == "damage":
    # An Outlook file damaged in one known place each time: what is damaged is named, the rest read.
    f = Pst(sys.argv[5]); cases = {}
    def run(data):
        with tempfile.TemporaryDirectory() as work:
            shutil.copy(os.path.join(here, "pst_dump.gu"), work); open(work + "/in.pst", "wb").write(data)
            return subprocess.run([guion, "run", "pst_dump.gu", "in.pst"], cwd=work, capture_output=True, encoding="utf-8", timeout=60)
    def summary(out):
        if out.returncode: return "STOPPED " + out.stderr[:200]
        rows = [json.loads(l) for l in out.stdout.splitlines() if l.startswith("{")]
        if not rows: return out.stdout.strip()
        items = [r for r in rows if "id" in r]
        named = sorted(set(rows[0]["problems"]) | {p for r in items for p in r.get("problems", [])} | {r["error"] for r in items if "error" in r})
        return f"{sum('folder' in r for r in rows)} folders, {sum('error' not in r for r in items)} items read, named: {named}"
    print("whole:", summary(run(f.d)))
    big = max(f.blocks, key=lambda b: b[2]); d = bytearray(f.d); d[big[1] + big[2] // 2] ^= 1; print("a byte of the largest block:", summary(run(bytes(d))))
    root = next(p for p in f.pages if f.d[p[0] + (491 if f.wide else 499)] > 0); tail = 496 if f.wide else 500
    d = bytearray(f.d); own = struct.unpack_from(f.q, f.d, root[0] + (504 if f.wide else 504 - 0))[0] if f.wide else struct.unpack_from("<I", f.d, root[0] + 504)[0]
    last = root[1] - root[2]; struct.pack_into(f.q, d, root[0] + last + f.w, own); struct.pack_into(f.q, d, root[0] + last + 2 * f.w, root[0]); f.fix(d, root[0], tail, tail); print("an index that leads back to itself:", summary(run(bytes(d))))
    leaf = next(p for p in reversed(f.pages) if p[2] in (24, 12) and f.d[p[0] + (491 if f.wide else 499)] == 0); d = bytearray(f.d)
    struct.pack_into(f.q, d, leaf[0] + f.w, len(d) + 64); f.fix(d, leaf[0], tail, tail); print("a block past the end:", summary(run(bytes(d))))
    print("cut in half:", summary(run(f.d[:len(f.d) // 2]))); print("not one:", summary(run(b"PK" * 400))); print("empty:", summary(run(b"")))
    d = bytearray(f.d); d[513 if f.wide else 461] = 2; d[8:8] = b""; struct.pack_into("<I", d, 4, crc(bytes(d[8:479]))); print("high encryption:", summary(run(bytes(d)))); sys.exit()
if kind in ("imap", "smtp"):
    samples = [json.load(open(f)) for f in sorted(glob.glob(os.path.join(here, "transcripts/*.json")))]
    samples = [s for s in samples if s[0][0] == kind]
    words = [b"\r\n", b"* ", b"a1 OK ", b"NIL ", b"(", b")", b'"', b"{5}\r\n", b"{99999999999}\r\n", b"{", b"FETCH (", b"[", b"]", b"+ \r\n", b"250-", b"250 ", b"354 ", b"5", b"BODY[] ", b"\\", b"UID 4294967296 ", b"\0"]
    def make():
        steps = [list(x) for x in R.choice(samples)]
        for x in steps[1:]:
            if x[0] in ("server", "bytes") and R.random() < .6:
                raw = x[1].encode() if x[0] == "server" else base64.b64decode(x[1]); x[:] = ["bytes", base64.b64encode(change(raw, words)[:8000]).decode()]
        if R.random() < .3 and len(steps) > 3: del steps[R.randrange(2, len(steps))]
        return json.dumps(steps).encode()
elif kind == "pst":
    files = [Pst(f) for f in sys.argv[5:] or sorted(glob.glob(os.path.join(here, "pst/*.pst")))]
    def make(): return R.choice(files).mutant()
else:
    text = {
     "mbox": [b"From a@b.c Mon Jan  1 00:00:00 2024\nSubject: x\n\nbody\n>From here\n\nFrom d@e.f Tue Jan  2 00:00:00 2024\r\nSubject: y\r\n\r\nother\r\n\r\n" * 3, b"From - x\nContent-Length: 30\n\nabc\n\n"],
     "vcard": [b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ann B\r\nN:B;Ann;;;\r\nEMAIL;TYPE=home,pref:a@b.c\r\nTEL;TYPE=CELL:+1 555\r\nADR;TYPE=work:;;1 St;Town;ST;1;US\r\nPHOTO;ENCODING=b;TYPE=JPEG:/9j/\r\n 4AAQ\r\nNOTE:one\\ntwo\\, three\r\nitem1.URL:http://x\r\nitem1.X-ABLabel:_$!<Home>!$_\r\nEND:VCARD\r\n", b"BEGIN:VCARD\nVERSION:2.1\nN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:=C3=A9;B=\n;;;\nTEL;HOME;VOICE:1\nEND:VCARD\n", b"BEGIN:VCARD\nVERSION:4.0\nFN:Z\nBDAY:--0412\nPHOTO:data:image/png;base64,AAAA\nMEMBER:urn:x\nEND:VCARD\n"],
     "calendar": [b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nX-WR-CALNAME:W\r\nBEGIN:VTIMEZONE\r\nTZID:America/New_York\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:1\r\nDTSTAMP:20240101T000000Z\r\nDTSTART;TZID=America/New_York:20240105T090000\r\nDTEND;TZID=America/New_York:20240105T100000\r\nRRULE:FREQ=WEEKLY;COUNT=9;BYDAY=FR\r\nEXDATE;TZID=America/New_York:20240112T090000\r\nRDATE:20240106T140000Z\r\nSUMMARY:A\\, b\r\nLOCATION:Here\r\nORGANIZER;CN=\"X, Y\":mailto:x@y.z\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:q@y.z\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:1\r\nRECURRENCE-ID;TZID=America/New_York:20240119T090000\r\nDTSTART:20240119T150000Z\r\nDURATION:PT1H\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:2\r\nDTSTART;VALUE=DATE:20240201\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"],
     "html": [b"<!DOCTYPE html><html><head><meta charset=utf-8><style>p{}</style></head><body><p class=x id=y onclick=a()>One <b><i>two</b></i> &amp; &notin &#x41;<table><tr><td>a</td><td><a href='javascript:x'>b</a></td></table><ul><li>c<ol><li>d</ol></ul><pre>\n e</pre><img src=https://t.example/p alt=q><svg><style><![CDATA[x]]></style><foreignObject><div></svg><math><mtext><table><mglyph><style></math><template><select><option>f</template><noscript><p title='</noscript><img src=x>'></noscript><textarea></textarea><!-- g --><frameset><form><form><button><nobr><a><a>", b"<div style='color:red;background:url(x)'><blockquote><h1>T</h1></blockquote><br></div>"],
     "rtf": [bytes.fromhex("2d0000002b0000004c5a4675f1c5c7a703000a007263706731323542320af32068656c090020627705b06c647d0a800fa0"), bytes.fromhex("1a0000001c0000004c5a4675e2d44b51410004205758595a0d6e7d010eb0"), b"{\\rtf1\\ansi\\ansicpg1251\\fromhtml1{\\fonttbl{\\f0 A;}}{\\*\\htmltag64 <p>}\\htmlrtf {\\htmlrtf0 \\'cf\\u8364? \\u-10179?\\u-8704?\\bin3 abc\\uc2 x\\par}}"]}[kind]
    words = {"html": [b"<", b">", b"</", b"<a ", b"<b>", b"</b>", b"<p>", b"<div>", b"<table>", b"</table>", b"<td>", b"<svg>", b"<math>", b"<style>", b"<script>", b"<!--", b"-->", b"<![CDATA[", b"<template>", b"<select>", b"<noscript>", b"<plaintext>", b"&", b";", b'"', b"'", b"=", b"\0", b"\xff", b"\xef\xbb\xbf", b"href=", b"javascript:", b"<form>", b"<nobr>", b"<frameset>", b"<mglyph>", b"<annotation-xml encoding=text/html>"], "mbox": [b"\nFrom ", b"\r\n", b"\n\n", b">From ", b"\n>>From "], "vcard": [b"BEGIN:VCARD\n", b"END:VCARD\n", b"\n ", b";", b"=\n", b"AGENT:", b"\\", b",", b":", b'"', b"ENCODING=b", b"CHARSET=UTF-16"], "calendar": [b"BEGIN:VEVENT\r\n", b"END:VEVENT\r\n", b"BEGIN:VCALENDAR\r\n", b"\r\n ", b";", b":", b"RRULE:FREQ=SECONDLY\r\n", b"RECURRENCE-ID:20240112T140000Z\r\n", b"TZID=Nowhere", b"99999999999", b"-", b","], "rtf": [b"{", b"}", b"\\", b"\\bin99999", b"\\'", b"\\u-10179?", b"\\uc9", b"\xff\xff", b"LZFu", b"\\*"]}[kind]
    def make(): return change(R.choice(text), words)
def limit(): resource.setrlimit(resource.RLIMIT_CPU, (600, 600))
class Memory(ctypes.Structure if WINDOWS else object):
    """PROCESS_MEMORY_COUNTERS"""
    if WINDOWS: _fields_ = [("cb", ctypes.c_uint32), ("faults", ctypes.c_uint32)] + [(name, ctypes.c_size_t) for name in ("peak", "now", "peak_paged", "paged", "peak_nonpaged", "nonpaged", "pagefile", "peak_pagefile")]
def measured(command, cwd):
    """The finished program and the most memory it, or on Unix any program run so far, has used."""
    if not WINDOWS:
        out = subprocess.run(command, cwd=cwd, capture_output=True, preexec_fn=limit, timeout=300)
        return out, resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss * (1 if sys.platform == "darwin" else 1024)
    with subprocess.Popen(command, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as program:
        try: out, err = program.communicate(timeout=300)
        except subprocess.TimeoutExpired as slow:
            program.kill(); slow.stdout = program.communicate()[0]; raise
        # A finished program's numbers can be read for as long as its handle is open.
        memory = Memory(cb=ctypes.sizeof(Memory)); read = ctypes.windll.kernel32.K32GetProcessMemoryInfo
        read.argtypes = [ctypes.c_void_p, ctypes.POINTER(Memory), ctypes.c_uint32]
        if not read(int(program._handle), ctypes.byref(memory), memory.cb): raise ctypes.WinError()
        return subprocess.CompletedProcess(command, program.returncode, out, err), memory.peak
end = time.time() + seconds; done = 0; worst = 0; codes = {}
with tempfile.TemporaryDirectory() as work:
    for f in ("fuzz.gu", "play.gu"): shutil.copy(os.path.join(here, f), work)
    os.mkdir(work + "/in"); count = 60 if kind == "pst" else 200
    while time.time() < end:
        for i in range(count): open(f"{work}/in/{i}", "wb").write(make())
        command = [guion, "run"] + (["play.gu", "once"] if kind in ("imap", "smtp") else ["fuzz.gu", kind]) + ["in", str(count)]
        began = time.time()
        try: out, memory = measured(command, work)
        except subprocess.TimeoutExpired as slow:
            print("TOO SLOW after", (slow.stdout or b"").splitlines()[-1:]); shutil.copytree(work + "/in", f"{os.getcwd()}/fuzz-{kind}-{seed}-slow"); sys.exit(1)
        lines = out.stdout.decode("utf-8", "replace").splitlines(); worst = max(worst, memory)
        for l in lines:
            if not l.startswith("in/"): key = l if re.match(r"[EM][_I]", l) else "read"; codes[key] = codes.get(key, 0) + 1
        bad = next((l for l in lines if l.startswith("DIFFERS")), None)
        if out.returncode or bad or memory > 1.5e9:
            name = (bad or [l for l in lines if l.startswith("in/")][-1]).split()[-1]; keep = f"{os.getcwd()}/fuzz-{kind}-{seed}-bad"; shutil.copy(work + "/" + name, keep)
            print("STOPPED", kind, "kept", keep, bad or "", out.stderr.decode()[:300], memory); sys.exit(1)
        done += count
print(f"{kind}: {done} mutated samples in {seconds:.0f} s, none stopped it; most memory {worst / 1e6:.0f} MB; {dict(sorted(codes.items(), key=lambda x: -x[1])[:12])}")
