#!/usr/bin/env python3
"""Writes pst/made-items.pst: a small Unicode Outlook file, after [MS-PST], with a task, a
repeating task, a sticky note, a journal entry, a distribution list and an appointment. No real
Outlook export of these kinds is kept here; the property ids and layouts are those of
[MS-OXPROPS], [MS-OXOTASK], [MS-OXONOTE], [MS-OXOJRNL], [MS-OXOCNTC] and [MS-OXCDATA].

    python3 -I make_pst.py pst/made-items.pst
"""
import datetime
import struct
import sys
import uuid
import zlib


def crc(data):
    return zlib.crc32(data, 0xFFFFFFFF) ^ 0xFFFFFFFF


INT32, DOUBLE, BOOL, TIME, TEXT, BINARY, BINARIES = 3, 5, 11, 64, 31, 258, 4354


def filetime(*at):
    since = datetime.datetime(*at) - datetime.datetime(1601, 1, 1)
    return (since.days * 86400 + since.seconds) * 10_000_000


def encoded(kind, value):
    if kind == TEXT:
        return value.encode("utf-16-le")
    if kind == BINARY:
        return value
    if kind == TIME:
        return struct.pack("<Q", value)
    if kind == DOUBLE:
        return struct.pack("<d", value)
    if kind == BINARIES:
        offset = 4 + 4 * len(value)
        head = [struct.pack("<I", len(value))]
        for item in value:
            head.append(struct.pack("<I", offset))
            offset += len(item)
        return b"".join(head + value)
    raise ValueError(kind)


def property_context(properties):
    """A heap on one block holding a tree of (id, type, value)."""
    items = []

    def put(data):
        items.append(data)
        return len(items) << 5

    head_at = put(None)
    records = []
    for number, (kind, value) in sorted(properties.items()):
        if kind in (INT32, BOOL):
            held = value
        else:
            data = encoded(kind, value)
            held = put(data) if data else 0
        records.append(struct.pack("<HHI", number, kind, held))
    root = put(b"".join(records))
    items[0] = struct.pack("<BBBBI", 0xB5, 2, 6, 0, root)
    places, body = [12], b""
    for data in items:
        body += data
        places.append(12 + len(body))
    end = 12 + len(body)
    end += end % 2
    body += b"\0" * (end - 12 - len(body))
    page_map = struct.pack("<HH", len(items), 0) + struct.pack(f"<{len(places)}H", *places)
    header = struct.pack("<HBBI4x", end, 0xEC, 0xBC, head_at)
    block = header + body + page_map
    assert len(block) <= 8176, "one block only"
    return block


class File:
    def __init__(self):
        self.data = bytearray(1024)
        self.blocks = []
        self.nodes = []
        self.next_block = 4

    def node(self, number, parent, properties):
        body = property_context(properties)
        name = self.next_block
        self.next_block += 4
        whole = (len(body) + 16 + 63) // 64 * 64
        trailer = struct.pack("<HHIQ", len(body), 0, crc(body), name)
        self.blocks.append((name, len(self.data), len(body)))
        self.data += body + b"\0" * (whole - len(body) - 16) + trailer
        self.nodes.append((number, name, parent))

    def page(self, kind, entries, width, level):
        self.data += b"\0" * (-len(self.data) % 512)
        name = self.next_block
        self.next_block += 4
        page = bytearray(512)
        page[: len(entries) * width] = b"".join(entries)
        page[488:492] = bytes([len(entries), 488 // width, width, level])
        struct.pack_into("<BBHIQ", page, 496, kind, kind, 0, crc(bytes(page[:496])), name)
        at = len(self.data)
        self.data += page
        return name, at

    def index(self, kind, leaves, width):
        """A two level index: (key, entry) pairs in key order."""
        room = 488 // width
        children = []
        for start in range(0, len(leaves), room):
            part = leaves[start : start + room]
            name, at = self.page(kind, [entry for _, entry in part], width, 0)
            children.append(struct.pack("<QQQ", part[0][0], name, at))
        assert len(children) <= 488 // 24
        return self.page(kind, children, 24, 1)

    def write(self):
        blocks = [
            (name, struct.pack("<QQHHI", name, at, size, 2, 0))
            for name, at, size in sorted(self.blocks)
        ]
        nodes = [
            (number, struct.pack("<QQQII", number, data, 0, parent, 0))
            for number, data, parent in sorted(self.nodes)
        ]
        node_root = self.index(129, nodes, 32)
        block_root = self.index(128, blocks, 24)
        head = self.data
        head[0:4] = b"!BDN"
        head[8:10] = b"SM"
        struct.pack_into("<H", head, 10, 23)
        struct.pack_into("<QQ", head, 216, *node_root)
        struct.pack_into("<QQ", head, 232, *block_root)
        head[512] = 0x80
        head[513] = 0
        struct.pack_into("<I", head, 4, crc(bytes(head[8:479])))
        return bytes(head)


# The property sets, and the names each gives numbers to.
ADDRESS = "00062004-0000-0000-c000-000000000046"
TASK = "00062003-0000-0000-c000-000000000046"
NOTE = "0006200e-0000-0000-c000-000000000046"
LOG = "0006200a-0000-0000-c000-000000000046"
COMMON = "00062008-0000-0000-c000-000000000046"
APPOINTMENT = "00062002-0000-0000-c000-000000000046"
SETS = [ADDRESS, TASK, NOTE, LOG, COMMON, APPOINTMENT]
NAMED = {}


def named(set_name, number):
    return NAMED.setdefault((set_name, number), 0x8000 + len(NAMED))


def one_off(name, address):
    provider = bytes.fromhex("812b1fa4bea310199d6e00dd010f5402")
    texts = "".join(part + "\0" for part in (name, "SMTP", address))
    return b"\0" * 4 + provider + struct.pack("<HH", 0, 0x9001) + texts.encode("utf-16-le")


def minutes(*at):
    return filetime(*at) // 600_000_000


def weekly_pattern():
    """RecurrencePattern ([MS-OXOCAL] 2.2.1.44.1): every second week on Monday, ten times."""
    return struct.pack(
        "<HHHHHIIIIIIIIII",
        0x3004, 0x3004, 0x200B, 1, 0,  # versions, weekly, week pattern, calendar
        0, 2, 0,  # first date, period, sliding flag
        0x02,  # Monday
        0x2022, 10, 0,  # ends after a count, ten times, week starts Sunday
        0, 0,  # no deleted and no moved instances
        minutes(2026, 1, 5),
    ) + struct.pack("<I", minutes(2026, 5, 11))


def message(kind, subject, body="", more=None):
    out = {
        0x001A: (TEXT, kind),
        0x0037: (TEXT, subject),
        0x1000: (TEXT, body),
        0x3007: (TIME, filetime(2026, 1, 2, 8, 0)),
        0x3008: (TIME, filetime(2026, 1, 3, 9, 30)),
    }
    out.update(more or {})
    return out


def build():
    items = {
        "Tasks": ("IPF.Task", [
            message("IPM.Task", "Send the figures", "For the quarter.", {
                0x0017: (INT32, 2),
                named(TASK, 0x8101): (INT32, 1),
                named(TASK, 0x8102): (DOUBLE, 0.25),
                named(TASK, 0x8104): (TIME, filetime(2026, 1, 5)),
                named(TASK, 0x8105): (TIME, filetime(2026, 1, 30)),
                named(TASK, 0x8110): (INT32, 90),
                named(TASK, 0x8111): (INT32, 480),
                named(TASK, 0x811C): (BOOL, 0),
                named(TASK, 0x811F): (TEXT, "Ada Byron"),
                named(COMMON, 0x8503): (BOOL, 1),
                named(COMMON, 0x8502): (TIME, filetime(2026, 1, 29, 16, 0)),
            }),
            message("IPM.Task", "Water the plants", "", {
                named(TASK, 0x8101): (INT32, 2),
                named(TASK, 0x8102): (DOUBLE, 1.0),
                named(TASK, 0x810F): (TIME, filetime(2026, 1, 12)),
                named(TASK, 0x811C): (BOOL, 1),
                named(TASK, 0x8126): (BOOL, 1),
                named(TASK, 0x8116): (BINARY, weekly_pattern()),
            }),
        ]),
        "Notes": ("IPF.StickyNote", [
            message("IPM.StickyNote", "Door code", "Door code\r\n4471", {
                named(NOTE, 0x8B00): (INT32, 3),
                named(NOTE, 0x8B02): (INT32, 200),
                named(NOTE, 0x8B03): (INT32, 166),
            }),
        ]),
        "Journal": ("IPF.Journal", [
            message("IPM.Activity", "Call with Grace", "About the engine.", {
                named(LOG, 0x8700): (TEXT, "Phone call"),
                named(LOG, 0x8706): (TIME, filetime(2026, 1, 7, 10, 0)),
                named(LOG, 0x8708): (TIME, filetime(2026, 1, 7, 10, 25)),
                named(LOG, 0x8707): (INT32, 25),
                named(LOG, 0x8712): (TEXT, "Phone call"),
            }),
        ]),
        "Contacts": ("IPF.Contact", [
            message("IPM.DistList", "Committee", "", {
                named(ADDRESS, 0x8053): (TEXT, "Committee"),
                named(ADDRESS, 0x8054): (BINARIES, [
                    one_off("Ada Byron", "ada@example.org"),
                    one_off("Grace Hopper", "grace@example.org"),
                ]),
            }),
        ]),
        "Calendar": ("IPF.Appointment", [
            message("IPM.Appointment", "Review", "Bring the figures.", {
                named(APPOINTMENT, 0x820D): (TIME, filetime(2026, 2, 2, 14, 0)),
                named(APPOINTMENT, 0x820E): (TIME, filetime(2026, 2, 2, 15, 0)),
                named(APPOINTMENT, 0x8208): (TEXT, "Room 4"),
            }),
        ]),
    }
    out = File()
    guids = b"".join(uuid.UUID(name).bytes_le for name in SETS)
    entries = b"".join(
        struct.pack("<IHH", number, (SETS.index(set_name) + 3) << 1, place - 0x8000)
        for (set_name, number), place in NAMED.items()
    )
    out.node(0x61, 0, {2: (BINARY, guids), 3: (BINARY, entries)})
    top = 0x8022
    store = b"\0" * 20 + struct.pack("<I", top)
    out.node(0x21, 0, {0x35E0: (BINARY, store)})
    out.node(0x122, 0x122, {0x3001: (TEXT, "Root")})
    out.node(top, 0x122, {0x3001: (TEXT, "Top of Outlook data file")})
    folder, item = 0x8042, 0x200004
    for name, (kind, messages) in items.items():
        out.node(folder, top, {0x3001: (TEXT, name), 0x3602: (INT32, len(messages)), 0x3613: (TEXT, kind)})
        for properties in messages:
            out.node(item, folder, properties)
            item += 32
        folder += 32
    return out.write()


if __name__ == "__main__":
    with open(sys.argv[1], "wb") as target:
        target.write(build())
