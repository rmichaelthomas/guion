# Service list tool

Invocation: `PROGRAM --config FILE COMMAND [...]`

`FILE` is TOML with an array of tables `service`, each with `name` (text), `port` (integer), `enabled` (boolean), `tags` (array of text) and `cost_cents` (integer).

Commands:

- `list [--tag TAG]`: one line `NAME PORT on|off` per service in file order (`on` when enabled), only those having `TAG` if given.
- `show NAME`: five lines `name=`, `port=`, `enabled=` (`true` or `false`), `tags=` (comma separated, empty if none), `cost_cents=`. If there is no such service, print `unknown service: NAME` to standard output and exit with status 2.
- `total [--enabled-only]`: print the sum of `cost_cents`, over enabled services only with the flag.

Sample cases are in `public/`: each folder has `case.json` (the arguments), `in/` (the files present when the program runs) and `expected/` (what a correct program produces; `stdout.txt` is its exact standard output). Your program is also run on other inputs of the same shape. Unless a case says otherwise it must exit with status 0. Every output line ends with a newline.
