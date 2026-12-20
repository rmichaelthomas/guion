"""A small writer of BIFF records and OLE2 compound files, for the files the other writers (xlwt, LibreOffice) do not
make: BIFF2, BIFF3 and BIFF4 streams, BIFF5 with a code page, shared strings cut at chosen points, rich text and
phonetic runs, a FILEPASS record, and compound files with a mini stream or a chain of master-table sectors.
"""
import struct


def rec(code, body=b""):
    assert len(body) <= 8224 or code == 0x3C, (code, len(body))
    return struct.pack("<HH", code, len(body)) + body


def bof(version, kind, build=0x0DBB, year=0x07CC):
    """BIFF8 and BIFF5 BOF (version 0x0600 and 0x0500) or the old ones (0x0409, 0x0209, 0x0009)."""
    if version == 8:
        return rec(0x0809, struct.pack("<HHHHII", 0x0600, kind, build, year, 0x41, 0x06))
    if version == 5:
        return rec(0x0809, struct.pack("<HHHH", 0x0500, kind, 0x1CE6, 0x07CD))
    if version == 4:
        return rec(0x0409, struct.pack("<HH", 0, kind))
    if version == 3:
        return rec(0x0209, struct.pack("<HH", 0, kind))
    return rec(0x0009, struct.pack("<HH", 0, kind))


EOF_REC = rec(0x0A)


def ole_file(streams, sector=512, force_master_chain=False):
    """streams: {name: bytes}; one level below the root. Streams under 4096 bytes go in the mini stream."""
    ssz = sector
    nent = ssz // 4
    mini_cut = 4096
    mini_streams = {n: d for n, d in streams.items() if len(d) < mini_cut}
    big_streams = {n: d for n, d in streams.items() if len(d) >= mini_cut}
    # mini stream
    mini_data = b""
    mini_fat = []
    mini_starts = {}
    for n, d in mini_streams.items():
        count = (len(d) + 63) // 64
        mini_starts[n] = len(mini_fat) if count else -2
        for i in range(count):
            mini_fat.append(len(mini_fat) + 1 if i < count - 1 else -2)
        mini_data += d + b"\0" * (count * 64 - len(d))
    # layout of sectors: [big streams][mini stream][mini fat][directory][fat][msat ext]
    sectors = []  # list of (kind, bytes)
    def add(data):
        start = len(sectors)
        count = max(1, (len(data) + ssz - 1) // ssz) if data else 0
        for i in range(count):
            sectors.append(data[i * ssz:(i + 1) * ssz].ljust(ssz, b"\0"))
        return start, count
    fat_entries = []
    def chain(start, count):
        for i in range(count):
            fat_entries_set(start + i, start + i + 1 if i < count - 1 else -2)
    fat = {}
    def fat_entries_set(i, v): fat[i] = v
    starts = {}
    for n, d in big_streams.items():
        s, c = add(d); starts[n] = s; chain(s, c)
    mini_start = -2
    if mini_data:
        s, c = add(mini_data); mini_start = s; chain(s, c)
    minifat_start = -2
    minifat_count = 0
    if mini_fat:
        raw = b"".join(struct.pack("<i", v) for v in mini_fat)
        s, c = add(raw); minifat_start = s; minifat_count = c; chain(s, c)
    # directory
    names = list(streams.keys())
    entries = []
    def dirent(name, typ, left, right, child, start, size):
        nm = name.encode("utf-16-le")
        e = nm.ljust(64, b"\0") + struct.pack("<HBBiii", len(nm) + 2 if name else 0, typ, 1, left, right, child)
        e += b"\0" * 16 + b"\0" * 4 + b"\0" * 16
        e += struct.pack("<iII", start, size, 0)
        assert len(e) == 128, len(e)
        return e
    # a simple chain: root.child = first entry, each entry's right = next
    ents = [dirent("Root Entry", 5, -1, -1, 1 if names else -1, mini_start, len(mini_data))]
    for i, n in enumerate(names):
        start = starts.get(n, mini_starts.get(n, -2))
        ents.append(dirent(n, 2, -1, i + 2 if i + 1 < len(names) else -1, -1, start, len(streams[n])))
    draw = b"".join(ents)
    s, c = add(draw); dir_start = s; chain(s, c)
    # FAT sectors needed
    n_data = len(sectors)
    fat_sectors = 1
    msat_ext = 0
    while True:
        total = n_data + fat_sectors + msat_ext
        need = (total + nent - 1) // nent
        ext = 0 if need <= 109 and not force_master_chain else max(1, (need - 109 + nent - 2) // (nent - 1))
        if need == fat_sectors and ext == msat_ext:
            break
        fat_sectors, msat_ext = need, ext
    fat_start = len(sectors)
    for i in range(fat_sectors):
        fat[fat_start + i] = -3
    msat_start = fat_start + fat_sectors
    for i in range(msat_ext):
        fat[msat_start + i] = -4
    total = n_data + fat_sectors + msat_ext
    table = [fat.get(i, -1) for i in range(fat_sectors * nent)]
    raw = b"".join(struct.pack("<i", v) for v in table)
    for i in range(fat_sectors):
        sectors.append(raw[i * ssz:(i + 1) * ssz])
    fat_ids = list(range(fat_start, fat_start + fat_sectors))
    # master table
    head_ids = fat_ids[:109]
    rest = fat_ids[109:]
    for e in range(msat_ext):
        chunk = rest[e * (nent - 1):(e + 1) * (nent - 1)]
        chunk = chunk + [-1] * (nent - 1 - len(chunk))
        nxt = msat_start + e + 1 if e + 1 < msat_ext else -2
        sectors.append(b"".join(struct.pack("<i", v) for v in chunk + [nxt]))
    header = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1" + b"\0" * 16 + struct.pack("<HHHHH", 0x3E, 3, 0xFFFE, {512: 9, 4096: 12}[ssz], 6) + b"\0" * 6 + b"\0" * 4
    header += struct.pack("<iiiiiiii", fat_sectors if ssz == 512 else 0, dir_start, 0, mini_cut, minifat_start, minifat_count, msat_start if msat_ext else -2, msat_ext)
    header += b"".join(struct.pack("<i", v) for v in head_ids + [-1] * (109 - len(head_ids)))
    header = header[:512]
    return header.ljust(512 if ssz == 512 else ssz, b"\0") + b"".join(sectors)


def sst_records(strings, limit=8224):
    """strings: list of (text, runs, phonetic_bytes). Returns the SST record and its CONTINUE records, the strings cut
    at `limit` bytes a record as Excel cuts them (a string's characters may continue in the next record, which then
    starts with the flags byte of the rest)."""
    chunks = []
    cur = bytearray(struct.pack("<II", len(strings), len(strings)))
    room = lambda: limit - len(cur)

    def flush():
        nonlocal cur
        chunks.append(bytes(cur))
        cur = bytearray()

    for text, runs, pho in strings:
        wide = any(ord(c) > 255 for c in text) or any(ord(c) > 127 and False for c in text)
        flags = (1 if wide else 0) | (8 if runs else 0) | (4 if pho else 0)
        head = struct.pack("<HB", len(text), flags) + (struct.pack("<H", runs) if runs else b"") + (struct.pack("<I", len(pho)) if pho else b"")
        if room() < len(head) + (2 if wide else 1) and len(text) > 0:
            flush()
        cur += head
        data = text.encode("utf-16-le") if wide else text.encode("latin-1")
        unit = 2 if wide else 1
        pos = 0
        while pos < len(data):
            if room() < unit:
                flush(); cur += bytes([1 if wide else 0])
            take = max(unit, (room() // unit) * unit)
            take = min(take, len(data) - pos)
            cur += data[pos:pos + take]; pos += take
            if pos < len(data) and room() < unit:
                flush(); cur += bytes([1 if wide else 0])
        for r in range(runs):
            if room() < 4:
                flush()
            cur += struct.pack("<HH", r, r)
        pos = 0
        while pos < len(pho):
            if room() == 0:
                flush()
            take = min(room(), len(pho) - pos)
            cur += pho[pos:pos + take]; pos += take
    if cur or not chunks:
        flush()
    out = rec(0xFC, chunks[0])
    for c in chunks[1:]:
        out += rec(0x3C, c)
    return out


def boundsheet8(offset, name, kind=0):
    nm = name.encode("latin-1") if all(ord(c) < 256 for c in name) else name.encode("utf-16-le")
    flag = 0 if all(ord(c) < 256 for c in name) else 1
    return rec(0x85, struct.pack("<iBB", offset, 0, kind) + bytes([len(name), flag]) + nm)


XF8 = rec(0xE0, struct.pack("<HHHBBBBIiH", 0, 0, 0xFFF5, 0, 0, 0, 0, 0, 0, 0))


def xf8(fmt):
    return rec(0xE0, struct.pack("<HHHBBBBIiH", 0, fmt, 0x0001, 0, 0, 0, 0, 0, 0, 0))


def workbook8(sheets, sst=None, formats=(), xfs=1, date1904=False, codepage=1200, extra_globals=b""):
    """sheets: list of (name, bytes of the sheet records between its BOF and EOF). Returns the Workbook stream."""
    glob = bof(8, 5) + rec(0x42, struct.pack("<H", codepage)) + rec(0x22, struct.pack("<H", 1 if date1904 else 0)) + extra_globals
    for key, text in formats:
        glob += rec(0x41E, struct.pack("<HHB", key, len(text), 0) + text.encode("latin-1"))
    glob += XF8 * 1
    for i in range(xfs - 1):
        glob += xf8(0)
    glob_tail = (sst_records(sst) if sst is not None else b"") + EOF_REC
    # boundsheets come before the SST in Excel's files; the offsets depend on their length
    bs_len = sum(len(boundsheet8(0, n)) for n, _ in sheets)
    pos = len(glob) + bs_len + len(glob_tail)
    bs = b""
    offsets = []
    for n, body in sheets:
        offsets.append(pos)
        sheet = bof(8, 0x10) + body + EOF_REC
        pos += len(sheet)
    for (n, body), off in zip(sheets, offsets):
        bs += boundsheet8(off, n)
    out = glob + bs + glob_tail
    for n, body in sheets:
        out += bof(8, 0x10) + body + EOF_REC
    return out


def number(r, c, v, xf=0):
    return rec(0x203, struct.pack("<HHHd", r, c, xf, v))


def labelsst(r, c, i, xf=0):
    return rec(0xFD, struct.pack("<HHHi", r, c, xf, i))


def rk(r, c, value, xf=0, div100=False):
    """An RK cell: an integer, or an integer/100, or a float with the low 34 bits dropped."""
    if isinstance(value, int):
        raw = (value << 2) | 2
        return rec(0x27E, struct.pack("<HHHI", r, c, xf, raw & 0xFFFFFFFF))
    if div100:
        raw = (int(round(value * 100)) << 2) | 3
        return rec(0x27E, struct.pack("<HHHI", r, c, xf, raw & 0xFFFFFFFF))
    bits = struct.unpack("<Q", struct.pack("<d", value))[0]
    return rec(0x27E, struct.pack("<HHHI", r, c, xf, (bits >> 32) & 0xFFFFFFFC))


def mulrk(r, first, items, xf=0):
    body = struct.pack("<HH", r, first)
    for raw in items:
        body += struct.pack("<HI", xf, raw & 0xFFFFFFFF)
    body += struct.pack("<H", first + len(items) - 1)
    return rec(0xBD, body)


def boolerr(r, c, v, is_err=0, xf=0):
    return rec(0x205, struct.pack("<HHHBB", r, c, xf, v, is_err))


def formula_num(r, c, v, xf=0):
    return rec(0x06, struct.pack("<HHHdHIH", r, c, xf, v, 0, 0, 0))


def formula_special(r, c, tag, val=0, xf=0):
    res = bytes([tag, 0, val, 0, 0, 0, 0xFF, 0xFF])
    return rec(0x06, struct.pack("<HHH", r, c, xf) + res + struct.pack("<HIH", 0, 0, 0))


def string_rec(text):
    return rec(0x207, struct.pack("<HB", len(text), 0) + text.encode("latin-1"))


# ---- BIFF2 to BIFF5 -------------------------------------------------------------------------------------------

def old_sheet(version, cells, formats=(), xfs=(), dim=(0, 1, 0, 1), codepage=None, extra=b""):
    """A BIFF2, BIFF3 or BIFF4 stream: the one sheet. `cells` are records already built (see the helpers below)."""
    out = bof(version, 0x10)
    if codepage is not None:
        out += rec(0x42, struct.pack("<H", codepage))
    for key, text in formats:
        t = text.encode("latin-1")
        if version == 2 or version == 3:
            out += rec(0x1E, bytes([len(t)]) + t)
        else:
            out += rec(0x41E, struct.pack("<H", key) + bytes([len(t)]) + t)
    for fmt in xfs:
        if version == 2:
            out += rec(0x43, bytes([0, 0, fmt]))[:4] if False else rec(0x43, bytes([0, 0, fmt & 0x3F, 0]))
        elif version == 3:
            out += rec(0x243, bytes([0, fmt, 0, 0, 0, 0]) + b"\0" * 6)
        else:
            out += rec(0x443, bytes([0, fmt, 0, 0, 0, 0]) + b"\0" * 6)
    out += extra
    if version == 2:
        out += rec(0x0000, struct.pack("<HHHH", dim[0], dim[1], dim[2], dim[3]))
    else:
        out += rec(0x0200, struct.pack("<HHHHH", dim[0], dim[1], dim[2], dim[3], 0))
    out += b"".join(cells)
    return out + EOF_REC


def attr2(fmt=0, xf=0):
    return bytes([xf, fmt & 0x3F, 0])


def number2(r, c, v, fmt=0, xf=0):
    return rec(0x03, struct.pack("<HH", r, c) + attr2(fmt, xf) + struct.pack("<d", v))


def integer2(r, c, v, fmt=0, xf=0):
    return rec(0x02, struct.pack("<HH", r, c) + attr2(fmt, xf) + struct.pack("<H", v))


def label2(r, c, text, enc="latin-1"):
    t = text.encode(enc)
    return rec(0x04, struct.pack("<HH", r, c) + attr2() + bytes([len(t)]) + t)


def boolerr2(r, c, v, is_err=0):
    return rec(0x05, struct.pack("<HH", r, c) + attr2() + bytes([v, is_err]))


def label3(r, c, text, enc="latin-1", xf=0):
    t = text.encode(enc)
    return rec(0x204, struct.pack("<HHHH", r, c, xf, len(t)) + t)


def workbook5(sheets, codepage=1252, formats=(), xf_formats=(0,), enc="cp1252"):
    """BIFF5 Workbook stream; sheets are (name, records)."""
    glob = bof(5, 5) + rec(0x42, struct.pack("<H", codepage)) + rec(0x22, struct.pack("<H", 0))
    for key, text in formats:
        t = text.encode("latin-1")
        glob += rec(0x41E, struct.pack("<H", key) + bytes([len(t)]) + t)
    for f in xf_formats:
        glob += rec(0xE0, struct.pack("<HHHBBIi", 0, f, 0xFFF5 if f == 0 else 1, 0, 0, 0, 0))
    bs_len = sum(len(rec(0x85, b"\0" * 6 + bytes([len(n.encode(enc))]) + n.encode(enc))) for n, _ in sheets)
    pos = len(glob) + bs_len + len(EOF_REC)
    bs = b""
    shs = b""
    for n, body in sheets:
        nm = n.encode(enc)
        bs += rec(0x85, struct.pack("<iBB", pos + len(shs), 0, 0) + bytes([len(nm)]) + nm)
        shs += bof(5, 0x10) + body + EOF_REC
    return glob + bs + EOF_REC + shs
