# Event summary

Invocation: `PROGRAM events.jsonl`

Each line of `events.jsonl` should be a JSON object with a text `user`, a text `action` and an integer `ms`. Ignore lines that are empty or only spaces. Any other line that is not such an object (invalid JSON, not an object, a field missing or of the wrong type) is a bad line.

For each user, in ascending order of name (by Unicode code point), print

    NAME events=N total_ms=T actions=A|B

where the actions are that user's distinct actions in ascending order joined by `|`. Then print `bad_lines=K`.

Sample cases are in `public/`: each folder has `case.json` (the arguments), `in/` (the files present when the program runs) and `expected/` (what a correct program produces; `stdout.txt` is its exact standard output). Your program is also run on other inputs of the same shape. Unless a case says otherwise it must exit with status 0. Every output line ends with a newline.
