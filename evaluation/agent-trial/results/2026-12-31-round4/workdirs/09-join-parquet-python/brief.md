# Join to Parquet

Invocation: `PROGRAM customers.csv orders.jsonl OUTPUT.parquet`

`customers.csv` has the columns `customer_id`, `name`, `country`. Each line of `orders.jsonl` is an object with integers `order_id`, `customer_id`, `amount_cents`.

Write the Parquet file named by the third argument with one row per order, sorted by `order_id`, and the columns `order_id` (int64), `customer_name` (string), `country` (string), `amount_cents` (int64). An order whose customer is not in the CSV gets `customer_name` `unknown` and `country` `??`.

Then read that Parquet file back and print `rows=N`, followed by one line `COUNTRY TOTAL_CENTS` per country in ascending order.

In a sample case, `expected/artifact.json` shows the column types and rows the Parquet file must hold.

Sample cases are in `public/`: each folder has `case.json` (the arguments), `in/` (the files present when the program runs) and `expected/` (what a correct program produces; `stdout.txt` is its exact standard output). Your program is also run on other inputs of the same shape. Unless a case says otherwise it must exit with status 0. Every output line ends with a newline.
