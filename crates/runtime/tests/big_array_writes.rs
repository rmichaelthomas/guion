//! `array_set` on a big array, in a loop, writes in place. A reclamation at a safepoint (due once
//! 16 MiB are charged) stored the live arrays again as views not marked owned, so the next write
//! copied the whole array; and the copy charged enough to make the next reclamation due, so an
//! array of 16 MiB or more was copied by every write (a 2,100,000-element `Array[f64]` took 1.2
//! ms a write instead of nothing). The writes below take well under a second; copying every
//! one takes half a minute.

#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

#[cfg(feature = "jit")]
#[test]
fn a_big_array_is_written_in_place_after_a_reclamation() {
    use guion_runtime::{HostPolicy, Runtime};
    let source = "fn fill(carry: Array[f64], n: Int) -> Array[f64]:
    var out = array_f64_zeros([n])
    if array_size(carry) > 1:
        set out = carry
    var i = 0
    while i < 20000:
        set out = array_set(out, (i * 7919) % n, 1.5)
        set i = i + 1
    return out

fn run(n: Int, windows: Int) -> Array[f64]:
    var carry = array_f64_zeros([1])
    var w = 0
    while w < windows:
        let out = fill(carry, n)
        set carry = out
        set w = w + 1
    return carry

fn main() -> Int:
    let a = run(2100000, 3)
    return array_size(a)
";
    let artifact = guion_compiler::compile("big.gu", source).expect("program compiles");
    let mut runtime = Runtime::new()
        .load(
            artifact,
            HostPolicy {
                instruction_limit: 5_000_000_000,
                ..HostPolicy::default()
            },
        )
        .expect("loads");
    let started = std::time::Instant::now();
    let result = runtime.invoke("main", vec![]);
    assert!(result.is_ok(), "{result:?}");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(8),
        "60,000 writes into a 17 MB array took {:?}",
        started.elapsed()
    );
}
