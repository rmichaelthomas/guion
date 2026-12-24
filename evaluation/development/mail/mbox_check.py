"""std:mbox against a reader written plainly over the whole file: random mailboxes in both forms and
both line ends, with every window size near a boundary. python3 -I mbox_check.py GUION WORK [COUNT]"""
import hashlib, os, random, re, subprocess, sys
from concurrent.futures import ThreadPoolExecutor
guion, work, count = sys.argv[1], sys.argv[2], int(sys.argv[3]) if len(sys.argv) > 3 else 60
here = os.path.dirname(os.path.abspath(__file__))
MARK = [b"From 1790000000000000001@xxx Wed Dec 23 10:00:00 +0000 2026", b"From jonah@example.com Thu Jan  1 00:00:00 1970", b"From - Sat Jan 03 01:05:34 1996", b"From MAILER-DAEMON Fri Jul  8 12:08:34 2011 remote from x"]
LINES = [b"", b"", b"hello", b"From what I hear it is fine", b"From x 12:30 no year", b"From here in 2026 on", b">From quoted", b">>From twice", b"> From spaced", b"x" * 900, b"Subject: a", b"From a@b Wed Dec 23 10:00:00 2026", b">", b"y" * 5000]
def make(rng, form, nl):
    out, want = [], []
    pos = 0
    for _ in range(rng.randrange(1, 12)):
        mark = rng.choice(MARK) + nl
        body = [rng.choice(LINES) for _ in range(rng.randrange(0, 40))]
        while body and body[-1] == b"": body.pop()
        written = []
        for line in body:
            if re.match(rb">*From " if form == "mboxrd" else rb"From ", line): line = b">" + line
            written.append(line)
        plain = body if form == "mboxrd" else [l[1:] if l.startswith(b">From ") else l for l in written]
        text = b"".join(l + nl for l in written)
        want.append((pos + len(mark), len(text), b"".join(l + nl for l in plain), mark.strip()))
        out.append(mark + text + nl)
        pos += len(out[-1])
    data = b"".join(out)
    if rng.random() < .3: data = data[:-len(nl)]
    return data, want
def one(seed):
    rng = random.Random(seed)
    form = rng.choice(["mboxrd", "mboxo"]); nl = rng.choice([b"\n", b"\r\n"])
    data, want = make(rng, form, nl)
    path = f"m{seed}.mbox"
    open(os.path.join(work, path), "wb").write(data)
    limit = rng.choice([50000000, 3000])
    window = rng.choice([4096, 4097, 4099, 4101, 5000, 65536])
    got = subprocess.run([guion, "run", os.path.join(work, "mbox_dump.gu"), path, form, str(window), str(limit)], capture_output=True, text=True, cwd=work)
    lines = [f"{s} {n} {hashlib.sha256(b if n <= limit else b'').hexdigest()} {m.decode()}" for s, n, b, m in want]
    if got.stdout.splitlines() != lines:
        return f"seed {seed} {form} {nl!r} window {window}:\n{got.stdout}{got.stderr}\nwanted\n" + "\n".join(lines)
with ThreadPoolExecutor(8) as pool:
    bad = [r for r in pool.map(one, range(count)) if r]
print("\n".join(bad[:2]))
print(f"mailboxes: {count}; different: {len(bad)}")
sys.exit(bool(bad))
