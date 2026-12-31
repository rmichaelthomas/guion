# /// script
# requires-python = ">=3.10"
# dependencies = ["openpyxl"]
# ///
"""Write the input files of every public and hidden case.

Run once with `uv run --script tools/make_fixtures.py`, then
`python3 run_trial.py --write-expected` to fill in expected outputs from the
Python references. The committed files are the source of truth; rerunning this
rewrites the .xlsx files with new timestamps.
"""

import io
import json
import random
import shutil
import zipfile
from pathlib import Path

import openpyxl

TASKS = Path(__file__).resolve().parent.parent / "tasks"


def case(task, name, args, files=None, extra=None, server=None):
    """One case folder. `public*` cases are shown to the agent, `case*` are held out."""
    where = "public" if name.startswith("public") else "hidden"
    root = TASKS / task / where / name
    shutil.rmtree(root, ignore_errors=True)
    root.mkdir(parents=True)
    spec = {"args": args}
    spec.update(extra or {})
    (root / "case.json").write_text(json.dumps(spec, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    for folder, contents in (("in", files or {}), ("server", server or {})):
        for filename, data in contents.items():
            path = root / folder / filename
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data.encode("utf-8") if isinstance(data, str) else data)


def quote(value):
    value = str(value)
    if any(c in value for c in ',"\n'):
        return '"' + value.replace('"', '""') + '"'
    return value


def csv_text(rows):
    return "".join(",".join(quote(v) for v in row) + "\n" for row in rows)


def orders_csv(seed, count, regions, header=("order_id", "region", "customer", "status", "quantity", "unit_price_cents")):
    rng = random.Random(seed)
    rows = [list(header)]
    for number in range(1, count + 1):
        record = {
            "order_id": number,
            "region": rng.choice(regions),
            "customer": rng.choice(["Ada", "Lovelace, Ltd", 'The "Best" Shop', "Grace"]),
            "status": rng.choice(["paid", "paid", "shipped", "cancelled"]),
            "quantity": rng.randint(1, 9),
            "unit_price_cents": rng.choice([99, 250, 1999, 100000]),
        }
        rows.append([record[name] for name in header])
    return csv_text(rows)


task = "01-csv-report"
for name, seed, count, regions, header in [
    ("public1", 1, 12, ["North", "South"], None),
    ("case1", 2, 40, ["North", "South", "East", "West"], None),
    ("case2", 3, 25, ["Asia, Pacific", "Europe", "Americas"], None),
    ("case3", 4, 30, ["b", "a", "c"], ("status", "unit_price_cents", "region", "quantity", "order_id", "customer")),
]:
    text = orders_csv(seed, count, regions, header) if header else orders_csv(seed, count, regions)
    case(task, name, ["orders.csv"], {"orders.csv": text})
tie = [["order_id", "region", "customer", "status", "quantity", "unit_price_cents"],
       [1, "zeta", "x", "paid", 2, 50], [2, "alpha", "y", "paid", 1, 100], [3, "mid", "z", "cancelled", 5, 100]]
case(task, "case4", ["orders.csv"], {"orders.csv": csv_text(tie)})

task = "02-jsonl-group"


def events(seed, count, users, bad):
    rng = random.Random(seed)
    lines = []
    for _ in range(count):
        lines.append(json.dumps({"user": rng.choice(users), "action": rng.choice(["open", "save", "close", "share"]), "ms": rng.randint(0, 9000)}, ensure_ascii=False))
    for line in bad:
        lines.insert(rng.randrange(len(lines) + 1), line)
    return "\n".join(lines) + "\n"


case(task, "public1", ["events.jsonl"], {"events.jsonl": events(1, 10, ["ana", "bo"], ["not json", ""])})
case(task, "case1", ["events.jsonl"], {"events.jsonl": events(2, 60, ["ana", "bo", "cy", "Zed"], [])})
case(task, "case2", ["events.jsonl"], {"events.jsonl": events(3, 30, ["émile", "zoë", "adam"], ['{"user":"x","action":"open"}', '{"user":"x","action":"open","ms":"5"}', "{", "", "   ", "[1,2]"])})
case(task, "case3", ["events.jsonl"], {"events.jsonl": events(4, 5, ["solo"], ['{"user":1,"action":"a","ms":2}', '{"user":"a","action":"a","ms":2.5}'])})

task = "03-xlsx-summary"


def workbook(sheets):
    book = openpyxl.Workbook()
    book.remove(book.active)
    for title, rows in sheets:
        sheet = book.create_sheet(title)
        for row in rows:
            sheet.append(row)
    out = io.BytesIO()
    book.save(out)
    return out.getvalue()


def sales(seed, header, count):
    rng = random.Random(seed)
    values = {"Item": lambda: rng.choice(["nut", "bolt", "gear"]), "Amount": lambda: rng.randint(-50, 5000), "Qty": lambda: rng.randint(1, 20), "Note": lambda: rng.choice([None, "rush"])}
    return [list(header)] + [[values[h]() for h in header] for _ in range(count)]


for name, sheets in [
    ("public1", [("Q1", sales(1, ["Item", "Amount"], 5)), ("Q2", sales(2, ["Item", "Amount"], 3))]),
    ("case1", [("January", sales(3, ["Item", "Qty", "Amount"], 20)), ("February", sales(4, ["Amount", "Item"], 15)), ("March", sales(5, ["Note", "Item", "Amount", "Qty"], 9))]),
    ("case2", [("Only", sales(6, ["Item", "Amount", "Note"], 30))]),
    ("case3", [("Empty", [["Item", "Amount"]]), ("Sparse", [["Item", "Amount"], ["a", 5], [None, None], ["b", None], ["c", 7]])]),
]:
    case(task, name, ["sales.xlsx", "summary.md"], {"sales.xlsx": workbook(sheets)}, extra={"outputs": ["summary.md"]})

task = "04-api-sqlite"


def items(seed, count):
    rng = random.Random(seed)
    return [{"id": i, "name": rng.choice(["lamp", "desk", "chair", "O'Brien \"pro\""]) + str(i), "category": rng.choice(["office", "home", "garden"]), "price_cents": rng.randint(1, 5000)} for i in range(1, count + 1)]


for name, seed, count, size, minimum in [("public1", 1, 7, 3, 1000), ("case1", 2, 53, 10, 2500), ("case2", 3, 30, 30, 0), ("case3", 4, 41, 7, 4000)]:
    case(task, name, ["{base_url}", "shop.db", str(minimum)], extra={"fixture": "paged", "artifacts": ["shop.db"]},
         server={"items.json": json.dumps({"page_size": size, "items": items(seed, count)}) + "\n"})

task = "05-toml-cli"


def config(services):
    out = 'title = "services"\n'
    for name, port, enabled, tags, cost in services:
        out += f"\n[[service]]\nname = {json.dumps(name)}\nport = {port}\nenabled = {str(enabled).lower()}\ntags = {json.dumps(tags)}\ncost_cents = {cost}\n"
    return out


small = config([("web", 80, True, ["public"], 500), ("db", 5432, False, ["private", "data"], 1200)])
large = config([("api", 8080, True, ["public", "v2"], 700), ("cron", 0, False, [], 5), ("cache", 6379, True, ["private"], 250), ("mail", 25, False, ["public"], 90)])
flags = ["--config", "app.toml"]
case(task, "public1", flags + ["list"], {"app.toml": small})
case(task, "public2", flags + ["show", "db"], {"app.toml": small})
case(task, "public3", flags + ["total", "--enabled-only"], {"app.toml": small})
case(task, "case1", flags + ["list", "--tag", "public"], {"app.toml": large})
case(task, "case2", flags + ["show", "cache"], {"app.toml": large})
case(task, "case3", flags + ["show", "nope"], {"app.toml": large}, extra={"exit": 2})
case(task, "case4", flags + ["total"], {"app.toml": large})
case(task, "case5", flags + ["total", "--enabled-only"], {"app.toml": large})

task = "06-web-service"


def get(path):
    return {"method": "GET", "path": path}


def post(path, body):
    return {"method": "POST", "path": path, "body": body}


def service(name, catalogue, requests):
    case(task, name, ["serve", "{port}"], {"items.json": json.dumps(catalogue, ensure_ascii=False) + "\n"}, extra={"requests": requests})


shop = [{"id": 1, "name": "lamp", "price_cents": 1500}, {"id": 2, "name": "desk", "price_cents": 9000}]
other = [{"id": 10, "name": "café table", "price_cents": 1}, {"id": 7, "name": "rug", "price_cents": 42}]
service("public1", shop, [get("/health"), get("/items/1"), post("/sum", '{"numbers":[1,2,3]}')])
service("case1", other, [get("/health"), get("/items/10"), get("/items/7"), get("/items/1")])
service("case2", other, [post("/sum", '{"numbers":[]}'), post("/sum", '{"numbers":[-5,10,1000000000000]}'), post("/sum", "nonsense"), post("/sum", '{"nums":[1]}'), post("/sum", '{"numbers":["1"]}'), get("/health")])
service("case3", shop, [get("/nothing"), get("/items/"), get("/items/2"), post("/health", "{}"), get("/health")])

task = "07-pdf-text"


def pdf(pages):
    objects = [b"<< /Type /Catalog /Pages 2 0 R >>", None, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"]
    kids = []
    for lines in pages:
        content = b"BT /F1 12 Tf 72 720 Td 14 TL "
        for line in lines:
            escaped = line.replace("\\", "\\\\").replace("(", "\\(").replace(")", "\\)")
            content += b"(" + escaped.encode("latin-1") + b") Tj T* "
        content += b"ET"
        objects.append(b"<< /Length %d >>\nstream\n" % len(content) + content + b"\nendstream")
        stream = len(objects)
        objects.append(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents %d 0 R >>" % stream)
        kids.append(len(objects))
    objects[1] = b"<< /Type /Pages /Kids [%s] /Count %d >>" % (" ".join(f"{k} 0 R" for k in kids).encode(), len(kids))
    out = bytearray(b"%PDF-1.4\n")
    offsets = []
    for number, body in enumerate(objects, 1):
        offsets.append(len(out))
        out += b"%d 0 obj\n" % number + body + b"\nendobj\n"
    xref = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1)
    out += b"".join(b"%010d 00000 n \n" % o for o in offsets)
    out += b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objects) + 1, xref)
    return bytes(out)


for name, pages in [
    ("public1", [["Quarterly report", "All targets met."], ["Appendix A"]]),
    ("case1", [["Invoice 2041", "Total due: 310.00 EUR (net 30)"]]),
    ("case2", [["One two three"], ["four five", "six seven eight"], ["nine"], ["ten eleven"]]),
    ("case3", [["Résumé of the café visit", "Prices rose 5% this year."], [], ["After a blank page."]]),
]:
    case(task, name, ["doc.pdf"], {"doc.pdf": pdf(pages)})

task = "08-log-buckets"


def log(seed, count, junk, start_hour=9):
    rng = random.Random(seed)
    stamps = sorted((rng.randrange(start_hour, start_hour + 3), rng.randrange(60), rng.randrange(60)) for _ in range(count))
    lines = [f"2026-03-05T{h:02d}:{m:02d}:{s:02d}Z {rng.choice(['INFO', 'INFO', 'WARN', 'ERROR'])} [{rng.choice(['auth', 'billing'])}] request {rng.randrange(1000)} done took={rng.randrange(1, 900)}ms" for h, m, s in stamps]
    for line in junk:
        lines.insert(rng.randrange(len(lines) + 1), line)
    return "\n".join(lines) + "\n"


junk = ["Traceback (most recent call last):", "  at handler.go:42", "2026-03-05T09:00:00Z DEBUG [auth] noisy took=1ms", "2026-03-05T09:00:00Z ERROR [auth] no duration here", ""]
case(task, "public1", ["server.log"], {"server.log": log(1, 12, junk[:2])})
case(task, "case1", ["server.log"], {"server.log": log(2, 80, [])})
case(task, "case2", ["server.log"], {"server.log": log(3, 40, junk, 0)})
edges = [f"2026-03-05T10:{m}:{s}Z {lvl} [auth] x took={ms}ms" for m, s, lvl, ms in [("00", "00", "INFO", 5), ("14", "59", "WARN", 1000), ("15", "00", "ERROR", 2), ("44", "59", "ERROR", 9), ("45", "00", "INFO", 10)]]
case(task, "case3", ["server.log"], {"server.log": "\n".join(edges) + "\n"})

task = "09-join-parquet"


def join_files(seed, customers, orders, unknown):
    rng = random.Random(seed)
    people = [["customer_id", "name", "country"]] + [[i, rng.choice(["Ada", "Smith, J.", "Zoë", "Lin"]), rng.choice(["DE", "FR", "US", "JP"])] for i in range(1, customers + 1)]
    ids = list(range(100, 100 + orders))
    rng.shuffle(ids)
    lines = [json.dumps({"order_id": i, "customer_id": rng.randint(1, customers + unknown), "amount_cents": rng.randint(1, 100000)}) for i in ids]
    return {"customers.csv": csv_text(people), "orders.jsonl": "\n".join(lines) + "\n"}


for name, files in [("public1", join_files(1, 3, 6, 1)), ("case1", join_files(2, 10, 50, 0)), ("case2", join_files(3, 5, 40, 4)), ("case3", join_files(4, 1, 8, 2))]:
    case(task, name, ["customers.csv", "orders.jsonl", "joined.parquet"], files, extra={"artifacts": ["joined.parquet"]})

task = "10-zip-to-targz"


def archive(files):
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as handle:
        for name, data in files.items():
            handle.writestr(zipfile.ZipInfo(name, (2026, 1, 1, 0, 0, 0)), data, zipfile.ZIP_DEFLATED)
    return out.getvalue()


for name, files in [
    ("public1", {"a.txt": "hello\n", "docs/b.txt": "two words\n", "skip.bin": "nope"}),
    ("case1", {"notes/one.txt": "alpha\nbeta\n" * 40, "notes/deep/two.txt": "gamma", "notes/image.png": "xx", "three.txt": "Delta Epsilon\n"}),
    ("case2", {"uni.txt": "café straße naïve\n", "empty.txt": "", "README.md": "skip me"}),
    ("case3", {"only.csv": "a,b\n", "txt": "no extension", "x.txt.bak": "skip"}),
]:
    case(task, name, ["input.zip", "output.tar.gz"], {"input.zip": archive(files)}, extra={"artifacts": ["output.tar.gz"]})

task = "11-ledger-money"


def ledger(seed, count, accounts, extra=()):
    rng = random.Random(seed)
    rows = [["entry", "account", "amount", "rate"]]
    for i in range(1, count + 1):
        rows.append([i, rng.choice(accounts), f"{rng.randint(-100000, 100000) / 100:.2f}", rng.choice(["1", "1.0725", "0.5", "0.333333", "1.125"])])
    for account, amount, rate in extra:
        rows.append([len(rows), account, amount, rate])
    return csv_text(rows)


halves = [("h", "0.125", "1"), ("h", "0.135", "1"), ("h", "2.675", "1"), ("n", "-0.125", "1"), ("n", "-1.005", "1")]
case(task, "public1", ["ledger.csv"], {"ledger.csv": ledger(1, 8, ["cash", "rent"], [("cash", "0.125", "1")])})
case(task, "case1", ["ledger.csv"], {"ledger.csv": ledger(2, 100, ["cash", "rent", "tax", "fees"])})
case(task, "case2", ["ledger.csv"], {"ledger.csv": ledger(3, 0, [], halves)})
case(task, "case3", ["ledger.csv"], {"ledger.csv": ledger(4, 30, ["big", "small"], [("big", "90000000000000.01", "1.0001"), ("big", "0.10", "1"), ("big", "0.20", "1"), ("small", "0.0049", "1"), ("zero", "5", "0")])})

task = "12-jwt"


def jwt(claims, secret, header=None, pad=False):
    import base64
    import hashlib
    import hmac

    def b64(data):
        text = base64.urlsafe_b64encode(data).decode()
        return text if pad else text.rstrip("=")

    head = b64(json.dumps(header or {"alg": "HS256", "typ": "JWT"}, separators=(",", ":")).encode())
    body = b64(json.dumps(claims, separators=(",", ":"), ensure_ascii=False).encode())
    mac = hmac.new(secret.encode(), f"{head}.{body}".encode(), hashlib.sha256).digest()
    return f"{head}.{body}.{b64(mac)}"


key = "correct horse battery staple"


def sign(name, claims, secret=key):
    case(task, name, ["sign", "claims.json", "secret.txt"], {"claims.json": claims + "\n", "secret.txt": secret + "\n"})


def check(name, token, now, secret=key):
    case(task, name, ["verify", "token.txt", "secret.txt", str(now)], {"token.txt": token + "\n", "secret.txt": secret + "\n"})


sign("public1", '{"sub": "ana", "exp": 2000000000}')
check("public2", jwt({"sub": "ana", "exp": 2000}, key), 1000)
check("public3", jwt({"sub": "ana", "exp": 2000}, "another key"), 1000)
sign("case1", '{"name": "Zoë ☕", "roles": ["b", "a"], "exp": 1900000000, "nested": {"z": 1, "a": true}}')
sign("case2", '{"z": null, "a": "with \\"quotes\\" and / slash"}', "s3cret-key")
check("case3", jwt({"sub": "bo", "exp": 500}, key), 500)
check("case4", jwt({"sub": "bo", "role": "admin"}, key), 999999)
good = jwt({"sub": "cy", "exp": 9000}, key)
forged = jwt({"sub": "root", "exp": 9000}, "wrong").split(".")
check("case5", ".".join(good.split(".")[:2] + [forged[2]]), 10)
check("case6", "only.two", 10)
check("case7", jwt({"sub": "cy"}, key, header={"alg": "none"}), 10)
print("fixtures written")
