//! Closures: function values that capture the variables they use.

use std::process::Command;

static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn run(source: &str) -> (bool, String, String) {
    let directory = std::env::temp_dir().join(format!(
        "guion-syntax-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("main.gu"), source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .arg("run")
        .arg("main.gu")
        .current_dir(&directory)
        .output()
        .expect("guion starts");
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn a_lambda_captures_the_variables_it_uses() {
    let (ok, out, err) = run(r##"fn main() -> Int:
    let offset = 10
    let add = fn(x: Int) -> Int: x + offset
    print(f"{add(5)}")
    return 0
"##);
    assert!(ok, "{err}");
    assert_eq!(out, "15\n");
}

#[test]
fn a_closure_can_be_returned_and_keeps_its_values() {
    let (ok, out, err) = run(r##"fn adder(n: Int) -> fn(Int) -> Int:
    return fn(x: Int) -> Int: x + n

fn main() -> Int:
    let add2 = adder(2)
    let add40 = adder(40)
    print(f"{add2(1)} {add40(1)} {add2(add40(0))}")
    return 0
"##);
    assert!(ok, "{err}");
    assert_eq!(out, "3 41 42\n");
}

#[test]
fn closures_work_with_the_list_builtins() {
    let (ok, out, err) = run(r##"fn main() -> Int:
    let limit = 3
    let scale = 10
    let numbers = [1, 2, 3, 4, 5]
    let big = filter_list(numbers, fn(x: Int) -> Bool: x > limit)
    let scaled = map_list(big, fn(x: Int) -> Int: x * scale)
    let total = fold_list(scaled, 0, fn(acc: Int, x: Int) -> Int: acc + x + limit)
    print(f"{len(big)} {total}")
    if any_list(numbers, fn(x: Int) -> Bool: x == limit):
        print("found")
    return 0
"##);
    assert!(ok, "{err}");
    assert_eq!(out, "2 96\nfound\n");
}

#[test]
fn a_nested_fn_is_a_local_function_that_captures() {
    let (ok, out, err) = run(r##"fn main() -> Int:
    let base = 100
    fn bump(x: Int) -> Int:
        let doubled = x * 2
        return doubled + base
    print(f"{bump(1)} {bump(2)}")
    return 0
"##);
    assert!(ok, "{err}");
    assert_eq!(out, "102 104\n");
}

#[test]
fn a_closure_captures_the_value_at_creation_not_a_later_change() {
    let (ok, out, err) = run(r##"fn main() -> Int:
    var n = 1
    let show = fn() -> Int: n
    set n = 99
    print(f"{show()} {n}")
    return 0
"##);
    assert!(ok, "{err}");
    assert_eq!(out, "1 99\n");
}

#[test]
fn a_closure_cannot_change_what_it_captured() {
    let (ok, _, err) = run(r##"fn main() -> Int:
    var n = 1
    fn bump() -> Int:
        set n = n + 1
        return n
    print(f"{bump()}")
    return 0
"##);
    assert!(!ok);
    assert!(!err.is_empty());
}

#[test]
fn closures_capture_closures_and_other_values() {
    let (ok, out, err) = run(r##"record Config:
    prefix: Text

fn main() -> Int:
    let config = Config("id-")
    let label = fn(n: Int) -> Text: config.prefix + int_to_text(n)
    let twice = fn(n: Int) -> Text: label(n) + label(n + 1)
    print(twice(7))
    return 0
"##);
    assert!(ok, "{err}");
    assert_eq!(out, "id-7id-8\n");
}

#[test]
fn sorting_with_a_capturing_literal_uses_the_captured_value() {
    let (ok, out, err) = run(r##"fn main() -> Int:
    let k = 2
    let sorted = sort_by_int_key([3, 1, 2], fn(x: Int) -> Int: (x * k) % 5)
    print(f"{sorted[0]}{sorted[1]}{sorted[2]}")
    return 0
"##);
    assert!(ok, "{err}");
    assert_eq!(out, "312\n");
}

#[test]
fn sorting_with_a_closure_held_in_a_variable_uses_the_captured_value() {
    let (ok, out, err) = run(r##"fn main() -> Int:
    let k = 2
    let key = fn(x: Int) -> Int: (x * k) % 5
    let sorted = sort_by_int_key([3, 1, 2], key)
    print(f"{sorted[0]}{sorted[1]}{sorted[2]}")
    return 0
"##);
    assert!(ok, "{err}");
    assert_eq!(out, "312\n");
}

#[test]
fn a_worker_literal_cannot_capture_a_task_and_the_message_names_the_type() {
    let (ok, _, err) = run(r##"fn work(n: Int) -> Int:
    return n + 1

fn main() -> Int:
    together:
        let t = start(work, 1)
        let r = parallel_map([1, 2], fn(x: Int) -> Int: x + len([t]), 2)
        print(r)
    return 0
"##);
    assert!(!ok);
    assert!(err.contains("E_FN_CLOSURE"), "{err}");
    assert!(err.contains("Task"), "{err}");
}

#[test]
fn start_takes_a_function_literal_that_captures_values() {
    let (ok, out, err) = run(r##"fn work(n: Int) -> Int:
    return n + 1

fn main() -> Int:
    let k = 10
    let names = ["a", "b"]
    together:
        let t = start(fn(x: Int) -> Int: x * k + len(names), 4)
        let v = start(work, 6)
        print(wait(t))
        print(wait(v))
    return 0
"##);
    assert!(ok, "{err}");
    assert_eq!(out, "Ok(42)\nOk(7)\n");
}

#[test]
fn start_takes_a_closure_held_in_a_variable() {
    let (ok, out, err) = run(r##"fn main() -> Int:
    let k = 10
    let add = fn(x: Int) -> Int: x + k
    together:
        let a = start(add, 1)
        let b = start(add, 2)
        print(wait(a))
        print(wait(b))
    return 0
"##);
    assert!(ok, "{err}");
    assert_eq!(out, "Ok(11)\nOk(12)\n");
}

#[test]
fn a_started_closure_sees_the_values_it_captured_not_later_changes() {
    let (ok, out, err) = run(r##"fn main() -> Int:
    var k = 1
    let f = fn(x: Int) -> Int: x + k
    set k = 100
    together:
        let t = start(f, 1)
        print(wait(t))
    return 0
"##);
    assert!(ok, "{err}");
    assert_eq!(out, "Ok(2)\n");
}

#[test]
fn a_started_closure_that_faults_is_a_task_error_and_the_others_still_finish() {
    let (ok, out, err) = run(r##"fn main() -> Int:
    let items = [1, 2, 3]
    together:
        let bad = start(fn(i: Int) -> Int: items[i], 9)
        let good = start(fn(i: Int) -> Int: items[i], 1)
        print(wait(good))
        print(is_ok(wait(bad)))
    return 0
"##);
    assert!(ok, "{err}");
    assert_eq!(out, "Ok(2)\nfalse\n");
}

#[test]
fn start_refuses_a_literal_that_captures_a_task_and_names_the_type() {
    let (ok, _, err) = run(r##"fn work(n: Int) -> Int:
    return n + 1

fn main() -> Int:
    together:
        let t = start(work, 1)
        let u = start(fn(x: Int) -> Int: x + len([t]), 2)
        print(wait(u))
    return 0
"##);
    assert!(!ok);
    assert!(err.contains("E_FN_CLOSURE"), "{err}");
    assert!(err.contains("`t`") && err.contains("Task"), "{err}");
}

#[test]
fn a_function_value_cannot_capture_a_task_at_all() {
    let (ok, _, err) = run(r##"fn work(n: Int) -> Int:
    return n + 1

fn main() -> Int:
    together:
        let t = start(work, 1)
        let f = fn(x: Int) -> Int: x + len([t])
        print(f(2))
    return 0
"##);
    assert!(!ok);
    assert!(err.contains("E_FN_CLOSURE"), "{err}");
}

#[test]
fn sort_by_takes_a_function_literal_that_captures_nothing() {
    let (ok, out, err) = run(r##"fn main() -> Int:
    let sorted = sort_by([3, 1, 2], fn(x: Int) -> Int: 0 - x)
    print(f"{sorted[0]}")
    return 0
"##);
    assert!(ok, "{err}");
    assert_eq!(out, "3\n");
}

#[test]
fn an_unimported_std_function_names_its_module_instead_of_a_lexical_neighbour() {
    let (ok, _, err) = run(r##"fn main() -> Int:
    print(text_join(["a", "b"], ","))
    return 0
"##);
    assert!(!ok);
    assert!(err.contains("E_NAME_UNKNOWN"), "{err}");
    assert!(err.contains("import \"std:text\""), "{err}");
    assert!(!err.contains("text_find"), "{err}");
}

#[test]
fn a_nested_function_calls_itself_by_name() {
    let (ok, out, err) = run(r##"fn main() -> Int:
    fn fact(n: Int) -> Int:
        if n < 2:
            return 1
        return n * fact(n - 1)
    print(fact(10))
    return 0
"##);
    assert!(ok, "{err}");
    assert_eq!(out, "3628800\n");
}

#[test]
fn a_recursive_nested_function_sees_its_captures_on_every_call() {
    let (ok, out, err) = run(r##"fn main() -> Int:
    let base = 100
    let names = ["a", "bb", "ccc"]
    fn total(n: Int) -> Int:
        if n == 0:
            return base + len(names)
        return n + total(n - 1)
    print(total(5))
    print(map_list([0, 1, 2], total))
    return 0
"##);
    assert!(ok, "{err}");
    assert_eq!(out, "118\n[103, 104, 106]\n");
}

#[test]
fn nested_functions_declared_together_call_each_other() {
    let (ok, out, err) = run(r##"fn main() -> Int:
    let step = 1
    fn is_even(n: Int) -> Bool:
        if n == 0:
            return true
        return is_odd(n - step)
    fn is_odd(n: Int) -> Bool:
        if n == 0:
            return false
        return is_even(n - step)
    print(is_even(10))
    print(is_odd(10))
    print(is_odd(7))
    return 0
"##);
    assert!(ok, "{err}");
    assert_eq!(out, "true\nfalse\ntrue\n");
}

#[test]
fn a_recursive_nested_function_is_held_in_a_closure_and_used_by_a_literal() {
    let (ok, out, err) = run(r##"fn main() -> Int:
    let scale = 2
    fn fibs(n: Int) -> Int:
        if n < 2:
            return n * scale
        return fibs(n - 1) + fibs(n - 2)
    let squares = map_list([1, 2, 3], fn(x: Int) -> Int: fibs(x + 5) + x)
    print(squares)
    let again = fibs
    print(again(6))
    return 0
"##);
    assert!(ok, "{err}");
    assert_eq!(out, "[17, 28, 45]\n16\n");
}

#[test]
fn a_recursive_nested_function_stops_at_the_call_depth_limit() {
    let (ok, _, err) = run(r##"fn main() -> Int:
    fn down(k: Int) -> Int:
        if k == 0:
            return 0
        return 1 + down(k - 1)
    print(down(100000))
    return 0
"##);
    assert!(!ok);
    assert!(err.contains("R_CALL_DEPTH"), "{err}");
}

#[test]
fn a_nested_function_can_call_a_later_sibling_that_does_not_call_back() {
    let (ok, out, err) = run(r##"fn main() -> Int:
    let k = 10
    fn first(n: Int) -> Int:
        return second(n) + k
    fn second(n: Int) -> Int:
        return n + k
    print(first(1))
    return 0
"##);
    assert!(ok, "{err}");
    assert_eq!(out, "21\n");
}

#[test]
fn a_nested_function_cannot_see_a_sibling_declared_after_a_statement_between_them() {
    let (ok, _, err) = run(r##"fn main() -> Int:
    fn first(n: Int) -> Int:
        return second(n)
    let k = 5
    fn second(n: Int) -> Int:
        return n + k
    print(first(1))
    return 0
"##);
    assert!(!ok);
    assert!(err.contains("E_NAME_UNKNOWN"), "{err}");
}
