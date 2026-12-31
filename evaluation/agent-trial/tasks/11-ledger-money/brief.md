# Ledger totals

Invocation: `PROGRAM ledger.csv`

`ledger.csv` has the columns `entry`, `account`, `amount`, `rate`. `amount` and `rate` are decimal numbers written as text. All arithmetic must be exact decimal arithmetic.

For each entry compute `amount * rate`, rounded to 2 decimal places with ties going to the even digit. Sum those rounded values per account.

Print one line `ACCOUNT TOTAL` per account in ascending order, then `TOTAL T`, the sum of the account totals. Write every amount with exactly two decimal places, a leading `-` when negative (zero is `0.00`), and no thousands separators.

Sample cases are in `public/`: each folder has `case.json` (the arguments), `in/` (the files present when the program runs) and `expected/` (what a correct program produces; `stdout.txt` is its exact standard output). Your program is also run on other inputs of the same shape. Unless a case says otherwise it must exit with status 0. Every output line ends with a newline.
