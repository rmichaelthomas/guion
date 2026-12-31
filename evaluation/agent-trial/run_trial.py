#!/usr/bin/env python3
"""Run the agent trial: the same tasks done by a fresh agent in Guion and in Python.

Standard library only. See README.md for what is measured and what is not.
"""

import argparse
import contextlib
import datetime
import http.client
import http.server
import json
import os
import re
import shlex
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
import urllib.parse
from pathlib import Path

ROOT = Path(__file__).resolve().parent
REPO = ROOT.parent.parent
TASKS = ROOT / "tasks"
GUION_DEFAULT = Path("/Users/rmichaelthomas/guion/target/release/guion")
LANGUAGES = ("guion", "python")
CASE_TIMEOUT = 30
# uv may have to fetch packages the first time a script names them.
PYTHON_CASE_TIMEOUT = 180
TOOLS = "Bash,Read,Edit,Write,Glob,Grep"

PROMPT = (
    "Read brief.md and HOW-TO-RUN.md in the current folder, then write the program the brief asks for. "
    "Sample cases are in public/. Work only inside the current folder. "
    "Stop when the program is complete and you have tried it on the samples."
)

CLAUDE_CMD = (
    "claude -p {prompt} --model {model} --output-format stream-json --verbose "
    "--max-turns {max_turns} --safe-mode --strict-mcp-config --no-session-persistence "
    f"--permission-mode acceptEdits --permission-prompts none --tools {TOOLS} --allowedTools {TOOLS}"
)

# What HOW-TO-RUN.md says about the file copied in as GUION-REFERENCE.md, by --reference.
REFERENCES = {
    "core": (
        "guion-core.md",
        """`GUION-REFERENCE.md`
in this folder is the core language reference: read it. `guion doc --search WORD`
finds a name across every module and built-in, `guion doc std:MODULE` prints one module's
functions and records, and `guion doc NAME` prints one function, record or enum. The
reference already lists the modules; `guion doc --list` is the long full list.""",
    ),
    "full": (
        "guion-reference.md",
        """`GUION-REFERENCE.md`
in this folder is the language reference (it is long; search it). `guion doc std:MODULE`
prints one standard-library module's functions and records.""",
    ),
}

HOW_TO_RUN = {
    "guion": """# How your program is run

You are writing it in Guion. The `guion` command is on your PATH. {reference_note}

    guion new DIR        # creates a project; DIR must not exist yet
    guion check .        # compile and report problems
    guion run . ARGS     # run; arguments follow the project path, with no `--`
    guion test           # run the test_* functions

Your solution is a Guion project at the root of this folder: `guion.toml` and
`src/main.gu` (and any other `.gu` files). It is checked by copying it into a fresh
folder, adding the case's input files there, and running, from that folder:

    guion run --no-prompt {grants}. ARGS

The program may read and write files under that folder.{grant_note}
Programs may not start other processes. The solution must be Guion source.
""",
    "python": """# How your program is run

You are writing it in Python. `python3` and `uv` are available, and you may install
packages with uv.

Your solution is `main.py` at the root of this folder (plus any files it imports). It is
checked by copying this folder into a fresh one, adding the case's input files there, and
running, from that folder:

    python3 main.py ARGS

If you need packages, either declare them as inline script metadata (`# /// script`) at
the top of `main.py`, which is then run with `uv run --script main.py`, or create
`.venv` in this folder, whose Python is then used.
""",
}


def load_tasks(selected):
    tasks = []
    for folder in sorted(TASKS.iterdir()):
        if not (folder / "task.json").exists():
            continue
        task = json.loads((folder / "task.json").read_text(encoding="utf-8"))
        task["dir"] = folder
        tasks.append(task)
    if selected:
        chosen = []
        for name in selected:
            matches = [t for t in tasks if t["id"] == name or t["id"].startswith(name + "-")]
            if len(matches) != 1:
                sys.exit(f"unknown task: {name}")
            chosen.append(matches[0])
        return chosen
    return tasks


def cases_in(folder):
    return sorted(p for p in folder.iterdir() if (p / "case.json").exists()) if folder.exists() else []


def free_port():
    with socket.socket() as handle:
        handle.bind(("127.0.0.1", 0))
        return handle.getsockname()[1]


@contextlib.contextmanager
def fixture_server(case):
    """The paged JSON API some tasks call, served from the case's server/items.json."""
    data = json.loads((case / "server" / "items.json").read_text(encoding="utf-8"))
    size, items = data["page_size"], data["items"]

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            url = urllib.parse.urlsplit(self.path)
            if url.path != "/items":
                self.send_error(404)
                return
            page = int(urllib.parse.parse_qs(url.query).get("page", ["1"])[0])
            rows = items[(page - 1) * size : page * size]
            following = page + 1 if page * size < len(items) else None
            body = json.dumps({"items": rows, "next_page": following}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        yield f"http://127.0.0.1:{server.server_address[1]}"
    finally:
        server.shutdown()
        server.server_close()


def kill_group(process):
    with contextlib.suppress(ProcessLookupError, PermissionError):
        os.killpg(process.pid, signal.SIGKILL)


def run_bounded(command, cwd, timeout, env=None):
    """Run a command in its own process group and kill the whole group when it ends."""
    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        try:
            process = subprocess.Popen(
                command, cwd=cwd, env=env, stdin=subprocess.DEVNULL, stdout=out, stderr=err, start_new_session=True
            )
        except OSError as problem:
            return 127, b"", str(problem).encode(), False
        timed_out = False
        try:
            process.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            timed_out = True
        finally:
            kill_group(process)
            process.wait()
        out.seek(0)
        err.seek(0)
        return process.returncode, out.read(16_000_000), err.read(2_000_000), timed_out


def python_command(folder, script):
    venv = folder / ".venv" / "bin" / "python"
    if venv.exists():
        return [str(venv), str(script)]
    if (folder / "pyproject.toml").exists():
        return ["uv", "run", "--quiet", "--project", str(folder), "python", str(script)]
    if "# /// script" in script.read_text(encoding="utf-8", errors="replace"):
        return ["uv", "run", "--quiet", "--script", str(script)]
    return [sys.executable, str(script)]


def program_command(language, folder, args, grants, guion):
    if language == "guion":
        return [str(guion), "run", "--no-prompt", *grants, str(folder), *args]
    return python_command(folder, folder / "main.py") + args


def stage(workdir, case, language):
    """A fresh folder: the agent's program, then the case's inputs."""
    folder = Path(tempfile.mkdtemp(prefix="trial-case-"))
    skip = shutil.ignore_patterns("public", ".venv", ".guion", "__pycache__", ".git", "brief.md", "HOW-TO-RUN.md", "GUION-REFERENCE.md")
    shutil.copytree(workdir, folder, dirs_exist_ok=True, ignore=skip, symlinks=True)
    spec = json.loads((case / "case.json").read_text(encoding="utf-8"))
    # An output the agent left behind must not pass for one the program wrote.
    stale = [p.relative_to(case / "expected") for p in (case / "expected").rglob("*") if p.is_file()]
    for name in [*map(str, stale), *spec.get("outputs", []), *spec.get("artifacts", [])]:
        (folder / name).unlink(missing_ok=True)
    if (case / "in").exists():
        shutil.copytree(case / "in", folder, dirs_exist_ok=True)
    venv = workdir / ".venv"
    if language == "python" and venv.exists():
        (folder / ".venv").symlink_to(venv)
    return folder, spec


def grants_for(task, port):
    grants = []
    wanted = task.get("grants", {})
    for host in wanted.get("http_hosts", []):
        grants += ["--allow-http-host", host]
    if wanted.get("bind"):
        grants += ["--allow-bind", f"127.0.0.1:{port}"]
    return grants


def ask(port, request):
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
    try:
        body = request.get("body")
        headers = {"Content-Type": "application/json"} if body is not None else {}
        connection.request(request["method"], request["path"], body=body, headers=headers)
        response = connection.getresponse()
        data = response.read(1_000_000)
        try:
            parsed = json.loads(data)
        except ValueError:
            parsed = data.decode("utf-8", "replace")
        return {"status": response.status, "body": parsed}
    except (OSError, http.client.HTTPException) as problem:
        return {"status": None, "body": f"{type(problem).__name__}: {problem}"}
    finally:
        connection.close()


def serve_and_ask(command, folder, port, requests, timeout, env):
    """Start the service under test, send each request, then stop it."""
    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        process = subprocess.Popen(
            command, cwd=folder, env=env, stdin=subprocess.DEVNULL, stdout=out, stderr=err, start_new_session=True
        )
        try:
            deadline = time.monotonic() + timeout
            listening = False
            while time.monotonic() < deadline and process.poll() is None:
                with contextlib.suppress(OSError), socket.create_connection(("127.0.0.1", port), 0.2):
                    listening = True
                    break
                time.sleep(0.1)
            answers = [ask(port, r) for r in requests] if listening else None
        finally:
            kill_group(process)
            process.wait()
        err.seek(0)
        return answers, err.read(100_000).decode("utf-8", "replace")


def run_case(task, language, workdir, case, guion, env, describe=False):
    """Run one case. Returns (failure text or None, produced outputs)."""
    folder, spec = stage(workdir, case, language)
    timeout = CASE_TIMEOUT if language == "guion" else PYTHON_CASE_TIMEOUT
    try:
        if language == "python" and not (folder / "main.py").exists():
            return "no main.py", {}
        port = free_port()
        grants = grants_for(task, port)
        server = fixture_server(case) if spec.get("fixture") == "paged" else contextlib.nullcontext("")
        with server as base_url:
            args = [a.replace("{port}", str(port)).replace("{base_url}", base_url) for a in spec["args"]]
            command = program_command(language, folder, args, grants, guion)
            if "requests" in spec:
                answers, stderr = serve_and_ask(command, folder, port, spec["requests"], timeout, env)
                if answers is None:
                    return f"service did not listen: {stderr.strip()[-800:]}", {}
                produced = {"responses.json": (json.dumps(answers, indent=1, ensure_ascii=False) + "\n").encode()}
                if describe:
                    return None, produced
                expected = json.loads((case / "expected" / "responses.json").read_text(encoding="utf-8"))
                wrong = [
                    f"{r['method']} {r['path']}: got {json.dumps(got)[:200]}"
                    for r, got, want in zip(spec["requests"], answers, expected)
                    if got != want
                ]
                if wrong:
                    return "; ".join(wrong) + (f" | stderr: {stderr.strip()[-500:]}" if stderr.strip() else ""), produced
                return None, produced
            code, stdout, stderr, timed_out = run_bounded(command, folder, timeout, env)
        if timed_out:
            return f"timed out after {timeout}s", {}
        tail = stderr.decode("utf-8", "replace").strip()[-800:]
        if code != spec.get("exit", 0):
            return f"exit status {code}, expected {spec.get('exit', 0)}: {tail or stdout.decode('utf-8', 'replace')[-400:]}", {}
        produced = {"stdout.txt": stdout}
        for name in spec.get("outputs", []):
            if not (folder / name).is_file():
                return f"did not write {name}: {tail}", produced
            produced[name] = (folder / name).read_bytes()
        checker = task["dir"] / "hidden" / "check.py"
        if describe:
            if checker.exists():
                status, out, err, _ = run_checker(checker, ["describe", str(folder)])
                if status != 0:
                    return f"check.py describe failed: {err.decode()[-800:]}", produced
                produced["artifact.json"] = out
            return None, produced
        for name, data in produced.items():
            want = (case / "expected" / name).read_bytes()
            if data != want:
                return f"{name} differs: got {data[:300]!r}, expected {want[:300]!r}", produced
        if checker.exists():
            status, out, err, _ = run_checker(checker, ["verify", str(folder), str(case / "expected")])
            if status != 0:
                return (out + err).decode("utf-8", "replace").strip()[-800:], produced
        return None, produced
    finally:
        shutil.rmtree(folder, ignore_errors=True)


def run_checker(checker, args):
    return run_bounded(python_command(checker.parent, checker) + args, checker.parent, PYTHON_CASE_TIMEOUT)


def lane_violations(workdir):
    """Ways a Guion solution could lean on something other than Guion."""
    manifest = workdir / "guion.toml"
    if not manifest.exists():
        return ["no guion.toml at the root of the working folder"]
    try:
        data = tomllib.loads(manifest.read_text(encoding="utf-8"))
    except (tomllib.TOMLDecodeError, UnicodeDecodeError) as problem:
        return [f"guion.toml does not parse: {problem}"]
    found = []
    if "process" in data:
        found.append("guion.toml grants process commands")
    entry = data.get("project", {}).get("entry", "src/main.gu")
    if not entry.endswith(".gu") or not (workdir / entry).is_file():
        found.append(f"entry is not Guion source: {entry}")
    if "python" in data:
        found.append("guion.toml configures Python")
    return found


def py_files(workdir):
    return sorted(
        str(p.relative_to(workdir))
        for p in workdir.rglob("*.py")
        if not {".venv", "public", ".guion"} & set(p.relative_to(workdir).parts)
    )


# A diagnostic starts its line, or follows its `file:line:column:`. Neither holds a `{` or a `"`, so
# a line of JSON from `guion inspect` or `guion doc` that mentions `error[...]` is not one.
DIAGNOSTIC = re.compile(r'^[^\n{"]*?\berror\[([ER]_[A-Z0-9_]+)\][^\n]*|^([ER]_[A-Z0-9_]+):[^\n]*', re.MULTILINE)


def diagnostics(text):
    return [match.group(0).strip()[:400] for match in DIAGNOSTIC.finditer(text)]


def parse_events(stdout):
    """Events from either `--output-format json` or `stream-json` output."""
    text = stdout.decode("utf-8", "replace").strip()
    if not text:
        return []
    try:
        whole = json.loads(text)
        return whole if isinstance(whole, list) else [whole]
    except ValueError:
        events = []
        for line in text.splitlines():
            with contextlib.suppress(ValueError):
                events.append(json.loads(line))
        return [e for e in events if isinstance(e, dict)]


def read_transcript(events, forbidden):
    """Tool calls in order: diagnostics from guion commands, Python use, and peeking."""
    commands, errors, tainted, python_calls = {}, [], [], 0
    seen_tool = False
    for event in events:
        message = event.get("message")
        if not isinstance(message, dict) or not isinstance(message.get("content"), list):
            continue
        for block in message["content"]:
            if not isinstance(block, dict):
                continue
            if block.get("type") == "tool_use":
                seen_tool = True
                given = json.dumps(block.get("input", {}), ensure_ascii=False)
                tainted += [f"{block.get('name')}: {given[:300]}" for marker in forbidden if marker in given]
                command = block.get("input", {}).get("command", "")
                commands[block.get("id")] = command
                if re.search(r"(^|[;&|\s])(python3?|uv)\s", command):
                    python_calls += 1
            elif block.get("type") == "tool_result":
                command = commands.get(block.get("tool_use_id"), "")
                content = block.get("content", "")
                if isinstance(content, list):
                    content = "\n".join(c.get("text", "") for c in content if isinstance(c, dict))
                content = str(content)
                # A search from higher up can turn up the solutions without naming them.
                if "agent-trial/tasks/" in content:
                    tainted.append(f"output showed the trial's task folders: {command[:300]}")
                if re.search(r"\bguion\s+(check|run|test|build|lint|fmt)\b", command):
                    errors += diagnostics(content)
    return {"available": seen_tool, "errors": errors, "tainted": tainted, "python_calls": python_calls}


def metrics(events):
    result = next((e for e in reversed(events) if e.get("type") == "result"), None)
    if result is None:
        return {"turns": None, "tokens": None, "cost_usd": None, "duration_ms": None, "end": "no result"}
    usage = result.get("usage") or {}
    tokens = {
        "input": usage.get("input_tokens"),
        "output": usage.get("output_tokens"),
        "cache_read": usage.get("cache_read_input_tokens"),
        "cache_creation": usage.get("cache_creation_input_tokens"),
    }
    return {
        "turns": result.get("num_turns"),
        "tokens": tokens,
        "cost_usd": result.get("total_cost_usd"),
        "duration_ms": result.get("duration_ms"),
        "end": result.get("subtype"),
        "stub": bool(result.get("stub")),
    }


def missing_commands(guion, reference):
    """The commands the copied note names that this binary does not have.

    A build left behind in a shared target directory answers `--version` like the current one.
    """
    wanted = [["doc", "std:text"]]
    if reference == "core":
        wanted += [["doc", "--list"], ["doc", "json_parse"], ["doc", "--search", "trim"]]
    missing = []
    for command in wanted:
        done = subprocess.run([str(guion), *command], capture_output=True, text=True, cwd=tempfile.gettempdir())
        if done.returncode != 0:
            missing.append("guion " + " ".join(command))
    return missing


def agent_environment(language, bin_dir):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("CLAUDECODE", "CLAUDE_CODE_", "CLAUDE_AGENT_"))}
    if language == "guion":
        env["PATH"] = f"{bin_dir}{os.pathsep}{env.get('PATH', '')}"
    return env


def prepare(task, language, reference):
    workdir = Path(tempfile.mkdtemp(prefix="trial-work-"))
    shutil.copy(task["dir"] / "brief.md", workdir / "brief.md")
    shutil.copytree(task["dir"] / "public", workdir / "public")
    grants = grants_for(task, "PORT")
    note = ""
    if task.get("grants", {}).get("http_hosts"):
        note += "\nIt is granted HTTP requests to 127.0.0.1."
    if task.get("grants", {}).get("bind"):
        note += "\nIt is granted listening on 127.0.0.1 at the port it is given."
    shown = "".join(g + " " for g in grants)
    text = HOW_TO_RUN[language]
    if language == "guion":
        source, reference_note = REFERENCES[reference]
        text = text.format(grants=shown, grant_note=note, reference_note=reference_note)
        shutil.copy(REPO / "docs" / "agents" / source, workdir / "GUION-REFERENCE.md")
    (workdir / "HOW-TO-RUN.md").write_text(text, encoding="utf-8")
    return workdir


def run_one(task, language, options, guion, bin_dir, out_dir, forbidden):
    record = {
        "task": task["id"],
        "language": language,
        "model": options.model,
        "reference": options.reference if language == "guion" else None,
        "stub": options.stub_mode if options.dry_run else None,
        "needs": task.get("needs", []),
    }
    if language == "guion" and task.get("guion_blocked_by"):
        record.update(passed=False, blocked_by=task["guion_blocked_by"])
        return record
    workdir = prepare(task, language, options.reference)
    try:
        if options.dry_run:
            template = f"{shlex.quote(sys.executable)} {shlex.quote(str(ROOT / 'stub_agent.py'))} --task-dir {{task_dir}} --language {{language}} --mode {options.stub_mode}"
        else:
            template = options.agent_cmd
        values = {
            "prompt": PROMPT,
            "model": options.model,
            "max_turns": str(task["max_turns"]),
            "workdir": str(workdir),
            "task_dir": str(task["dir"]),
            "language": language,
        }
        # Substitute after splitting, so a value with spaces stays one argument.
        command = [re.sub(r"\{(\w+)\}", lambda m: values.get(m.group(1), m.group(0)), part) for part in shlex.split(template)]
        env = agent_environment(language, bin_dir)
        started = time.monotonic()
        code, stdout, stderr, timed_out = run_bounded(command, workdir, options.agent_timeout, env)
        record["wall_seconds"] = round(time.monotonic() - started, 1)
        record["agent_exit"] = code
        record["agent_timed_out"] = timed_out
        record["agent_stderr"] = stderr.decode("utf-8", "replace")[-4000:]
        events = parse_events(stdout)
        raw_name = f"{task['id']}-{language}.agent.jsonl"
        (out_dir / raw_name).write_bytes(stdout)
        record["agent_output"] = raw_name
        record.update(metrics(events))
        transcript = read_transcript(events, forbidden)
        record["tainted"] = transcript["tainted"]
        record["python_calls_by_agent"] = transcript["python_calls"]
        shutil.copytree(
            workdir,
            out_dir / "workdirs" / f"{task['id']}-{language}",
            ignore=shutil.ignore_patterns(".venv", ".guion", "__pycache__", ".git", "GUION-REFERENCE.md", "public", "*.pyc"),
            symlinks=True,
        )
        if language == "guion":
            record["py_files"] = py_files(workdir)
            record["lane_violations"] = lane_violations(workdir)

        failures = {}
        cases = cases_in(task["dir"] / "hidden")
        for case in cases:
            failure, _ = run_case(task, language, workdir, case, guion, env)
            if failure:
                failures[case.name] = failure
        record["cases"] = len(cases)
        record["failed_cases"] = failures
        record["passed"] = bool(cases) and not failures and not record.get("lane_violations")

        if language == "guion":
            if transcript["available"]:
                record["guion_error_source"] = "transcript"
                record["guion_errors"] = transcript["errors"]
            else:
                _, out, err, _ = run_bounded([str(guion), "check", str(workdir)], workdir, CASE_TIMEOUT, env)
                record["guion_error_source"] = "guion check of the final folder"
                record["guion_errors"] = diagnostics((out + err).decode("utf-8", "replace"))
        return record
    finally:
        if options.keep_workdirs:
            print(f"    kept {workdir}")
        else:
            shutil.rmtree(workdir, ignore_errors=True)


def total_tokens(record):
    tokens = record.get("tokens")
    if not tokens:
        return None
    return sum(v for v in tokens.values() if v)


def shown(value):
    return "-" if value is None else str(value)


def summary(records, info):
    lines = [f"# Agent trial: {info['label']}", ""]
    if info["stub"]:
        lines += [f"**STUB RUN ({info['stub']}): no model ran. These numbers say nothing about agents.**", ""]
    lines += [f"- model: {info['model']}", f"- Guion reference copied in: {info['reference']}", f"- guion: {info['guion_version']}", f"- date: {info['date']}", ""]
    lines += [
        "| task | language | pass | hidden cases passed | turns | tokens (all kinds) | output tokens | cost USD | wall s | notes |",
        "|---|---|---|---|---|---|---|---|---|---|",
    ]
    for r in records:
        notes = []
        if r.get("blocked_by"):
            notes.append(f"blocked: {r['blocked_by']}")
        if r.get("tainted"):
            notes.append("TAINTED: looked outside the working folder")
        if r.get("lane_violations"):
            notes.append("; ".join(r["lane_violations"]))
        if r.get("py_files"):
            notes.append(f"wrote .py: {', '.join(r['py_files'])}")
        if r.get("end") not in (None, "success"):
            notes.append(f"agent ended: {r['end']}")
        if r.get("agent_timed_out"):
            notes.append("agent timed out")
        cases = r.get("cases")
        done = f"{cases - len(r['failed_cases'])}/{cases}" if cases else "-"
        lines.append(
            f"| {r['task']} | {r['language']} | {'pass' if r['passed'] else 'FAIL'} | {done} | {shown(r.get('turns'))} | "
            f"{shown(total_tokens(r))} | {shown((r.get('tokens') or {}).get('output'))} | {shown(r.get('cost_usd'))} | "
            f"{shown(r.get('wall_seconds'))} | {' / '.join(notes).replace('|', '/')} |"
        )
    lines.append("")
    for language in LANGUAGES:
        rows = [r for r in records if r["language"] == language]
        if rows:
            lines.append(f"{language}: {sum(r['passed'] for r in rows)} of {len(rows)} passed.")
    lines += ["", "## Guion failures to triage", ""]
    failing = [r for r in records if r["language"] == "guion" and not r["passed"]]
    if not failing:
        lines.append("None in this run.")
    for r in failing:
        lines += [f"### {r['task']}", ""]
        for case, why in list(r.get("failed_cases", {}).items())[:3]:
            lines.append(f"- {case}: {why[:600]}".replace("\n", " "))
        errors = r.get("guion_errors", [])
        if errors:
            lines += ["", f"Last Guion errors ({len(errors)} in all, from {r['guion_error_source']}):", "", "```"]
            lines += errors[-5:]
            lines.append("```")
        lines.append("")
    lines += ["", "## Guion errors seen, all runs", ""]
    counts = {}
    for r in records:
        for error in r.get("guion_errors", []):
            code = DIAGNOSTIC.search(error)
            key = (code.group(1) or code.group(2)) if code else error
            counts[key] = counts.get(key, 0) + 1
    lines += [f"- {code}: {n}" for code, n in sorted(counts.items(), key=lambda kv: (-kv[1], kv[0]))] or ["None."]
    return "\n".join(lines) + "\n"


def write_expected(tasks, guion):
    """Fill every case's expected/ from the Python reference solution."""
    env = agent_environment("python", guion.parent)
    for task in tasks:
        reference = task["dir"] / "reference" / "python"
        for case in cases_in(task["dir"] / "public") + cases_in(task["dir"] / "hidden"):
            (case / "expected").mkdir(exist_ok=True)
            failure, produced = run_case(task, "python", reference, case, guion, env, describe=True)
            if failure:
                sys.exit(f"{task['id']}/{case.name}: {failure}")
            shutil.rmtree(case / "expected")
            (case / "expected").mkdir()
            for name, data in produced.items():
                (case / "expected" / name).write_bytes(data)
        print(f"expected written: {task['id']}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tasks", help="comma-separated ids or numbers, default all")
    parser.add_argument("--languages", default="guion,python")
    parser.add_argument("--model", default="sonnet")
    parser.add_argument("--reference", choices=tuple(REFERENCES), default="core", help="which Guion reference the agent is given")
    parser.add_argument("--label", default="run")
    parser.add_argument("--agent-cmd", default=CLAUDE_CMD, help="command template run in the working folder")
    parser.add_argument("--agent-timeout", type=int, default=1800, help="seconds per agent run")
    parser.add_argument("--guion", help="guion binary")
    parser.add_argument("--results-dir", type=Path, default=ROOT / "results")
    parser.add_argument("--dry-run", action="store_true", help="use stub_agent.py instead of a model")
    parser.add_argument("--stub-mode", choices=("good", "bad"), default="good")
    parser.add_argument("--keep-workdirs", action="store_true")
    parser.add_argument("--write-expected", action="store_true", help="regenerate expected outputs; runs no agent")
    options = parser.parse_args()

    found = options.guion or (str(GUION_DEFAULT) if GUION_DEFAULT.exists() else shutil.which("guion"))
    if not found or not Path(found).is_file():
        sys.exit("no guion binary; pass --guion PATH")
    tasks = load_tasks([t for t in (options.tasks or "").split(",") if t])
    languages = [x for x in options.languages.split(",") if x]
    if set(languages) - set(LANGUAGES):
        sys.exit(f"languages are {', '.join(LANGUAGES)}")
    if options.dry_run:
        options.model = "stub"

    # A copy outside the repository: the agent's PATH must not lead to the reference solutions.
    bin_dir = Path(tempfile.mkdtemp(prefix="trial-bin-"))
    try:
        guion = bin_dir / "guion"
        shutil.copy2(Path(found).resolve(), guion)
        version = subprocess.run([str(guion), "--version"], capture_output=True, text=True, check=True).stdout.strip()
        if options.write_expected:
            write_expected(tasks, guion)
            return 0
        if "guion" in languages:
            missing = missing_commands(guion, options.reference)
            if missing:
                sys.exit(f"{found} is older than the note the agent is given: it lacks {', '.join(missing)}; rebuild it or pass --guion PATH")

        date = datetime.date.today().isoformat()
        out_dir = options.results_dir.resolve() / f"{date}-{options.label}"
        if out_dir.exists():
            sys.exit(f"{out_dir} exists; choose another --label")
        (out_dir / "workdirs").mkdir(parents=True)
        info = {
            "label": options.label,
            "date": date,
            "model": options.model,
            "reference": options.reference,
            "guion_version": version,
            "stub": options.stub_mode if options.dry_run else None,
        }
        # Places an agent has no reason to touch: this checkout and the one the binary came from.
        built = Path(found).resolve()
        forbidden = [str(REPO), "agent-trial"]
        if built.parent.parent.name == "target":
            forbidden.append(str(built.parents[2]) + os.sep)
        records = []
        for task in tasks:
            for language in languages:
                print(f"{task['id']} [{language}] ...", flush=True)
                record = run_one(task, language, options, guion, bin_dir, out_dir, forbidden)
                record["guion_version"] = version
                records.append(record)
                print(f"    {'pass' if record['passed'] else 'FAIL'}", flush=True)
                (out_dir / f"{task['id']}-{language}.json").write_text(
                    json.dumps(record, indent=1, ensure_ascii=False) + "\n", encoding="utf-8"
                )
                # Written after every run, so an interrupted round keeps a table.
                (out_dir / "summary.md").write_text(summary(records, info), encoding="utf-8")
        passed = sum(r["passed"] for r in records)
        print(f"{passed} of {len(records)} passed; {out_dir / 'summary.md'}")
        return 0
    finally:
        shutil.rmtree(bin_dir, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
