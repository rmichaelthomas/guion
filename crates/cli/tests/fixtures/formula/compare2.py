"""Compares std:formula version 2 with LibreOffice: works the formulas of cases2.txt out in a
headless LibreOffice and prints those whose answers differ from table2.tsv.

    python3 compare2.py [soffice] [table2.tsv]

Every formula becomes an array formula over a block of the size of our answer in a sheet of its own
workbook, written by hand as .xlsx without stored values, which LibreOffice works out when it opens
the file; the answers are read back from the workbook that it writes. Numbers agree to 9 digits.
Only a program is run: nothing of LibreOffice is copied here.
"""
import os, re, subprocess, sys, tempfile, zipfile, datetime
from xml.sax.saxutils import escape
import xml.etree.ElementTree as ET

HERE = os.path.dirname(os.path.abspath(__file__))
SOFFICE = sys.argv[1] if len(sys.argv) > 1 else "/Applications/LibreOffice.app/Contents/MacOS/soffice"
TABLE = sys.argv[2] if len(sys.argv) > 2 else os.path.join(HERE, "table2.tsv")

# The functions that .xlsx files name with a prefix.
NEW = """ACOT ACOTH AGGREGATE ARABIC BASE BETA.DIST BETA.INV BINOM.DIST BINOM.DIST.RANGE BINOM.INV BITAND
BITLSHIFT BITOR BITRSHIFT BITXOR CEILING.MATH CEILING.PRECISE CHISQ.DIST CHISQ.DIST.RT CHISQ.INV CHISQ.INV.RT CHISQ.TEST
CHOOSECOLS CHOOSEROWS COMBINA CONCAT CONFIDENCE.NORM CONFIDENCE.T COT COTH COVARIANCE.P COVARIANCE.S CSC CSCH DAYS
DECIMAL DROP ENCODEURL ERF.PRECISE ERFC.PRECISE EXPAND EXPON.DIST F.DIST F.DIST.RT F.INV F.INV.RT F.TEST FILTER
FLOOR.MATH FLOOR.PRECISE FORECAST.LINEAR FORMULATEXT GAMMA GAMMA.DIST GAMMA.INV GAMMALN.PRECISE GAUSS HSTACK
HYPGEOM.DIST IFNA IFS ISFORMULA ISOWEEKNUM LET LOGNORM.DIST LOGNORM.INV MAXIFS MINIFS MODE.MULT MODE.SNGL MUNIT
NEGBINOM.DIST NORM.DIST NORM.INV NORM.S.DIST NORM.S.INV NUMBERVALUE PDURATION PERCENTILE.EXC PERCENTILE.INC
PERCENTRANK.EXC PERCENTRANK.INC PERMUTATIONA PHI POISSON.DIST QUARTILE.EXC QUARTILE.INC RANDARRAY RANK.AVG RANK.EQ
REGEXEXTRACT REGEXREPLACE REGEXTEST RRI SEC SECH SEQUENCE SHEET SHEETS SKEW.P SORT SORTBY STDEV.P STDEV.S SWITCH T.DIST
T.DIST.2T T.DIST.RT T.INV T.INV.2T T.TEST TAKE TEXTAFTER TEXTBEFORE TEXTJOIN TEXTSPLIT TOCOL TOROW UNICHAR UNICODE
UNIQUE VALUETOTEXT VAR.P VAR.S VSTACK WEIBULL.DIST WRAPCOLS WRAPROWS XLOOKUP XMATCH XOR Z.TEST""".split()
XLWS = {"FILTER", "SORT"}


def col(n):
    out = ""
    while n:
        n, r = divmod(n - 1, 26)
        out = chr(65 + r) + out
    return out


def cell(ref, text):
    if text.startswith("'"):
        return f'<c r="{ref}" t="inlineStr"><is><t>{escape(text[1:])}</t></is></c>'
    if text in ("TRUE", "FALSE"):
        return f'<c r="{ref}" t="b"><v>{int(text == "TRUE")}</v></c>'
    if re.fullmatch(r"\d{4}-\d\d-\d\d", text):
        text = str((datetime.date.fromisoformat(text) - datetime.date(1899, 12, 30)).days)
    return f'<c r="{ref}"><v>{text}</v></c>'


def prefixed(formula):
    parts = re.split(r'("(?:[^"]|"")*")', formula[1:])
    for i in range(0, len(parts), 2):
        def one(m):
            name = m.group(1)
            if name in NEW:
                return ("_xlfn._xlws." if name in XLWS else "_xlfn.") + name + "("
            return m.group(0)
        parts[i] = re.sub(r"([A-Z][A-Z0-9.]*)\(", one, parts[i])
    text = "".join(parts)
    if "LET(" in text:
        for name in ("big", "x", "y", "r"):
            text = re.sub(rf"\b{name}\b(?!\()", "_xlpm." + name, text)
    return text


def main():
    cells, rows = {}, []
    for line in open(os.path.join(HERE, "cases2.txt"), encoding="utf-8"):
        line = line.rstrip("\n")
        if line and line[0] not in "#=":
            ref, text = line.split(" ", 1)
            cells[ref] = text
    for line in open(TABLE, encoding="utf-8"):
        rows.append(line.rstrip("\n").split("\t"))
    grid = {}
    for ref, text in cells.items():
        m = re.fullmatch(r"([A-Z]+)(\d+)", ref)
        n = 0
        for c in m.group(1):
            n = n * 26 + ord(c) - 64
        grid.setdefault(int(m.group(2)), {})[n] = cell(ref, text)
    # Each formula has its own rows from row 101 on, in columns AA and up.
    at, places = 101, []
    for formula, answer in ((r[0], r[1]) for r in rows):
        block = [r.split(",") for r in answer.split(";")] if answer[:1] not in "'!" or ";" in answer else [[answer]]
        h, w = len(block), max(len(r) for r in block)
        if formula.startswith(("=TEXT", "=ENCODE")) and not formula.startswith("=TEXTSPLIT"):
            block, h, w = [[answer]], 1, 1
        top, end = f"AA{at}", f"{col(26 + w)}{at + h - 1}"
        grid.setdefault(at, {})[27] = f'<c r="{top}"><f t="array" ref="{top}:{end}">{escape(prefixed(formula))}</f></c>'
        places.append((formula, block, at))
        at += h
    sheet = "".join(f'<row r="{r}">' + "".join(grid[r][c] for c in sorted(grid[r])) + "</row>" for r in sorted(grid))
    head = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
    main_ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
    rel_ns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    ct = "application/vnd.openxmlformats-officedocument.spreadsheetml."
    with tempfile.TemporaryDirectory() as d:
        src = os.path.join(d, "in.xlsx")
        with zipfile.ZipFile(src, "w") as z:
            z.writestr("[Content_Types].xml", head + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                       f'<Override PartName="/xl/workbook.xml" ContentType="{ct}sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="{ct}worksheet+xml"/></Types>')
            z.writestr("_rels/.rels", head + f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="{rel_ns}/officeDocument" Target="xl/workbook.xml"/></Relationships>')
            z.writestr("xl/workbook.xml", head + f'<workbook xmlns="{main_ns}" xmlns:r="{rel_ns}"><sheets><sheet name="Data" sheetId="1" r:id="r1"/></sheets></workbook>')
            z.writestr("xl/_rels/workbook.xml.rels", head + f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="{rel_ns}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>')
            z.writestr("xl/worksheets/sheet1.xml", head + f'<worksheet xmlns="{main_ns}"><sheetData>{sheet}</sheetData></worksheet>')
        out = os.path.join(d, "out")
        subprocess.run([SOFFICE, f"-env:UserInstallation=file://{d}/profile", "--headless", "--convert-to", "xlsx", "--outdir", out, src],
                       check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=120)
        z = zipfile.ZipFile(os.path.join(out, "in.xlsx"))
        ns = {"m": main_ns}
        strings = []
        if "xl/sharedStrings.xml" in z.namelist():
            for si in ET.fromstring(z.read("xl/sharedStrings.xml")).findall("m:si", ns):
                strings.append("".join(t.text or "" for t in si.iter(f"{{{main_ns}}}t")))
        got = {}
        for c in ET.fromstring(z.read("xl/worksheets/sheet1.xml")).iter(f"{{{main_ns}}}c"):
            v = c.find("m:v", ns)
            kind, text = c.get("t"), v.text if v is not None and v.text else ""
            if kind == "s":
                text = "'" + strings[int(text)]
            elif kind == "str":
                text = "'" + text
            elif kind == "b":
                text = "TRUE" if text == "1" else "FALSE"
            got[c.get("r")] = text
    differ = 0
    for formula, block, at in places:
        theirs = [[got.get(f"{col(27 + j)}{at + i}", "") for j in range(len(r))] for i, r in enumerate(block)]
        if not all(same(a, b) for x, y in zip(block, theirs) for a, b in zip(x, y)):
            differ += 1
            print(formula, " ours ", ";".join(",".join(r) for r in block), " theirs ", ";".join(",".join(r) for r in theirs), sep="\t")
    print(f"{len(places)} formulas, {differ} differ")


def same(a, b):
    if a == b:
        return True
    try:
        if a[:1] == "d":
            x = float(a[1:]) + 25569
        else:
            x = float(a[1:] if a[:1] == "t" else a)
        y = float({"TRUE": 1, "FALSE": 0, "": 0}.get(b, b))
        return abs(x - y) <= 1e-9 * max(1e-12, abs(x), abs(y)) or abs(x - y) < 1e-15
    except ValueError:
        return a in ("'", "") and b in ("'", "", "0")


main()
