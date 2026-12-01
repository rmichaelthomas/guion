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
| map_fold | 0.179 | 0.049 | 0.259 | 3.64 (3.64-3.79) | 0.69 (0.69-0.70) |
| filter | 0.163 | 0.050 | 0.201 | 3.25 (3.23-3.28) | 0.81 (0.80-0.82) |
| any_all | 0.314 | 0.063 | 0.371 | 4.98 (4.94-5.02) | 0.84 (0.84-0.85) |
| call_fn | 0.068 | 0.032 | 0.285 | 2.16 (2.10-2.19) | 0.24 (0.23-0.25) |
| sort_by_key | 0.349 | 0.141 | 0.441 | 2.46 (2.41-2.54) | 0.79 (0.78-0.80) |
| sort_by | 0.423 | 0.069 | 0.735 | 6.18 (5.69-6.22) | 0.57 (0.56-0.60) |
| parallel_map | 0.072 | 0.400 | 2.573 | 0.18 (0.18-0.18) | 0.03 (0.03-0.03) |

Readings:

- The `loop` lanes are machine code now. A function that builds a list with `list_push`, updates
  it with `list_set`, makes a new list each round, or calls `list_argsort` used to stay on the
  interpreter, and the loop lanes with it. Against the run before list building had machine code
  (the same workloads, the same machine):

  | workload | loop lane before (s) | loop lane now (s) |
  |---|---|---|
  | map_fold | 0.233 | 0.049 |
  | filter | 0.214 | 0.050 |
  | any_all | 0.413 | 0.063 |
  | sort_by_key | 0.293 | 0.141 |
  | sort_by | 0.139 | 0.069 |

  `call_fn` and `parallel_map`, whose loop lanes did not build lists, did not move.
- The closure lanes of the three list workloads did not get faster, and are within a few percent
  of where they were (0.168, 0.159, 0.293 s before; 0.179, 0.163, 0.314 s now). Their `main` is
  machine code now, but each `map_list`, `filter_list`, `any_list` and `all_list` still runs
  through the batched helper, which reads the list out of the arena as values, calls the function
  once per element through the entry point, and stores a result list back. That was the same work
  the interpreter did, plus a copy of the list to and from the arena. So against the loop lane,
  which no longer has the interpreter's costs, the closure lanes are 3.3 to 5.0 times slower
  (2.2 for `call_fn`), where they were 0.7 to 0.75 times the interpreted loop. The closure lanes are
  still 0.69 to 0.84 of CPython's time. Calling the function value from inside the loop, without
  the helper, is what would close the gap.
- `sort_by` with a key function runs at 0.79 of CPython's `sorted(key=...)`, `sort_by` with a
  comparator at 0.57. Their `main` is still on the interpreter (below).
- `parallel_map` is 0.03 of CPython's time; the worker body is compiled, and only the dispatch is
  on the VM.
- The measurements were taken on a machine with a video call running; the CPython lanes match the
  earlier run to within 3%, so the noise is small, but it is not zero.

## `guion inspect --speed` for each lane

Every function literal compiles to machine code. `main` is machine code in `map_fold`, `filter`,
`any_all` and `call_fn`, and in every `loop` lane. A loop that makes a new list or a closure on
every round used to block `main` (`native_loop_value_arena_retention`), because machine code keeps
what it makes in its arena until the function returns. Loop safepoints now retire the dead lists
and closures: a live `Int`, `Bool` or `Float64` list is moved out of the arena and back without
being copied, and the arena is looked at again each time 16 MiB has been charged.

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
sort_by_key   main: interpreter, unsupported_types_or_control_flow (blocked near line 6)
              lambda@8:26#0: machine code
sort_by       main: interpreter, unsupported_types_or_control_flow (blocked near line 6)
              lambda@8:26#0: machine code
parallel_map  work: machine code
              main: interpreter, unsupported_types_or_control_flow (blocked near line 11)
```

The `loop` lanes: `main` is machine code in every one of them (`work` as well in `parallel_map`).

The three closure `main` functions still on the interpreter call `sort_by`, `sort_by_key` and
`parallel_map`; those are instructions of their own (`Op::SortBy*`, `Op::ParallelMap`) that machine
code does not run. The line it names is the one before them, where the list is built.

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
