//! `start` with a closure: a function literal that uses outside variables, or a closure held in a
//! variable. Every program gives the same output, error, message and trace with machine code on
//! and off; what a closure captures must be safe to hand to a task.

mod sort_support;

use sort_support::{both_with, policy, same};

#[test]
fn a_task_runs_a_closure_that_captures_every_kind_of_value() {
    let source = "record Weights:\n    scale: Int\n\nfn main() -> Unit:\n    let k = 3\n    let f = 0.5\n    let flip = true\n    let table = [9, 8, 7, 6, 5, 4, 3, 2, 1, 0]\n    let w = Weights(2)\n    let prefix = \"n\"\n    together:\n        let a = start(fn(x: Int) -> Int: x * k + w.scale, 4)\n        let b = start(fn(x: Int) -> Float64: f * int_to_float(x), 5)\n        let c = start(fn(x: Int) -> Int: table[x], 2)\n        let d = start(fn(x: Int) -> Text: prefix + int_to_text(x), 7)\n        print(wait(a))\n        print(wait(b))\n        print(wait(c))\n        print(wait(d))\n    together:\n        let e = start(fn(x: Bool) -> Bool: x and flip, true)\n        print(wait(e))\n";
    let out = same(source);
    assert_eq!(out, "Ok(14)\nOk(2.5)\nOk(7)\nOk(n7)\nOk(true)\n");
}

#[test]
fn a_closure_held_in_a_variable_starts_many_tasks() {
    let source = "fn main() -> Unit:\n    let k = 10\n    let add = fn(x: Int) -> Int: x + k\n    together:\n        let a = start(add, 1)\n        let b = start(add, 2)\n        let c = start(add, 3)\n        print(wait(a))\n        print(wait(b))\n        print(wait(c))\n";
    assert_eq!(same(source), "Ok(11)\nOk(12)\nOk(13)\n");
}

#[test]
fn a_started_closure_that_faults_keeps_its_code_and_the_others_finish() {
    let source = "fn main() -> Unit:\n    let items = [1, 2, 3]\n    together:\n        let bad = start(fn(i: Int) -> Int: items[i], 9)\n        let good = start(fn(i: Int) -> Int: items[i], 1)\n        print(wait(good))\n        print(wait(bad))\n";
    let result = both_with(source, policy());
    assert_eq!(result.native, result.vm);
}

#[test]
fn a_closure_that_holds_a_native_resource_is_refused_when_it_reaches_start_through_a_variable() {
    let prefix = "import \"std:toml\"\n\nfn main() -> Unit:\n    let parsed = toml_parse(\"a = 1\")\n    let doc = unwrap(parsed)\n";
    let through_variable = format!(
        "{prefix}    let f = fn(x: Int) -> Int: x + len(unwrap(toml_keys(doc, [])))\n    together:\n        let t = start(f, 1)\n        print(wait(t))\n"
    );
    let result = both_with(&through_variable, policy());
    assert_eq!(result.native, result.vm);
    assert_eq!(result.native.unwrap_err().0, "R_FN_CLOSURE");
}
