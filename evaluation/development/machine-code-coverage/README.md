# Machine-code coverage kit

Which patterns that known issues 22, 48, 49 and 50 (and the four other rejection reasons) list as
"runs on the interpreter" have machine code today, and what each costs against the interpreter.
This is the baseline (`results_baseline.json`, stage S0 of the closures and machine-code batch);
the same kit is re-run after the work for the after numbers.

Run it with `python3 run.py [--trials N] [--no-build]` (builds `guion` in release first unless
`--no-build`). Everything is measured on this machine (Apple M1 Pro); the guion build is
`guion 0.13.0 (artifact format 107, timezone data 2026c)`.

## What is in the kit

| Path | What |
| --- | --- |
| `issue22_function_values.gu`, `issue48_arrays.gu`, `issue49_records.gu`, `issue50_lists.gu`, `other_reasons.gu` | one small function per clause, named after the clause; `control_*` functions are patterns the known issues say already work |
| `deep_recursion/` | a project with `call_depth_limit = 1000` (the only way to get the `recursive_function` reason); built to an artifact before `inspect --speed` |
| `lifted/` | the two language limits of issue 22 (a nested `fn` calling itself, `start` with a capturing closure), refused at the baseline and lifted in stage S1; `results_lifted.json` has the run (`python3 run.py --lifted-only`) |
| `bugs/` | a defect found while building the kit |
| `workloads/` | programs whose time is in Guion code (not in a Rust kernel), timed on both tiers |
| `run.py` | records per function: machine code or not, `reason_code`, blocking line; times the workloads |

Method. `guion inspect --speed --json` gives, per function, `runs_as` and `reason_code`. The
CLI has no switch for the interpreter alone; `guion run --record TAPE` runs on the bytecode VM
only (`with_tape` turns machine code off), so the interpreter lane is
`guion run --no-cache --record <fresh tape> file`. Its own cost is nil here: startup of an
empty program is 6.5 ms on the machine-code tier and 6.9 ms on the interpreter lane. Times are
the **median of 5** end-to-end wall-clock runs of `guion run --no-cache` (the minimum is in the
JSON), the two lanes interleaved in a shuffled order (seed 2026). Output must be equal across
the lanes or the run stops. Times are whole-program: where the pattern's function stays on the
interpreter, `main` usually does too (it calls it), so the ratio is about 1.00; where it is not
1.00 the difference comes from the rest of the program (the loop in `main` that builds the
input), not from the pattern.

## Coverage today

`MC` = has machine code; otherwise the interpreter runs it, with the `reason_code` shown.

| Issue | Function (clause) | Tier today | reason_code |
| --- | --- | --- | --- |
| 22 | `calls_parallel_map` | interpreter | unsupported_types_or_control_flow |
| 22 | `calls_try_parallel_map` | interpreter | unsupported_types_or_control_flow |
| 22 | `calls_merge_sorted_by_int_key` | interpreter | unsupported_types_or_control_flow |
| 22 | `sorts_list_of_text` | interpreter | unsupported_types_or_control_flow |
| 22 | `sorts_list_of_text_by_comparator` | interpreter | unsupported_types_or_control_flow |
| 22 | `sorts_list_of_records_by_comparator` | MC |  |
| 22 | `sorts_list_of_records_by_int_key` | MC |  |
| 22 | `sorts_list_of_lists_by_comparator` | interpreter | unsupported_types_or_control_flow |
| 22 | `sorts_list_of_lists_by_int_key` | interpreter | unsupported_types_or_control_flow |
| 22 | `returns_a_parameter_list` | interpreter | unsupported_types_or_control_flow |
| 22 | `returns_a_captured_list` | interpreter | unsupported_types_or_control_flow |
| 22 | `unwraps_a_result_that_holds_a_list` | interpreter | unsupported_types_or_control_flow |
| 22 | `unwraps_an_option_that_holds_a_list` | interpreter | unsupported_types_or_control_flow |
| 22 | `control_makes_a_closure_that_captures_an_int (control)` | MC |  |
| 48 | `builds_add_scalar` | interpreter | unsupported_types_or_control_flow |
| 48 | `builds_take` | MC |  |
| 48 | `builds_slice` | interpreter | unsupported_types_or_control_flow |
| 48 | `builds_concat` | interpreter | unsupported_types_or_control_flow |
| 48 | `builds_to_list` | interpreter | unsupported_types_or_control_flow |
| 48 | `pushes_array_onto_a_list` | interpreter | unsupported_types_or_control_flow |
| 48 | `makes_record_literal_with_array_field` | interpreter | unsupported_types_or_control_flow |
| 48 | `control_takes_an_array_parameter (control)` | MC |  |
| 48 | `control_reads_an_array_field (control)` | MC |  |
| 48 | `makes_a_closure_that_captures_an_array` | interpreter | unsupported_types_or_control_flow |
| 49 | `builds_list_of_text_records` | interpreter | native_loop_value_arena_retention |
| 49 | `compares_text_records` | interpreter | unsupported_types_or_control_flow |
| 49 | `maps_text_records` | interpreter | unsupported_types_or_control_flow |
| 49 | `filters_text_records` | interpreter | unsupported_types_or_control_flow |
| 49 | `folds_text_records` | interpreter | unsupported_types_or_control_flow |
| 49 | `any_text_records` | interpreter | unsupported_types_or_control_flow |
| 49 | `all_text_records` | interpreter | unsupported_types_or_control_flow |
| 49 | `try_maps_text_records` | interpreter | unsupported_types_or_control_flow |
| 49 | `sorts_text_records_by_comparator` | interpreter | unsupported_types_or_control_flow |
| 49 | `sorts_text_records_by_int_key` | interpreter | unsupported_types_or_control_flow |
| 49 | `maps_list_field_records` | interpreter | unsupported_types_or_control_flow |
| 49 | `filters_list_field_records` | interpreter | unsupported_types_or_control_flow |
| 49 | `folds_list_field_records` | interpreter | unsupported_types_or_control_flow |
| 49 | `sorts_list_field_records_by_int_key` | interpreter | unsupported_types_or_control_flow |
| 49 | `maps_array_field_records` | interpreter | unsupported_types_or_control_flow |
| 49 | `filters_array_field_records` | interpreter | unsupported_types_or_control_flow |
| 49 | `sorts_array_field_records_by_int_key` | interpreter | unsupported_types_or_control_flow |
| 49 | `makes_a_closure_that_captures_a_record` | interpreter | unsupported_types_or_control_flow |
| 49 | `makes_a_closure_that_captures_a_list` | interpreter | unsupported_types_or_control_flow |
| 49 | `map_returns_records` | MC |  |
| 49 | `comparator_sort_by_over_records` | MC |  |
| 49 | `fold_with_a_record_accumulator` | interpreter | unsupported_types_or_control_flow |
| 49 | `try_map_list_returns_records` | interpreter | unsupported_types_or_control_flow |
| 49 | `control_records_of_ints_map_filter_fold (control)` | MC |  |
| 49 | `control_text_record_built_and_read (control)` | MC |  |
| 50 | `returns_a_parameter_list` | interpreter | unsupported_types_or_control_flow |
| 50 | `returns_a_captured_list` | interpreter | unsupported_types_or_control_flow |
| 50 | `pushes_to_a_list_a_function_returned` | interpreter | unsupported_types_or_control_flow |
| 50 | `sets_in_a_list_a_function_returned` | interpreter | unsupported_types_or_control_flow |
| 50 | `makes_a_closure_that_captures_text` | interpreter | unsupported_types_or_control_flow |
| 50 | `makes_a_closure_that_captures_a_list` | interpreter | unsupported_types_or_control_flow |
| 50 | `builds_list_of_text_with_list_push` | MC |  |
| 50 | `for_loop_pushes_to_a_list` | interpreter | unsupported_types_or_control_flow |
| 50 | `try_map_list_over_list_of_lists` | interpreter | unsupported_types_or_control_flow |
| 50 | `sort_by_int_key_over_list_of_lists` | interpreter | unsupported_types_or_control_flow |
| 50 | `loop_keeps_int_rows_live` | interpreter | unsupported_types_or_control_flow |
| 50 | `loop_keeps_float_rows_live` | interpreter | unsupported_types_or_control_flow |
| 50 | `loop_keeps_bool_rows_live` | interpreter | unsupported_types_or_control_flow |
| 50 | `rows_inside_an_option_kept_live` | interpreter | unsupported_types_or_control_flow |
| 50 | `rows_inside_a_result_kept_live` | interpreter | unsupported_types_or_control_flow |
| 50 | `calls_a_function_that_builds_text_list` | MC |  |
| 50 | `calls_a_function_that_returns_a_parameter_list` | interpreter | callee_requires_vm |
| 50 | `control_map_list_over_list_of_lists (control)` | MC |  |
| 50 | `control_filter_list_over_list_of_lists (control)` | interpreter | unsupported_types_or_control_flow |
| 50 | `control_fold_list_over_list_of_lists (control)` | MC |  |
| 50 | `control_any_list_over_list_of_lists (control)` | MC |  |
| 50 | `control_all_list_over_list_of_lists (control)` | MC |  |
| other | `text_append_to_local` | interpreter | text_append_to_local |
| other | `record_list_field_read` | interpreter | record_list_field_read |
| other | `native_loop_value_arena_retention` | interpreter | native_loop_value_arena_retention |
| other | `recursive_function` | MC |  |
| other | `fib` | interpreter | recursive_function |

Issue 48 lists one row per kernel in the table above only for the four the issue names plus `builds_take`; the kit has 35 kernel functions (`builds_*`). Interpreter: builds_add_scalar, builds_sub_scalar, builds_mul_scalar, builds_div_scalar, builds_add, builds_sub, builds_mul, builds_div, builds_pow, builds_maximum, builds_minimum, builds_neg, builds_abs, builds_sqrt, builds_exp, builds_log, builds_sin, builds_round, builds_floor, builds_clip, builds_cumsum, builds_sort, builds_argsort, builds_slice, builds_concat, builds_reshape, builds_transpose, builds_flatten, builds_matmul, builds_to_list, builds_to_i64, builds_gt_scalar, builds_where, builds_filter, builds_stack. Machine code: .

## Arrays after S3 (issue 48)

`results_s3.json` (`python3 run.py --stage "S3 arrays" --output results_s3.json`). Every row of
issue 48 that was interpreter-only at the baseline has machine code now: the 35 kernel functions
(`builds_*`, every one but `builds_take`, which already had it), `pushes_array_onto_a_list` and
`makes_record_literal_with_array_field`. `makes_a_closure_that_captures_an_array` had it after S2.
The array kernels are covered by `crates/runtime/tests/arrays_machine_code.rs`, which runs all
103 array functions on both tiers.

Two workloads put many small array operations in one loop (200,000 iterations on a 16-element
array), where the cost is the crossing into the kernel, not the kernel:

| Workload | fn? | Machine-code tier | Interpreter lane | Interpreter / machine code |
| --- | --- | --- | --- | --- |
| `array_sum(array_add_scalar(a, 1.5))` summed (`small_array_ops_loop.gu`) | yes | 0.061 | 0.054 | 0.88 |
| `set a = array_mul_scalar(array_add_scalar(a, 0.5), 0.5)` (`array_update_in_place_loop.gu`) | yes | 0.076 | 0.064 | 0.85 |

Machine code is 12 to 15 percent slower here: each kernel call decodes its operands from handles,
runs the same Rust kernel and stores the result behind a new handle, which costs more than the
interpreter's direct call. Startup (7 ms and 6 ms) is inside both numbers.

Still on the interpreter (known issue 48): a function that overwrites an array in place where the
holder count cannot be proved from how the function is written, such as `var b = a` followed by
`set b = array_neg(b)`, `array_neg(identity(a))` where `identity` returns its parameter, and the
`array_set` assignment on such a local.

## Records after S4 (issue 49)

`results_s4.json` (`python3 run.py --stage "S4 records" --output results_s4.json`). These issue 49 rows had no machine code before and have it now: `builds_list_of_text_records`, `compares_text_records`, `maps_text_records`, `filters_text_records`, `folds_text_records`, `any_text_records`, `all_text_records`, `try_maps_text_records`, `sorts_text_records_by_comparator`, `sorts_text_records_by_int_key`, `maps_list_field_records`, `filters_list_field_records`, `folds_list_field_records`, `sorts_list_field_records_by_int_key`, `maps_array_field_records`, `filters_array_field_records`, `sorts_array_field_records_by_int_key`, `fold_with_a_record_accumulator` and `try_map_list_returns_records`. The patterns are covered on both tiers, with error cases and allocation and step limit sweeps, by `crates/runtime/tests/records_machine_code.rs`.

Seconds, median of 5 runs, whole program, machine-code tier / interpreter lane. The S3 column is the state before S4 (the function was on the interpreter, so the machine-code tier ran only the callers).

| Workload | S3 | S4 | Interpreter / machine code (S4) |
| --- | --- | --- | --- |
| `sort_by_int_key` over records with a Text field | 0.184 / 0.164 | 0.260 / 0.164 | 0.63 |
| `map_list`, `filter_list`, `fold_list` over records with a Text field | 0.588 / 0.574 | 0.708 / 0.577 | 0.81 |
| `==` on records with a Text field | 0.512 / 0.505 | 0.574 / 0.509 | 0.89 |
| map whose function returns records | 0.699 / 0.828 | 0.703 / 0.837 | 1.19 |
| comparator `sort_by` over records | 0.710 / 0.860 | 0.713 / 0.868 | 1.22 |
| fold with a record accumulator | 0.539 / 0.860 | 0.878 / 0.875 | 1.00 |

The map-returning-records and comparator rows were already machine code in a function that called the interpreter's own instruction; they are faster than the interpreter by about the same margin. The three Text-field rows are slower than the interpreter. A sample of `sort_by_int_key` shows the interpreter's own sort (the same code the interpreter lane runs) and, around it, the record values cloned and dropped, a machine-code entry and arena reset for each call of a function that is the three instructions `p.age`, and the bridged field read; none of that is paid by the interpreter. The fold with a record accumulator runs at the interpreter's speed, but the S3 machine-code lane (0.539) was faster than that, because `main` was machine code and `work` was the interpreter running a lambda that was machine code, without a native list to read back as values on every call (300,000 records, 10 calls).

A loop that keeps a list of records of words live while it allocates (`names` and a `Point` list in `native_loop_value_arena_retention`, and the 300,000 `Pt` list of the map workload) is still `native_loop_value_arena_retention`. A first version of S4 carried such a list through the loop safepoint: the kit's `map_returns_records.gu` took 2.4 s and `loop_arena_retention.gu` 0.63 s, against 0.84 s and 0.19 s on the interpreter, because every record of the list is registered again after each safepoint. Only lists of records that are held as values (a `Text`, `List` or `Array` field) are carried.

## S4-fix (issue 49 slowdowns)

`results_s4fix.json` (`python3 run.py --stage "S4-fix" --output results_s4fix.json`). What changed:

- A host operation over records held as values (a `Text`, `List` or `Array` field) reads them in place from the caller's list. Each record gets a borrowed handle (`NATIVE_BORROWED_HANDLE_BASE` plus its index and field), a field read on it goes straight to the list's value, and the function runs over the whole list in one raw batch of machine-code calls instead of a fresh entry per element. This covers `map_list`, `filter_list`, `fold_list` (a carried record too), `any_list`, `all_list`, `try_map_list`, `sort_by`, `sort_by_key` and `sort_by_int_key`.
- A map whose function returns a record of `Int`, `Float64` or `Bool`, a fold whose accumulator is one, and a comparator `sort_by` over a list of them keep the records as words from start to end; the result is registered as one block of records.
- A list of records of words carried through a loop safepoint is registered as one block (root kind 9), not record by record, so `native_loop_value_arena_retention` is lifted. The next reclamation after a safepoint is put off further when the last one freed little.
- `print` of a record, a list of records, a list of `Int`, `Float64`, `Bool` or `Text` or a list of such lists, and `list_slice` over records run in machine code; the interpreter enters machine code with a `List` of records argument.
- The process allocator (`crates/cli/src/pool_alloc.rs`) refills a thread's free list with at most 8,192 blocks from the shared list. It used to take the whole list, so after a million records were freed every refill and spill walked about a million blocks: the map workload took 4.9 s while main was machine code.

Seconds, median of 5 runs, whole program, machine-code tier / interpreter lane. The S3 column is before S4.

| Workload | S3 | S4 | S4-fix | Interpreter / machine code (S4-fix) |
| --- | --- | --- | --- | --- |
| `sort_by_int_key` over records with a Text field | 0.184 / 0.164 | 0.260 / 0.164 | 0.118 / 0.166 | 1.41 |
| `map_list`, `filter_list`, `fold_list` over records with a Text field | 0.588 / 0.574 | 0.708 / 0.577 | 0.214 / 0.577 | 2.70 |
| `==` on records with a Text field | 0.512 / 0.505 | 0.574 / 0.509 | 0.491 / 0.510 | 1.04 |
| map whose function returns records | 0.699 / 0.828 | 0.703 / 0.837 | 0.166 / 0.694 | 4.18 |
| comparator `sort_by` over records | 0.710 / 0.860 | 0.713 / 0.868 | 0.152 / 0.848 | 5.58 |
| fold with a record accumulator | 0.539 / 0.860 | 0.878 / 0.875 | 0.153 / 0.866 | 5.66 |
| `native_loop_value_arena_retention` | 0.189 / 0.189 | 0.186 / 0.187 | 0.266 / 0.187 | 0.70 |
| `sort_by` over `List[Text]` (`work` on the interpreter) | 0.271 / 0.227 | 0.268 / 0.227 | 0.337 / 0.226 | 0.67 |
| `List[Text]` built with `list_push` (control) | 0.189 / 0.110 | 0.169 / 0.110 | 0.146 / 0.110 | 0.75 |

Every record row is now as fast as the interpreter or faster. Two rows are slower:

- `native_loop_value_arena_retention` now runs in machine code (S4 left it on the interpreter) and is slower than the interpreter. Each pushed `Point` is registered with the arena one at a time and each pushed text is made and freed through the host. That is the cost the `List[Text]` control row shows too.
- `sort_by` over `List[Text]` is unchanged code on this path: `work` is on the interpreter in every stage, and `main` calls it. Its machine-code lane moves between about 0.27 s and 0.34 s with the size of the process environment, for this build and for the S4 build alike. A run under `zsh` gives 0.274 s for both builds; under the kit's Python `subprocess`, this build gives 0.34 s and the S4 build 0.27 s, and padding the environment by 32 to 128 bytes brings this build to 0.27 s. That points to stack or code placement rather than added work, but the slower figure is what the kit records.

The records kit (`../records`, 5 trials) gives 88 ns a call for its machine-code caller and 545 ns for the interpreter caller, against 86 ns and 534 ns in its committed results. Its startup was 7 ms higher on this run, for both callers. The closures kit's closure-over-loop ratios are within the committed results' 95% intervals.

## Lists after S5 (issue 50)

`results_s5.json` (`python3 run.py --stage "S5 lists" --output results_s5.json`). These rows had no machine code before and have it now: `returns_a_parameter_list` (issues 22 and 50), `identity_list`, `for_loop_pushes_to_a_list`, `try_map_list_over_list_of_lists`, `control_filter_list_over_list_of_lists`, `loop_keeps_int_rows_live`, `loop_keeps_float_rows_live`, `loop_keeps_bool_rows_live`, `rows_inside_an_option_kept_live`, `rows_inside_a_result_kept_live`, `unwraps_a_result_that_holds_a_list`, `unwraps_an_option_that_holds_a_list`, `calls_a_function_that_returns_a_parameter_list`, and `main` of `issue48_arrays.gu` and `issue49_records.gu` (their callees all have machine code now). The patterns are covered on both tiers, with error cases and allocation and step limit sweeps, by `crates/runtime/tests/lists_machine_code.rs`.

Seconds, median of 5 runs, whole program, machine-code tier / interpreter lane (S4-fix, then S5).

| Workload | S4-fix | S5 | Interpreter / machine code (S5) |
| --- | --- | --- | --- |
| function that returns a parameter list | 0.699 / 0.708 | 0.048 / 0.707 | 14.8 |
| `for x in xs` loop that pushes to a list | 0.564 / 0.564 | 0.147 / 0.558 | 3.79 |
| `sort_by_int_key` over a list of lists | 0.248 / 0.255 | 0.250 / 0.255 | 1.02 |
| list of Int rows kept live across a loop | 0.147 / 0.147 | 0.103 / 0.145 | 1.41 |
| unwrap of an Option that holds a list | 0.498 / 0.499 | 0.245 / 0.497 | 2.03 |
| `sort_by` over `List[Text]` | 0.337 / 0.226 | 0.336 / 0.226 | 0.67 |
| `native_loop_value_arena_retention` | 0.266 / 0.187 | 0.266 / 0.186 | 0.70 |
| `List[Text]` built with `list_push` (control) | 0.146 / 0.110 | 0.149 / 0.110 | 0.73 |

What remains on the interpreter:

- `pushes_to_a_list_a_function_returned` and `sets_in_a_list_a_function_returned` (and `main` of `issue50_lists.gu`, which calls them). The interpreter copies a list that something else holds when it is pushed to or set, and charges the copy from the capacity of the list it was handed; machine code cannot know that capacity for a list that came in as an argument.
- `sort_by_int_key` over a list of lists (and `sorts_list_of_lists_by_*`). A first version ran these in machine code and took 0.538 s against 0.257 s on the interpreter: each sort turns every row into the interpreter's value and back, and a sample showed that conversion (about a third of the time) around the interpreter's own sort. The sort stays on the interpreter, where the kit row is 1.02.
- The three slow rows of S4-fix (`sort_by` over `List[Text]`, `native_loop_value_arena_retention`, `List[Text]` built with `list_push`) are unchanged.

A function that updates in place a list it also passes to a call stays on the interpreter, as the call may return that list (a closure `fn(a): a` handed `xs` and then `list_set(xs, 0, 50)`): `crates/runtime/tests/forwarder_charges.rs` found machine code updating the list the closure returned.

## Text, lists and crossings after S6a (issues 48, 49 and 50)

`results_s6a.json` (`python3 run.py --stage "S6a" --output results_s6a.json`). These rows had no machine code before and have it now: `sorts_list_of_text`, `sorts_list_of_text_by_comparator`, `sorts_list_of_lists_by_comparator` and `sorts_list_of_lists_by_int_key` (issue 22), `sort_by_int_key_over_list_of_lists` (issue 50), `text_append_to_local` (other reasons), and the new row `updates_a_list_a_closure_captured` (issue 50). 108 of the 118 rows have machine code. The patterns are covered on both tiers, with error cases and allocation and step limit sweeps, by `crates/runtime/tests/text_and_crossings_machine_code.rs`.

What changed:

- Text: a concatenation and an `Int` written as text take a short path through the arena, and a temporary text they use up is let go of at once. `set s = s + piece` and `return s + piece` on a text local nothing else holds append in place, charging the appended bytes as the interpreter does.
- Records: a pushed record of words goes into a block of records, not a box and a hash entry of its own.
- Sorts: `sort` over `Int`, `Float64` and `Text` lists, and `sort_by`, `sort_by_key` and `sort_by_int_key` over `Text` lists and over lists of `Int`, `Float64` and `Bool` rows, run in machine code. The keys or the comparator's answers come from raw calls on the elements read in place (a row is passed as its descriptor), and only the order is applied, with the interpreter's charges.
- Closures: a list a closure captured and then updated (`set xs = list_push(xs, n)`) is copied at that update, as the interpreter copies a list with two holders.
- Array kernels: an operand a kernel made is read from its view first, the kernels name themselves from a table built once (this made both lanes faster), an array result goes into the view of an operand that dies at the kernel, and the crossing no longer takes a charge tally.

Seconds, median of 5 runs, whole program, machine-code tier / interpreter lane (S5, then S6a).

| Workload | S5 | S6a | Interpreter / machine code (S6a) |
| --- | --- | --- | --- |
| `sort_by` over `List[Text]` | 0.336 / 0.226 | 0.071 / 0.226 | 3.17 |
| `sort_by_int_key` over a list of lists | 0.250 / 0.255 | 0.121 / 0.262 | 2.17 |
| `text_append_to_local` | 0.331 / 0.330 | 0.207 / 0.332 | 1.60 |
| `native_loop_value_arena_retention` | 0.266 / 0.186 | 0.158 / 0.190 | 1.21 |
| `List[Text]` built with `list_push` (control) | 0.149 / 0.110 | 0.110 / 0.111 | 1.01 |
| 200,000 `array_add_scalar` + `array_sum` on a 16-element array | 0.061 / 0.054 | 0.049 / 0.044 | 0.90 |
| 200,000 in-place `array_add_scalar`/`array_mul_scalar` updates | 0.076 / 0.064 | 0.056 / 0.048 | 0.85 |

What remains:

- The two small-array rows are still slower in machine code. On a 2,000,000-call run each kernel call takes about 105 ns in machine code and 94 ns on the interpreter; the kernel itself is the same Rust code on both. A sample puts about 15% of the machine-code time in the crossing (finding the instruction, reading the operands' handles, storing the result's view) and about 15% in the allocator, which frees at each loop safepoint the arrays the interpreter frees one by one as it replaces them.
- `pushes_to_a_list_a_function_returned` and `sets_in_a_list_a_function_returned` (and `main` of `issue50_lists.gu`, which calls them). For `return list_push(ys, 9)` and `return list_set(ys, 0, 9)` the interpreter lets go of the function's locals first and then updates in place when nothing else holds the list, or copies it. For a list that came in as an argument that depends on whether the caller still holds it, which machine code does not carry into the function, and machine code has no `list_push` that hands back a new list at all (only the form that updates a local).
- An in-place array kernel on a local copied from a parameter, or on an array a call returned from a parameter, and `array_set` on such a local, stay on the interpreter (issue 48).
- `record_list_field_read` (other reasons) is unchanged: it reads a list field of a record held in a list, which machine code does not do.

## Held updates and small kernels after S6b (issues 48 and 50)

`results_s6b.json` (`python3 run.py --stage "S6b" --output results_s6b.json`). These rows had no machine code before and have it now: `pushes_to_a_list_a_function_returned`, `sets_in_a_list_a_function_returned` and `main` of `issue50_lists.gu`. 111 of the 118 rows have machine code. The patterns are covered on both tiers, with error cases and allocation and step limit sweeps, by `crates/runtime/tests/held_updates_machine_code.rs` and, for the sorts, `crates/runtime/tests/text_and_crossings_machine_code.rs`.

What changed:

- Lists a call returned: `list_push` and `list_set` that hand back a list have machine code, and decide at run time, as the interpreter does, whether to update in place or copy. A list descriptor carries an `owned` mark, set on entry from the interpreter's holder count, and its capacity, so a copy is charged as the interpreter charges it. Machine code compares the function's other names of the list at the update. A machine-code caller clears the mark for the length of a call when it still holds the list or cannot follow where it came from, and a list pushed as a row into another list is marked shared.
- Arrays held elsewhere: an element-wise kernel or `array_set` on a local copied from a parameter, or on an array a call returned from a parameter, counts the function's other holders in machine code and reads the view's `owned` mark, and the arena updates in place or charges a whole copy. An error of such a kernel is raised where it happens.
- Small kernels: `array_sum` and `array_add_scalar`, `array_sub_scalar`, `array_mul_scalar` and `array_div_scalar` over an `Array[f64]` run as Cranelift loops. The sum adds in the kernel's order: one running sum under 8 elements, eight combined in a fixed order up to 128, and the host's pairwise sum beyond. The element-wise loop writes in place or into a new array charged as the kernel charges, and raises the kernel's error at the first element that is not finite. A division by zero, a sum that is not finite and arrays of more than 65,536 elements (which the kernel splits over threads) still call the kernel. The array a store replaces is freed at once when nothing else holds it, as the interpreter frees it, instead of at the next safepoint.
- Sorts over rows of text: `sort_by`, `sort_by_key` and `sort_by_int_key` over a `List[List[Text]]` run in machine code. The rows hold text handles of the sorting function's arena, which the called function's arena cannot read, so the host reads them out and runs the interpreter's sort, with its results, errors and charges.

Seconds, median of 5 runs, whole program, machine-code tier / interpreter lane (S6a, then S6b). Both lanes print the same output.

| Workload | S6a | S6b | Interpreter / machine code (S6b) |
| --- | --- | --- | --- |
| 200,000 `array_add_scalar` + `array_sum` on a 16-element array | 0.049 / 0.044 | 0.022 / 0.044 | 2.02 |
| 200,000 in-place `array_add_scalar`/`array_mul_scalar` updates | 0.056 / 0.048 | 0.024 / 0.048 | 1.99 |

The other rows are within 6% of S6a.

What remains:

- A function whose update is decided at run time, whether to a list a call returned or to an array copied from a parameter, stays on the interpreter when it is also used as a function value (a closure, or the function given to `map_list`). A call through a function value does not carry in whether the caller still holds the value.
- An in-place array kernel on an operand machine code cannot follow, such as an array read from a record field or a list, stays on the interpreter (issue 48).
- `record_list_field_read` (other reasons) is unchanged.
- The `issue22_function_values.gu` rows (`parallel_map`, `try_parallel_map`, `merge_sorted_by_int_key` and its `main`) and the `call_depth_limit = 1000` `fib` row are unchanged.

## The remaining rows after S6c (issues 22, 48, 49 and 50)

`results_s6c.json` (`python3 run.py --stage "S6c" --output results_s6c.json`). These rows had no machine code before and have it now: `calls_parallel_map`, `calls_try_parallel_map`, `calls_merge_sorted_by_int_key` and `main` of `issue22_function_values.gu`, `record_list_field_read` and `main` of `other_reasons.gu`, and `fib` of the `call_depth_limit = 1000` project. All 118 rows have machine code. The patterns are covered on both tiers, with error cases and allocation and step limit sweeps, by `crates/runtime/tests/remaining_machine_code.rs` and `crates/runtime/tests/deep_recursion_native.rs`.

What changed:

- `parallel_map`, `try_parallel_map` and `merge_sorted_by_int_key` are host list operations of machine code: the host runs the interpreter's instruction on the operands. The workers run the function as the interpreter's workers do, with the same worker limit, and what they use is committed to the calling thread's charges, so a function abandoned after the operation hands back exactly what it charged. The kit's timings cannot show `parallel_map` (the interpreter lane runs one worker); the closures kit's `parallel_map` closure lane, whose `main` is now machine code, takes 0.066 s, as before.
- A list of records or results read from a record field is made once per interpreter list (records of scalars as one block of words) and shared on every read, as the interpreter shares it; it is not owned, so an update copies it.
- Recursion under a call depth limit above 256 runs native calls on a stack of their own, sized from the remaining levels times the largest compiled frame plus 8 MiB for the host. The depth checks every native call makes stop it at the interpreter's exact depth. Windows and targets other than 64-bit ARM and x86 keep recursion on the interpreter above 256.
- A closure may capture any number of values, and an `Option` or `Result` of anything, a list of records or a list of lists, and still be called in machine code.
- A function that decides its update at run time can be used as a function value; a list updated in place may be handed to a call that copies it or keeps nothing of it; an in-place array kernel on an array read from a field of a record parameter copies it, as the interpreter does.

Seconds, median of 5 runs, whole program, machine-code tier / interpreter lane. Both lanes print the same output.

| Workload | S6b | S6c | Interpreter / machine code (S6c) |
| --- | --- | --- | --- |
| `record_list_field_read` | 0.391 / 0.389 (interpreter both) | 0.324 / 0.385 | 1.19 |
| `fib(32)` under `call_depth_limit = 1000` | 0.832 (interpreter) | 0.048 | 17.2 |

The other rows are within 6% of S6b, except `list of Int rows kept live across a loop` (0.118 s against 0.107 s).

What remains:

- An in-place array kernel on an array read from a list element, or from a field of a record that is not a parameter the function never replaces, stays on the interpreter (issue 48).
- A function that updates a list in place after handing it to a call that may return that same list, which it keeps, and a function that pushes to or sets in a list read from a record field stay on the interpreter (issue 50).
- A call through a function value counts as reaching every function the program makes into a value, so a function that makes such a call and is also called from one of those functions counts as recursive, and stays on the interpreter (`native_loop_value_arena_retention`) when it loops while allocating, as before.

## The remaining edges after S7 (issues 22, 48 and 50), and before and after for the batch

`results_s7.json` (`python3 run.py --stage "S7" --output results_s7.json`; it was `results.json` until S8) is the final file of the batch. All 126 rows have machine code: the 113 clauses (12 had machine code at the baseline, of 107 then) and the 13 controls. New rows in S7, each machine code: `kernel_on_an_array_read_from_a_list_item` and `kernel_on_an_array_read_from_a_local_record_field` (issue 48), `pushes_after_handing_to_a_call_that_returns_it`, `pushes_to_a_list_read_from_a_record_field` and the control `control_hands_back` (issue 50), and `calls_a_function_value_in_a_loop_that_allocates` with the controls `control_doubles` and `control_counts_through_a_value` (issue 22). The patterns are covered on both tiers, with error cases and allocation and step limit sweeps, by `crates/runtime/tests/remaining_machine_code.rs`.

What changed:

- S6c's check for a stack of its own on every native call kept the per-element call's arguments in memory (the closure that switched stacks took their addresses), which cost the closures kit's `map_fold` closure lane 5 to 9%. The common call is straight again and the switch is out of line: paired against the build before that check (efc73bdc), 15 runs each, `map_fold` closure 0.0912 s against 0.0910 s and `sort_by` closure 0.404 s against 0.408 s, and `list of Int rows kept live across a loop` 0.128 s against 0.129 s (the machine was loaded during that pairing; the table below has it at 0.110 s).
- A push to a list of `Int` or `Bool` that another local may hold (after `let zs = same(ys)`, or on `var ps = c.points`) is decided at run time from the list's `owned` mark and the function's other names of it, and a copy is charged as the interpreter charges its push to a shared list. A list or array read out of a record or a list is marked as not owned.
- An in-place array kernel on an array read out of a list item or a record field copies it, as the interpreter does, when a parameter or a local holds the container for the whole call.
- A call through a function value reaches only the functions made into values of its type; recursion is found with strongly connected components over those edges.
- Windows gets the deep-recursion stack (`VirtualAlloc`, a guard page, the TEB's stack bounds switched for the call). It is built for Windows here (`x86_64-pc-windows-gnu`; the msvc target is not installed), not run there.

Seconds, median of 5 runs, whole program, machine-code tier / interpreter lane; "Before" is `results_baseline.json` (or the stage that added the workload). Every row prints the same output on both lanes.

| Workload | Before (baseline) | S6c | S7 | Interpreter / machine code (S7) |
| --- | --- | --- | --- | --- |
| sort_by_int_key over records with a Text field | 0.187 / 0.168 (no machine code) | 0.121 / 0.167 | 0.119 / 0.164 | 1.37 |
| filter/map/fold over records with a Text field | 0.592 / 0.584 (no machine code) | 0.227 / 0.578 | 0.216 / 0.577 | 2.67 |
| == on records with a Text field | 0.512 / 0.512 (no machine code) | 0.431 / 0.518 | 0.436 / 0.513 | 1.18 |
| map whose function returns records | 0.702 / 0.852 | 0.142 / 0.697 | 0.137 / 0.695 | 5.05 |
| comparator sort_by over records | 0.762 / 0.912 | 0.156 / 0.916 | 0.148 / 0.872 | 5.88 |
| fold with a record accumulator | 0.550 / 0.865 (no machine code) | 0.137 / 0.874 | 0.135 / 0.872 | 6.48 |
| closure that captures a list | 0.330 / 0.229 (no machine code) | 0.195 / 0.233 | 0.194 / 0.231 | 1.19 |
| 200,000 array_add_scalar + array_sum on a 16-element array | 0.061 / 0.054, first measured in S3 | 0.022 / 0.043 | 0.023 / 0.043 | 1.87 |
| 200,000 in-place array_add_scalar/array_mul_scalar updates of a 16-element array | 0.076 / 0.064, first measured in S3 | 0.024 / 0.048 | 0.025 / 0.048 | 1.93 |
| function that returns a parameter list | 0.709 / 0.704 (no machine code) | 0.049 / 0.699 | 0.048 / 0.694 | 14.42 |
| for x in xs loop that pushes to a list | 0.568 / 0.567 (no machine code) | 0.152 / 0.567 | 0.151 / 0.561 | 3.70 |
| sort_by_int_key over a list of lists | 0.253 / 0.262 (no machine code) | 0.122 / 0.257 | 0.120 / 0.255 | 2.12 |
| list of Int rows kept live across a loop | 0.151 / 0.151 (no machine code) | 0.118 / 0.149 | 0.110 / 0.150 | 1.36 |
| unwrap of an Option that holds a list | 0.501 / 0.502 (no machine code) | 0.245 / 0.505 | 0.248 / 0.500 | 2.01 |
| sort_by over List[Text] | 0.270 / 0.229 (no machine code) | 0.075 / 0.227 | 0.071 / 0.226 | 3.18 |
| text_append_to_local | 0.331 / 0.331 (no machine code) | 0.204 / 0.330 | 0.204 / 0.330 | 1.62 |
| record_list_field_read | 0.392 / 0.394 (no machine code) | 0.324 / 0.385 | 0.327 / 0.389 | 1.19 |
| native_loop_value_arena_retention | 0.193 / 0.192 (no machine code) | 0.160 / 0.189 | 0.157 / 0.194 | 1.24 |
| List[Text] built with list_push (control: machine code) | 0.199 / 0.111 | 0.107 / 0.109 | 0.109 / 0.110 | 1.01 |
| recursive_function at call depth limit 128 (control: machine code) | 0.049 / 0.839 | 0.049 / 0.832 | 0.049 / 0.831 | 17.05 |
| `fib(32)` under `call_depth_limit = 1000` | 0.838 (no machine code) | 0.048 | 0.048 | 17.6 |

Every workload is now faster in machine code than on the interpreter lane, except `List[Text] built with list_push`, which is level (1.01). The S7 column is within 5% of S6c's on every row, and faster on most; `list of Int rows kept live across a loop` is 7% faster (0.110 s against 0.118 s, near S6b's 0.107 s). The slowest change is `200,000 array_add_scalar + array_sum` (0.023 s against 0.022 s). Paired against the S7 regression fix alone, 41 runs each, it takes 0.0220 s against 0.0213 s, and the same program with 1,000,000 iterations 0.0747 s against 0.0740 s: about 0.6 ms more per run, not per call.

What remains (known issues 48 and 50):

- Issue 48: an in-place update of an array read out of a list or record that may let go of it before the update: one held by a local stored more than once, stored inside a loop, or updated with `list_set`, or a temporary (`array_neg(make_rows()[0])`). The interpreter's holder count then depends on what the container did since the read, which machine code does not follow.
- Issue 50: a push to a list another name may hold, when it is inside a loop or a loop of the function allocates (machine code would keep every copy until the call returns, and a loop safepoint stores lists again under new handles, so comparing names would not be exact); such a push to a list of `Float64`, `Text`, records or rows; and `list_set` assignment on a list read from a record field or held by another name.

## What known issues 48 and 50 still listed, after S8

`results.json` (`python3 run.py --no-build --stage "S8" --output results.json`, 2026-12-25) adds one function for each case rows 48 and 50 of `docs/known-issues.md` listed as left to the interpreter, and one for each case they list now. 149 rows, 136 with machine code. The two `main` functions are on the interpreter because they call the functions that are.

| Program | Machine code in S8 | Still on the interpreter (`unsupported_types_or_control_flow`) |
| --- | --- | --- |
| `issue48_arrays.gu` | `kernel_on_a_temporary_read_from_a_call`, `array_set_on_a_temporary_read_from_a_call` (and `make_rows`, the call they read) | `kernel_on_an_array_read_from_a_list_stored_twice`, `..._stored_in_a_loop`, `..._updated_with_list_set`, `kernel_on_an_array_read_from_a_record_stored_twice` |
| `issue50_lists.gu` | `updates_a_list_parameter_through_a_second_name`, `list_read_out_of_a_map_named_then_updated`, `update_of_a_list_a_record_literal_also_holds`, `update_of_a_list_a_map_literal_also_holds`, `inserts_into_and_removes_from_a_list_of_records`, `inserts_into_and_removes_from_a_list_of_text_records`, `loop_that_prints_a_map`, `updates_a_float_list_parameter_through_a_second_name`, `updates_a_text_list_parameter_through_a_second_name` | `updates_a_list_parameter_through_a_second_name_in_a_loop`, `update_of_a_list_a_literal_named_twice_also_holds`, `sets_a_field_of_a_record_that_holds_a_list`, `sets_an_item_of_a_list_inside_a_record_in_a_list`, `updates_inside_a_list_of_maps`, `updates_inside_rows_of_records`, `updates_a_list_four_deep` |

The patterns are compared on both tiers, with error cases and allocation and step limit sweeps, by `crates/runtime/tests/held_updates_native.rs`, which also runs random programs of these updates.

`left_machine_code` is new in the results: for each program and workload, where machine code handed an instruction back to the interpreter during the run (from `guion run --json`). A function can have machine code and leave it at every call, and then the pattern is not running there: `list_insert` on a list of records did that until its item was accepted as a push's is. The list is empty for every program and workload: `maps_array_field_records` in `issue49_records.gu` left once at its `map_list` until a function that calls array functions was accepted there.

Two workloads are new. Cycles, least of 7 runs, against the build before S8 (930fa7db), where both functions ran on the interpreter: `list parameter updated through a second name` 151 M against 183 M, `list_insert and list_remove on a list of records` 84 M against 175 M.

## Lifted in S1 (language limits of issue 22, and one defect)

At the baseline (`results_baseline.json`, `refused_today`) these were refused with the code shown;
`results_lifted.json` is the same programs after S1, run on both tiers with equal output.

| Program | Baseline | After S1 (both tiers) |
| --- | --- | --- |
| `lifted/mutual_nested_recursion.gu` | E_NAME_UNKNOWN | prints `true` |
| `lifted/nested_fn_calls_itself.gu` | E_NAME_UNKNOWN | prints `120` |
| `lifted/nested_fn_captures_and_recurses.gu` | (new, E_NAME_UNKNOWN) | prints `118` |
| `lifted/start_with_capturing_literal.gu` | E_FN_CLOSURE | prints `Ok(42)` |
| `lifted/start_with_closure_through_variable.gu` | R_FN_CLOSURE | prints `Ok(42)` |
| `bugs/result_ok_list_of_lists.gu` | R_NATIVE_RESULT on the default tier | prints `2` (fixed: the returned value is rebuilt by its declared type) |

## Timings (Guion-code workloads)

Seconds, median of 5 runs, whole program. `fn?` is whether the pattern's function has machine code.

| Pattern (issue) | fn? | reason_code | Machine-code tier | Interpreter lane | Interpreter / machine code |
| --- | --- | --- | --- | --- | --- |
| sort_by_int_key over records with a Text field (49) | no | unsupported_types_or_control_flow | 0.187 | 0.168 | 0.89 |
| filter/map/fold over records with a Text field (49) | no | unsupported_types_or_control_flow | 0.592 | 0.584 | 0.99 |
| == on records with a Text field (49) | no | native_loop_value_arena_retention | 0.512 | 0.512 | 1.00 |
| map whose function returns records (49) | yes |  | 0.702 | 0.852 | 1.21 |
| comparator sort_by over records (49) | yes |  | 0.762 | 0.912 | 1.20 |
| fold with a record accumulator (49) | no | unsupported_types_or_control_flow | 0.550 | 0.865 | 1.57 |
| closure that captures a list (49/50) | no | native_loop_value_arena_retention | 0.330 | 0.229 | 0.69 |
| function that returns a parameter list (22/50) | no | unsupported_types_or_control_flow | 0.709 | 0.704 | 0.99 |
| for x in xs loop that pushes to a list (50) | no | unsupported_types_or_control_flow | 0.568 | 0.567 | 1.00 |
| sort_by_int_key over a list of lists (22/50) | no | unsupported_types_or_control_flow | 0.253 | 0.262 | 1.03 |
| list of Int rows kept live across a loop (50) | no | unsupported_types_or_control_flow | 0.151 | 0.151 | 1.00 |
| unwrap of an Option that holds a list (22) | no | unsupported_types_or_control_flow | 0.501 | 0.502 | 1.00 |
| sort_by over List[Text] (22) | no | unsupported_types_or_control_flow | 0.270 | 0.229 | 0.85 |
| text_append_to_local (other) | no | text_append_to_local | 0.331 | 0.331 | 1.00 |
| record_list_field_read (other) | no | record_list_field_read | 0.392 | 0.394 | 1.00 |
| native_loop_value_arena_retention (other) | no | native_loop_value_arena_retention | 0.193 | 0.192 | 1.00 |
| List[Text] built with list_push (control: machine code) (50) | yes |  | 0.199 | 0.111 | 0.56 |
| recursive_function at call depth limit 128 (control: machine code) (other) | yes |  | 0.049 | 0.839 | 17.23 |
| same recursion at call depth limit 1000 (`deep_recursion/`, default tier) | no | recursive_function | 0.838 | | |

Not timed at the baseline: the array kernels (issue 48; timed in S3, above). The kernel does the work in Rust on both tiers, so the
time is the same wherever it is called from.

## Stale clauses and surprises (baseline)

Clauses already running as machine code, so the known issue is stale there (to be corrected in S7):

- Issue 22: `sort_by` with a comparator and `sort_by_int_key` over a list of records whose fields
  are `Int`, `Float64` or `Bool` have machine code. Sorting a `List[Text]` and a list of lists, and
  records with a `Text` field, do not.
- Issue 50: a function that builds a `List[Text]` with `list_push` has machine code
  (`builds_list_of_text_with_list_push`), and so does a function that calls it. A `List[Text]`
  built in a loop that also builds text per row (`f"p{i}"` pushed into a list of records) is the
  `native_loop_value_arena_retention` case instead.
- Issue 48: `array_take` has machine code. Every other kernel in the kit (35 of 36), the push
  of an `Array` onto a list and the record literal with an `Array` field do not.
- Issue 49: a map whose function returns records and a comparator `sort_by` over records of
  `Int` fields have machine code and measure 1.20 to 1.21 times faster than the interpreter lane
  (whole program, including the loop that builds the input), so "not faster than the interpreter"
  is also stale. A fold with a record accumulator is interpreter-only.
- Issue 50: `filter_list` over a list of lists is listed as machine code; the kit's
  `control_filter_list_over_list_of_lists` (returns the filtered rows) is on the interpreter.

Other findings:

- A defect: `Ok([[1, 2], [3]])` typed `Result[List[List[Int]], Text]` fails at run time on the
  default tier with `R_NATIVE_RESULT` ("native function returned an invalid value handle"); the
  interpreter lane prints the right answer. `Result[List[Int], Text]` and
  `Option[List[List[Int]]]` are fine (`bugs/result_ok_list_of_lists.gu`).
- `guion inspect --speed` on a project or source file does not read the project's
  `call_depth_limit`; only the built artifact carries it, so `recursive_function` is shown only for
  the artifact.
- With the default depth limit (128) recursion has machine code and is 17 times faster than the
  interpreter; with the limit at 1000 the same program takes the interpreter's time.
- Machine code is slower than the interpreter lane in three places: the `List[Text]` build
  (machine code `build`, 0.56 of the interpreter's speed), a closure that captures a list made in
  a loop (0.69) and `sort_by` over `List[Text]` (0.85). The last two sit next to machine-code
  closures called from interpreter functions, so the cost looks like crossings between tiers;
  this is a measurement of the whole program, not an isolated cause.
- `sort_by_int_key` over records with a `Text` field runs 10 percent faster on the interpreter
  lane (0.89).
- The interpreter lane is `--record`, which the CLI offers for tapes; there is no flag to turn
  machine code off. Parallel work is not timed because the tape mode limits `parallel_map` to one
  worker.

## After S2 (closures that capture any value)

`results_s2.json` (`python3 run.py --no-build --stage "S2 closure captures" --output
results_s2.json`) is the same run after `MakeClosure` in machine code took every capture kind.
Functions that went from the interpreter to machine code:

| Program | Function |
| --- | --- |
| `issue22_function_values.gu`, `issue50_lists.gu` | `returns_a_captured_list` (it makes a closure over the list) |
| `issue48_arrays.gu` | `makes_a_closure_that_captures_an_array` |
| `issue49_records.gu` | `makes_a_closure_that_captures_a_record`, `makes_a_closure_that_captures_a_list` |
| `issue50_lists.gu` | `makes_a_closure_that_captures_text`, `makes_a_closure_that_captures_a_list` |

Workload "closure that captures a list" (the closure is made in a loop and captures a list and
an `Int`): the function has machine code now, and the whole program runs in 0.183 s against the
interpreter lane's 0.230 s (x1.25; it was 0.330 s against 0.229 s, x0.69, when the function stayed
on the interpreter and called into machine code). Every other row of the run is unchanged within
noise.
