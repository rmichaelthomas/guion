"""Renders what pyarrow reads from a Parquet file as the text the Guion Parquet tests compare with.

One `column NAME KIND` line per column, then one line per row: `null`, an integer, `f:` and a float,
`true` or `false`, a JSON string, `x:` and hexadecimal for bytes, `[...]` for a list, `{...}` with
JSON keys for a struct and `{[key,value],...}` for a map. A BYTE_ARRAY column with no annotation
whose values are not all UTF-8 is `bytes`, as the Guion reader gives it.
"""
import sys, json, struct, datetime, decimal
import pyarrow as pa, pyarrow.parquet as pq

def utf8_ok(values):
    for v in values:
        if v is None: continue
        try: v.decode('utf-8')
        except UnicodeDecodeError: return False
    return True

def quote(s):
    return json.dumps(s, ensure_ascii=False)

def micros(arr):
    t = arr.type
    out = []
    if pa.types.is_timestamp(t):
        unit = t.unit
        for v in arr.cast(pa.int64()).to_pylist():
            if v is None: out.append(None)
            elif unit == 's': out.append(v*1000000)
            elif unit == 'ms': out.append(v*1000)
            elif unit == 'us': out.append(v)
            else: out.append(v//1000)
        return out
    if pa.types.is_date32(t):
        return [None if v is None else v*86400000000 for v in arr.cast(pa.int32()).to_pylist()]
    if pa.types.is_date64(t):
        return [None if v is None else (v//86400000)*86400000000 for v in arr.cast(pa.int64()).to_pylist()]
    if pa.types.is_time32(t):
        return [None if v is None else v*1000 for v in arr.cast(pa.int32()).to_pylist()]
    if pa.types.is_time64(t):
        unit = t.unit
        return [None if v is None else (v if unit=='us' else v//1000) for v in arr.cast(pa.int64()).to_pylist()]

def render(arr, uuid=False):
    """one string per row"""
    t = arr.type
    n = len(arr)
    if pa.types.is_dictionary(t):
        return render(arr.dictionary_decode(), uuid)
    if pa.types.is_null(t):
        return ["null"]*n
    if pa.types.is_timestamp(t) or pa.types.is_date(t) or pa.types.is_time(t):
        return ["null" if v is None else str(v) for v in micros(arr)]
    if pa.types.is_boolean(t):
        return ["null" if v is None else ("true" if v else "false") for v in arr.to_pylist()]
    if pa.types.is_integer(t):
        return ["null" if v is None else str(v) for v in arr.to_pylist()]
    if pa.types.is_floating(t):
        return ["null" if v is None else "f:" + repr(float(v)) for v in arr.to_pylist()]
    if pa.types.is_decimal(t):
        return ["null" if v is None else "f:" + repr(float(v)) for v in arr.to_pylist()]
    if pa.types.is_string(t) or pa.types.is_large_string(t):
        return ["null" if v is None else quote(v) for v in arr.to_pylist()]
    if pa.types.is_binary(t) or pa.types.is_large_binary(t) or pa.types.is_fixed_size_binary(t):
        vals = arr.to_pylist()
        if uuid and pa.types.is_fixed_size_binary(t):
            import uuid as U
            return ["null" if v is None else quote(str(U.UUID(bytes=v))) for v in vals]
        if utf8_ok(vals):
            return ["null" if v is None else quote(v.decode('utf-8')) for v in vals]
        return ["null" if v is None else "x:" + v.hex() for v in vals]
    if pa.types.is_struct(t):
        kids = [(t.field(i).name, render(arr.field(i), False)) for i in range(t.num_fields)]
        valid = arr.is_valid().to_pylist()
        return ["null" if not valid[i] else "{" + ",".join(quote(k) + ":" + col[i] for k, col in kids) + "}" for i in range(n)]
    if pa.types.is_list(t) or pa.types.is_large_list(t) or pa.types.is_fixed_size_list(t):
        child = render(arr.flatten() if False else arr.values, False)
        out = []
        if pa.types.is_fixed_size_list(t):
            size = t.list_size
            for i in range(n):
                out.append("null" if not arr[i].is_valid else "[" + ",".join(child[i*size:(i+1)*size]) + "]")
            return out
        offsets = arr.offsets.to_pylist()
        valid = arr.is_valid().to_pylist()
        for i in range(n):
            out.append("null" if not valid[i] else "[" + ",".join(child[offsets[i]:offsets[i+1]]) + "]")
        return out
    if pa.types.is_map(t):
        keys = render(arr.keys, False); items = render(arr.items, False)
        offsets = arr.offsets.to_pylist()
        valid = arr.is_valid().to_pylist()
        return ["null" if not valid[i] else "{" + ",".join("[" + keys[j] + "," + items[j] + "]" for j in range(offsets[i], offsets[i+1])) + "}" for i in range(n)]
    raise Exception("unhandled " + str(t))

def kind_of(t):
    if pa.types.is_dictionary(t): return kind_of(t.value_type)
    if pa.types.is_timestamp(t) or pa.types.is_date(t): return "timestamp"
    if pa.types.is_time(t): return "i64"
    if pa.types.is_boolean(t): return "bool"
    if pa.types.is_integer(t): return "i64"
    if pa.types.is_floating(t) or pa.types.is_decimal(t): return "f64"
    if pa.types.is_struct(t): return "struct"
    if pa.types.is_map(t): return "map"
    if pa.types.is_list(t) or pa.types.is_large_list(t) or pa.types.is_fixed_size_list(t): return "list"
    return "text"

def render_table(table, uuid_cols=()):
    lines = []
    for name in table.column_names:
        col = table.column(name).combine_chunks() if table.column(name).num_chunks else pa.array([], table.schema.field(name).type)
        if isinstance(col, pa.ChunkedArray): col = col.chunk(0)
        rows = render(col, name in uuid_cols)
        k = kind_of(col.type)
        if k == "text" and (pa.types.is_binary(col.type) or pa.types.is_large_binary(col.type) or pa.types.is_fixed_size_binary(col.type)):
            if not (name in uuid_cols) and not utf8_ok(col.to_pylist()): k = "bytes"
        lines.append("column %s %s" % (name, k))
        lines.extend(rows)
    return lines



def main(path, uuid_cols=(), **kw):
    return render_table(pq.read_table(path, **kw), uuid_cols)


if __name__ == "__main__":
    for line in main(sys.argv[1]):
        print(line)
