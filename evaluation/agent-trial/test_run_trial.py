"""Self-test of the harness's own reading of output; runs no agent.

    python3 evaluation/agent-trial/test_run_trial.py
"""

import os
import stat
import tempfile
import unittest
from pathlib import Path

import run_trial


class Diagnostics(unittest.TestCase):
    def test_reads_compiler_and_runtime_diagnostics(self):
        text = (
            "src/main.gu:48:24: error[E_TYPE_FIELD]: field access requires a record value\n"
            "error[E_SYNTAX]: expected an expression\n"
            "R_RESULT_UNWRAP: unwrap of Err\n"
        )
        codes = [run_trial.DIAGNOSTIC.search(line) for line in run_trial.diagnostics(text)]
        self.assertEqual(
            [m.group(1) or m.group(2) for m in codes],
            ["E_TYPE_FIELD", "E_SYNTAX", "R_RESULT_UNWRAP"],
        )

    def test_passes_over_json_that_mentions_a_diagnostic(self):
        blob = '{"builtins":[],"functions":[{"summary":"fails with error[E_JSON_TYPE]"}]}\n'
        self.assertEqual(run_trial.diagnostics(blob), [])
        self.assertEqual(run_trial.diagnostics('  "message": "error[E_X]: no"\n'), [])


class OldBinary(unittest.TestCase):
    def test_names_the_commands_a_binary_lacks(self):
        with tempfile.TemporaryDirectory() as folder:
            old = Path(folder) / "guion"
            old.write_text('#!/bin/sh\n[ "$2" = "std:text" ]\n')
            os.chmod(old, os.stat(old).st_mode | stat.S_IXUSR)
            self.assertEqual(
                run_trial.missing_commands(old, "core"),
                ["guion doc --list", "guion doc json_parse", "guion doc --search trim"],
            )
            self.assertEqual(run_trial.missing_commands(old, "full"), [])


if __name__ == "__main__":
    unittest.main()
