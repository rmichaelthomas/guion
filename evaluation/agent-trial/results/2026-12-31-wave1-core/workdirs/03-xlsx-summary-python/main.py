# /// script
# requires-python = ">=3.9"
# dependencies = ["openpyxl"]
# ///
"""Summarise the Amount column of every sheet in a workbook as a Markdown table."""

import sys

from openpyxl import load_workbook


def summarise(sheet):
    """Return (number of data rows, sum of Amount) for one worksheet."""
    rows = sheet.iter_rows(values_only=True)
    header = next(rows, ())
    names = [str(v).strip() if v is not None else "" for v in header]
    # A completely blank sheet has no header and therefore no data.
    if not any(names) and sheet.max_row <= 1:
        return 0, 0
    if "Amount" not in names:
        sys.exit(f"sheet {sheet.title!r} has no Amount column")
    column = names.index("Amount")

    count = total = 0
    for row in rows:
        if all(v is None or v == "" for v in row):
            continue
        count += 1
        amount = row[column]
        if amount is not None and str(amount).strip():
            total += int(amount)
    return count, total


def main():
    if len(sys.argv) != 3:
        sys.exit("usage: main.py sales.xlsx summary.md")
    source, destination = sys.argv[1:]

    # data_only reads the stored results of formulas rather than their text.
    workbook = load_workbook(source, data_only=True)

    lines = ["| sheet | rows | total |", "|---|---:|---:|"]
    all_rows = all_total = 0
    for sheet in workbook.worksheets:
        count, total = summarise(sheet)
        all_rows += count
        all_total += total
        name = sheet.title.replace("|", "\\|")
        lines.append(f"| {name} | {count} | {total} |")
    lines.append(f"| **all** | {all_rows} | {all_total} |")

    with open(destination, "w", encoding="utf-8", newline="\n") as out:
        out.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
