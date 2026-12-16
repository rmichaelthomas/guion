//! The register form's entry table: an original instruction that a fused compare-and-branch
//! stands for must not enter at the branch's zero-fuel follow-up jump.
//!
//! `a >= x and b <= n - y` compiles to `...; LessEqual; Jump(L2); L1: Const(false); L2:
//! JumpIfFalse(T)`. The register form folds the comparison and the jump through the test into one
//! branch, then a `Jump` past the test that keeps the branch's start. When the branch's operands
//! were still in locals (it has a stack recipe, so it cannot be entered), the follow-up `Jump`
//! became the entry for the comparison; the stack interpreter, handing back there after running
//! the subtraction itself, skipped the comparison and took the true way. Known issue 64.

use guion_compiler::compile;
use guion_runtime::{HostPolicy, Runtime};

fn output(source: &str, runtime: Runtime) -> String {
    let artifact = compile("entry.gu", source)
        .unwrap_or_else(|error| panic!("{} {}", error.code, error.message));
    let policy = HostPolicy {
        instruction_limit: 50_000_000_000,
        ..HostPolicy::default()
    };
    let mut instance = runtime.load(artifact, policy).expect("artifact loads");
    instance
        .invoke("main", vec![])
        .unwrap_or_else(|error| panic!("{}: {}", error.code, error.message));
    instance.take_output()
}

// Many iterations of the same shape, so that the stack interpreter hands back at every position of
// the condition at some point (each fuel slice ends somewhere else in it).
const LOOP: &str = r#"record Bounds:
    low: Int
    high: Int

fn count_inside(b: Bounds, xs: List[Int], n: Int) -> Int:
    var count = 0
    for x in xs:
        if x >= b.low and x <= n - b.high:
            set count = count + 1
    return count

fn main() -> Unit:
    var xs: List[Int] = []
    var i = 0
    while i < 200000:
        set xs = list_push(xs, i % 100)
        set i = i + 1
    print(count_inside(Bounds(10, 30), xs, 100))
"#;

#[test]
fn every_hand_back_point_of_a_fused_and_test_keeps_the_comparison() {
    // x in 10..=70 of 0..100, 2,000 times.
    assert_eq!(output(LOOP, Runtime::vm_only()), "122000\n");
    assert_eq!(output(LOOP, Runtime::new()), "122000\n");
}
