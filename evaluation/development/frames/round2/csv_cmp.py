import io, os, subprocess, sys, math, warnings, random
import pandas as pd, numpy as np
warnings.filterwarnings("ignore")
GUION = os.environ["GUION"]
US = "\x1f"
NA_MARK = "\x02NA"

def run_guion(data: bytes, opts: dict, mode="bytes"):
    open("csv_in.bin", "wb").write(data)
    open("csv_mode.txt", "w").write(mode)
    open("csv_opts.txt", "w").write("".join(f"{k.encode().hex()}={v.encode().hex()}\n" for k, v in opts.items()))
    if os.path.exists("csv_out.txt"): os.remove("csv_out.txt")
    r = subprocess.run([GUION, "run", "csvh.gu", "--approve-capabilities"], capture_output=True, text=True)
    if r.returncode or not os.path.exists("csv_out.txt"):
        return ("RUNERR", r.stdout + r.stderr)
    chunks, cur = [], []
    errs = []
    for line in open("csv_out.txt").read().splitlines():
        if line == "CHUNK":
            if cur: chunks.append(cur)
            cur = []
        elif line.startswith("ERR\t"):
            _, code, msg = line.split("\t")
            errs.append((code, bytes.fromhex(msg).decode()))
        else:
            _, name, kind, n, cells = line.split("\t")
            vals = [bytes.fromhex(c).decode() for c in cells.split(",")] if int(n) else []
            cur.append((bytes.fromhex(name).decode(), kind, vals))
    if cur or not chunks: chunks.append(cur)
    return ("OK", chunks, errs)

def guion_df(chunks):
    cols = {}
    kinds = {}
    for chunk in chunks:
        for name, kind, vals in chunk:
            cols.setdefault(name, []).extend(vals)
            kinds.setdefault(name, set()).add(kind)
    return cols, kinds

def compare(label, data, gopts, pkw, mode="bytes", chunk=None):
    """Return None when equal, else a description."""
    try:
        if chunk:
            frames = list(pd.read_csv(io.BytesIO(data), chunksize=chunk, **pkw))
            pdf = pd.concat(frames, ignore_index=True) if frames else pd.DataFrame()
            pchunks = len(frames)
        else:
            pdf = pd.read_csv(io.BytesIO(data), **pkw)
            pchunks = 1
        perr = None
    except Exception as e:
        pdf, perr = None, f"{type(e).__name__}: {str(e)[:80]}"
    g = run_guion(data, gopts, mode)
    if g[0] == "RUNERR": return f"guion run failed: {g[1][:300]}"
    _, chunks, errs = g
    if perr:
        return None if errs else f"pandas fails ({perr}) but Guion read it"
    if errs:
        return f"Guion error {errs[0]} but pandas read {pdf.shape}"
    cols, kinds = guion_df(chunks)
    if list(cols) != [str(c) for c in pdf.columns]:
        return f"columns differ: guion {list(cols)} pandas {list(pdf.columns)}"
    if chunk and mode.startswith("chunk"):
        n_g = len([c for c in chunks if c])
        if n_g != pchunks: return f"chunk count {n_g} vs pandas {pchunks}"
    for name in pdf.columns:
        s = pdf[name]; gv = cols[str(name)]; gk = kinds[str(name)]
        if len(gv) != len(s): return f"{name}: rows {len(gv)} vs {len(s)}"
        # kind
        dt = s.dtype
        exp = ("i64" if pd.api.types.is_integer_dtype(dt) else "f64" if pd.api.types.is_float_dtype(dt)
               else "bool" if pd.api.types.is_bool_dtype(dt) else "text")
        nas = s.isna().to_numpy()
        if not chunk or len(gk) == 1:
            kind = next(iter(gk))
            ok = kind == exp
            if not ok and exp == "f64" and kind == "i64" and nas.any(): ok = True   # int with NA: pandas upcasts
            if not ok and str(dt) == "uint64" and kind == "f64": ok = True        # above the i64 range: f64 here
            if not ok and exp == "text" and kind == "bool" and nas.any(): ok = True # bool with NA: pandas object
            if not ok and exp == "text" and kind in ("i64","f64") and False: ok = True
            if not ok: return f"{name}: kind guion {kind} pandas {dt}"
        for i, (a, b) in enumerate(zip(gv, s.tolist())):
            if nas[i]:
                if a != NA_MARK: return f"{name}[{i}]: guion {a!r} pandas NA"
                continue
            if a == NA_MARK: return f"{name}[{i}]: guion NA pandas {b!r}"
            if isinstance(b, (bool, np.bool_)):
                if a != ("true" if b else "false"): return f"{name}[{i}]: {a!r} vs {b!r}"
            elif isinstance(b, (int, np.integer)):
                if (float(a) != float(b)) if 'f64' in gk else (int(a) != int(b)): return f"{name}[{i}]: {a!r} vs {b!r}"
            elif isinstance(b, (float, np.floating)):
                if float(a) != float(b): return f"{name}[{i}]: {a!r} vs {b!r}"
            else:
                if a != b: return f"{name}[{i}]: {a!r} vs {b!r}"
    return None

def L(*items): return US.join(items)
cases = []
def case(name, data, gopts=None, pkw=None, mode="bytes", chunk=None):
    cases.append((name, data if isinstance(data, bytes) else data.encode(), gopts or {}, pkw or {}, mode, chunk))

basic = "id,name,score,flag,when\n1,ann,1.5,true,2020-01-01\n2,bob,2.25,false,2020-01-02\n3,,NA,True,\n4,\"d,e\",4,FALSE,x\n"
case("basic", basic)
case("basic as file", basic, mode="file")
case("sep semicolon", basic.replace(",", ";"), {"sep": ";"}, {"sep": ";"})
case("sep tab", basic.replace(",", "\t"), {"sep": "\t"}, {"sep": "\t"})
case("sep pipe", basic.replace(",", "|"), {"sep": "|"}, {"sep": "|"})
case("sep whitespace", "a  b   c\n1 2  3\n4   5 6\n", {"sep": "\\s+"}, {"sep": r"\s+"})
case("quote single", "a,b\n'x,y',2\n'p''q',3\n", {"quotechar": "'"}, {"quotechar": "'"})
case("quote embedded newline", 'a,b\n"line1\nline2",1\n"say ""hi""",2\n')
case("quote doublequote off + escape", 'a,b\n"x\\"y",1\n', {"doublequote": "false", "escapechar": "\\"}, {"doublequote": False, "escapechar": "\\"})
case("escapechar", 'a,b\nx\\,y,1\n', {"escapechar": "\\"}, {"escapechar": "\\"})
case("quoting all", '"a","b"\n"1","2"\n"x","3"\n')
case("quoting nonnumeric", '"a","b"\n"x",1\n"y",2\n', {"quoting": "nonnumeric"}, {"quoting": 2})
case("quoting none", 'a,b\n"x,1\ny,2\n', {"quoting": "none"}, {"quoting": 3})
case("header none", "1,2\n3,4\n", {"header": "none"}, {"header": None})
case("header none with names", "1,2\n3,4\n", {"names": L("x", "y")}, {"names": ["x", "y"], "header": None})
case("header row 1", "junk,junk\na,b\n1,2\n3,4\n", {"header": "1"}, {"header": 1})
case("names replacing header", "a,b\n1,2\n", {"names": L("x", "y"), "header": "0"}, {"names": ["x", "y"], "header": 0})
case("skiprows int", "junk\njunk2\na,b\n1,2\n", {"skiprows": "2"}, {"skiprows": 2})
case("skiprows list", "a,b\n1,2\nskip,me\n3,4\n", {"skiprows_lines": L("2")}, {"skiprows": [2]})
case("skipfooter", "a,b\n1,2\n3,4\ntotal,6\n", {"skipfooter": "1"}, {"skipfooter": 1, "engine": "python"})
case("nrows", "a,b\n1,2\n3,4\n5,6\n7,8\n", {"nrows": "2"}, {"nrows": 2})
case("nrows 0", "a,b\n1,2\n", {"nrows": "0"}, {"nrows": 0})
case("comment", "# top\na,b\n1,2 # tail\n# whole\n3,4\n", {"comment": "#"}, {"comment": "#"})
case("comment in quotes", 'a,b\n"x#y",2\n', {"comment": "#"}, {"comment": "#"})
case("blank lines kept", "a,b\n1,2\n\n3,4\n", {"skip_blank_lines": "false"}, {"skip_blank_lines": False})
case("blank lines skipped", "a,b\n\n1,2\n\n\n3,4\n\n")
case("crlf", "a,b\r\n1,2\r\n3,4\r\n")
case("cr only", "a,b\r1,2\r3,4\r")
case("no trailing newline", "a,b\n1,2\n3,4")
case("skipinitialspace", "a, b\n1, x\n2, \"y,z\"\n", {"skipinitialspace": "true"}, {"skipinitialspace": True})
case("na default list", "a,b\n" + "\n".join(f"{i},{v}" for i, v in enumerate(["", "NA", "N/A", "NULL", "NaN", "nan", "null", "None", "n/a", "#N/A", "#NA", "-NaN", "-nan", "<NA>", "1.#IND", "-1.#IND", "1.#QNAN", "-1.#QNAN", "#N/A N/A", "x"])) + "\n")
case("na_values extra", "a,b\n1,missing\n2,ok\n3,-\n", {"na_values": L("missing", "-")}, {"na_values": ["missing", "-"]})
case("na_values keep_default off", "a,b\n1,NA\n2,missing\n3,\n", {"na_values": L("missing"), "keep_default_na": "false"}, {"na_values": ["missing"], "keep_default_na": False})
case("na_filter off", "a,b\n1,NA\n2,\n", {"na_filter": "false"}, {"na_filter": False})
case("na per column", "a,b\n1,-1\n-1,x\n", {"na_values.a": L("-1")}, {"na_values": {"a": ["-1"]}})
case("true/false values", "a,b\n1,yes\n2,no\n3,yes\n", {"true_values": L("yes"), "false_values": L("no")}, {"true_values": ["yes"], "false_values": ["no"]})
case("bool inference", "a\ntrue\nFalse\nTRUE\n")
case("thousands", 'a,b\n"1,234",5\n"12,345,678",6\n', {"thousands": ","}, {"thousands": ","})
case("thousands float", 'a\n"1,234.5"\n"12,345.25"\n', {"thousands": ","}, {"thousands": ","})
case("decimal comma", 'a;b\n1,5;x\n2,25;y\n', {"sep": ";", "decimal": ","}, {"sep": ";", "decimal": ","})
case("decimal+thousands", 'a;b\n"1.234,5";x\n', {"sep": ";", "decimal": ",", "thousands": "."}, {"sep": ";", "decimal": ",", "thousands": "."})
case("usecols names", basic, {"usecols": L("name", "id")}, {"usecols": ["name", "id"]})
case("usecols index", basic, {"usecols_index": L("0", "2")}, {"usecols": [0, 2]})
case("ragged short rows", "a,b,c\n1,2\n3,4,5\n")
case("ragged long row error", "a,b\n1,2\n3,4,5\n6,7\n", {}, {})
case("on_bad_lines skip", "a,b\n0,0\n1,2,3\n4,5\n6,7\n", {"on_bad_lines": "skip"}, {"on_bad_lines": "skip"})
case("dup header names", "a,a,b\n1,2,3\n")
case("empty header name", "a,,c\n1,2,3\n")
case("ints big", "a\n9223372036854775807\n-9223372036854775808\n0\n")
case("ints overflow to float", "a\n9223372036854775808\n1\n")
case("floats", "a\n1e3\n-2.5E-2\n.5\n5.\n+3\n")
case("int with plus/space", "a\n+1\n 2\n3 \n")
case("leading zeros", "a\n007\n010\n")
case("mixed int text", "a\n1\nx\n3\n")
case("only header", "a,b,c\n")
case("empty rows col all NA", "a,b\n,1\nNA,2\n")
case("unicode", "name,v\nz\u00e9ro,1\n\u65e5\u672c,2\n\U0001f600,3\n")
case("bom utf-8-sig", b"\xef\xbb\xbfa,b\n1,2\n", {"encoding": "utf-8-sig"}, {"encoding": "utf-8-sig"}, mode="file")
case("latin-1", "a,b\ncaf\u00e9,1\n".encode("latin-1"), {"encoding": "latin-1"}, {"encoding": "latin-1"}, mode="file")
case("latin-1 bytes", "a,b\ncaf\u00e9,1\n".encode("latin-1"), {"encoding": "latin-1"}, {"encoding": "latin-1"}, mode="bytes")
case("windows-1252", "a,b\n\u20ac,1\n".encode("cp1252"), {"encoding": "windows-1252"}, {"encoding": "cp1252"}, mode="file")
case("shift_jis", "a,b\n\u65e5\u672c,1\n".encode("shift_jis"), {"encoding": "shift_jis"}, {"encoding": "shift_jis"}, mode="file")
case("utf-16", "a,b\n1,2\n".encode("utf-16"), {"encoding": "utf-16"}, {"encoding": "utf-16"}, mode="file")
case("invalid utf-8 strict", b"a,b\n\xff,1\n", {}, {}, mode="file")
case("invalid utf-8 replace", b"a,b\n\xff,1\n", {"encoding_errors": "replace"}, {"encoding_errors": "replace"}, mode="file")
case("kind override text", "a,b\n007,1\n010,2\n", {"kind.a": "text"}, {"dtype": {"a": str}})
case("kind override f64", "a\n1\n2\n", {"kind.a": "f64"}, {"dtype": {"a": "float64"}})
case("kind override error", "a\n1\nx\n", {"kind.a": "i64"}, {"dtype": {"a": "int64"}})
case("chunk 2 of 5", "a,b\n" + "".join(f"{i},{i*1.5}\n" for i in range(5)), {}, {}, mode="chunk:2", chunk=2)
case("chunk exact", "a,b\n" + "".join(f"{i},{i}\n" for i in range(6)), {}, {}, mode="chunk:3", chunk=3)
case("chunk 1", "a,b\n" + "".join(f"{i},x{i}\n" for i in range(4)), {}, {}, mode="chunk:1", chunk=1)
case("chunk quoted newline", 'a,b\n"x\ny",1\n"z",2\n"w",3\n', {}, {}, mode="chunk:2", chunk=2)
case("chunk with nrows", "a,b\n" + "".join(f"{i},{i}\n" for i in range(9)), {"nrows": "5"}, {"nrows": 5}, mode="chunk:2", chunk=2)
case("chunk header only", "a,b\n", {}, {}, mode="chunk:2", chunk=2)
case("chunk text across chunks", "a\nx\ny\nx\nz\n", {}, {}, mode="chunk:2", chunk=2)

# random fixtures
rng = random.Random(5)
def rand_field(kind):
    r = rng.random()
    if r < 0.08: return ""
    if kind == "int": return str(rng.randint(-10**6, 10**6))
    if kind == "float": return repr(round(rng.uniform(-1e4, 1e4), rng.randint(0, 6)))
    if kind == "bool": return rng.choice(["true", "false", "True", "False"])
    s = "".join(rng.choice("abc ,\"\n;xyz09") for _ in range(rng.randint(0, 8)))
    return '"' + s.replace('"', '""') + '"' if any(c in s for c in ',"\n') or s.strip() != s or not s else s
for n in range(12):
    kinds = [rng.choice(["int", "float", "bool", "text"]) for _ in range(rng.randint(2, 6))]
    rows = rng.randint(0, 120)
    text = ",".join(f"c{i}" for i in range(len(kinds))) + "\n"
    for _ in range(rows):
        text += ",".join(rand_field(k) for k in kinds) + "\n"
    case(f"random {n} {kinds}", text)
    if rows:
        case(f"random {n} chunked", text, {}, {}, mode="chunk:7", chunk=7)

fails = []
for name, data, gopts, pkw, mode, chunk in cases:
    r = compare(name, data, gopts, pkw, mode, chunk)
    if r: fails.append((name, r))
print("cases", len(cases), "agree with pandas", len(cases) - len(fails))
for name, r in fails: print("DIFF", name, "->", r)
sys.exit(1 if fails else 0)
