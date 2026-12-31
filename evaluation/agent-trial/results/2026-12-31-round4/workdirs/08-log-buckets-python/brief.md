# Log buckets

Invocation: `PROGRAM server.log`

A well-formed line looks like

    2026-03-05T09:41:07Z WARN [auth] any message text took=123ms

that is: a UTC timestamp ending in `Z`, a level `INFO`, `WARN` or `ERROR`, a service name of lower-case letters in square brackets, a message, and a final `took=<digits>ms`. Every other line (including empty lines and other levels) is skipped.

Group well-formed lines into 15-minute buckets by timestamp. In time order, print one line per non-empty bucket:

    2026-03-05T09:30Z info=A warn=B error=C max_ms=M

where the label is the start of the bucket. Then print `skipped=K`, the number of skipped lines.

Sample cases are in `public/`: each folder has `case.json` (the arguments), `in/` (the files present when the program runs) and `expected/` (what a correct program produces; `stdout.txt` is its exact standard output). Your program is also run on other inputs of the same shape. Unless a case says otherwise it must exit with status 0. Every output line ends with a newline.
