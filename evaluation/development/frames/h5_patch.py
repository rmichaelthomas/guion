"""Helpers for the hostile-structure makers: Jenkins' lookup3 (the checksum HDF5 puts on its newer structures), and a patcher that
changes a field of a structure in a file and writes the checksum again."""
import struct


def lookup3(data, initval=0):
    mask = 0xFFFFFFFF

    def rot(x, k):
        return ((x << k) | (x >> (32 - k))) & mask

    def mix(a, b, c):
        a = (a - c) & mask; a ^= rot(c, 4); c = (c + b) & mask
        b = (b - a) & mask; b ^= rot(a, 6); a = (a + c) & mask
        c = (c - b) & mask; c ^= rot(b, 8); b = (b + a) & mask
        a = (a - c) & mask; a ^= rot(c, 16); c = (c + b) & mask
        b = (b - a) & mask; b ^= rot(a, 19); a = (a + c) & mask
        c = (c - b) & mask; c ^= rot(b, 4); b = (b + a) & mask
        return a, b, c

    def final(a, b, c):
        c ^= b; c = (c - rot(b, 14)) & mask
        a ^= c; a = (a - rot(c, 11)) & mask
        b ^= a; b = (b - rot(a, 25)) & mask
        c ^= b; c = (c - rot(b, 16)) & mask
        a ^= c; a = (a - rot(c, 4)) & mask
        b ^= a; b = (b - rot(a, 14)) & mask
        c ^= b; c = (c - rot(b, 24)) & mask
        return a, b, c

    length = len(data)
    a = b = c = (0xDEADBEEF + length + initval) & mask
    i = 0
    while length - i > 12:
        a = (a + struct.unpack_from("<I", data, i)[0]) & mask
        b = (b + struct.unpack_from("<I", data, i + 4)[0]) & mask
        c = (c + struct.unpack_from("<I", data, i + 8)[0]) & mask
        a, b, c = mix(a, b, c)
        i += 12
    rest = data[i:] + b"\0" * 12
    if length - i == 0:
        return c
    a = (a + struct.unpack_from("<I", rest, 0)[0]) & mask
    b = (b + struct.unpack_from("<I", rest, 4)[0]) & mask
    c = (c + struct.unpack_from("<I", rest, 8)[0]) & mask
    # the tail is zero-padded, which adds what lookup3's byte-wise tail adds
    a, b, c = final(a, b, c)
    return c


def find(buf, sig):
    out = []
    at = buf.find(sig)
    while at >= 0:
        out.append(at)
        at = buf.find(sig, at + 1)
    return out


def set_checksum(buf, start, length):
    """Writes the checksum of buf[start:start+length-4] into the last four bytes of the `length` bytes at `start`."""
    body = bytes(buf[start:start + length - 4])
    buf[start + length - 4:start + length] = struct.pack("<I", lookup3(body))


def patch(buf, at, width, value):
    buf[at:at + width] = value.to_bytes(width, "little")
