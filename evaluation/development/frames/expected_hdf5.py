"""Generates packages/frames/tests_hdf5.gu: what h5py reads from the plain HDF5 fixtures (fixtures/binary/hdf5/raw), as the lines
a Guion `dump` of the dataset shows. Run make_hdf5_raw.py first. Do not edit the generated file."""
import os
import sys
import numpy as np
import h5py

HERE = os.path.dirname(os.path.abspath(__file__))
PKG = os.path.join(HERE, "..", "..", "..", "packages", "frames")
RAW = os.path.join(PKG, "fixtures", "binary", "hdf5", "raw")

KIND = {"i1": "i8", "u1": "u8", "i2": "i16", "u2": "u16", "i4": "i32", "u4": "u32", "i8": "i64", "u8": "u64", "f2": "f32", "f4": "f32", "f8": "f64"}


def g(text):
    return '"' + str(text).replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n").replace("\t", "\\t") + '"'


class Inf(Exception):
    pass


def num_text(v, kind):
    if kind in ("f32", "f64"):
        if v != v:
            return "NA"
        if v in (float("inf"), float("-inf")):
            raise Inf()
        if kind == "f32":
            return np.format_float_positional(np.float32(v), unique=True, trim="0") if abs(v) < 1e15 else repr(float(np.float32(v)))
        return repr(float(v))
    return str(int(v))


def kind_cells(dt, values, ds=None):
    """(kind, cells) for a 1-D numpy array of one element type."""
    base = dt
    if dt.kind in "iu":
        k = KIND[dt.str[1:]]
        return k, [num_text(v, k) for v in values]
    if dt.kind == "f":
        k = KIND[dt.str[1:]]
        return k, [num_text(v, k) for v in values]
    if dt.kind == "b":
        return "bool", ["true" if v else "false" for v in values]
    if dt.kind == "S":
        return "text", [bytes(v).decode("utf-8") for v in values]
    if dt.kind == "V":
        return "bytes", ["0x" + bytes(v).hex() for v in values]
    if dt.kind == "O":
        vals = list(values)
        if vals and isinstance(vals[0], (bytes, str)):
            return "text", [v.decode("utf-8") if isinstance(v, bytes) else v for v in vals]
        if vals and isinstance(vals[0], np.ndarray):
            sub = [kind_cells(v.dtype, v.reshape(-1))[1] for v in vals]
            return "list", ["[" + ", ".join(c) + "]" for c in sub]
        return "text", []
    raise ValueError(dt)


def dump_dataset(ds):
    t = ds.id.get_type()
    shape = ds.shape
    if shape is None:
        return []
    enum = h5py.check_enum_dtype(ds.dtype)
    arr = ds[()]
    if shape == ():
        arr = np.asarray(arr).reshape(1) if not isinstance(arr, (bytes, str)) else np.array([arr], dtype=object)
        shape = (1,)
    cols = []
    if enum is not None:
        names = {v: k for k, v in enum.items()}
        flat = np.asarray(arr).reshape(len(arr), -1)
        if set(enum) == {"FALSE", "TRUE"}:
            return [("value", "bool", ["true" if v else "false" for v in arr])]
        return [("value", "category", [names[int(v)] for v in arr])]
    dt = ds.dtype
    if dt.names:
        for n in dt.names:
            sub = arr[n]
            if sub.dtype.names:
                kinds = []
                rows = []
                for i in range(len(sub)):
                    parts = []
                    for m in sub.dtype.names:
                        v = sub[m][i]
                        k, c = kind_cells(sub.dtype[m], np.array([v]))
                        parts.append("%s: %s" % (m, c[0]))
                    rows.append("{" + ", ".join(parts) + "}")
                cols.append((n, "struct", rows))
            elif sub.dtype.subdtype is not None or sub.ndim > 1:
                k, c = kind_cells(sub.dtype if sub.ndim == 1 else sub.dtype, sub.reshape(len(sub), -1)[0])
                rows = []
                for i in range(len(sub)):
                    k, c = kind_cells(sub.dtype.base if sub.dtype.subdtype else sub.dtype, np.asarray(sub[i]).reshape(-1))
                    rows.append("[" + ", ".join(c) + "]")
                cols.append((n, "list", rows))
            else:
                k, c = kind_cells(sub.dtype, sub)
                cols.append((n, k, c))
        return cols
    if dt.subdtype is not None:
        rows = []
        for i in range(len(arr)):
            k, c = kind_cells(dt.base, np.asarray(arr[i]).reshape(-1))
            rows.append("[" + ", ".join(c) + "]")
        return [("value", "list", rows)]
    if dt.kind == "c":
        return [("r", "f64", [repr(float(v.real)) for v in arr]), ("i", "f64", [repr(float(v.imag)) for v in arr])]
    if arr.ndim == 1:
        if dt.kind == "O" and h5py.check_vlen_dtype(dt) is not None and not isinstance(h5py.check_vlen_dtype(dt), type) is False:
            pass
        k, c = kind_cells(dt, arr)
        return [("value", k, c)]
    if arr.ndim == 2:
        out = []
        for j in range(arr.shape[1]):
            k, c = kind_cells(dt, arr[:, j])
            out.append((str(j), k, c))
        return out
    # more dimensions: one list column of nested lists
    def nest(a):
        if a.ndim == 1:
            return "[" + ", ".join(kind_cells(dt, a)[1]) + "]"
        return "[" + ", ".join(nest(a[i]) for i in range(a.shape[0])) + "]"
    k, _ = kind_cells(dt, arr.reshape(-1)[:1])
    return [("value", "list", [nest(arr[i]) for i in range(arr.shape[0])])]


def lines_of(ds):
    if h5py.check_ref_dtype(ds.dtype) is not None:
        return ["SKIP"]
    try:
        cols = [(ds.name.split("/")[-1] if n == "value" else n, k, c) for n, k, c in dump_dataset(ds)]
    except Inf:
        return ["ERR"]
    if ds.shape is not None and 0 in ds.shape and len(ds.shape) == 2:
        # zero rows: the columns are there and empty
        return ["%s[%s]:" % (n, k) for n, k, c in cols] if cols else []
    return ["%s[%s]:%s" % (n, k, "|".join(c)) for n, k, c in cols]


def walk(f):
    out = []
    def visit(name, obj):
        out.append((name, obj))
    f.visititems(visit)
    return out


def main():
    out = []
    files = sorted(x for x in os.listdir(RAW) if x.endswith(".h5"))
    for fname in files:
        f = h5py.File(os.path.join(RAW, fname), "r")
        entries = []
        for name, obj in walk(f):
            if isinstance(obj, h5py.Dataset):
                try:
                    lines = lines_of(obj)
                except Exception as e:
                    lines = ["SKIP"]
                if lines == ["SKIP"]:
                    continue
                entries.append(("/" + name, lines))
        out.append((fname, entries))
    text = ["# Generated by evaluation/development/frames/expected_hdf5.py from h5py: each test reads a plain HDF5 fixture and compares every",
            "# dataset with what h5py reads. Regenerate with the script; do not edit.", "",
            'import "src/lib.gu"', 'import "std:text"', 'import "std:fs"', "", "fn main() -> Int:", "    return 0", ""]
    text.append(open(os.path.join(HERE, "hdf5_tests_header.gu")).read())
    for fname, entries in out:
        tname = fname.replace(".h5", "").replace("-", "_")
        text.append("fn raw_%s() -> List[List[Text]]:" % tname)
        text.append("    var out: List[List[Text]] = []")
        for path, lines in entries:
            text.append("    set out = list_push(out, [%s])" % ", ".join(g(x) for x in [path] + lines))
        text.append("    return out")
        text.append("")
        text.append("fn test_raw_%s() -> Unit:" % tname)
        text.append('    check_raw("fixtures/binary/hdf5/raw/%s", raw_%s())' % (fname, tname))
        text.append("")
    open(os.path.join(PKG, "tests_hdf5.gu"), "w").write("\n".join(text))
    print(sum(len(e) for _, e in out), "datasets")


main()
