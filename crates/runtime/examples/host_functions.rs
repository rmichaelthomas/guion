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
