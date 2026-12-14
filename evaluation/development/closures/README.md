# Function values and higher-order operations

How much a program pays for writing it with function values (`map_list`, `filter_list`,
`fold_list`, `any_list`, `all_list`, `sort_by` with a key or a comparator, `parallel_map`, and a
function value called in a loop) instead of a hand-written `while` loop, and how that compares with
idiomatic CPython. Run with `python3 run.py [trials] [output.json]`; the committed `results.json`
is the 7-trial run.

## Machine and versions

- Apple M1 Pro, 16 GB, macOS-27.0.1-arm64.
- Guion: `guion 0.10.0 (artifact format 92, timezone data 2026c)`, `target/release/guion` built
  from this tree with `cargo build --release -p guion-cli`.
- CPython: 3.14.7 (`uv python find 3.14.7`; the path and version string are in `results.json`).

## Protocol

7 trials. Each trial runs every lane of every workload once, in a shuffled order (seed 2026),
and records end-to-end wall time from process start to exit. Guion runs as
`guion run --no-cache` (so the time includes compilation); CPython runs with `-I`. Every lane's
output must equal the CPython lane's output exactly on every trial, or the run stops. The ratio
is the closure lane's time over the other lane's time, paired within a trial; `results.json`
holds the median and a 95% bootstrap interval (`bootstrap_median_ci` from the arrays kit). A
ratio below 1 means the closure lane is faster.

Each workload directory holds three lanes that print the same output:

- `closure.gu`: function values and the higher-order operations.
- `loop.gu`: the same result from hand-written `while` loops.
- `closure.py`: CPython written the usual way (`map`, `filter`, `functools.reduce`, `any`/`all`,
  `sorted(key=...)`, `sorted(key=cmp_to_key(...))`). For `parallel_map` the CPython lane is a plain
  list comprehension on one thread, since the standard library has no equivalent that does not
  start processes; read that row as "Guion with 8 workers against single-threaded Python".

| workload | what runs |
|---|---|
| `map_fold` | 500,000 Ints; 5 rounds of `map_list(xs, fn(x) -> x*x + k)` then `fold_list(ys, 0, fn(a, b) -> a + b)` (the first literal captures `k`) |
| `filter` | 500,000 Ints; 8 rounds of `filter_list` with a capturing literal |
| `any_all` | 500,000 Ints; 10 rounds of a full-scan `any_list` and a full-scan `all_list`, each capturing |
| `call_fn` | a local function value called 3,000,000 times in a `while` loop |
| `sort_by_key` | 1,000,000 Ints, `sort_by` with a non-capturing key literal (`x % 1000`) |
| `sort_by` | 500,000 Ints, `sort_by` with a non-capturing two-parameter comparator literal |
| `parallel_map` | 64 items, a named worker of 1,000,000 loop steps each, 8 workers |

The `loop` lane of the two sort workloads uses the list toolkit (artifact format 92): it builds the
list and a key list in one `while` loop, then `list_take(xs, list_argsort(keys))`, which is the
stable key sort. It used to be a hand-written bottom-up merge sort of 60 lines, because the language
had no list sort to call; that version took 1.817 s (`sort_by_key`) and 0.865 s (`sort_by`) in the
first run. The `parallel_map` closure lane builds its inputs with `list_range(1, 65)` instead of a
`list_push` loop. Lists in the other lanes are built with `list_push`, so list construction is in
every time.

## Results

Median seconds per lane, and the median of paired per-trial ratios with the 95% interval.

| workload | closure (s) | loop (s) | CPython (s) | closure / loop | closure / CPython |
|---|---|---|---|---|---|
| map_fold | 0.086 | 0.047 | 0.249 | 1.81 (1.80-1.82) | 0.35 (0.34-0.35) |
| filter | 0.080 | 0.049 | 0.196 | 1.64 (1.62-1.65) | 0.41 (0.40-0.41) |
| any_all | 0.158 | 0.061 | 0.364 | 2.58 (2.57-2.63) | 0.43 (0.43-0.44) |
| call_fn | 0.066 | 0.030 | 0.276 | 2.16 (2.12-2.19) | 0.24 (0.23-0.24) |
| sort_by_key | 0.269 | 0.133 | 0.415 | 2.04 (2.02-2.07) | 0.65 (0.64-0.65) |
| sort_by | 0.364 | 0.067 | 0.669 | 5.45 (5.37-5.55) | 0.54 (0.54-0.55) |
| parallel_map | 0.066 | 0.393 | 2.539 | 0.17 (0.17-0.17) | 0.03 (0.03-0.03) |

Readings:

- Against the previous run (the helper converted each list to values and back; `sort_by` and
  `sort_by_key` had an interpreter `main`):

  | workload | closure before (s) | closure now (s) | closure / loop before | closure / loop now |
  |---|---|---|---|---|
  | map_fold | 0.179 | 0.086 | 3.64 | 1.81 |
  | filter | 0.163 | 0.080 | 3.25 | 1.64 |
  | any_all | 0.314 | 0.158 | 4.98 | 2.58 |
  | call_fn | 0.068 | 0.066 | 2.16 | 2.16 |
  | sort_by_key | 0.349 | 0.269 | 2.46 | 2.04 |
  | sort_by | 0.423 | 0.364 | 6.18 | 5.45 |

- The `map_list`, `filter_list`, `fold_list`, `any_list` and `all_list` helper now reads the
  elements of an Int, Bool or Float64 list from the arena as words, calls the function once per
  element through a pooled entry with raw words, and writes the result list as words. Calls in a
  batch hand the fuel one left to the next, so the budget's counter is touched once per block,
  not twice per element. The closure lanes are 1.6 to 2.6 times their loop lanes, not within
  1.5. What is left is the per-element cost of entering machine code through the host: the closure
  lane takes 0.039 s longer than the loop lane in `map_fold` (5,000,000 calls, about 8 ns each)
  and 0.097 s longer in `any_all` (10,000,000 calls, about 10 ns each); a loop in machine code
  that called the function directly would not pay it. Every closure lane is faster than CPython,
  at 0.24 to 0.65 of its time.
- `sort_by` with a comparator is 5.5 times its loop lane: the loop lane sorts keys with
  `list_argsort`, which calls no function, and the comparator lane calls the function about
  n log n times. It runs at 0.54 of CPython's `sorted(key=cmp_to_key(...))`.
- `sort_by`, `sort_by_key` and `sort_by_int_key` now have machine code in a function that holds
  them, so `main` of both sort closure lanes is machine code. The helper runs the interpreter's
  own instruction, with the batched key and comparator calls, so the sort itself is not faster;
  what changed is that the surrounding function is machine code.
- `parallel_map` is 0.03 of CPython's time; the worker body is compiled. Since
  `results_s6c.json`, `parallel_map` and `try_parallel_map` are called from machine code too: the
  host runs the interpreter's instruction, whose workers run the function, and what they use is
  counted against the calling function's limits. The closure lane's `main` is machine code; the
  time is unchanged (0.066 s), as the workers do the work.
- `results_s6c.json` (the same lanes after S6c): the loop, CPython and `parallel_map` lanes are
  within 8% of the table above, which comes from an earlier build; the `map_fold`, `filter`,
  `any_all` and `sort_by` closure lanes take 10 to 13% longer than it.
- `results_s7.json` (7 trials, after S7). S6c's per-call own-stack check made the
  per-element call keep its arguments in memory; the common call is straight again, so the
  closure lanes are back to the build before that check (efc73bdc): paired over 15 runs on the same
  machine, `map_fold` closure 0.0912 s against 0.0910 s and `sort_by` closure 0.404 s against
  0.408 s. The table above came from an earlier build still; against it the `map_fold`, `filter`,
  `any_all` and `sort_by` closure lanes take 6 to 9% longer. This run shared the machine with
  other programs (load average about 4).

  | workload | closure (s) | loop (s) | CPython (s) | closure / loop | closure / CPython |
  |---|---|---|---|---|---|
  | map_fold | 0.092 | 0.050 | 0.260 | 1.85 (1.82-1.90) | 0.35 (0.35-0.36) |
  | filter | 0.088 | 0.050 | 0.205 | 1.77 (1.74-1.79) | 0.43 (0.43-0.43) |
  | any_all | 0.167 | 0.062 | 0.372 | 2.69 (2.67-2.75) | 0.45 (0.45-0.46) |
  | call_fn | 0.070 | 0.032 | 0.279 | 2.22 (2.13-2.31) | 0.25 (0.25-0.26) |
  | sort_by_key | 0.258 | 0.129 | 0.414 | 2.01 (1.89-2.12) | 0.64 (0.62-0.66) |
  | sort_by | 0.398 | 0.065 | 0.679 | 6.21 (6.05-6.46) | 0.59 (0.58-0.60) |
  | parallel_map | 0.068 | 0.402 | 2.627 | 0.17 (0.16-0.24) | 0.03 (0.03-0.04) |
- The measurements were taken with nothing else heavy running; CPython lanes match the earlier
  run to within 3%.

## `guion inspect --speed` for each lane

Every function literal compiles to machine code, and so does every lane's `main` (checked by
`crates/runtime/tests/closures_kit.rs`).

```
map_fold      main: machine code
              lambda@12:31#0: machine code
              lambda@13:46#1: machine code
filter        main: machine code
              lambda@12:34#0: machine code
any_all       main: machine code
              lambda@12:25#0: machine code
              lambda@14:25#1: machine code
call_fn       main: machine code
              lambda@3:13#0: machine code
sort_by_key   main: machine code
              lambda@8:26#0: machine code
sort_by       main: machine code
              lambda@8:26#0: machine code
parallel_map  work: machine code
              main: machine code
```

The `loop` lanes: `main` is machine code in every one of them (`work` as well in `parallel_map`).

The `parallel_map` closure lane's `main` calls `parallel_map` and reads its
`Result[List[Int], TaskError]` in machine code (it stayed on the interpreter before S6c).

## Where the time goes (`map_fold`, closure lane)

Method: `sample <pid> 5` on `closure.gu` with 30 rounds instead of 5 (3,526 samples on the main
thread). The raw dump is not committed. Shares below are of those samples, self time (top of
stack). File and line references are `crates/runtime/src/lib.rs` unless stated.

| frame (self time) | samples | share |
|---|---|---|
| `Instance::start_guest_frame` (arena set-up, argument encoding, outcome decoding, inlined) | 973 | 27.6% |
| allocator `dealloc` (`pool_alloc`) | 361 | 10.2% |
| `_platform_memset` | 348 | 9.9% |
| allocator `alloc` (`pool_alloc`) | 248 | 7.0% |
| drop glue of `NativeListArena` | 197 | 5.6% |
| `mach_absolute_time` (from `Instant::now`) | 165 | 4.7% |
| argument-encoding iterator (`zip`/`map` of args and parameter types in `start_guest_frame`) | 128 | 3.6% |
| libsystem malloc and free | about 270 | about 7.7% |
| `commit_native_output` self | 74 | 2.1% |
| drop glue of `Vec<Value>` and `Value`, `Value::clone` | about 135 | about 3.8% |

The compiled lambda itself does not appear among the frames above 5 samples; the unnamed
machine-code frames total about 30 samples (under 1%). Everything else is the cost of entering and
leaving it.

### The per-element path

Verified by reading the code and by the sample:

1. The VM runs `Op::HigherOrder(MapList)` in the arm at line 1606. It pops the function value,
   checks arity, then **clones the whole input list into a `Vec<Value>`** (`values.as_ref().clone()`,
   line 1634; charged at line 1646). Each element is a boxed `Value` (a `BigInt`-carrying `Value::Int`).
2. For each item it calls the closure at line 1654, which builds `args: Vec<Value>` (one
   allocation) and, for a closure, clones the captured values in front of the arguments (line 1655
   to 1660). It calls `invoke_inner` (line 4507).
3. `invoke_inner` checks `native_code.has_function(index)`, so the lambda **does** have machine code
   and the VM does enter it for every element. It does not interpret the lambda. It calls
   `start_guest_frame` (line 4621).
4. `start_guest_frame` per element:
   - `check_call_depth` and the entry-list scan (`entry_list_items`), line 4629.
   - A fresh `NativeListArena::new(...)` (`native_arena.rs:211`). That is about 40 fields, 15
     empty `Vec`s and `AddressedBoxes`, a `HashMap`, a `BTreeMap`, and a `Box::into_raw(Box::new([NativeTaggedValue; 8]))`
     (a zeroed 256-byte heap block, freed in `Drop`, `native_arena.rs:198`).
   - `attach_runtime_context` (`native_arena.rs:1274`): clones the `Arc<Artifact>`, the constants
     `Arc`, the budget `Arc` and the VM limits.
   - Argument encoding by `args.iter().zip(&f.parameters).map(...).collect::<Option<Vec<_>>>()`
     (line 4673 to 4930): an `Int` becomes a `to_i64()`, so a scalar-only lambda pays only the
     iterator, but the result still allocates a `Vec<i64>`.
   - `NativeCode::invoke` (`native_backend.rs:1453`): allocates and fills with -1 a
     `trace_buffer` of `call_depth_limit * 2 + 1` i64 words (default limit 128, so 257 words, about
     2 KB, `native_backend.rs:1466-1469`), and allocates an `output` `Vec<i64>`, then calls the
     function pointer. This `resize` is the likely source of the 9.9% `memset`: the sample
     attributes about 166 of 348 memset samples to `start_guest_frame` at one offset, which is
     the inlined `invoke`; the rest come from `alloc_zeroed` (the `output` vector, the arena
     boxes).
   - After return: refunds fuel, walks `trace_buffer` into `outcome.trace`, decodes the result
     (`Type::Int` becomes `Value::Int(BigInt::from_i64(..))`, line 4983), and calls
     `commit_native_output` (line 5262), which unconditionally runs
     `arena.last_flush = Some(Instant::now())` (line 4531), a `clock_gettime` per element
     (`mach_absolute_time`, 4.7%, plus the call overhead; 112 and 144 samples in two stacks).
   - Drops the arena (5.6%).
5. Back in the arm, `mapped.push(value)`, and `Value::from_list_items` at the end rebuilds the list
   (line 1676 onward; it scans for an all-Float64 list first, `model/src/lib.rs:3553`).
   `FoldList` repeats the same path with two arguments, where the accumulator is boxed, passed in
   and returned on every step; `FilterList` also clones each item and `AnyList`/`AllList` stop
   early.

Inferred, not separately measured: the `Value::Int(BigInt)` boxing and clone cost is spread across
the clone/drop frames (about 4%) and the allocator; I did not isolate it. I did not measure how
much of the allocator time is the arena versus the `Vec`s.

The VM's `Op::CallFn` (`vm-core/src/lib.rs:3849`) is the same shape for a function value called
through a variable (`call_fn`): it pops the value, checks arity, takes an argument `Vec` from the
pool, returns `VmStep::Call`, and the runtime starts the frame with `start_frame` (line 1208), which
reaches the same `start_guest_frame`. I did not run a profile of `call_fn` separately; its 31x
over the loop lane (0.909 s for 3,000,000 calls, about 300 ns each) is consistent with the same
per-call setup, with no list involved.

### What this says for a native implementation

- The lambda is already machine code and is already called per element. About 99% of the time
  is the entry and exit protocol, not the lambda's arithmetic, and not the interpreter running it.
  Making `MakeFn`/`CallFn`/`HigherOrder` native means replacing that protocol, not just compiling
  more code.
- A compiled `map_list`/`filter_list`/`fold_list`/`any_list`/`all_list` loop that calls the target's
  machine-code pointer directly with raw `i64` arguments needs none of: the per-element
  `NativeListArena`, `attach_runtime_context`, `trace_buffer` and `output` allocations, the
  `commit_native_output` clock read, the `Vec<Value>` of arguments, or the boxing of each element
  and result. The loop can reuse the caller's arena and the caller's trace buffer.
- The native caller's `main` is on the interpreter in all of these programs because it builds its
  list with `list_push` (the "blocked near line 6"). A native higher-order op only helps when the
  function that holds it is native, so either the list-building shape (or the case where `main`
  is blocked by in-place list updates) has to compile too, or the VM-to-native entry needs a
  cheap path for a list argument: stage A1's native `map_list` must also run when called from the
  interpreter's `Op::HigherOrder` arm. A first, smaller step that applies in both cases is a
  batched entry: enter native code once for the whole list and let a compiled loop call the
  lambda, rather than one entry per element.
- Native errors must keep the VM's span trace (`error.trace.push(instruction.span)`, line 1664),
  allocation charges (line 1646 charges the cloned `Vec<Value>`), and the `R_FN_INVALID` arity
  check (line 1618); `TryMapList` needs a per-item fault boundary (line 1693).
