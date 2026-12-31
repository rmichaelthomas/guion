# Sales report

Invocation: `PROGRAM orders.csv`

`orders.csv` is a CSV file with a header row and, in any order, the columns `order_id`, `region`, `customer`, `status`, `quantity`, `unit_price_cents`. Fields may be quoted and may contain commas and quotes.

Leave out rows whose `status` is `cancelled`. For each region compute the number of remaining orders and the total of `quantity * unit_price_cents`.

Print CSV to standard output: the header `region,orders,total_cents`, then one row per region, largest total first, ties by region name ascending. Quote a field only when CSV requires it.

Sample cases are in `public/`: each folder has `case.json` (the arguments), `in/` (the files present when the program runs) and `expected/` (what a correct program produces; `stdout.txt` is its exact standard output). Your program is also run on other inputs of the same shape. Unless a case says otherwise it must exit with status 0. Every output line ends with a newline.
