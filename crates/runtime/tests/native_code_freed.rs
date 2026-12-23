//! The pages a program's machine code lives in are given back when the program is dropped, so a
//! process that loads one program after another does not keep the code of all of them. This has
//! a test binary of its own, as the count is of the whole process.

#![cfg(feature = "jit")]

use guion_compiler::compile;
use guion_runtime::{live_native_modules, HostPolicy, Runtime};

const SOURCE: &str = r#"fn count(n: Int) -> Int:
    var i = 0
    var total = 0
    while i < n:
        set total = total + i % 7
        set i = i + 1
    return total

fn main() -> Int:
    return count(1000)
"#;

#[test]
fn dropping_every_holder_of_a_program_frees_its_machine_code() {
    let artifact = compile("main.gu", SOURCE).unwrap();
    for _ in 0..50 {
        let runtime = Runtime::new();
        let mut prototype = runtime
            .load_prototype(artifact.clone(), HostPolicy::default())
            .unwrap();
        prototype.prepare();
        assert_eq!(live_native_modules(), 1);
        let mut instance = runtime.fork(&prototype, HostPolicy::default()).unwrap();
        // The instance alone keeps the code it runs.
        drop(prototype);
        instance.invoke("main", vec![]).unwrap();
        assert_eq!(live_native_modules(), 1);
        drop(instance);
        assert_eq!(live_native_modules(), 0);
    }
}
