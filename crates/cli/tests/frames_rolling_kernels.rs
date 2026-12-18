//! Format-114 rolling window kernels used by the `frames` package: `array_rolling_min`,
//! `array_rolling_max` and `array_rolling_quantile` over `[start, end)` bounds.

use std::process::Command;

fn run(name: &str, lines: &str) -> (bool, String, String) {
    let dir = std::env::temp_dir().join(format!(
        "guion-frames-kernels-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut source = String::from("fn main() -> Unit:\n");
    for line in lines.lines() {
        source.push_str("    ");
        source.push_str(line);
        source.push('\n');
    }
    std::fs::write(dir.join("main.gu"), source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "main.gu"])
        .current_dir(&dir)
        .output()
        .expect("guion starts");
    let _ = std::fs::remove_dir_all(&dir);
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn prints(name: &str, lines: &str, expected: &str) {
    let (ok, stdout, stderr) = run(name, lines);
    assert!(ok, "{name} failed: {stderr}");
    assert_eq!(stdout, expected, "{name}");
}

fn fails_with(name: &str, lines: &str, code: &str) {
    let (ok, stdout, stderr) = run(name, lines);
    assert!(!ok, "{name} unexpectedly succeeded: {stdout}");
    assert!(
        stderr.contains(code),
        "{name}: expected {code}, got {stderr}"
    );
    assert!(!stderr.contains("panicked"), "{name} panicked: {stderr}");
}

#[test]
fn rolling_min_and_max_over_sliding_windows() {
    let bounds = "array_i64([0, 0, 1, 2, 3, 1, 2, 3, 4, 5, 1, 1, 1, 1, 1])";
    prints(
        "rolling-minmax",
        &format!("let v = array_f64([3.0, 1.0, 4.0, 1.0, 5.0])\nprint(array_rolling_min(v, {bounds}, array_f64([1.0])))\nprint(array_rolling_max(v, {bounds}, array_f64([1.0])))"),
        "[3, 1, 1, 1, 1, 1, 1, 1, 1, 1]\n[3, 3, 4, 4, 5, 1, 1, 1, 1, 1]\n",
    );
}

#[test]
fn rolling_windows_skip_missing_rows_and_honour_min_periods() {
    prints(
        "rolling-missing",
        "let v = array_f64([1.0, 9.0, 2.0])\nlet b = array_i64([0, 0, 0, 1, 2, 3, 1, 0, 1])\nprint(array_rolling_min(v, b, array_f64([1.0])))\nprint(array_rolling_min(v, b, array_f64([2.0])))\nprint(array_rolling_max(v, b, array_f64([1.0])))",
        "[1, 1, 1, 1, 1, 1]\n[0, 0, 1, 0, 0, 1]\n[1, 1, 2, 1, 1, 1]\n",
    );
}

#[test]
fn rolling_windows_that_move_backwards_are_rebuilt() {
    prints(
        "rolling-backwards",
        "let v = array_f64([5.0, 6.0, 7.0, 8.0])\nlet b = array_i64([2, 0, 1, 0, 4, 1, 3, 4, 1, 1, 1, 1])\nprint(array_rolling_min(v, b, array_f64([1.0])))\nprint(array_rolling_max(v, b, array_f64([1.0])))\nprint(array_rolling_quantile(v, b, array_f64([1.0, 0.5, 0.0])))",
        "[7, 5, 6, 5, 1, 1, 1, 1]\n[8, 5, 7, 8, 1, 1, 1, 1]\n[7.5, 5, 6.5, 6.5, 1, 1, 1, 1]\n",
    );
}

#[test]
fn rolling_quantile_interpolations() {
    let b = "array_i64([0, 0, 0, 0, 1, 2, 3, 4, 1, 1, 1, 1])";
    prints(
        "rolling-quantile",
        &format!("let v = array_f64([4.0, 1.0, 3.0, 2.0])\nprint(array_rolling_quantile(v, {b}, array_f64([1.0, 0.5, 0.0])))\nprint(array_rolling_quantile(v, {b}, array_f64([1.0, 0.5, 1.0])))\nprint(array_rolling_quantile(v, {b}, array_f64([1.0, 0.5, 2.0])))\nprint(array_rolling_quantile(v, {b}, array_f64([1.0, 0.5, 3.0])))\nprint(array_rolling_quantile(v, {b}, array_f64([1.0, 0.5, 4.0])))\nprint(array_rolling_quantile(v, {b}, array_f64([4.0, 0.0, 0.0])))"),
        "[4, 2.5, 3, 2.5, 1, 1, 1, 1]\n[4, 1, 3, 2, 1, 1, 1, 1]\n[4, 4, 3, 3, 1, 1, 1, 1]\n[4, 2.5, 3, 2.5, 1, 1, 1, 1]\n[4, 1, 3, 3, 1, 1, 1, 1]\n[0, 0, 0, 1, 0, 0, 0, 1]\n",
    );
}

#[test]
fn rolling_kernels_check_their_operands() {
    fails_with(
        "rolling-shape",
        "print(array_rolling_min(array_f64([1.0, 2.0]), array_i64([0, 1]), array_f64([1.0])))",
        "R_ARRAY_SHAPE",
    );
    fails_with(
        "rolling-params",
        "print(array_rolling_quantile(array_f64([1.0]), array_i64([0, 1, 1]), array_f64([1.0])))",
        "R_ARRAY_SHAPE",
    );
}

const MOMENT_BOUNDS: &str = "array_i64([0, 0, 1, 2, 1, 2, 3, 4, 1, 1, 1, 1])";

#[test]
fn rolling_moments_sum_mean_var_std() {
    prints(
        "moments-sum",
        &format!("let v = array_f64([1.0, 2.0, 3.0, 4.0])\nprint(array_rolling_moments(v, {MOMENT_BOUNDS}, array_f64([1.0, 0.0, 1.0])))\nprint(array_rolling_moments(v, {MOMENT_BOUNDS}, array_f64([1.0, 1.0, 1.0])))"),
        "[1, 3, 5, 7, 1, 1, 1, 1]\n[1, 1.5, 2.5, 3.5, 1, 1, 1, 1]\n",
    );
    prints(
        "moments-spread",
        &format!("let v = array_f64([1.0, 2.0, 3.0, 4.0])\nprint(array_rolling_moments(v, {MOMENT_BOUNDS}, array_f64([1.0, 2.0, 1.0])))\nprint(array_rolling_moments(v, {MOMENT_BOUNDS}, array_f64([1.0, 3.0, 0.0])))"),
        "[0, 0.5, 0.5, 0.5, 0, 1, 1, 1]\n[0, 0.5, 0.5, 0.5, 1, 1, 1, 1]\n",
    );
}

#[test]
fn rolling_moments_constant_windows_have_zero_variance_and_gaps_are_skipped() {
    prints(
        "moments-flat",
        "let v = array_f64([2.0, 2.0, 2.0])\nprint(array_rolling_moments(v, array_i64([0, 0, 0, 1, 2, 3, 1, 1, 1]), array_f64([1.0, 2.0, 1.0])))",
        "[0, 0, 0, 0, 1, 1]\n",
    );
    prints(
        "moments-gaps",
        "let v = array_f64([1.0, 0.0, 3.0])\nprint(array_rolling_moments(v, array_i64([0, 0, 0, 1, 2, 3, 1, 0, 1]), array_f64([1.0, 1.0, 1.0])))\nprint(array_rolling_moments(v, array_i64([0, 0, 0, 1, 2, 3, 1, 0, 1]), array_f64([2.0, 0.0, 1.0])))",
        "[1, 1, 2, 1, 1, 1]\n[0, 0, 4, 0, 0, 1]\n",
    );
}

#[test]
fn rolling_moments_refuse_wrong_shapes() {
    fails_with(
        "moments-bounds",
        "let v = array_f64([1.0, 2.0])\nprint(array_rolling_moments(v, array_i64([0, 1]), array_f64([1.0, 0.0, 1.0])))",
        "R_ARRAY_SHAPE",
    );
    fails_with(
        "moments-params",
        "let v = array_f64([1.0, 2.0])\nprint(array_rolling_moments(v, array_i64([0, 0, 1, 2, 1, 1]), array_f64([1.0])))",
        "R_ARRAY_SHAPE",
    );
    fails_with(
        "moments-mode",
        "let v = array_f64([1.0, 2.0])\nprint(array_rolling_moments(v, array_i64([0, 0, 1, 2, 1, 1]), array_f64([1.0, 9.0, 1.0])))",
        "R_ARRAY_SHAPE",
    );
}

#[test]
fn ewm_sum_mean_var_and_shapes() {
    prints(
        "ewm-sum",
        "let v = array_f64([1.0, 2.0, 3.0])\nprint(array_ewm(v, array_f64([1.0, 1.0, 1.0, 0.0, 0.0, 0.0]), array_f64([0.5, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0])))",
        "[1, 2.5, 4.25, 1, 1, 1]\n",
    );
    prints(
        "ewm-mean-var",
        "let v = array_f64([1.0, 2.0, 3.0])\nlet aux = array_f64([1.0, 1.0, 1.0, 0.0, 0.0, 0.0])\nlet m = array_ewm(v, aux, array_f64([0.5, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0]))\nprint(array_get(m, 1) > 1.6666666 and array_get(m, 1) < 1.6666667)\nprint(array_get(m, 2) > 2.4285714 and array_get(m, 2) < 2.4285715)\nlet w = array_ewm(array_f64([1.0, 2.0]), array_f64([1.0, 1.0, 0.0, 0.0]), array_f64([0.5, 1.0, 0.0, 0.0, 2.0, 0.0, 0.0]))\nprint(array_get(w, 1) > 0.4999999 and array_get(w, 1) < 0.5000001)\nprint(array_get(w, 2))\nprint(array_get(w, 3))",
        "true\ntrue\ntrue\n0\n1\n",
    );
    fails_with(
        "ewm-aux",
        "print(array_ewm(array_f64([1.0, 2.0]), array_f64([1.0]), array_f64([0.5, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0])))",
        "R_ARRAY_SHAPE",
    );
    fails_with(
        "ewm-params",
        "print(array_ewm(array_f64([1.0, 2.0]), array_f64([1.0, 1.0, 0.0, 0.0]), array_f64([0.5])))",
        "R_ARRAY_SHAPE",
    );
}

#[test]
fn calendar_parts_of_microseconds() {
    // 2024-03-01 10:20:30.5 UTC, 1969-12-31 23:59:59 and 1600-02-29 12:00:00.
    let micros = "array_i64([1709288430500000, -1000000, -11670955200000000])";
    prints(
        "calendar-date",
        &format!("let t = {micros}\nprint(array_calendar(t, 0))\nprint(array_calendar(t, 1))\nprint(array_calendar(t, 2))\nprint(array_calendar(t, 6))"),
        "[2024, 1969, 1600]\n[3, 12, 2]\n[1, 31, 29]\n[4, 2, 1]\n",
    );
    prints(
        "calendar-clock",
        &format!("let t = {micros}\nprint(array_calendar(t, 3))\nprint(array_calendar(t, 4))\nprint(array_calendar(t, 5))"),
        "[10, 23, 12]\n[20, 59, 0]\n[30, 59, 0]\n",
    );
    fails_with(
        "calendar-part",
        "print(array_calendar(array_i64([0]), 7))",
        "R_ARRAY_SHAPE",
    );
}

#[test]
fn select_gives_the_values_at_sorted_ranks() {
    prints(
        "select",
        "let v = array_f64([5.0, 1.0, 4.0, 2.0, 3.0, 2.0])\nprint(array_select(v, array_i64([0, 5, 2, 2, 3])))",
        "[1, 5, 2, 2, 3]\n",
    );
    fails_with(
        "select-rank",
        "print(array_select(array_f64([1.0, 2.0]), array_i64([2])))",
        "R_ARRAY_INDEX",
    );
}
