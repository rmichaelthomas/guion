"""Shared by the ORC scripts: an Arrow table (as pyarrow reads an ORC file) written as the lines a Guion `dump` shows for the
frame `frame_read_orc` gives (one per column: `name[kind]:cell|cell`)."""

import datetime as dt
import decimal
import json

import numpy as np
import pyarrow as pa


def kind_of(t):
    if pa.types.is_boolean(t):
        return "bool"
    if pa.types.is_integer(t):
        return {8: "i8", 16: "i16", 32: "i32", 64: "i64"}[t.bit_width]
    if pa.types.is_float32(t):
        return "f32"
    if pa.types.is_float64(t):
        return "f64"
    if pa.types.is_string(t) or pa.types.is_large_string(t):
        return "text"
    if pa.types.is_binary(t) or pa.types.is_large_binary(t):
        return "bytes"
    if pa.types.is_decimal(t):
        return "decimal"
    if pa.types.is_date(t):
        return "date"
    if pa.types.is_timestamp(t):
        return "timestamp"
    if pa.types.is_list(t) or pa.types.is_large_list(t):
        return "list"
    if pa.types.is_map(t):
        return "map"
    if pa.types.is_struct(t):
        return "struct"
    if pa.types.is_union(t):
        return "json"
    raise ValueError(str(t))


def ts_text(v):
    # v is a pandas Timestamp or datetime
    import pandas as pd
    v = pd.Timestamp(v)
    if v.tzinfo is not None:
        v = v.tz_convert("UTC").tz_localize(None)
    text = v.strftime("%Y-%m-%d %H:%M:%S")
    nano = v.microsecond * 1000 + v.nanosecond
    if nano % 1000:
        text += ".%09d" % nano
    elif v.microsecond:
        text += ".%06d" % v.microsecond
    return text


def quote(s):
    return json.dumps(s, ensure_ascii=False)


def scalar(v, t):
    if v is None:
        return "NA"
    if pa.types.is_boolean(t):
        return "true" if v else "false"
    if pa.types.is_integer(t):
        return str(int(v))
    if pa.types.is_float32(t):
        return str(np.float32(v))
    if pa.types.is_floating(t):
        return repr(float(v))
    if pa.types.is_decimal(t):
        return str(v)
    if pa.types.is_date(t):
        return v.isoformat()
    if pa.types.is_timestamp(t):
        return ts_text(v)
    if pa.types.is_binary(t) or pa.types.is_large_binary(t):
        return "0x" + bytes(v).hex()
    return str(v)


def nested(v, t):
    """A value inside a list, map or struct, as Guion shows it."""
    if v is None:
        return "NA"
    if pa.types.is_string(t) or pa.types.is_large_string(t):
        return quote(v)
    if pa.types.is_list(t) or pa.types.is_large_list(t):
        return "[" + ", ".join(nested(x, t.value_type) for x in v) + "]"
    if pa.types.is_map(t):
        return "{" + ", ".join("%s: %s" % (nested(k, t.key_type), nested(x, t.item_type)) for k, x in v) + "}"
    if pa.types.is_struct(t):
        return "{" + ", ".join("%s: %s" % (f.name, nested(v[f.name], f.type)) for f in t) + "}"
    return scalar(v, t)


def jsonable(v):
    if isinstance(v, float):
        return v
    return v


def cell(v, t):
    if v is None:
        return "NA"
    if pa.types.is_union(t):
        return json.dumps(v, ensure_ascii=False, sort_keys=True, separators=(", ", ": ")) if False else json.dumps(v, ensure_ascii=False)
    if pa.types.is_list(t) or pa.types.is_large_list(t) or pa.types.is_map(t) or pa.types.is_struct(t):
        return nested(v, t)
    return scalar(v, t)


def lines(table):
    out = []
    for i, f in enumerate(table.schema):
        col = table.column(i)
        values = col.to_pylist()
        out.append("%s[%s]:%s" % (f.name, kind_of(f.type), "|".join(cell(v, f.type) for v in values)))
    return out
