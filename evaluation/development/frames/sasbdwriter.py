"""A small writer of sas7bdat files, to make the cases the real files do not have.

SAS writes the format and publishes none of it, so this follows what pandas' reader and ReadStat read. It writes 32 and
64 bit files in either byte order, numbers of 3 to 8 bytes, text, formats and labels, uncompressed rows on data pages or
the first rows on a mixed page, and rows compressed with SASYZCRL (RLE) or SASYZCR2 (RDC) in data subheaders. Special
missing values are written as SAS writes them.
"""

import struct

MAGIC = bytes([0] * 12 + [0xC2, 0xEA, 0x81, 0x60, 0xB3, 0x14, 0x11, 0xCF, 0xBD, 0x92, 0x08, 0x00, 0x09, 0xC7, 0x31, 0x8C, 0x18, 0x1F, 0x10, 0x11])

SIG = {
    "rowsize": b"\xf7\xf7\xf7\xf7",
    "colsize": b"\xf6\xf6\xf6\xf6",
    "counts": b"\x00\xfc\xff\xff",
    "text": b"\xfd\xff\xff\xff",
    "names": b"\xff\xff\xff\xff",
    "attrs": b"\xfc\xff\xff\xff",
    "format": b"\xfe\xfb\xff\xff",
    "list": b"\xfe\xff\xff\xff",
}

SAS_EPOCH_OFFSET = 0


class Column:
    def __init__(self, name, kind, width=8, fmt="", label=""):
        self.name = name
        self.kind = kind  # "n" or "s"
        self.width = width
        self.fmt = fmt
        self.label = label


def _literal(out, data):
    """Copy commands for the bytes."""
    data = bytes(data)
    while data:
        n = len(data)
        if n >= 4160 + 64:
            take = min(n, 64 + 255 + 4096 + 3840)
            extra = take - 64 - 4096
            out.append(0x10 | (extra // 256))
            out.append(extra % 256)
        elif n >= 112:
            take = min(n, 64 + 255 + 3840)
            extra = take - 64
            out.append(0x00 | (extra // 256))
            out.append(extra % 256)
        elif n >= 96:
            take = min(n, 111)
            out.append(0x20 | (take - 96))
        elif n >= 64:
            take = n
            extra = take - 64
            out.append(0x00 | (extra // 256))
            out.append(extra % 256)
        elif n >= 49:
            take = n
            out.append(0xB0 | (take - 49))
        elif n >= 33:
            take = n
            out.append(0xA0 | (take - 33))
        elif n >= 17:
            take = n
            out.append(0x90 | (take - 17))
        else:
            take = n
            out.append(0x80 | (take - 1))
        out.extend(data[:take])
        data = data[take:]


def rle_compress(row):
    """Compress with SASYZCRL commands, using every command a reader has to know (except the unused 0x30)."""
    out = bytearray()
    lit = bytearray()
    i = 0
    n = len(row)
    special = {0x40: (0xD0, 0x50), 0x20: (0xE0, 0x60), 0x00: (0xF0, 0x70)}
    while i < n:
        b = row[i]
        j = i
        while j < n and row[j] == b:
            j += 1
        run = j - i
        minimum = 2 if b in special else 3
        if run < minimum:
            lit.extend(row[i:j])
            i = j
            continue
        _literal(out, lit)
        lit = bytearray()
        r = run
        while r >= minimum:
            if b in special:
                if r >= 18:
                    take = min(r, 17 + 4095)
                    out.append(special[b][1] | ((take - 17) // 256))
                    out.append((take - 17) % 256)
                else:
                    take = r
                    out.append(special[b][0] | (take - 2))
            else:
                if r >= 19:
                    take = min(r, 18 + 4095)
                    out.append(0x40 | ((take - 18) // 256))
                    out.append((take - 18) % 256)
                    out.append(b)
                else:
                    take = r
                    out.append(0xC0 | (take - 3))
                    out.append(b)
            r -= take
        if r:
            lit.extend([b] * r)
        i = j
    _literal(out, lit)
    return bytes(out)


def rdc_compress(row):
    """Compress with SASYZCR2 (Ross Data Compression): literals, runs and copies from earlier output."""
    out = bytearray()
    items = []  # (is_command, bytes)
    i = 0
    n = len(row)
    while i < n:
        # a run
        b = row[i]
        j = i
        while j < n and row[j] == b:
            j += 1
        run = j - i
        if run >= 3:
            take = min(run, 18)
            if run > 18:
                take = min(run, 19 + 255 * 16 + 15)
                extra = take - 19
                items.append((True, bytes([0x10 | (extra % 16), extra // 16, b])))
            else:
                items.append((True, bytes([0x00 | (take - 3), b])))
            i += take
            continue
        # a copy from earlier
        best = 0
        best_off = 0
        for off in range(3, min(i, 4095 + 3) + 1):
            k = 0
            while i + k < n and row[i + k] == row[i + k - off] and k < 271:
                k += 1
            if k > best:
                best, best_off = k, off
        if best >= 3:
            if best <= 15:
                # short pattern: cmd = length (3..15), ofs = cnt+3+(next<<4)
                o = best_off - 3
                items.append((True, bytes([(best << 4) | (o & 15), o >> 4])))
                i += best
                continue
            take = min(best, 16 + 255)
            o = best_off - 3
            items.append((True, bytes([0x20 | (o & 15), o >> 4, take - 16])))
            i += take
            continue
        items.append((False, bytes([row[i]])))
        i += 1
    # groups of 16 items, each with a 16-bit control word (a set bit is a command)
    pos = 0
    while pos < len(items):
        group = items[pos:pos + 16]
        pos += 16
        ctrl = 0
        for k, (is_cmd, _) in enumerate(group):
            if is_cmd:
                ctrl |= 0x8000 >> k
        out.extend(struct.pack(">H", ctrl))
        for _, data in group:
            out.extend(data)
    return bytes(out)


class Writer:
    def __init__(self, columns, rows, u64=False, big=False, encoding_code=20, compression=None, page_length=4096,
                 mix=False, dataset="TEST", created=0.0, text_encoding="utf-8", blocks_split=False):
        self.columns = columns
        self.rows = rows
        self.u64 = u64
        self.big = big
        self.encoding_code = encoding_code
        self.compression = compression  # None, "RLE" or "RDC"
        self.page_length = page_length
        self.mix = mix
        self.dataset = dataset
        self.created = created
        self.text_encoding = text_encoding
        self.blocks_split = blocks_split

    # ---- helpers
    @property
    def int_len(self):
        return 8 if self.u64 else 4

    @property
    def bo(self):
        return 32 if self.u64 else 16

    @property
    def ptr_len(self):
        return 24 if self.u64 else 12

    def u(self, v, n):
        return v.to_bytes(n, "big" if self.big else "little")

    def num(self, value, width):
        """A number as `width` bytes of a double (the high bytes when narrower)."""
        if value is None:
            raw = struct.pack(">d", float("nan"))
            raw = bytes([0xFF, 0xFE, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF])  # `.`
        elif isinstance(value, tuple):
            raw = bytes([0xFF, value[1]]) + bytes(6)
        else:
            raw = struct.pack(">d", float(value))
        part = raw[:width]
        return part if self.big else part[::-1]

    def encode_text(self, s):
        return s.encode(self.text_encoding)

    # ---- layout
    def row_bytes(self, row):
        out = bytearray()
        for col, v in zip(self.columns, row):
            if col.kind == "n":
                out += self.num(v, col.width)
            else:
                data = b"" if v is None else (v if isinstance(v, bytes) else self.encode_text(v))
                if len(data) > col.width:
                    raise ValueError("text too long for its column")
                out += data.ljust(col.width, b" ")
        return bytes(out)

    def build(self):
        il = self.int_len
        cols = self.columns
        # offsets in the row
        offsets = []
        at = 0
        for c in cols:
            offsets.append(at)
            at += c.width
        row_length = at
        rows = [self.row_bytes(r) for r in self.rows]

        # text blocks: one (or several when asked) holding compression literal, names, formats, labels
        texts = []

        def block_text(s):
            return s

        pool = bytearray()
        comp_literal = {"RLE": b"SASYZCRL", "RDC": b"SASYZCR2", None: b""}[self.compression]
        head = bytearray(b"\x00" * 4)  # size field, filled in at the end
        refs = {}
        pool = bytearray(head)

        def add(data):
            data = bytes(data)
            off = len(pool)
            pool.extend(data)
            return off, len(data)

        comp_ref = (0, 0)
        if comp_literal:
            comp_ref = add(comp_literal)
        name_refs = [add(self.encode_text(c.name)) for c in cols]
        fmt_refs = [add(self.encode_text(c.fmt)) if c.fmt else (0, 0) for c in cols]
        lab_refs = [add(self.encode_text(c.label)) if c.label else (0, 0) for c in cols]
        # pad the block to 8 bytes
        while len(pool) % 8:
            pool.append(0)
        blocks = [bytes(pool)]
        if self.blocks_split:
            # a second block with the formats and labels, to make the names, formats and labels use different blocks
            pool2 = bytearray(b"\x00" * 4)
            fmt_refs2 = []
            lab_refs2 = []
            for c in cols:
                if c.fmt:
                    o = len(pool2); pool2.extend(self.encode_text(c.fmt)); fmt_refs2.append((1, o, len(self.encode_text(c.fmt))))
                else:
                    fmt_refs2.append((1, 0, 0))
                if c.label:
                    o = len(pool2); pool2.extend(self.encode_text(c.label)); lab_refs2.append((1, o, len(self.encode_text(c.label))))
                else:
                    lab_refs2.append((1, 0, 0))
            while len(pool2) % 8:
                pool2.append(0)
            blocks.append(bytes(pool2))
            fmt_refs = [(r[1], r[2]) for r in fmt_refs2]
            lab_refs = [(r[1], r[2]) for r in lab_refs2]
            fmt_block = lab_block = 1
        else:
            fmt_block = lab_block = 0

        subs = []  # (signature, body, comp, type)

        # row size
        rs_len = 808 if self.u64 else 480
        body = bytearray(rs_len)
        body[0:4] = SIG["rowsize"]
        if self.u64 and self.big:
            body[0:8] = b"\x00\x00\x00\x00\xf7\xf7\xf7\xf7"
        body[5 * il:6 * il] = self.u(row_length, il)
        body[6 * il:7 * il] = self.u(len(rows), il)
        body[9 * il:10 * il] = self.u(len(cols), il)
        body[10 * il:11 * il] = self.u(0, il)
        subs.append(("rowsize", body, 0, 0))
        # column size
        body = bytearray(SIG["colsize"] + bytes(il - 4) + self.u(len(cols), il))
        if self.u64 and self.big:
            body[0:8] = b"\x00\x00\x00\x00\xf6\xf6\xf6\xf6"
        subs.append(("colsize", body, 0, 0))
        # counts (not read, but real files have it)
        body = bytearray(304 if not self.u64 else 304)
        body[0:4] = SIG["counts"]
        if self.u64:
            body[4:8] = b"\xff\xff\xff\xff"
        subs.append(("counts", body, 0, 0))
        # column text
        for k, blk in enumerate(blocks):
            body = bytearray(SIG["text"] + (b"\xff\xff\xff\xff" if self.u64 else b""))
            b2 = bytearray(blk)
            b2[0:2] = self.u(len(blk) , 2)
            body += b2
            subs.append(("text", body, 0, 1))
        # names
        n = len(cols)
        nm_len = 2 * il + 12 + 8 * n
        body = bytearray(nm_len)
        body[0:4] = SIG["names"]
        if self.u64:
            body[4:8] = b"\xff\xff\xff\xff"
        body[il:il + 2] = self.u(nm_len - 2 * il - 12 + 8, 2)
        for k in range(n):
            base = il + 8 * (k + 1)
            body[base:base + 2] = self.u(0, 2)
            body[base + 2:base + 4] = self.u(name_refs[k][0], 2)
            body[base + 4:base + 6] = self.u(name_refs[k][1], 2)
        subs.append(("names", body, 0, 1))
        # attributes
        at_len = 2 * il + 12 + (il + 8) * n
        body = bytearray(at_len)
        body[0:4] = SIG["attrs"]
        if self.u64:
            body[4:8] = b"\xff\xff\xff\xff"
        for k, c in enumerate(cols):
            base = il + 8 + k * (il + 8)
            body[base:base + il] = self.u(offsets[k], il)
            body[base + il:base + il + 4] = self.u(c.width, 4)
            body[base + il + 4:base + il + 6] = self.u(k + 1, 2)
            body[base + il + 6] = 1 if c.kind == "n" else 2
        subs.append(("attrs", body, 0, 1))
        # formats and labels, one for each column
        for k, c in enumerate(cols):
            f_len = 3 * il + 40
            body = bytearray(f_len)
            body[0:4] = SIG["format"]
            if self.u64:
                body[4:8] = b"\xff\xff\xff\xff"
            base = 3 * il
            body[base + 22:base + 24] = self.u(fmt_block, 2)
            body[base + 24:base + 26] = self.u(fmt_refs[k][0], 2)
            body[base + 26:base + 28] = self.u(fmt_refs[k][1], 2)
            body[base + 28:base + 30] = self.u(lab_block, 2)
            body[base + 30:base + 32] = self.u(lab_refs[k][0], 2)
            body[base + 32:base + 34] = self.u(lab_refs[k][1], 2)
            subs.append(("format", body, 0, 0))
        meta = subs

        # the pages
        pages = []
        pl = self.page_length
        bo = self.bo
        ptr = self.ptr_len

        def make_page(ptype, sub_list, data_rows, mix_rows):
            page = bytearray(pl)
            count = len(sub_list)
            # subheader bodies from the end of the page downwards
            end = pl
            pointers = []
            for sig, body, comp, typ in sub_list:
                end -= len(body)
                if end < bo + 8 + count * ptr:
                    raise ValueError("page too small for its subheaders")
                page[end:end + len(body)] = body
                pointers.append((end, len(body), comp, typ))
            for k, (o, l, comp, typ) in enumerate(pointers):
                p = bo + 8 + k * ptr
                page[p:p + self.int_len] = self.u(o, self.int_len)
                page[p + self.int_len:p + 2 * self.int_len] = self.u(l, self.int_len)
                page[p + 2 * self.int_len] = comp
                page[p + 2 * self.int_len + 1] = typ
            # truncated-subheader pointer (the last in real files); keep a zero pointer out
            page[bo:bo + 2] = self.u(ptype, 2)
            rows_here = data_rows if ptype == 0x100 else (mix_rows if ptype == 0x200 else 0)
            page[bo + 2:bo + 4] = self.u(len(sub_list) + rows_here if ptype != 0x100 else rows_here, 2)
            page[bo + 4:bo + 6] = self.u(count, 2)
            return page, bo + 8 + count * ptr

        # the first page: the metadata, then (mixed) the first rows
        stream = list(meta)
        packed = []
        if self.compression:
            for r in rows:
                c = rle_compress(r) if self.compression == "RLE" else rdc_compress(r)
                if len(c) >= len(r):
                    packed.append((r, 0 if False else 0))  # stored as it is: the length is the row length
                else:
                    packed.append((c, 4))
            data_subs = [("data", p, comp, 1) for p, comp in packed]
        if self.compression:
            # metadata page(s): as many compressed rows as fit
            page_subs = []
            used = bo + 8
            first = True
            cur = []
            budget = pl
            all_subs = stream + data_subs
            for s in all_subs:
                need = len(s[1]) + ptr
                if used + need > budget:
                    page, _ = make_page(0x0000, cur, 0, 0)
                    pages.append(page)
                    cur = []
                    used = bo + 8
                cur.append(s)
                used += need
            if cur:
                page, _ = make_page(0x0000, cur, 0, 0)
                pages.append(page)
        else:
            mix_rows = []
            rest = rows
            page_head_size = bo + 8 + len(stream) * ptr
            body_size = sum(len(s[1]) for s in stream)
            if self.mix:
                x = page_head_size
                first_row = x + x % 8
                room = pl - body_size - first_row
                fit = max(0, room // row_length) if row_length else 0
                mix_rows = rows[:fit]
                rest = rows[fit:]
                page, start = make_page(0x0200, stream, 0, len(mix_rows))
                pos = first_row
                for r in mix_rows:
                    page[pos:pos + row_length] = r
                    pos += row_length
                # the row-count on a mixed page is the number of rows in it (the subheader count is separate)
                page[bo + 2:bo + 4] = self.u(len(mix_rows) , 2)
                pages.append(page)
                # the mix_page_row_count is given in the row-size subheader
                rs = bytearray(stream[0][1])
                rs[15 * il:16 * il] = self.u(len(mix_rows), il)
                stream[0] = ("rowsize", rs, 0, 0)
                # rebuild page 0 with the right mix count
                page, start = make_page(0x0200, stream, 0, len(mix_rows))
                pos = first_row
                for r in mix_rows:
                    page[pos:pos + row_length] = r
                    pos += row_length
                page[bo + 2:bo + 4] = self.u(len(mix_rows), 2)
                pages[0] = page
            else:
                page, _ = make_page(0x0000, stream, 0, 0)
                pages.append(page)
            per_page = (pl - bo - 8) // row_length if row_length else 0
            i = 0
            while i < len(rest):
                chunk = rest[i:i + per_page]
                page = bytearray(pl)
                page[bo:bo + 2] = self.u(0x100, 2)
                page[bo + 2:bo + 4] = self.u(len(chunk), 2)
                pos = bo + 8
                for r in chunk:
                    page[pos:pos + row_length] = r
                    pos += row_length
                pages.append(page)
                i += per_page

        # the header
        header_length = 1024 if not self.u64 else 8192
        hdr = bytearray(header_length)
        hdr[0:32] = MAGIC
        hdr[32] = 0x33 if self.u64 else 0x22
        align = 4 if self.u64 else 0
        hdr[35] = 0x33 if self.u64 else 0x22
        if self.u64:
            hdr[35] = 0x33
        hdr[37] = 0 if self.big else 1
        hdr[39] = 0x31
        hdr[70] = self.encoding_code
        hdr[84:92] = b"SAS FILE"
        hdr[92:92 + len(self.dataset)] = self.dataset.encode("ascii")
        hdr[156:160] = b"DATA"
        a1 = 4 if (hdr[35] == 0x33) else 0
        order = ">d" if self.big else "<d"
        hdr[164 + a1:172 + a1] = struct.pack(order, self.created)
        hdr[172 + a1:180 + a1] = struct.pack(order, self.created)
        hdr[196 + a1:200 + a1] = self.u(header_length, 4)
        hdr[200 + a1:204 + a1] = self.u(pl, 4)
        hdr[204 + a1:208 + a1] = self.u(len(pages), 4)
        return bytes(hdr) + b"".join(bytes(p) for p in pages)
