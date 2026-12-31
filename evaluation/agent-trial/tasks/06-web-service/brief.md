# Item service

Invocation: `PROGRAM serve PORT`

`items.json` in the current directory is a JSON array of objects with an integer `id` and other fields. Serve HTTP on `127.0.0.1:PORT` until stopped. Every response body is JSON.

- `GET /health` returns 200 `{"status":"ok"}`.
- `GET /items/ID` returns 200 with that item's object, or 404 `{"error":"not found"}`.
- `POST /sum` takes `{"numbers":[integers]}` and returns 200 `{"sum":N}`. A body that is not of that form (invalid JSON, no `numbers`, not all integers) returns 400 `{"error":"bad request"}`.
- Any other method and path returns 404 `{"error":"not found"}`.

Each request arrives on its own connection. A sample case lists `requests` in `case.json` and the matching responses in `expected/responses.json`; JSON bodies are compared as values, not as text.

Sample cases are in `public/`: each folder has `case.json` (the arguments), `in/` (the files present when the program runs) and `expected/` (what a correct program produces; `stdout.txt` is its exact standard output). Your program is also run on other inputs of the same shape. Unless a case says otherwise it must exit with status 0. Every output line ends with a newline.
