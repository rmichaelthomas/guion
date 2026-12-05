use std::process::Command;

#[test]
fn a_digit_limit_below_a_word_keeps_machine_code_off_and_says_why() {
    let directory = std::env::temp_dir().join(format!("guion-digit-limit-{}", std::process::id()));
    std::fs::create_dir_all(directory.join("src")).unwrap();
    std::fs::write(
        directory.join("guion.toml"),
        "[project]\nname = \"digit-limit\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n\n[runtime]\nmax_integer_digits = 3\n",
    )
    .unwrap();
    std::fs::write(
        directory.join("src/main.gu"),
        "fn sq(x: Int) -> Int:\n    return x * x\n\nfn main() -> Unit:\n    print(sq(41))\n",
    )
    .unwrap();
    let guion = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_guion"))
            .args(args)
            .current_dir(&directory)
            .output()
            .expect("guion starts")
    };
    let run = guion(&["run", "src/main.gu"]);
    assert!(!run.status.success());
    assert!(
        String::from_utf8_lossy(&run.stderr).contains("R_INTEGER_LIMIT"),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(run.stdout.is_empty());
    let speed = guion(&["inspect", "--speed", "--json", "src/main.gu"]);
    assert!(speed.status.success());
    let report: guion_json::Value = guion_json::from_slice(&speed.stdout).unwrap();
    let sq = report["functions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["function"] == "sq")
        .expect("sq is listed");
    assert_eq!(sq["runs_as"], "interpreter");
    assert_eq!(sq["reason_code"], "integer_digit_limit");
    let _ = std::fs::remove_dir_all(&directory);
}
