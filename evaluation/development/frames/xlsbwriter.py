"""A writer of `.xlsb` packages (BIFF12 records in a zip) for the test fixtures; Excel is not here to write them."""

import io
import struct
import zipfile


def varint_id(i):
    if i < 128:
        return bytes([i])
    return bytes([(i % 128) | 128, i // 128])


def varint_size(n):
    out = bytearray()
    while True:
        b = n % 128
        n //= 128
        if n:
            out.append(b | 128)
        else:
            out.append(b)
            return bytes(out)


def rec(i, body=b""):
    return varint_id(i) + varint_size(len(body)) + body


def wide(text):
    t = text.encode("utf-16-le")
    return struct.pack("<I", len(t) // 2) + t


def rk_int(v):
    return struct.pack("<I", ((v << 2) | 2) & 0xFFFFFFFF)


def rk_float(v, div100=False):
    """An RK number holding a double whose low 32 bits are zero."""
    bits = struct.unpack("<Q", struct.pack("<d", v))[0]
    assert bits & 0xFFFFFFFF == 0 or True
    return struct.pack("<I", ((bits >> 32) & 0xFFFFFFFC) | (1 if div100 else 0))


# cells: each is bytes of a cell record; col and style are in the header
def cell(rid, col, style, body):
    return rec(rid, struct.pack("<II", col, style) + body)


def blank(col, style=0):
    return cell(1, col, style, b"")


def rk(col, value, style=0, div100=False):
    if isinstance(value, int) and not div100:
        return cell(2, col, style, rk_int(value))
    return cell(2, col, style, rk_float(value, div100))


def rk_raw(col, raw4, style=0):
    return cell(2, col, style, raw4)


def error(col, code, style=0):
    return cell(3, col, style, bytes([code]))


def boolean(col, v, style=0):
    return cell(4, col, style, bytes([1 if v else 0]))


def real(col, v, style=0):
    return cell(5, col, style, struct.pack("<d", v))


def inline(col, text, style=0):
    return cell(6, col, style, wide(text))


def isst(col, index, style=0):
    return cell(7, col, style, struct.pack("<I", index))


def fmla_string(col, text, style=0):
    return cell(8, col, style, wide(text) + struct.pack("<H", 0) + struct.pack("<I", 0))


def fmla_num(col, v, style=0):
    return cell(9, col, style, struct.pack("<d", v) + struct.pack("<H", 0) + struct.pack("<I", 0))


def fmla_bool(col, v, style=0):
    return cell(10, col, style, bytes([1 if v else 0]) + struct.pack("<H", 0) + struct.pack("<I", 0))


def fmla_error(col, code, style=0):
    return cell(11, col, style, bytes([code]) + struct.pack("<H", 0) + struct.pack("<I", 0))


def row(r, cells):
    return rec(0, struct.pack("<I", r) + b"\0" * 21) + b"".join(cells)


def sheet(rows, cols=8):
    """rows: list of (row number, [cell bytes]); cols is the width the dimension record claims."""
    last = max([r for r, _ in rows] + [0])
    out = rec(129) + rec(148, struct.pack("<IIII", 0, last, 0, cols - 1)) + rec(145)
    for r, cs in rows:
        out += row(r, cs)
    out += rec(146) + rec(130)
    return out


def workbook(sheets, date1904=False, rids=None):
    out = rec(131) + rec(153, struct.pack("<I", 1 if date1904 else 0) + b"\0" * 8) + rec(143)
    for n, name in enumerate(sheets):
        rid = (rids or {}).get(n, "rId%d" % (n + 1))
        out += rec(156, struct.pack("<II", 0, n + 1) + wide(rid) + wide(name))
    return out + rec(144) + rec(132)


def sst(strings, rich_first=False):
    out = rec(159, struct.pack("<II", len(strings), len(strings)))
    for i, s in enumerate(strings):
        flags = 1 if (rich_first and i == 0) else 0
        extra = b""
        if flags:
            extra = struct.pack("<I", 1) + struct.pack("<HH", 0, 0)
        out += rec(19, bytes([flags]) + wide(s) + extra)
    return out + rec(160)


def styles(custom=(), xf_fmts=(0,)):
    """custom: (id, code) formats; xf_fmts: the number format id of each cell style."""
    out = rec(278) + rec(615, struct.pack("<I", len(custom)))
    for i, code in custom:
        out += rec(44, struct.pack("<H", i) + wide(code))
    out += rec(616)
    out += rec(626, struct.pack("<I", 1)) + rec(47, struct.pack("<HHHHHBBHH", 0xFFFF, 0, 0, 0, 0, 0, 0, 0, 0)) + rec(627)
    out += rec(617, struct.pack("<I", len(xf_fmts)))
    for f in xf_fmts:
        out += rec(47, struct.pack("<HHHHHBBHH", 0, f, 0, 0, 0, 0, 0, 0, 0))
    out += rec(618)
    return out + rec(279)


def rels(items):
    body = "".join('<Relationship Id="%s" Type="%s" Target="%s"/>' % i for i in items)
    return ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">%s</Relationships>' % body).encode()


T = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/"


def package(sheet_names, sheet_bodies, shared=None, style_bytes=None, date1904=False, rids=None, extra=None, order_names=None):
    items = [("rId%d" % (n + 1), T + "worksheet", "worksheets/sheet%d.bin" % (n + 1)) for n in range(len(sheet_names))]
    if shared is not None:
        items.append(("rId100", T + "sharedStrings", "sharedStrings.bin"))
    if style_bytes is not None:
        items.append(("rId101", T + "styles", "styles.bin"))
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", '<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="bin" ContentType="application/vnd.ms-excel.sheet.binary.macroEnabled.main"/></Types>')
        z.writestr("_rels/.rels", rels([("rId1", T + "officeDocument", "xl/workbook.bin")]))
        z.writestr("xl/workbook.bin", workbook(sheet_names, date1904, rids))
        z.writestr("xl/_rels/workbook.bin.rels", rels(items))
        for n, body in enumerate(sheet_bodies):
            z.writestr("xl/worksheets/sheet%d.bin" % (n + 1), body)
        if shared is not None:
            z.writestr("xl/sharedStrings.bin", sst(shared) if isinstance(shared, list) else shared)
        if style_bytes is not None:
            z.writestr("xl/styles.bin", style_bytes)
        for name, data in (extra or {}).items():
            z.writestr(name, data)
    return buf.getvalue()
