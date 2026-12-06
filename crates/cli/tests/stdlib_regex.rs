use std::process::Command;

fn run_source(name: &str, source: &str) -> std::process::Output {
    let dir = std::env::temp_dir().join(format!("guion-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.gu"), source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "main.gu"])
        .current_dir(&dir)
        .output()
        .expect("guion starts");
    let _ = std::fs::remove_dir_all(&dir);
    output
}

// Expected values below were produced with CPython's re module for the syntax both engines share.
#[test]
fn regex_matches_finds_replaces_and_splits_like_cpython() {
    let source = r##"import "std:regex"
fn main() -> Int:
    assert(unwrap(regex_is_match("^[a-z]+[0-9]{2}$", "abc42")))
    assert(not unwrap(regex_is_match("^[a-z]+[0-9]{2}$", "abc4")))
    assert(unwrap(regex_find_all("[0-9]+", "a1 b22 c333")) == ["1", "22", "333"])
    assert(len(unwrap(regex_find_all("x", "abc"))) == 0)
    let groups = unwrap(unwrap(regex_find("(\\w+)@(\\w+)\\.com", "mail bob@example.com now")))
    assert(groups == ["bob@example.com", "bob", "example"])
    assert(not is_some(unwrap(regex_find("zzz", "abc"))))
    let optional = unwrap(unwrap(regex_find("a(b)?c", "ac")))
    assert(optional == ["ac", ""])
    assert(unwrap(regex_replace("[0-9]+", "a1 b22", "#")) == "a# b#")
    assert(unwrap(regex_replace_first("[0-9]+", "a1 b22", "#")) == "a# b22")
    assert(unwrap(regex_replace("(\\w+) (\\w+)", "hello world", "$2 $1")) == "world hello")
    assert(unwrap(regex_split(",\\s*", "a, b,c,   d")) == ["a", "b", "c", "d"])
    assert(unwrap(regex_find_all("é+", "caféé é")) == ["éé", "é"])
    assert(unwrap(regex_is_match(regex_escape("a.b*c"), "a.b*c")))
    assert(not unwrap(regex_is_match(regex_escape("a.b"), "axb")))
    return 0
"##;
    let output = run_source("regex-basic", source);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn invalid_patterns_return_errors_and_ordinary_matching_stays_linear() {
    let source = r##"import "std:regex"
import "std:types"
fn main() -> Int:
    assert(not is_ok(regex_is_match("(", "x")))
    assert(not is_ok(regex_find_all("[a-", "x")))
    assert(not is_ok(regex_is_match("(?<=a+)b", "ab")))
    assert(not is_ok(regex_is_match("(a)\\2", "aa")))
    match regex_is_match("(", "x"):
        Ok(found):
            return 1
        Err(problem):
            assert(problem.code == "E_REGEX_INVALID")
    var long = ""
    var count = 0
    while count < 30000:
        set long = long + "a"
        set count = count + 1
    assert(unwrap(regex_is_match("(a+)+$", long)))
    assert(not unwrap(regex_is_match("(a+)+b", long)))
    return 0
"##;
    let output = run_source("regex-errors", source);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

// Backreferences, lookaround, atomic groups, possessive quantifiers and conditionals are accepted;
// the expected values come from CPython 3.15's re.
#[test]
fn python_features_match_cpython() {
    let source = r##"import "std:regex"
fn main() -> Int:
    assert(unwrap(regex_is_match("(a)\\1", "aa")))
    assert(not unwrap(regex_is_match("(a)\\1", "ab")))
    assert(unwrap(regex_is_match("(?P<c>.)(?P=c)", "xyy")))
    assert(unwrap(regex_find_all("(?<=a)b", "abab")) == ["b", "b"])
    assert(unwrap(regex_find_all("(?<!a)b", "abbb")) == ["b", "b"])
    assert(unwrap(regex_replace("(?>a+)b", "aaab aab", "X")) == "X X")
    assert(unwrap(regex_replace("a*+b", "aaab", "X")) == "X")
    assert(not unwrap(regex_is_match("a++a", "aaa")))
    assert(unwrap(regex_find_all("(a)?(?(1)b|c)", "abc")) == ["ab", "c"])
    assert(unwrap(regex_is_match("(?i)k", "\u{212a}")))
    return 0
"##;
    let output = run_source("regex-python", source);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn match_records_compiled_patterns_and_python_replacement_match_cpython() {
    let source = r##"import "std:regex"
import "std:types"
fn shout(m: RegexMatch) -> Text:
    return "<" + m.text + ">"

fn main() -> Int:
    let found = unwrap(unwrap(regex_find_match("(?P<y>\\d{4})-(\\d+)?", "on 2026- ok")))
    assert(found.text == "2026-")
    assert(found.start == 3)
    assert(found.end == 8)
    assert(len(found.groups) == 2)
    assert(unwrap(found.groups[0]).start == 3)
    assert(unwrap(found.groups[0]).end == 7)
    assert(not is_some(found.groups[1]))
    assert(unwrap(map_get(found.named, "y")).text == "2026")
    assert(not is_some(unwrap(regex_match("b", "ab"))))
    assert(is_some(unwrap(regex_fullmatch("a+", "aaa"))))
    assert(not is_some(unwrap(regex_fullmatch("a+", "aab"))))
    assert(not is_some(unwrap(regex_search_from("^b", "a\nb", 1))))
    assert(unwrap(unwrap(regex_search_from("b", "abab", 2))).start == 3)
    assert(unwrap(regex_group_names("(?P<a>.)(.)(?P<b>.)")) == ["a", "", "b"])
    assert(unwrap(regex_sub("(\\w+) (\\w+)", "hello world", "\\2 \\1", 0)) == "world hello")
    assert(unwrap(regex_sub("(?P<a>x)", "axbx", "[\\g<a>\\g<a>]", 1)) == "a[xx]bx")
    assert(unwrap(regex_sub("x*", "abxd", "-", 0)) == "-a-b--d-")
    assert(unwrap(regex_split_limit("(,)\\s*", "a, b,c", 1)) == ["a", ",", "b,c"])
    assert(unwrap(regex_split_limit("x*", "axbc", 0)) == ["", "a", "", "b", "c", ""])
    assert(unwrap(regex_replace_count("[0-9]+", "a1 b22 c3", "#", 2)) == "a# b# c3")
    assert(unwrap(regex_replace_with("[0-9]+", "a1 b22", shout)) == "a<1> b<22>")
    let re = unwrap(regex_compile("^b", regex_multiline()))
    assert(unwrap(regex_compiled_is_match(re, "a\nb")))
    assert(not unwrap(regex_is_match("^b", "a\nb")))
    let ci = unwrap(regex_compile("straSSe", regex_ignorecase()))
    assert(unwrap(regex_compiled_is_match(ci, "STRASSE")))
    assert(unwrap(regex_compiled_find_all(ci, "strasse STRASSE")) == ["strasse", "STRASSE"])
    assert(unwrap(regex_compiled_split(re, "a\nb\nc")) == ["a\n", "\nc"])
    return 0
"##;
    let output = run_source("regex-records", source);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn new_functions_report_syntax_size_and_limit_errors_with_codes() {
    let source = r##"import "std:regex"
import "std:types"
fn main() -> Int:
    match regex_compile("ab(", 0):
        Ok(done):
            return 1
        Err(problem):
            assert(problem.code == "E_REGEX_SYNTAX")
            assert(problem.column == 3)
    match regex_compile("a", 4):
        Ok(done):
            return 2
        Err(problem):
            assert(problem.code == "E_REGEX_FLAGS")
    match regex_compile("(((a{1000}){1000}){1000}){1000}", 0):
        Ok(done):
            return 3
        Err(problem):
            assert(problem.code == "E_REGEX_SIZE")
    var long = ""
    var count = 0
    while count < 40:
        set long = long + "a"
        set count = count + 1
    match regex_find_match("(a+)+\\1b", long):
        Ok(found):
            return 4
        Err(problem):
            assert(problem.code == "E_REGEX_LIMIT")
    match regex_sub("a", "a", "\\2", 0):
        Ok(done):
            return 5
        Err(problem):
            assert(problem.code == "E_REGEX_TEMPLATE")
    return 0
"##;
    let output = run_source("regex-codes", source);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn byte_strings_that_are_not_utf8_are_searched_as_bytes() {
    let source = r##"import "std:regex"
fn main() -> Int:
    let data = bytes_from_ints([104, 105, 255, 104, 105, 0, 200])
    let found = unwrap(regex_find_all_bytes("(?-u)h.", data))
    assert(len(found) == 2)
    assert(bytes_to_ints(found[0]) == [104, 105])
    let spans = unwrap(regex_find_all_bytes_spans("(?-u)\\xFF(h)", 0, data))
    assert(spans == [[2, 4, 3, 4]])
    let high = unwrap(regex_find_all_bytes_spans("(?-u)[\\x80-\\xFF]", 0, data))
    assert(high == [[2, 3], [6, 7]])
    let empties = unwrap(regex_find_all_bytes_spans("(?-u)", 0, bytes_from_ints([255, 255])))
    assert(empties == [[0, 0], [1, 1], [2, 2]])
    return 0
"##;
    let output = run_source("regex-bytes", source);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
