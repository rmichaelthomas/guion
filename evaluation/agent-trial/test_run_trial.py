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


def sample(name):
    """A trimmed capture of one real run: write hello.txt, `command -v guion`, a failing `guion check`."""
    return run_trial.parse_events((Path(__file__).parent / "samples" / f"{name}.jsonl").read_bytes())


class OtherAgents(unittest.TestCase):
    def test_reads_codex_output(self):
        measured, events = run_trial.read_output("codex", sample("codex"))
        self.assertEqual(
            measured["tokens"], {"input": 12581, "output": 237, "cache_read": 49447, "cache_creation": 0}
        )
        # pwd, printf, command -v, guion check, and the closing message.
        self.assertEqual((measured["turns"], measured["end"], measured["cost_usd"]), (5, "success", None))
        self.assertEqual((measured["model_requests"], measured["duration_ms"]), (None, None))
        transcript = run_trial.read_transcript(events, ["agent-trial"])
        self.assertTrue(transcript["available"])
        self.assertEqual(len(transcript["errors"]), 1)
        self.assertIn("error[E_TYPE_RETURN]", transcript["errors"][0])
        self.assertEqual(transcript["tainted"], [])

    def test_reads_opencode_output(self):
        measured, events = run_trial.read_output("opencode", sample("opencode"))
        self.assertEqual(
            measured["tokens"],
            {"input": 8607, "output": 247 + 98, "cache_read": 15616, "cache_creation": 0},
        )
        self.assertEqual((measured["turns"], measured["model_requests"], measured["reasoning_tokens"]), (4, 4, 98))
        self.assertEqual((measured["end"], measured["cost_usd"], measured["duration_ms"]), ("success", 0, None))
        transcript = run_trial.read_transcript(events, ["agent-trial"])
        self.assertIn("error[E_TYPE_RETURN]", transcript["errors"][0])
        self.assertEqual(len(transcript["errors"]), 1)

    def test_a_run_cut_short_has_no_totals(self):
        for agent in ("codex", "opencode"):
            measured, events = run_trial.read_output(agent, sample(agent)[:-1])
            self.assertEqual((measured["turns"], measured["tokens"], measured["end"]), (None, None, "no result"))
            self.assertTrue(events)
        failed = {"type": "turn.failed", "error": {"message": "usage limit reached"}}
        self.assertEqual(run_trial.read_output("codex", [failed])[0]["end"], "error: usage limit reached")

    def test_sees_python_inside_the_shell_codex_wraps_around_a_command(self):
        item = {"id": "item_1", "type": "command_execution", "command": "/bin/zsh -c 'python3 x.py'"}
        _, events = run_trial.read_output("codex", [{"type": "item.completed", "item": item}])
        self.assertEqual(run_trial.read_transcript(events, [])["python_calls"], 1)

    def test_leaves_out_the_model_flag_when_no_model_is_named(self):
        values = {"model": None, "prompt": "do it"}
        command = run_trial.agent_command(run_trial.CODEX_CMD, values)
        self.assertNotIn("--model", command)
        self.assertEqual(command[-1], "do it")
        command = run_trial.agent_command(run_trial.CODEX_CMD, {**values, "model": "m"})
        self.assertEqual(command[-3:], ["--model", "m", "do it"])

    def test_gives_the_other_tools_an_empty_settings_folder(self):
        env = {"HOME": "/home/someone", "OLDPWD": "/elsewhere", "CODEX_HOME": "/nowhere"}
        with run_trial.agent_home("codex", env, Path("/tmp/work")) as own:
            self.assertNotEqual(own["CODEX_HOME"], "/nowhere")
            self.assertEqual((own["PWD"], "OLDPWD" in own), ("/tmp/work", False))
        with run_trial.agent_home("opencode", env, Path("/tmp/work")) as own:
            self.assertNotEqual(own["HOME"], "/home/someone")
            config = Path(own["HOME"], ".config", "opencode", "opencode.json")
            self.assertIn("websearch", config.read_text(encoding="utf-8"))
        self.assertFalse(config.exists())
        with run_trial.agent_home("claude", env, Path("/tmp/work")) as own:
            self.assertEqual(own, env)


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


class Segments(unittest.TestCase):
    def test_a_run_woken_again_adds_its_segments(self):
        events = [
            {"type": "result", "num_turns": 15, "duration_ms": 100, "total_cost_usd": 0.4,
             "usage": {"input_tokens": 10, "output_tokens": 20, "cache_read_input_tokens": 300}},
            {"type": "result", "subtype": "success", "num_turns": 2, "duration_ms": 5, "total_cost_usd": 0.5,
             "usage": {"input_tokens": 1, "output_tokens": 2, "cache_read_input_tokens": 30}},
        ]
        got = run_trial.metrics(events)
        self.assertEqual(got["turns"], 17)
        self.assertEqual(got["tokens"], {"input": 11, "output": 22, "cache_read": 330, "cache_creation": None})
        self.assertEqual(got["cost_usd"], 0.5)
        self.assertEqual(got["duration_ms"], 105)
        self.assertEqual(got["end"], "success")


if __name__ == "__main__":
    unittest.main()
