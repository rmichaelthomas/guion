//! A caller that pushes onto a list a machine-code function returned is charged what it is
//! charged for the interpreter's own list: the returned list has the capacity the interpreter's
//! operation would have given it, so the push allocates, or does not, in both tiers. Every list
//! kind and producing operation is compared on output, error, the smallest allocation limit a
//! run succeeds under and the smallest step limit.

mod sort_support;

use guion_runtime::{HostPolicy, Runtime};
use sort_support::{policy, run_with, RunResult};

struct Kind {
    name: &'static str,
    element: &'static str,
    literal: &'static str,
    pushed: &'static str,
    key_param: &'static str,
    key_body: &'static str,
    predicate: &'static str,
    mapper: &'static str,
}

const KINDS: [Kind; 4] = [
    Kind {
        name: "Int",
        element: "i * 3 % 5",
        literal: "7",
        pushed: "9",
        key_param: "x: Int",
        key_body: "0 - x",
        predicate: "x >= 0",
        mapper: "x + 1",
    },
    Kind {
        name: "Float64",
        element: "int_to_float(i) * 0.5",
        literal: "1.5",
        pushed: "0.25",
        key_param: "x: Float64",
        key_body: "7",
        predicate: "x >= 0.0",
        mapper: "x * 2.0",
    },
    Kind {
        name: "Bool",
        element: "i % 2 == 0",
        literal: "true",
        pushed: "false",
        key_param: "x: Bool",
        key_body: "1",
        predicate: "x or true",
        mapper: "not x",
    },
    Kind {
        name: "Text",
        element: "\"ab\"",
        literal: "\"cd\"",
        pushed: "\"ef\"",
        key_param: "x: Text",
        key_body: "len(x)",
        predicate: "len(x) >= 0",
        mapper: "x",
    },
];

fn program(kind: &Kind, operation: &str, count: usize) -> String {
    let list = format!("List[{}]", kind.name);
    let body = match operation {
        "literal" => {
            let items = vec![kind.literal; count].join(", ");
            format!("fn keep() -> {list}:\n    let r: {list} = [{items}]\n    return r\n\n")
        }
        "filter" => format!(
            "fn keep(xs: {list}) -> {list}:\n    return filter_list(xs, fn(x: {}) -> Bool: {})\n\n",
            kind.name, kind.predicate
        ),
        "built" => format!(
            "fn keep() -> {list}:\n    var r: {list} = []\n    var j = 0\n    while j < {count}:\n        set r = list_push(r, {})\n        set j = j + 1\n    return r\n\n",
            kind.literal
        ),
        "map" => format!(
            "fn keep(xs: {list}) -> {list}:\n    return map_list(xs, fn(x: {}) -> {}: {})\n\n",
            kind.name, kind.name, kind.mapper
        ),
        _ => format!(
            "fn keep(xs: {list}) -> {list}:\n    return sort_by(xs, fn({}) -> Int: {})\n\n",
            kind.key_param, kind.key_body
        ),
    };
    let call = if operation == "literal" || operation == "built" {
        "keep()"
    } else {
        "keep(src)"
    };
    format!(
        "{body}fn main() -> Unit:\n    var src: {list} = []\n    var i = 0\n    while i < {count}:\n        set src = list_push(src, {})\n        set i = i + 1\n    var a = {call}\n    set a = list_push(a, {})\n    print(len(a))\n",
        kind.element, kind.pushed
    )
}

fn run(native: bool, source: &str, policy: HostPolicy) -> (RunResult, usize) {
    let runtime = if native {
        Runtime::new()
    } else {
        Runtime::vm_only()
    };
    run_with(runtime, source, policy)
}

/// The smallest value of `limit` (by bisection, the runs being monotone in it) a run succeeds under.
fn smallest(native: bool, source: &str, make: &dyn Fn(u64) -> HostPolicy, ceiling: u64) -> u64 {
    let (mut low, mut high) = (0, ceiling);
    assert!(run(native, source, make(high)).0.is_ok(), "{source}");
    while low < high {
        let middle = (low + high) / 2;
        if run(native, source, make(middle)).0.is_ok() {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

#[test]
fn pushing_onto_a_returned_list_charges_as_the_interpreter_does() {
    let mut mismatches = Vec::new();
    for kind in &KINDS {
        for operation in ["literal", "built", "filter", "map", "sort"] {
            for count in [0usize, 3, 9, 20] {
                let source = program(kind, operation, count);
                let (native, calls) = run(true, &source, policy());
                let (vm, _) = run(false, &source, policy());
                let label = format!("{} {operation} {count}", kind.name);
                if native != vm {
                    mismatches.push(format!("{label}: native {native:?}, vm {vm:?}"));
                    continue;
                }
                if vm.is_err() {
                    mismatches.push(format!("{label}: does not run: {vm:?}"));
                    continue;
                }
                let allocation = |limit: u64| HostPolicy {
                    allocation_limit_bytes: limit as usize,
                    ..policy()
                };
                let steps = |limit: u64| HostPolicy {
                    instruction_limit: limit,
                    ..policy()
                };
                let a_native = smallest(true, &source, &allocation, 1 << 20);
                let a_vm = smallest(false, &source, &allocation, 1 << 20);
                let s_native = smallest(true, &source, &steps, 1 << 20);
                let s_vm = smallest(false, &source, &steps, 1 << 20);
                if (a_native, s_native) != (a_vm, s_vm) {
                    mismatches.push(format!(
                        "{label} (native calls {calls}): allocation {a_native} vs {a_vm}, steps {s_native} vs {s_vm}"
                    ));
                }
            }
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}
