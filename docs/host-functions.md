# Host functions

A host function is a function the application that embeds Guion provides to the program. The program declares it in source, the embedder grants it by name, and the embedder answers it: with a Rust closure in a native application, or with a JavaScript function in a page that runs `guion_vm.wasm`. Guion defines no host function names. Each embedder defines its own.

A host function follows the same rules as every other Guion effect: it is declared in source, denied unless granted, listed by `guion inspect` before the program runs, and recorded when it happens.

## The declaration

```text
extern host "namespace:function" fn alias(parameter: Type, ...) -> Type
```

The quoted target is `namespace:function`. Each part matches `[a-z][a-z0-9_]*`, and the namespace may join such parts with `.` (`app.store:load_count`). The alias is the name the program calls. Arguments are positional only. The declaration is artifact format 95; a program with no `extern host` declaration is unaffected beyond the format number of its artifact.

A host signature may use `Int`, `Float64`, `Bool`, `Text`, `Bytes`, `Unit`, `List`, `Map`, records, `Option`, `Result` and `Json`: the values the browser ABI can carry. A task, `TaskError`, `JsonError`, `FileError`, `HttpError`, a native resource, a function value or an array is `E_EXTERN_HOST_TYPE`. A `Map` is keyed by `Text`, because the wire form of a map is text-keyed; `Map[Int, T]` is `E_EXTERN_HOST_TYPE`.

The compile errors of the declaration:

| Code | Meaning |
|---|---|
| `E_EXTERN_LANGUAGE` | a word other than `python` or `host` after `extern` |
| `E_EXTERN_TARGET` | a target that is not `namespace:function` as above |
| `E_EXTERN_HOST_TYPE` | a parameter or result type outside the list above; the message names the parameter |
| `E_EXTERN_HOST_KEYWORD` | a keyword argument at a call (`f(x=1)`) |
| `E_EXTERN_PUBLIC` | `pub extern`; an external declaration cannot be exported |

The program, which both embedders below answer:

```guion
record Quote:
    item: Text
    cents: Int

extern host "shop:price_of" fn price_of(item: Text) -> Option[Int]
extern host "shop:record_total" fn record_total(cents: Int) -> Unit

fn quote(item: Text) -> Result[Quote, Text]:
    let price = price_of(item)
    if is_some(price):
        return Ok(Quote(item, unwrap(price)))
    return Err("no price for " + item)

fn main() -> Int:
    var total = 0
    for item in ["tea", "scone", "unicorn"]:
        let result = quote(item)
        if is_ok(result):
            let line = unwrap(result)
            print(line.item)
            print(line.cents)
            set total = total + line.cents
        else:
            print("skipped: " + error(result))
    record_total(total)
    return total
```

A call to a host function counts as an outside effect wherever the compiler asks whether a function is pure. The program can only call the functions it declares: there is no way to call a host function by a name computed at run time.

## What a caller can meet

| Code | When |
|---|---|
| `R_HOST_CALL_UNAVAILABLE` | The host has no function registered under that name. This is what `guion run` and `guion test` report, because the command line provides none. |
| `R_HOST_CALL_DENIED` | The function is registered, or can be answered, but the program was not granted it. The error carries a grant hint: `[capabilities] host = ["ns:fn"]`. |
| `R_HOST_CALL_FAILED` | The host answered with an error. The message is `host function `ns:fn` failed: ` followed by the host's message. |
| `R_HOST_CALL_NESTED` | The page's answer is pending (see below) and the call was made from code that cannot pause. |
| `R_CALL_TYPE` | The host answered with a value that is not of the declared result type. The message names the function. |

A native embedder is checked in this order: a name that is not registered is `R_HOST_CALL_UNAVAILABLE` first; a registered name that is not granted is `R_HOST_CALL_DENIED`. A browser has no registration. A name the request lists in `capabilities` is answered by the page, and a name it does not list is `R_HOST_CALL_DENIED`.

A function either returns a value of its declared type or fails; a failure ends the run. A host that wants a recoverable failure declares a `Result` return type and returns `Err`.

## Granting and answering in Rust

`HostPolicy::with_host_function` and `with_host_functions` name the functions a program may call. The policy is empty by default. `Instance::register_host_function` supplies the closure; registering a function never grants it. The closure is `FnMut(&[Value]) -> Result<Value, HostFunctionError> + Send`, it runs synchronously, and a `HostFunctionError` becomes `R_HOST_CALL_FAILED`. A name that is not `namespace:function` is refused when you register it, with an `Err`.

```rust
// An application that embeds Guion and provides two functions to the program in
// `language/examples/host_functions.gu`. `docs/host-functions.md` shows this file, and the
// test `crates/runtime/tests/host_functions.rs` compiles and runs it.
use guion_compiler::compile;
use guion_model::{BigInt, Value};
use guion_runtime::{HostFunctionError, HostPolicy, Runtime};
use std::sync::{Arc, Mutex};

const PROGRAM: &str = include_str!("../../../language/examples/host_functions.gu");

/// Runs the program and returns what it printed, its result and the total the program
/// reported back to the application.
pub fn run() -> Result<(String, Value, i64), String> {
    let artifact = compile("host_functions.gu", PROGRAM).map_err(|error| format!("{error:?}"))?;

    // The program may call these two functions, and no others.
    let policy = HostPolicy::default().with_host_functions(["shop:price_of", "shop:record_total"]);
    let mut instance = Runtime::new()
        .load(artifact, policy)
        .map_err(|error| format!("{}: {}", error.code, error.message))?;

    // Registering a function makes it available; the policy above is what allows the call.
    instance
        .register_host_function("shop:price_of", |args| match &args[0] {
            Value::Text(item) => Ok(match &**item {
                "tea" => Value::OptionSome(Box::new(Value::Int(BigInt::from_i64(350)))),
                "scone" => Value::OptionSome(Box::new(Value::Int(BigInt::from_i64(275)))),
                _ => Value::OptionNone,
            }),
            other => Err(HostFunctionError::new(format!(
                "expected Text, got {other}"
            ))),
        })
        .map_err(|error| error.message().to_string())?;

    let reported = Arc::new(Mutex::new(0));
    let slot = reported.clone();
    instance
        .register_host_function("shop:record_total", move |args| match &args[0] {
            Value::Int(cents) => {
                *slot.lock().unwrap() = cents.to_i64().unwrap_or(0);
                Ok(Value::Unit)
            }
            other => Err(HostFunctionError::new(format!("expected Int, got {other}"))),
        })
        .map_err(|error| error.message().to_string())?;

    let value = instance
        .invoke("main", vec![])
        .map_err(|error| format!("{}: {}", error.code, error.message))?;
    let total = *reported.lock().unwrap();
    Ok((instance.take_output(), value, total))
}

#[allow(dead_code)]
fn main() {
    match run() {
        Ok((output, value, total)) => {
            print!("{output}");
            println!("result: {value}");
            println!("the application recorded {total}");
        }
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(1);
        }
    }
}
```

This file builds and runs as `cargo run -p guion-runtime --example host_functions`, and a test runs it. It prints:

```text
tea
350
scone
275
skipped: no price for unicorn
result: 625
the application recorded 625
```

The closure's answer is checked against the declared result type and the run's limits, exactly as an argument is. A call made from inside a `map_list` callback or a sort key is answered at once like any other. Workers of `parallel_map` reach the same closure, one at a time: the closure is behind a mutex, so it never runs on two threads at once. Natively compiled code does not call host functions: a function that contains a host call runs on the interpreter, with the same results, while the functions around it keep their machine code. `Instance::steps_used` reports the instructions of the latest invocation, the same count the browser reports for the same program.

## Granting and answering in a browser

A page lists the names it will answer in the request's `capabilities` (ABI 1.1; see the SPEC in the source tree for the shapes). A call to a listed name pauses the run: `execute_artifact_v1` returns status `2` with a `pending` response naming the call and its arguments. The page answers with `resume_artifact_v1`, which returns `0`, `1` or `2` again, and `cancel_artifact_v1` drops a waiting run. One run waits per module instance. The playground loader wraps the loop as `runWithHost(modules, artifact, limits, call, hostFunctions)`: it sends the keys of `hostFunctions` as `capabilities`, awaits each function, and resumes with the result or, when a function throws, with the thrown message.

The program, the same shape as the one above:

```guion
extern host "app:fetch_title" fn fetch_title(id: Int) -> Text
extern host "app:save_note" fn save_note(note: Text) -> Bool

fn main() -> Int:
    print("asking the page")
    let title = fetch_title(7)
    print("title: " + title)
    let saved = save_note("read " + title)
    if saved:
        print("saved")
    return len(title)
```

The page:

```js
// A page that answers the two host functions of host-call.gu. `runWithHost` comes from the
// playground loader (site/src/playground/loader.mjs, shipped as loader.mjs beside the
// modules); `modules` is the result of loadModules(null, vmBytes); `artifact` is the
// Uint8Array of the host-call.gu artifact (`guion build host-call.gu`).
export async function answerThePage(runWithHost, modules, artifact) {
  const sleep = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds));
  const hostFunctions = {
    // Called with the arguments as ABI values; may answer after an await. A plain string
    // answer is sent as Text.
    "app:fetch_title": async (id) => {
      await sleep(25);
      return id.value === "7" ? "Dune" : "unknown";
    },
    // Answered at once, as an ABI value.
    "app:save_note": (note) => ({ type: "Bool", value: note.value.length > 0 }),
  };
  // The keys of hostFunctions are sent as the request's `capabilities`. A function that
  // throws ends the run with R_HOST_CALL_FAILED and the thrown message.
  return runWithHost(modules, artifact, { steps: 1000 }, {}, hostFunctions);
}
```

The run is paused, not blocked: the page can await a timer or a network request between the call and the answer. Output and steps add up across pauses, and the ceilings for steps and output apply to the whole run. The same program with the same answers gives the same value, output and step count natively and in the browser; tests compare them.

A pause needs a place to stop. A pending call made from inside a higher-order callback (`map_list`, `filter_list`, a sort key) or a parallel worker cannot pause, and is `R_HOST_CALL_NESTED`. The browser VM has no `parallel_map`, so the callbacks are the case that arises there. Calls made directly from the entry function or from functions it calls are fine.

Other errors a page can meet from the new exports: `E_ABI_STATE` when `resume_artifact_v1` finds nothing waiting or an `id` that is not the waiting one, and when `execute_artifact_v1` is called while a run waits (the legacy `execute_artifact` returns 1 with its error text set); in both cases the waiting run is kept; `E_ABI_REQUEST` when the resume body is malformed (the run keeps waiting); `E_ABI_VALUE` when the answer is not a well-formed wire value (the run ends); `R_CALL_TYPE` when it is well-formed but not the declared result type, which ends the run. A host function does not make any operation that the browser VM lacks (`read_text`, for one) work. An ABI 1.0 request grants nothing: a non-empty `capabilities` is `E_CAPABILITY_UNSUPPORTED`, and a host call is `R_HOST_CALL_DENIED`.

## What `inspect` shows

`guion inspect` lists each reachable host function before the program runs, with its parameters and result, and `guion inspect --json` adds a `host_calls` list. For the browser program above:

```json
{
  "host_calls": [
    {
      "declaration_used": true,
      "effect": "host.call",
      "function": "app:fetch_title",
      "grant": {
        "grant_model": "the embedding application grants and provides the function; guion run provides none",
        "manifest_key": "[capabilities].host",
        "run_option": null
      },
      "name": "fetch_title",
      "parameters": [
        {
          "name": "id",
          "type": "Int"
        }
      ],
      "reachable_from_entry": true,
      "result": "Text"
    },
    {
      "declaration_used": true,
      "effect": "host.call",
      "function": "app:save_note",
      "grant": {
        "grant_model": "the embedding application grants and provides the function; guion run provides none",
        "manifest_key": "[capabilities].host",
        "run_option": null
      },
      "name": "save_note",
      "parameters": [
        {
          "name": "note",
          "type": "Text"
        }
      ],
      "reachable_from_entry": true,
      "result": "Bool"
    }
  ]
}
```

`guion doc` lists the host functions the program declares. `guion inspect --grants` lists them among the needs, as `call the host function app:fetch_title`, and says they are provided and granted by the application that runs the program. The effect string is `host.call`.

`guion run` and `guion test` provide no host functions: the program fails at the call with `R_HOST_CALL_UNAVAILABLE`, and `guion check`, `build`, `inspect` and `doc` are unaffected. A `[capabilities] host` entry in `guion.toml` does not make the command line provide the function. A library package lists the functions its modules reach as `host = ["ns:fn"]` under `[capabilities]`; a call it has not declared is an error from `guion check`, a declared name nothing reaches is a warning, and `[approved-capabilities.NAME]` and `--approve-capabilities` treat `host` like `network`.

## Taping

A tape records each host call (its name, a hash of its arguments, and its result or error) and a replay answers from the tape without calling the closure, under relaxed and strict replay alike. A replay whose call has a different name or arguments is `R_TAPE_DIVERGED`. The tape format is unchanged: a host call is recorded as an external call,.

## Not included

Guion ships no host function, namespace or vocabulary: no document, event, storage or DOM contract. A module has no imports. There is no async API for native embedders. Natively compiled code and higher-order callbacks cannot wait for a page.

