# /// script
# requires-python = ">=3.9"
# dependencies = ["openpyxl"]
# ///
"""Summarise the Amount column of every sheet in a workbook as a Markdown table."""

import sys

import openpyxl


def has_value(value):
    return value is not None and value != ""


def summarise(sheet):
    """Return (data row count, Amount total) for one worksheet."""
    rows = sheet.iter_rows(values_only=True)
    header = next(rows, ())
    names = [str(v).strip() if v is not None else "" for v in header]
    amount = names.index("Amount") if "Amount" in names else None

    count = total = 0
    for row in rows:
        if not any(has_value(v) for v in row):
            continue
        if amount is None:
            sys.exit(f"sheet {sheet.title!r} has data but no Amount column")
        count += 1
        if has_value(row[amount]):
            total += int(row[amount])
    return count, total


def main():
    source, target = sys.argv[1:3]
    # data_only reads the saved results of formulas instead of their text.
    workbook = openpyxl.load_workbook(source, data_only=True)

    lines = ["| sheet | rows | total |", "|---|---:|---:|"]
    all_rows = all_total = 0
    for sheet in workbook.worksheets:
        count, total = summarise(sheet)
        all_rows += count
        all_total += total
        name = sheet.title.replace("|", "\\|")
        lines.append(f"| {name} | {count} | {total} |")
    lines.append(f"| **all** | {all_rows} | {all_total} |")

    with open(target, "w", encoding="utf-8", newline="\n") as out:
        out.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
