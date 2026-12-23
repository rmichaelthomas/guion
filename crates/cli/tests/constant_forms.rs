//! Every kind of expression a constant may hold gives the value the same expression has inside a
//! function, and the same error: the compiler works constants out on a host of its own
//! (`ConstantHost`), which must answer for all of them.

use guion_compiler::compile;
use guion_runtime::{HostPolicy, Runtime};

const HEAD: &str = "record P:
    n: Int
    t: Text

enum Shape:
    Dot
    Circle(radius: Int)

let XS = [4, 1, 3, 2]
let FS = [1.5, 2.25]
let TS = [\"b\", \"a\"]
let M = {\"a\": 1, \"b\": 2}
let N = {1: \"x\", 2: \"y\"}
let S = set_of([3, 1, 2])
let W = \"héllo wörld\"
let R = P(n = 3, t = \"q\")
let GRID = [[1, 2], [3, 4]]

";

fn run(source: &str) -> Result<String, String> {
    let artifact = compile("forms.gu", source).map_err(|error| error.code.to_string())?;
    let mut instance = Runtime::new()
        .load(artifact, HostPolicy::default())
        .map_err(|error| error.code.to_string())?;
    instance
        .invoke("main", vec![])
        .map_err(|error| error.code.to_string())?;
    Ok(instance.take_output())
}

#[test]
fn a_constant_has_the_value_of_its_expression() {
    let forms = [
        "1 + 2 * 3 - 4",
        "7 // 2 + 7 % 4 - (-9)",
        "7 / 2",
        "123456789012345678901234567890 * 987654321",
        "1.5 * 2.0 - 0.25",
        "3.0 / 8.0",
        "-2.5",
        "not true",
        "true and false or true",
        "1 < 2",
        "\"a\" < \"b\"",
        "1.5 >= 2.5",
        "\"a\" + \"b\"",
        "XS == [4, 1, 3, 2]",
        "M != {\"a\": 1}",
        "S == set_of([1, 2, 3])",
        "R == P(n = 3, t = \"q\")",
        "XS + [9]",
        "[XS, XS]",
        "[FS, [0.5]]",
        "{\"k\": XS, \"j\": [7]}",
        "{1: M}",
        "XS[2]",
        "FS[1]",
        "GRID[1][0]",
        "M[\"b\"]",
        "N[2]",
        "R.t",
        "[R, P(n = 1, t = W)][1].t",
        "XS[1:3]",
        "XS[:2]",
        "XS[2:]",
        "FS[0:1]",
        "TS[1:]",
        "W[1:5]",
        "W[6:]",
        "3 in XS",
        "9 not in XS",
        "1.5 in FS",
        "\"a\" in TS",
        "\"a\" in M",
        "5 in N",
        "\"wör\" in W",
        "2 in S",
        "set_of([\"b\", \"a\", \"b\"])",
        "set_new[Int]()",
        "(1, \"a\")",
        "((1, 2), [3])",
        "[(1, true)]",
        "Circle(3)",
        "[Dot, Circle(2)]",
        "f\"{XS} {M} {R} {W}\"",
        "f\"{1.23456:.2f}|{W:<14}|{42:>6}|{42:06}|{1234567:,}|{7:^5}|\"",
        "f\"{Circle(3)} {(1, 2)} {S}\"",
    ];
    // One program with every form, and one with each when they do not all agree.
    let source = |forms: &[&str]| {
        let mut constants = String::from(HEAD);
        let mut body = String::from("\nfn main() -> Int:\n");
        for (at, form) in forms.iter().enumerate() {
            constants.push_str(&format!("let C{at} = {form}\n"));
            body.push_str(&format!(
                "    let v{at} = {form}\n    print(C{at})\n    print(v{at})\n"
            ));
        }
        format!("{constants}{body}    return 0\n")
    };
    let check = |forms: &[&str]| {
        let output = run(&source(forms))?;
        let lines: Vec<&str> = output.lines().collect();
        assert_eq!(lines.len(), forms.len() * 2, "{output}");
        for (pair, form) in lines.chunks(2).zip(forms) {
            assert_eq!(pair[0], pair[1], "{form}");
        }
        Ok::<(), String>(())
    };
    if check(&forms).is_err() {
        for form in forms {
            assert_eq!(check(&[form]), Ok(()), "{form}");
        }
        panic!("the forms fail only together");
    }
}

#[test]
fn a_constant_fails_as_its_expression_does() {
    let sound = format!("{HEAD}fn main() -> Int:\n    return 0\n");
    assert_eq!(run(&sound), Ok(String::new()));
    for form in [
        "1 // 0",
        "1 % 0",
        "1.0 / 0.0",
        "XS[9]",
        "XS[-1]",
        "M[\"z\"]",
        "XS[3:1]",
        "W[2:99]",
        "1e308 * 10.0",
    ] {
        let constant = run(&format!(
            "{HEAD}let C = {form}\n\nfn main() -> Int:\n    print(C)\n    return 0\n"
        ));
        let inside = run(&format!(
            "{HEAD}fn main() -> Int:\n    print({form})\n    return 0\n"
        ));
        assert_eq!(constant, inside, "{form}");
        assert_ne!(constant, Err("R_HOST_UNSUPPORTED".to_owned()), "{form}");
    }
}
