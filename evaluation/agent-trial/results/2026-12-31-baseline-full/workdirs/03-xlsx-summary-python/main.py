# /// script
# requires-python = ">=3.9"
# dependencies = ["openpyxl"]
# ///
"""Summarise the rows and Amount total of every sheet in a workbook."""

import sys

from openpyxl import load_workbook


def filled(value):
    return value is not None and value != ""


def summarise(sheet):
    """Return (data row count, Amount total) for one sheet."""
    rows = sheet.iter_rows(values_only=True)
    header = next(rows, ())
    names = [str(v).strip() if v is not None else "" for v in header]
    # A completely blank sheet has no header and no data.
    if not any(names):
        return 0, 0
    column = names.index("Amount")

    count = total = 0
    for row in rows:
        if not any(filled(v) for v in row):
            continue
        count += 1
        if filled(row[column]):
            total += int(row[column])
    return count, total


def main():
    source, target = sys.argv[1:3]
    # data_only reads the saved results of formulas instead of their text.
    workbook = load_workbook(source, data_only=True)

    lines = ["| sheet | rows | total |", "|---|---:|---:|"]
    all_rows = all_total = 0
    for sheet in workbook.worksheets:
        count, total = summarise(sheet)
        all_rows += count
        all_total += total
        # An unescaped pipe in a sheet name would split the table cell.
        name = sheet.title.replace("|", "\\|")
        lines.append(f"| {name} | {count} | {total} |")
    lines.append(f"| **all** | {all_rows} | {all_total} |")

    with open(target, "w", encoding="utf-8", newline="\n") as out:
        out.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
