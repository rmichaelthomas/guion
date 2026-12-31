# Workbook summary

Invocation: `PROGRAM sales.xlsx summary.md`

`sales.xlsx` has one or more sheets. The first row of each sheet is a header that includes a column `Amount` (not always in the same position) holding whole numbers. A data row is a later row with at least one value in it. An empty `Amount` counts as 0.

Write `summary.md`:

    | sheet | rows | total |
    |---|---:|---:|
    | SHEETNAME | ROWS | TOTAL |
    | **all** | ROWS | TOTAL |

One line per sheet in the workbook's order: the number of data rows and the sum of `Amount`. The last line covers all sheets.

Sample cases are in `public/`: each folder has `case.json` (the arguments), `in/` (the files present when the program runs) and `expected/` (what a correct program produces; `stdout.txt` is its exact standard output). Your program is also run on other inputs of the same shape. Unless a case says otherwise it must exit with status 0. Every output line ends with a newline.
