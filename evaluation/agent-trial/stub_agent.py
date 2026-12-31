#!/usr/bin/env python3
"""A stand-in agent for checking the harness without a model.

`good` copies the reference solution into the current folder; `bad` writes a program
that runs cleanly and answers wrongly.
"""

import argparse
import json
import shutil
from pathlib import Path

WRONG = {
    "guion": {
        "guion.toml": '[project]\nname = "wrong"\nversion = "0.1.0"\nentry = "src/main.gu"\n',
        "src/main.gu": 'fn main() -> Int:\n    print("wrong")\n    return 0\n',
    },
    "python": {"main.py": 'print("wrong")\n'},
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--task-dir", type=Path, required=True)
    parser.add_argument("--language", choices=("guion", "python"), required=True)
    parser.add_argument("--mode", choices=("good", "bad"), default="good")
    args = parser.parse_args()
    if args.mode == "good":
        source = args.task_dir / "reference" / args.language
        shutil.copytree(source, ".", dirs_exist_ok=True, ignore=shutil.ignore_patterns(".guion", "__pycache__"))
    else:
        for name, text in WRONG[args.language].items():
            Path(name).parent.mkdir(parents=True, exist_ok=True)
            Path(name).write_text(text, encoding="utf-8")
    print(json.dumps({"type": "result", "subtype": "success", "stub": True, "num_turns": 0, "total_cost_usd": 0, "duration_ms": 0,
                      "usage": {"input_tokens": 0, "output_tokens": 0}}))


if __name__ == "__main__":
    main()
