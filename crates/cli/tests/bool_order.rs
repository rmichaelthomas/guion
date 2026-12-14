//! `<`, `<=`, `>` and `>=` on two `Bool` values (artifact format 108): `false < true`.

use std::path::PathBuf;
use std::process::{Command, Output};

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("guion-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(scratch: &Scratch, source: &str) -> Output {
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "main.gu"])
        .current_dir(&scratch.0)
        .env("GUION_NO_PROMPT", "1")
        .output()
        .expect("guion starts")
}

#[test]
fn bool_values_order_with_false_below_true() {
    let scratch = Scratch::new("bool-order");
    let output = run(
        &scratch,
        "fn main() -> Int:\n    let f = false\n    let t = true\n    print(f < t)\n    print(t < f)\n    print(f < f)\n    print(f <= f)\n    print(t <= f)\n    print(t > f)\n    print(f > t)\n    print(t >= t)\n    print(f >= t)\n    return 0\n",
    );
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "true\nfalse\nfalse\ntrue\nfalse\ntrue\nfalse\ntrue\nfalse\n"
    );
}

#[test]
fn a_bool_and_an_int_do_not_order() {
    let scratch = Scratch::new("bool-int-order");
    let output = run(
        &scratch,
        "fn main() -> Int:\n    print(true < 1)\n    return 0\n",
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("E_TYPE_OPERATOR"));
}
