# How your program is run

You are writing it in Python. `python3` and `uv` are available, and you may install
packages with uv.

Your solution is `main.py` at the root of this folder (plus any files it imports). It is
checked by copying this folder into a fresh one, adding the case's input files there, and
running, from that folder:

    python3 main.py ARGS

If you need packages, either declare them as inline script metadata (`# /// script`) at
the top of `main.py`, which is then run with `uv run --script main.py`, or create
`.venv` in this folder, whose Python is then used.
