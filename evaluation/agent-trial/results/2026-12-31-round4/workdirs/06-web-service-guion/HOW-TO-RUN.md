# How your program is run

You are writing it in Guion. The `guion` command is on your PATH. `GUION-REFERENCE.md`
in this folder is the core language reference: read it. `guion doc --search WORD`
finds a name across every module and built-in, `guion doc std:MODULE` prints one module's
functions and records, and `guion doc NAME` prints one function, record or enum. The
reference already lists the modules; `guion doc --list` is the long full list.

    guion new DIR        # creates a project; DIR must not exist yet
    guion check .        # compile and report problems
    guion run . ARGS     # run; arguments follow the project path, with no `--`
    guion test           # run the test_* functions

Your solution is a Guion project at the root of this folder: `guion.toml` and
`src/main.gu` (and any other `.gu` files). It is checked by copying it into a fresh
folder, adding the case's input files there, and running, from that folder:

    guion run --no-prompt --allow-bind 127.0.0.1:PORT . ARGS

The program may read and write files under that folder.
It is granted listening on 127.0.0.1 at the port it is given.
Programs may not start other processes. The solution must be Guion source.
