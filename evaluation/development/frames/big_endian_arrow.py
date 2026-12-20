"""Turns an Arrow IPC file or stream written by pyarrow (little-endian) into the same data as a big-endian one.

pyarrow only writes the byte order of the machine, so a big-endian file is laid out here: the schema gets its
`endianness` field set to Big, and every number in every buffer has its bytes reversed (a validity bitmap, the bytes of
a string and a boolean bitmap are not numbers). The widths come from the pyarrow types, not from the reader under test.
pyarrow reads the result back, converting it, so it is the oracle for what the file holds.
"""
import struct

import pyarrow as pa


def widths_of(t):
    """The width of one value in each buffer of an array of type `t`, in the order the buffers come."""
    if pa.types.is_dictionary(t):
        return [1, t.index_type.bit_width // 8]
    if pa.types.is_null(t):
        return []
    if pa.types.is_string_view(t) or pa.types.is_binary_view(t):
        return [1, 1]  # not turned: a reader that knows no big-endian views refuses the file
    if pa.types.is_boolean(t) or pa.types.is_fixed_size_binary(t) and not pa.types.is_decimal(t):
        return [1, 1]
    if pa.types.is_integer(t) or pa.types.is_floating(t) or pa.types.is_decimal(t):
        return [1, t.bit_width // 8]
    if pa.types.is_temporal(t):
        return [1, t.bit_width // 8]
    if pa.types.is_string(t) or pa.types.is_binary(t):
        return [1, 4, 1]
    if pa.types.is_large_string(t) or pa.types.is_large_binary(t):
        return [1, 8, 1]
    if pa.types.is_map(t):
        return [1, 4] + widths_of(t.value_field.type if False else pa.struct([t.key_field, t.item_field]))
    if pa.types.is_list(t):
        return [1, 4] + widths_of(t.value_type)
    if pa.types.is_large_list(t):
        return [1, 8] + widths_of(t.value_type)
    if pa.types.is_fixed_size_list(t):
        return [1] + widths_of(t.value_type)
    if pa.types.is_struct(t):
        out = [1]
        for i in range(t.num_fields):
            out += widths_of(t.field(i).type)
        return out
    if pa.types.is_union(t):
        out = [1, 4] if t.mode == "dense" else [1]
        for i in range(t.num_fields):
            out += widths_of(t.field(i).type)
        return out
    raise ValueError(t)


def u16(b, at): return struct.unpack_from("<H", b, at)[0]
def u32(b, at): return struct.unpack_from("<I", b, at)[0]
def i32(b, at): return struct.unpack_from("<i", b, at)[0]
def i64(b, at): return struct.unpack_from("<q", b, at)[0]


def slot(b, table, index):
    """The position of field `index` of the table at `table` (None when absent)."""
    vt = table - i32(b, table)
    vsize = u16(b, vt)
    if 4 + 2 * index + 2 > vsize:
        return None
    off = u16(b, vt + 4 + 2 * index)
    return None if off == 0 else table + off


def follow(b, at):
    return at + u32(b, at)


def with_big_schema(b, parent_table, header_slot, offset_slots):
    """The flatbuffer with a copy of the Schema table (field `header_slot` of `parent_table`) that says Big. The copy is put
    in front of the old schema, whose bytes (and everything after them) move up; `offset_slots` are the fields of the parent
    table that hold offsets, which are adjusted for the move."""
    b = bytes(b)
    pos = slot(b, parent_table, header_slot)
    old = follow(b, pos)
    old_vt = old - i32(b, old)
    cut = min(old, old_vt)
    parent_vt = parent_table - i32(b, parent_table)
    assert (parent_table < cut) == (parent_vt < cut), "the parent's vtable and table straddle the cut"
    refs = []
    for index in (1, 2, 3):
        at = slot(b, old, index)
        refs.append(None if at is None else follow(b, at))
    # the new vtable and table, laid out from `cut`
    vt_len = 12
    table_len = 4 + 4 + 12
    grow = vt_len + table_len
    assert cut % 4 == 0 and grow % 4 == 0
    new_vt, new_table = cut, cut + vt_len
    block = struct.pack("<HHHHHH", 12, table_len, 4, 8, 12, 16)
    block += struct.pack("<i", new_table - new_vt)
    block += struct.pack("<hH", 1, 0)
    for index, target in enumerate(refs):
        here = new_table + 8 + 4 * index
        block += struct.pack("<I", 0 if target is None else target + grow - here)
    out = bytearray(b[:cut] + block + b[cut:])
    for index, target in enumerate(refs):
        if target is None:
            struct.pack_into("<H", out, new_vt + 4 + 2 * (index + 1), 0)

    def moved(at):
        return at + grow if at >= cut else at

    # the offsets that cross the cut: the root, and the offset fields of the parent table
    sources = [0] + [slot(b, parent_table, i) for i in offset_slots]
    for src in sources:
        if src is None:
            continue
        target = src + u32(b, src)
        if src == pos:
            new_target = new_table
        else:
            new_target = moved(target)
        rel = new_target - moved(src)
        assert rel >= 0, "an offset would point backwards"
        struct.pack_into("<I", out, moved(src), rel)
    return bytes(out)


def swap_body(body, buffers, widths):
    out = bytearray(body)
    for (offset, length), width in zip(buffers, widths):
        if width > 1 and length:
            for at in range(offset, offset + length - width + 1, width):
                out[at:at + width] = body[at:at + width][::-1]
    return bytes(out)


def pad8(n):
    return (n + 7) // 8 * 8


def convert(data, schema, dictionary_value_types=None):
    """`data` (an IPC file or stream, little-endian) as a big-endian one; `schema` is the pa.Schema of the data."""
    is_file = data[:6] == b"ARROW1"
    at = 8 if is_file else 0
    out = bytearray(data[:8]) if is_file else bytearray()
    blocks = {"dict": [], "batch": []}
    field_types = [f.type for f in schema]
    dict_values = dictionary_value_types or {}
    seen_dicts = 0
    while True:
        if u32(data, at) != 0xFFFFFFFF:
            raise ValueError("no continuation marker")
        size = i32(data, at + 4)
        if size == 0:
            break
        meta = data[at + 8: at + 8 + size]
        root = u32(meta, 0)
        kind = meta[slot(meta, root, 1)]
        body_len = i64(meta, slot(meta, root, 3)) if slot(meta, root, 3) else 0
        body = data[at + 8 + size: at + 8 + size + body_len]
        header = follow(meta, slot(meta, root, 2))
        if kind == 1:
            meta = with_big_schema(meta, root, 2, [2, 4])
        else:
            batch = header
            if kind == 2:
                batch = follow(meta, slot(meta, header, 1))
            vec = follow(meta, slot(meta, batch, 2))
            count = u32(meta, vec)
            buffers = [(i64(meta, vec + 4 + 16 * i), i64(meta, vec + 4 + 16 * i + 8)) for i in range(count)]
            if kind == 3:
                widths = []
                for t in field_types:
                    widths += widths_of(t)
            else:
                widths = widths_of(dict_values[seen_dicts])
                seen_dicts += 1
            body = swap_body(body, buffers, widths)
        meta = bytes(meta)
        padded = pad8(len(meta) + 8) - 8
        meta = meta + b"\0" * (padded - len(meta))
        start = len(out)
        out += struct.pack("<Ii", 0xFFFFFFFF, len(meta)) + meta
        block = (start, 8 + len(meta), len(body))
        out += body
        if kind == 2:
            blocks["dict"].append(block)
        elif kind == 3:
            blocks["batch"].append(block)
        at += 8 + size + body_len
    out += struct.pack("<Ii", 0xFFFFFFFF, 0)
    if not is_file:
        return bytes(out)
    footer_len = u32(data, len(data) - 10)
    footer = bytearray(data[len(data) - 10 - footer_len: len(data) - 10])
    root = u32(footer, 0)
    for index, key in ((2, "dict"), (3, "batch")):
        field = slot(footer, root, index)
        if field is None:
            continue
        vec = follow(footer, field)
        count = u32(footer, vec)
        assert count == len(blocks[key]), (count, len(blocks[key]))
        for i, (offset, meta_len, body_len) in enumerate(blocks[key]):
            struct.pack_into("<qixxxxq", footer, vec + 4 + 24 * i, offset, meta_len, body_len)
    footer = with_big_schema(bytes(footer), root, 1, [1, 2, 3, 4])
    out += footer + struct.pack("<I", len(footer)) + b"ARROW1"
    return bytes(out)
