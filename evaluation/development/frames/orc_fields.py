"""The protocol buffer fields of an UNCOMPRESSED ORC file, as trees that can be changed and written back, to set every number
of the file's own structure (every varint of the postscript, the footer, the metadata, the stripe footers and the row indexes)
to values no honest file holds: 2^63, 2^64-1 and the like. The damaged-file tests use it (expected_orc.py), and so does the
longer mutation run: `python3 orc_fields.py file.orc out_dir [value ...]` writes every single-field change as a file.
"""
import copy
import os
import sys

def varint(b, i):
    r = 0
    s = 0
    while True:
        c = b[i]
        i += 1
        r |= (c & 0x7f) << s
        s += 7
        if c < 128:
            return r, i

def enc_varint(v):
    v &= (1 << 64) - 1
    o = bytearray()
    while v >= 0x80:
        o.append(v & 0x7f | 0x80)
        v >>= 7
    o.append(v)
    return bytes(o)

M = 'm'
CS_INT = {1:'s',2:'s',3:'s'}
CS = {2:{}, 3:{}, 4:{4:'s'}, 5:{}, 6:{}, 7:{}, 8:{}, 9:{4:'p'}}
CS = {2:{}, 3:{}, 4:{}, 5:{}, 6:{}, 7:{}, 8:{}}
PS = {4:'p', 8000:'s'}
FOOTER = {3:{}, 4:{2:'p', 3:'s', 7:{}}, 5:{}, 7:CS, 9:'s', 10:{}, 12:'s'}
META = {1:{1:CS}}
SF = {1:{}, 2:{}, 3:'s'}
RI = {1:{1:'p', 2:CS}}
BL = {1:{1:{}, 2:'s', 3:'s'}}
def parse(b, schema):
    items = []; i = 0
    while i < len(b):
        k, i = varint(b, i); f = k >> 3; w = k & 7
        if w == 0: v, i = varint(b, i)
        elif w == 1: v = b[i:i+8]; i += 8
        elif w == 5: v = b[i:i+4]; i += 4
        elif w == 2:
            l, i = varint(b, i); v = bytes(b[i:i+l]); i += l
            s = schema.get(f)
            if isinstance(s, dict):
                v = (M, parse(v, s))
            elif s == 'p':
                e = []; j = 0
                while j < len(v):
                    x, j = varint(v, j); e.append(x)
                v = ('p', e)
        else: raise Exception('wire')
        items.append([f, w, v])
    return items
def ser(items):
    o = bytearray()
    for f, w, v in items:
        o += enc_varint(f << 3 | w)
        if w == 0: o += enc_varint(v)
        elif w == 2:
            if isinstance(v, tuple):
                if v[0] == M: v = ser(v[1])
                else: v = b''.join(enc_varint(x) for x in v[1])
            o += enc_varint(len(v)) + v
        else: o += v
    return bytes(o)
def targets(items, path=()):
    """(item, packed index or None, path of field numbers) of every number in the tree."""
    for it in items:
        f, w, v = it
        if w == 0: yield (it, None, path + (f,))
        elif w == 2 and isinstance(v, tuple):
            if v[0] == M: yield from targets(v[1], path + (f,))
            else:
                for k in range(min(len(v[1]), 6)): yield (it, k, path + (f,))
def build(d, mutate=None, val=None):
    pl = d[-1]; ps = parse(d[-1-pl:-1], PS)
    fl = [x for x in ps if x[0]==1][0][2]; ml = ([x[2] for x in ps if x[0]==5] or [0])[0]
    fstart = len(d)-1-pl-fl
    foot = parse(d[fstart:fstart+fl], FOOTER)
    meta = parse(d[fstart-ml:fstart], META)
    stripes = []
    for it in foot:
        if it[0] == 3:
            m = it[2][1]
            g = {x[0]: x[2] for x in m}
            off, il, dl, sfl = g[1], g[2], g[3], g[4]
            sf = parse(d[off+il+dl:off+il+dl+sfl], SF)
            pos = off; streams = []
            for s in sf:
                if s[0] == 1:
                    sm = {x[0]: x[2] for x in s[2][1]}
                    kind, col, ln = sm[1], sm.get(2,0), sm.get(3,0)
                    raw = d[pos:pos+ln]; pos += ln
                    if kind == 6: raw = parse(raw, RI)
                    elif kind in (7, 8): raw = parse(raw, BL)
                    streams.append([kind, col, raw, s])
            stripes.append((it, sf, streams))
    return dict(d=d, ps=ps, foot=foot, meta=meta, stripes=stripes, header=d[:3])
def tree_targets(model):
    out = []
    out.append(('ps', lambda m: m['ps']))
    out.append(('footer', lambda m: m['foot']))
    out.append(('meta', lambda m: m['meta']))
    for si in range(len(model['stripes'])):
        out.append(('sf%d' % si, lambda m, si=si: m['stripes'][si][1]))
        for k in range(len(model['stripes'][si][2])):
            raw = model['stripes'][si][2][k][2]
            if isinstance(raw, list):
                out.append(('ix%d.%d' % (si, k), lambda m, si=si, k=k: m['stripes'][si][2][k][2]))
    return out
def serialize(m):
    out = bytearray(m['header']); foot = m['foot']
    sti = 0
    for it, sf, streams in m['stripes']:
        off = len(out)
        index = bytearray(); data = bytearray()
        for kind, col, raw, s in streams:
            if isinstance(raw, list): raw = ser(raw)
            for x in s[2][1]:
                if x[0] == 3 and x[2] < (1 << 63): x[2] = len(raw)
            (index if kind in (6, 7, 8) else data).extend(raw)
        sfb = ser(sf)
        out += index + data + sfb
        for x in it[2][1]:
            # a number set by a mutation (2^63 or more) stays; the others are the real lengths
            if x[0] == 1 and x[2] < (1 << 63): x[2] = off
            if x[0] == 2 and x[2] < (1 << 63): x[2] = len(index)
            if x[0] == 3 and x[2] < (1 << 63): x[2] = len(data)
            if x[0] == 4 and x[2] < (1 << 63): x[2] = len(sfb)
    mb = ser(m['meta']); out += mb
    fb = ser(foot); out += fb
    for x in m['ps']:
        if x[0] == 1 and x[2] < (1 << 63): x[2] = len(fb)
        if x[0] == 5 and x[2] < (1 << 63): x[2] = len(mb)
    pb = ser(m['ps']); out += pb + bytes([len(pb)])
    return bytes(out)

def mutants(data, values):
    """Every distinct kind of number of the file (where the structure puts it, not each place it occurs) set to each of
    `values`: (label, bytes) pairs."""
    base = build(data)
    seen = set()
    for ti, (tn, getter) in enumerate(tree_targets(base)):
        kind = tn.rstrip("0123456789.")
        for k, (it, pk, path) in enumerate(list(targets(getter(base)))):
            sig = (kind, path, pk is not None)
            if sig in seen:
                continue
            seen.add(sig)
            for v in values:
                m = copy.deepcopy(base)
                item, packed, _ = list(targets(getter(m)))[k]
                if packed is None:
                    item[2] = v
                else:
                    item[2][1][packed] = v
                try:
                    out = serialize(m)
                except Exception:
                    continue
                yield "%s.%s.%d" % (kind, ".".join(str(x) for x in path), values.index(v)), out


def main():
    src, outdir = sys.argv[1], sys.argv[2]
    vals = [int(x) for x in sys.argv[3:]] or [2**63, 2**64 - 1]
    d = open(src, 'rb').read()
    base = build(d)
    names = tree_targets(base)
    n = 0
    base_name = os.path.basename(src)[:-4]
    for ti, (tn, getter) in enumerate(names):
        cnt = len(list(targets(getter(base))))
        for k in range(cnt):
            for v in vals:
                m = copy.deepcopy(base)
                it, pk, _ = list(targets(getter(m)))[k]
                if pk is None: it[2] = v
                else: it[2][1][pk] = v
                try: data = serialize(m)
                except Exception: continue
                path = '%s/%s.%s.%d.%d.orc' % (outdir, base_name, tn, k, vals.index(v))
                open(path, 'wb').write(data); n += 1
    print(src, n)


if __name__ == "__main__":
    main()
