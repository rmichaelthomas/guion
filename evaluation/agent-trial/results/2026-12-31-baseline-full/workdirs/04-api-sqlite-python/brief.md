# Catalogue import

Invocation: `PROGRAM BASE_URL DATABASE MIN_PRICE_CENTS`

`GET BASE_URL/items?page=N`, starting at page 1, returns JSON `{"items": [{"id": int, "name": text, "category": text, "price_cents": int}, ...], "next_page": int or null}`. Fetch every page.

Store every item in a new SQLite database file `DATABASE`, in a table `items` with columns `id`, `name`, `category`, `price_cents`.

Then, over items whose `price_cents` is at least `MIN_PRICE_CENTS`, print one line per category in ascending order:

    CATEGORY count=N total_cents=T

Categories with no such item are not printed. To serve a sample locally: `python3 public/serve.py public/public1` prints the base URL to use.

Sample cases are in `public/`: each folder has `case.json` (the arguments), `in/` (the files present when the program runs) and `expected/` (what a correct program produces; `stdout.txt` is its exact standard output). Your program is also run on other inputs of the same shape. Unless a case says otherwise it must exit with status 0. Every output line ends with a newline.
