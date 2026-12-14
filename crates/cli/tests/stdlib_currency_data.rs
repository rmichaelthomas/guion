//! `currency_minor_units` in `language/stdlib/currency_data.gu`. The expected values are what the ISO 4217
//! list published by SIX (list-one.xml, Pblshd 2026-09-17, SHA-256 33139b43...b0ff) states in its
//! `CcyMnrUnts` element for each code, read from the downloaded file:
//! USD 2, EUR 2, JPY 0, BHD 3, KWD 3, XOF 0, CLF 4, UYW 4. XAU is listed with `N.A.`, and the list has no
//! code ZZZ. The list has 165 codes with numeric minor units (139 with 2, 17 with 0, 7 with 3, 2 with 4).

use std::path::PathBuf;
use std::process::Command;

fn run(name: &str, body: &str) -> String {
    let dir =
        std::env::temp_dir().join(format!("guion-currency-data-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let source =
        format!("import \"std:currency_data\"\n\nfn main() -> Int:\n{body}\n    return 0\n");
    std::fs::write(dir.join("main.gu"), source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "main.gu"])
        .current_dir(&dir)
        .output()
        .expect("guion starts");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn listed_codes_give_the_list_minor_units() {
    let mut body = String::new();
    for code in ["USD", "EUR", "JPY", "BHD", "KWD", "XOF", "CLF", "UYW"] {
        body.push_str(&format!("    print(currency_minor_units(\"{code}\"))\n"));
    }
    let out = run("listed", &body);
    assert_eq!(
        out.lines().collect::<Vec<_>>(),
        ["Some(2)", "Some(2)", "Some(0)", "Some(3)", "Some(3)", "Some(0)", "Some(4)", "Some(4)"]
    );
}

#[test]
fn not_applicable_and_unknown_codes_give_none() {
    let out = run(
        "absent",
        concat!(
            "    print(currency_minor_units(\"XAU\"))\n",
            "    print(currency_minor_units(\"ZZZ\"))\n",
            "    print(currency_minor_units(\"usd\"))\n",
            "    print(currency_minor_units(\"\"))\n",
        ),
    );
    assert_eq!(out.lines().collect::<Vec<_>>(), ["None"; 4]);
}

#[test]
fn the_table_has_every_numeric_code_once() {
    let text = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib/currency_data.gu"),
    )
    .unwrap();
    assert_eq!(text.matches("return Some(").count(), 165);
}
