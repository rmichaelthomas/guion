"""Machine-code coverage kit: which patterns from known issues 22, 48, 49 and 50 (and the other
rejection reasons) run as machine code today, and what each costs against the interpreter.

Usage: python3 run.py [--trials N] [--no-build] [--output results_baseline.json]

Three parts.

1. Coverage. For each program in PROGRAMS, `guion inspect --speed --json` is run and, for every
   function the program defines at top level, the file records whether it has machine code
   (`runs_as`), the `reason_code`, and the source line of the blocking instruction. Functions
   named `control_*` are patterns the known issues say already work; they are the control.
   The deep_recursion project is built to an artifact first because the call depth limit is
   read from the artifact's build metadata, not from the project, by `inspect --speed`.
   A function that has machine code can still hand an instruction back to the interpreter
   while it runs. `guion run --json` counts those, and `left_machine_code` lists them for each
   program and workload (function, line, operation, count): a pattern runs as machine code
   when its function has machine code and the list does not name it.
2. The programs in lifted/ (the two language limits of issue 22, refused when the kit was
   written) and bugs/ (a defect the kit found) are run on both tiers; the error code, if any,
   and the output are recorded. `--lifted-only` runs just this part.
3. Timing. Each program in workloads/ does its work in Guion code (not in a Rust kernel). It is
   run with `guion run --no-cache` on both tiers, TRIALS times each, with the lanes in a shuffled
   order (seed 2026). The report gives the median wall time of the TRIALS runs (and the minimum),
   in seconds, and the same for an empty program as the startup cost of each tier. Outputs must
   be equal across tiers or the run stops.

Tiers: the CLI has no switch for the interpreter alone. `guion run --record TAPE` runs on the
bytecode VM only (Runtime::with_tape turns machine code off), so the interpreter lane is
`guion run --no-cache --record <fresh tape> file`. The tape records host calls only; none of the
workloads make any, and the empty program measures the tape's own cost. `parallel_map` would be
limited to one worker in that mode, so no workload uses it (crates/runtime/tests/... and the
closures kit cover it).
"""

import argparse
import json
import os
import platform
import random
import re
import statistics
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
GUION = os.path.join(ROOT, "target", "release", "guion")

PROGRAMS = [
    ("issue22_function_values.gu", "22"),
    ("issue48_arrays.gu", "48"),
    ("issue49_records.gu", "49"),
    ("issue50_lists.gu", "50"),
    ("other_reasons.gu", "other"),
]

# name -> (workload file, the functions that carry the pattern, known issue / reason)
WORKLOADS = {
    "sort_by_int_key over records with a Text field": ("sort_text_records.gu", ["work"], "49"),
    "filter/map/fold over records with a Text field":
        ("map_filter_fold_text_records.gu", ["work"], "49"),
    "== on records with a Text field": ("text_record_equality.gu", ["same_count"], "49"),
    "map whose function returns records": ("map_returns_records.gu", ["work"], "49"),
    "comparator sort_by over records": ("comparator_sort_records.gu", ["work"], "49"),
    "fold with a record accumulator": ("fold_record_accumulator.gu", ["work"], "49"),
    "closure that captures a list": ("closure_captures_list.gu", ["work"], "49/50"),
    "200,000 array_add_scalar + array_sum on a 16-element array":
        ("small_array_ops_loop.gu", ["work"], "48"),
    "200,000 in-place array_add_scalar/array_mul_scalar updates of a 16-element array":
        ("array_update_in_place_loop.gu", ["work"], "48"),
    "function that returns a parameter list": ("returns_parameter_list.gu", ["same"], "22/50"),
    "for x in xs loop that pushes to a list": ("for_loop_pushes.gu", ["doubled"], "50"),
    "sort_by_int_key over a list of lists":
        ("sort_lists_of_lists_by_int_key.gu", ["work"], "22/50"),
    "list of Int rows kept live across a loop": ("rows_live_in_loop.gu", ["work"], "50"),
    "unwrap of an Option that holds a list": ("unwrap_option_list.gu", ["work"], "22"),
    "sort_by over List[Text]": ("sort_text_by_comparator.gu", ["work"], "22"),
    "text_append_to_local": ("text_append_to_local.gu", ["build"], "other"),
    "record_list_field_read": ("record_list_field_read.gu", ["total"], "other"),
    "native_loop_value_arena_retention": ("loop_arena_retention.gu", ["build"], "other"),
    "list parameter updated through a second name": ("second_name_update.gu", ["work"], "50"),
    "list_insert and list_remove on a list of records":
        ("record_list_insert_remove.gu", ["work"], "50"),
    "List[Text] built with list_push (control: machine code)":
        ("list_text_pushes.gu", ["build"], "50"),
    "recursive_function at call depth limit 128 (control: machine code)":
        ("recursive_function.gu", ["fib"], "other"),
}


def run(command, cwd=None):
    start = time.perf_counter()
    done = subprocess.run(command, cwd=cwd, capture_output=True, text=True)
    return time.perf_counter() - start, done


def top_level_functions(path):
    with open(path) as handle:
        return re.findall(r"^fn (\w+)", handle.read(), flags=re.M)


def speed_rows(target):
    done = subprocess.run([GUION, "inspect", "--speed", "--json", target],
                          capture_output=True, text=True, cwd=HERE)
    data = json.loads(done.stdout)
    if "diagnostic" in data:
        raise SystemExit(f"{target}: {data['diagnostic']}")
    return {row["function"]: row for row in data["functions"]}


def left_machine_code(path):
    """Where machine code handed an instruction back to the interpreter in a run of `path`."""
    done = subprocess.run([GUION, "run", "--json", "--no-cache", path],
                          capture_output=True, text=True, cwd=HERE)
    try:
        backend = json.loads(done.stdout).get("native_backend") or {}
    except json.JSONDecodeError:
        return None
    return [{"function": site["function"], "line": site["line"],
             "operation": site["operation"], "count": site["count"]}
            for site in backend.get("deoptimization_sites", [])]


def coverage(path, issue):
    names = top_level_functions(os.path.join(HERE, path))
    rows = speed_rows(path)
    out = []
    for name in names:
        row = rows[name]
        out.append({
            "function": name,
            "issue": issue,
            "control": name.startswith("control_"),
            "machine_code": row["runs_as"] == "machine code",
            "reason_code": row["reason_code"],
            "blocking_line": row["blocking_line"],
        })
    return out


def error_code(text):
    found = re.search(r"\b([ER]_[A-Z_]+)\b", text)
    return found.group(1) if found else None


def interpreter_command(source, tape_dir):
    return [GUION, "run", "--no-cache", "--record",
            os.path.join(tape_dir, f"tape-{random.random()}"), source]


def lifted_programs(scratch):
    rows = []
    for folder in ("lifted", "bugs"):
        for name in sorted(os.listdir(os.path.join(HERE, folder))):
            path = os.path.join(folder, name)
            _, native = run([GUION, "run", "--no-cache", path], HERE)
            _, vm = run(interpreter_command(path, scratch), HERE)
            rows.append({"program": path, "tier_default_code": error_code(native.stderr),
                         "tier_default_exit": native.returncode,
                         "interpreter_code": error_code(vm.stderr),
                         "interpreter_exit": vm.returncode,
                         "same_output": native.stdout == vm.stdout,
                         "output": native.stdout,
                         "message": native.stderr.strip().splitlines()[0]
                         if native.stderr.strip() else ""})
    return rows


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--trials", type=int, default=5)
    parser.add_argument("--no-build", action="store_true")
    parser.add_argument("--lifted-only", action="store_true",
                        help="run only part 2 (lifted/ and bugs/) and write results_lifted.json")
    parser.add_argument("--output", default=os.path.join(HERE, "results_baseline.json"))
    parser.add_argument("--stage", default="S0 baseline",
                        help="label written to the results file (S2 uses results_s2.json)")
    args = parser.parse_args()
    if not args.no_build:
        subprocess.run(["cargo", "build", "--release", "-p", "guion-cli"], cwd=ROOT, check=True)
    scratch = tempfile.mkdtemp(prefix="machine-code-coverage-")

    if args.lifted_only:
        report = {"schema": "guion-machine-code-coverage/lifted/v1",
                  "guion": subprocess.run([GUION, "--version"], capture_output=True, text=True)
                  .stdout.strip(), "programs": lifted_programs(scratch)}
        with open(os.path.join(HERE, "results_lifted.json"), "w") as handle:
            json.dump(report, handle, indent=2)
            handle.write("\n")
        for row in report["programs"]:
            print(row["program"], row["tier_default_code"] or "ok", row["interpreter_code"] or "ok",
                  "same output" if row["same_output"] else "DIFFERENT")
        return

    # 1. coverage
    functions = []
    program_outputs = {}
    for path, issue in PROGRAMS:
        functions += [dict(row, program=path) for row in coverage(path, issue)]
        _, native = run([GUION, "run", "--no-cache", path], HERE)
        _, vm = run(interpreter_command(path, scratch), HERE)
        program_outputs[path] = {"same_output_on_both_tiers": native.stdout == vm.stdout,
                                 "native_exit": native.returncode, "vm_exit": vm.returncode,
                                 "left_machine_code": left_machine_code(path)}
    artifact = os.path.join(scratch, "deep_recursion.gnx")
    subprocess.run([GUION, "build", ".", "-o", artifact], cwd=os.path.join(HERE, "deep_recursion"),
                   check=True, capture_output=True)
    rows = speed_rows(artifact)
    functions.append({"program": "deep_recursion/main.gu (call_depth_limit = 1000, built)",
                      "function": "fib", "issue": "other", "control": False,
                      "machine_code": rows["fib"]["runs_as"] == "machine code",
                      "reason_code": rows["fib"]["reason_code"],
                      "blocking_line": rows["fib"]["blocking_line"]})

    # 2. language limits that were lifted, and bugs found
    refused = lifted_programs(scratch)

    # 3. timing
    workloads = {}
    hello = os.path.join(scratch, "empty.gu")
    with open(hello, "w") as handle:
        handle.write("fn main() -> Unit:\n    print(1)\n")
    lanes = {}
    for label, (path, targets, issue) in WORKLOADS.items():
        source = os.path.join("workloads", path)
        status = speed_rows(source)
        workloads[label] = {
            "file": source, "issue": issue,
            "functions": {t: {"machine_code": status[t]["runs_as"] == "machine code",
                              "reason_code": status[t]["reason_code"]} for t in targets},
            "left_machine_code": left_machine_code(source),
            "samples_seconds": {"machine_code_tier": [], "interpreter_tier": []},
        }
        lanes[label] = source
    startup = {"machine_code_tier": [], "interpreter_tier": []}
    deep = {"limit_1000": []}
    rng = random.Random(2026)
    for trial in range(args.trials):
        jobs = [(label, tier) for label in lanes for tier in startup] + \
               [("__startup__", tier) for tier in startup] + [("__deep__", "limit_1000")]
        rng.shuffle(jobs)
        outputs = {}
        for label, tier in jobs:
            if label == "__deep__":
                elapsed, done = run([GUION, "run", "--no-cache", "."],
                                    os.path.join(HERE, "deep_recursion"))
                deep["limit_1000"].append(elapsed)
                outputs[(label, tier)] = done.stdout
                continue
            source = hello if label == "__startup__" else os.path.join(HERE, lanes[label])
            command = ([GUION, "run", "--no-cache", source] if tier == "machine_code_tier"
                       else interpreter_command(source, scratch))
            elapsed, done = run(command, HERE)
            if done.returncode != 0:
                raise SystemExit(f"{label} {tier}: {done.stderr}")
            if label == "__startup__":
                startup[tier].append(elapsed)
            else:
                workloads[label]["samples_seconds"][tier].append(elapsed)
            outputs[(label, tier)] = done.stdout
        for label in lanes:
            if outputs[(label, "machine_code_tier")] != outputs[(label, "interpreter_tier")]:
                raise SystemExit(f"output differs between tiers for {label}")
        if outputs[("__deep__", "limit_1000")] != outputs[("recursive_function at call depth "
                "limit 128 (control: machine code)", "machine_code_tier")]:
            raise SystemExit("deep_recursion output differs")
        print(f"trial {trial + 1}/{args.trials} done", file=sys.stderr)

    for entry in workloads.values():
        s = entry["samples_seconds"]
        entry["median_seconds"] = {tier: statistics.median(v) for tier, v in s.items()}
        entry["min_seconds"] = {tier: min(v) for tier, v in s.items()}
        entry["interpreter_over_machine_code"] = (
            entry["median_seconds"]["interpreter_tier"]
            / entry["median_seconds"]["machine_code_tier"])
    report = {
        "schema": "guion-machine-code-coverage/v1",
        "stage": args.stage,
        "trials": args.trials,
        "statistic": f"median of {args.trials} wall-clock runs of `guion run --no-cache`; "
                     "min also given",
        "machine": {"platform": platform.platform(), "machine": platform.machine(),
                    "memory_bytes": int(subprocess.run(["sysctl", "-n", "hw.memsize"],
                                                       capture_output=True, text=True).stdout)},
        "guion": subprocess.run([GUION, "--version"], capture_output=True, text=True)
        .stdout.strip(),
        "interpreter_lane": "guion run --no-cache --record TAPE (bytecode VM only; the CLI has "
                            "no other switch)",
        "program_runs": program_outputs,
        "functions": functions,
        "refused_today": refused,
        "startup_seconds": {tier: {"median": statistics.median(v), "samples": v}
                            for tier, v in startup.items()},
        "workloads": workloads,
        "recursive_function_at_limit_1000": {
            "median_seconds": statistics.median(deep["limit_1000"]),
            "samples_seconds": deep["limit_1000"]},
    }
    with open(args.output, "w") as handle:
        json.dump(report, handle, indent=2)
        handle.write("\n")
    print(f"startup: {report['startup_seconds']['machine_code_tier']['median']:.3f}s machine, "
          f"{report['startup_seconds']['interpreter_tier']['median']:.3f}s interpreter")
    for label, entry in workloads.items():
        m = entry["median_seconds"]
        print(f"{label:<66} {m['machine_code_tier']:.3f}s  {m['interpreter_tier']:.3f}s  "
              f"x{entry['interpreter_over_machine_code']:.2f}")


if __name__ == "__main__":
    main()
