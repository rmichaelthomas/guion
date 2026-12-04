"""A small zstd frame analyzer for the fixture generator and the verify script: it reads a frame
without decompressing it and reports which block types, literal types and sequence modes the
frame uses. It follows RFC 8878 and shares no code with Guion's decoder."""

import struct


def _fse_header_length(data, at, max_log):
    """Bytes taken by an FSE normalized-count header starting at data[at]."""
    value = int.from_bytes(data[at : at + 128].ljust(128, b"\0"), "little")
    pos = 0
    log = (value & 15) + 5
    pos += 4
    remaining = (1 << log) + 1
    threshold = 1 << log
    nbits = log + 1
    previous_zero = False
    symbol = 0
    while remaining > 1:
        if previous_zero:
            while True:
                run = (value >> pos) & 3
                pos += 2
                symbol += run
                if run != 3:
                    break
        mx = (2 * threshold - 1) - remaining
        low = (value >> pos) & (threshold - 1)
        if low < mx:
            count = low
            pos += nbits - 1
        else:
            count = (value >> pos) & (2 * threshold - 1)
            if count >= threshold:
                count -= mx
            pos += nbits
        count -= 1
        remaining -= abs(count)
        symbol += 1
        previous_zero = count == 0
        while remaining < threshold:
            nbits -= 1
            threshold >>= 1
    return (pos + 7) // 8, log


def analyze(frame):
    """Returns a set of tag strings for the first frame of `frame`."""
    tags = set()
    magic = struct.unpack("<I", frame[:4])[0]
    if magic & 0xFFFFFFF0 == 0x184D2A50:
        return {"skippable"}
    assert magic == 0xFD2FB528, "not a zstd frame"
    descriptor = frame[4]
    single = bool(descriptor & 0x20)
    checksum = bool(descriptor & 0x04)
    fcs_flag = descriptor >> 6
    dict_size = [0, 1, 2, 4][descriptor & 3]
    at = 5
    if not single:
        wd = frame[at]
        at += 1
        tags.add("window:%d" % (10 + (wd >> 3)))
    else:
        tags.add("single-segment")
    if dict_size:
        tags.add("dict-id")
    at += dict_size
    fcs_size = [1 if single else 0, 2, 4, 8][fcs_flag]
    tags.add("content-size" if fcs_size else "no-content-size")
    at += fcs_size
    tags.add("checksum" if checksum else "no-checksum")
    while True:
        header = frame[at] | (frame[at + 1] << 8) | (frame[at + 2] << 16)
        at += 3
        last = header & 1
        kind = (header >> 1) & 3
        size = header >> 3
        if kind == 0:
            tags.add("block:raw")
            at += size
        elif kind == 1:
            tags.add("block:rle")
            at += 1
        else:
            tags.add("block:compressed")
            body = frame[at : at + size]
            p = 0
            b0 = body[0]
            ltype = b0 & 3
            fmt = (b0 >> 2) & 3
            if ltype < 2:
                tags.add("lit:" + ("raw" if ltype == 0 else "rle"))
                if fmt in (0, 2):
                    hdr = 1
                    regen = b0 >> 3
                elif fmt == 1:
                    hdr = 2
                    regen = (b0 >> 4) | (body[1] << 4)
                else:
                    hdr = 3
                    regen = (b0 >> 4) | (body[1] << 4) | (body[2] << 12)
                p = hdr + (regen if ltype == 0 else 1)
            else:
                if fmt in (0, 1):
                    v = b0 | (body[1] << 8) | (body[2] << 16)
                    hdr, comp = 3, (v >> 14) & 0x3FF
                elif fmt == 2:
                    v = b0 | (body[1] << 8) | (body[2] << 16) | (body[3] << 24)
                    hdr, comp = 4, (v >> 18) & 0x3FFF
                else:
                    v = b0 | (body[1] << 8) | (body[2] << 16) | (body[3] << 24) | (body[4] << 32)
                    hdr, comp = 5, (v >> 22) & 0x3FFFF
                name = "treeless" if ltype == 3 else "huf"
                tags.add("lit:%s-%s" % (name, "1x" if fmt == 0 else "4x"))
                p = hdr + comp
            nb = body[p]
            p += 1
            if nb == 0:
                tags.add("seq:none")
            else:
                if nb >= 128:
                    tags.add("seq:count-long")
                if nb == 255:
                    tags.add("seq:count-3byte")
                p += 1 if 128 <= nb < 255 else (2 if nb == 255 else 0)
                modes = body[p]
                p += 1
                for label, mode, maxlog in (
                    ("ll", modes >> 6, 9),
                    ("of", (modes >> 4) & 3, 8),
                    ("ml", (modes >> 2) & 3, 9),
                ):
                    tags.add("%s:%s" % (label, ["predefined", "rle", "fse", "repeat"][mode]))
                    if mode == 1:
                        p += 1
                    elif mode == 2:
                        used, _ = _fse_header_length(body, p, maxlog)
                        p += used
            at += size
        if last:
            break
    return tags
