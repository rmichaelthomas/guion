# /// script
# requires-python = ">=3.10"
# dependencies = ["openpyxl"]
# ///
import sys

import openpyxl

book = openpyxl.load_workbook(sys.argv[1], read_only=True)
lines = ["| sheet | rows | total |", "|---|---:|---:|"]
grand_rows = 0
grand_total = 0
for sheet in book.worksheets:
    rows = list(sheet.iter_rows(values_only=True))
    header = list(rows[0])
    column = header.index("Amount")
    values = [row[column] for row in rows[1:] if any(cell is not None for cell in row)]
    total = sum(int(value) for value in values if value is not None)
    lines.append(f"| {sheet.title} | {len(values)} | {total} |")
    grand_rows += len(values)
    grand_total += total
lines.append(f"| **all** | {grand_rows} | {grand_total} |")
with open(sys.argv[2], "w", encoding="utf-8", newline="\n") as handle:
    handle.write("\n".join(lines) + "\n")
