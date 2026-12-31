# /// script
# requires-python = ">=3.9"
# dependencies = ["openpyxl"]
# ///
import sys

import openpyxl


def is_empty(value):
    return value is None or value == ""


def summarize(ws):
    rows = ws.iter_rows(values_only=True)
    header = next(rows, ())
    names = [str(v).strip() if v is not None else "" for v in header]
    column = names.index("Amount") if "Amount" in names else None
    count = total = 0
    for row in rows:
        if all(is_empty(v) for v in row):
            continue
        count += 1
        if column is not None and column < len(row) and not is_empty(row[column]):
            total += int(row[column])
    return count, total


def main():
    source, target = sys.argv[1:3]
    # data_only reads the saved results of formulas instead of their text.
    workbook = openpyxl.load_workbook(source, data_only=True)
    lines = ["| sheet | rows | total |", "|---|---:|---:|"]
    all_rows = all_total = 0
    for ws in workbook.worksheets:
        count, total = summarize(ws)
        all_rows += count
        all_total += total
        name = ws.title.replace("|", "\\|")
        lines.append(f"| {name} | {count} | {total} |")
    lines.append(f"| **all** | {all_rows} | {all_total} |")
    with open(target, "w", encoding="utf-8", newline="\n") as out:
        out.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
