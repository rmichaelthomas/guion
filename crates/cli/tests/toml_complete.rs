//! The complete `std:toml` (artifact format 102): TOML 1.1 and strict 1.0 reading, typed getters, tagged and
//! plain JSON, every kind of value put, removal, and a document that keeps every byte an edit does not touch.

#[path = "common/older_ops.rs"]
mod older_ops;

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

fn guion(scratch: &Scratch, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(args)
        .current_dir(&scratch.0)
        .env("GUION_NO_PROMPT", "1")
        .output()
        .expect("guion starts")
}

fn stdout_of(name: &str, source: &str) -> String {
    let scratch = Scratch::new(name);
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
    let output = guion(&scratch, &["run", "main.gu"]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

const HEAD: &str = "import \"std:toml\"\nimport \"std:json\"\nimport \"std:types\"\nimport \"std:time\"\n\nfn show(result: Result[Text, StdError]) -> Text:\n    match result:\n        Ok(text):\n            return text\n        Err(problem):\n            return \"ERR \" + problem.code + \" @\" + int_to_text(problem.line) + \":\" + int_to_text(problem.column)\n\n";

#[test]
fn versions_read_what_they_allow() {
    let out = stdout_of(
        "toml-versions",
        &format!(
            "{HEAD}fn main() -> Int:\n    let source = \"t = {{\\n  a = 1,\\n}}\\n\"\n    match toml_parse_version(source, \"1.0\"):\n        Ok(document):\n            print(\"ok\")\n        Err(problem):\n            print(problem.code + \" @\" + int_to_text(problem.line) + \":\" + int_to_text(problem.column))\n    match toml_parse_version(source, \"1.1\"):\n        Ok(document):\n            print(\"ok \" + toml_version(document))\n        Err(problem):\n            print(problem.code)\n    match toml_parse(source):\n        Ok(document):\n            print(\"default \" + toml_version(document))\n        Err(problem):\n            print(problem.code)\n    match toml_parse_version(\"a = 1\\n\", \"2.0\"):\n        Ok(document):\n            print(\"ok\")\n        Err(problem):\n            print(problem.code)\n    match toml_parse_version(\"e = \\\"\\\\e\\\"\\n\", \"1.0\"):\n        Ok(document):\n            print(\"ok\")\n        Err(problem):\n            print(problem.code)\n    match toml_parse_version(\"t = 07:32\\n\", \"1.1\"):\n        Ok(document):\n            print(show(toml_get_datetime(document, [\"t\"])))\n        Err(problem):\n            print(problem.code)\n    return 0\n"
        ),
    );
    assert_eq!(
        out,
        "E_TOML_PARSE @1:6\nok 1.1\ndefault 1.1\nE_TOML_VERSION\nE_TOML_PARSE\n07:32\n"
    );
}

#[test]
fn typed_getters_and_the_tagged_form() {
    let out = stdout_of(
        "toml-typed",
        &format!(
            "{HEAD}fn main() -> Int:\n    let document = unwrap(toml_parse(\"f = 1.5\\nx = nan\\nwhen = 1979-05-27T07:32:00Z\\nday = 1979-05-27\\n[[srv]]\\nname = \\\"a\\\"\\n[[srv]]\\nname = \\\"b\\\"\\n\"))\n    print(show(toml_kind(document, [\"srv\"])))\n    print(show(toml_kind(document, [\"nope\"])))\n    print(show(toml_kind(document, [\"when\"])))\n    match toml_get_float(document, [\"f\"]):\n        Ok(value):\n            print(float_to_text(value))\n        Err(problem):\n            print(problem.code)\n    match toml_get_float(document, [\"x\"]):\n        Ok(value):\n            print(\"float\")\n        Err(problem):\n            print(problem.code)\n    match toml_get(document, [\"x\"]):\n        Ok(value):\n            print(value.kind + \" \" + value.text + \" \" + json_stringify(value.tagged))\n        Err(problem):\n            print(problem.code)\n    match toml_get_instant(document, [\"when\"]):\n        Ok(instant):\n            print(int_to_text(instant.unix_microseconds))\n        Err(problem):\n            print(problem.code)\n    match toml_get_instant(document, [\"day\"]):\n        Ok(instant):\n            print(\"instant\")\n        Err(problem):\n            print(problem.code)\n    match toml_get_date(document, [\"day\"]):\n        Ok(date):\n            print(int_to_text(date.year) + \"-\" + int_to_text(date.month) + \"-\" + int_to_text(date.day))\n        Err(problem):\n            print(problem.code)\n    match toml_get_array_of_tables(document, [\"srv\"]):\n        Ok(tables):\n            print(int_to_text(len(tables)))\n            for table in tables:\n                print(table.kind + \" \" + json_stringify(table.tagged))\n        Err(problem):\n            print(problem.code)\n    print(show(toml_get_datetime(document, [\"day\"])))\n    match toml_len(document, [\"srv\"]):\n        Ok(count):\n            print(int_to_text(count))\n        Err(problem):\n            print(problem.code)\n    return 0\n"
        ),
    );
    assert_eq!(
        out,
        "array-of-tables\nERR E_TOML_MISSING @0:0\ndatetime\n1.5\nE_TOML_FLOAT\nfloat nan {\"type\":\"float\",\"value\":\"nan\"}\n296638320000000\nE_TOML_TYPE\n1979-5-27\n2\ntable {\"name\":{\"type\":\"string\",\"value\":\"a\"}}\ntable {\"name\":{\"type\":\"string\",\"value\":\"b\"}}\n1979-05-27\n2\n"
    );
}

#[test]
fn json_in_and_out_is_exact() {
    let out = stdout_of(
        "toml-json",
        &format!(
            "{HEAD}fn main() -> Int:\n    let document = unwrap(toml_parse(\"x = nan\\ny = inf\\nz = 0xff\\nday = 2020-01-01\\n[t]\\nk = [1, 2]\\n\"))\n    match toml_to_json(document):\n        Ok(value):\n            print(\"plain\")\n        Err(problem):\n            print(problem.code + \" \" + problem.message)\n    match toml_to_tagged_json(document):\n        Ok(value):\n            print(json_stringify(value))\n            match toml_from_tagged_json(value):\n                Ok(copy):\n                    print(toml_render(copy))\n                Err(problem):\n                    print(problem.code)\n        Err(problem):\n            print(problem.code)\n    let plain = unwrap(toml_parse(\"a = 1\\nb = [\\\"x\\\", 2.5]\\n[c]\\nd = true\\n\"))\n    match toml_to_json(plain):\n        Ok(value):\n            print(json_stringify(value))\n            match toml_from_json(value):\n                Ok(copy):\n                    print(toml_render(copy))\n                Err(problem):\n                    print(problem.code)\n        Err(problem):\n            print(problem.code)\n    match toml_from_json(json_array()):\n        Ok(copy):\n            print(\"ok\")\n        Err(problem):\n            print(problem.code)\n    return 0\n"
        ),
    );
    assert_eq!(
        out,
        "E_TOML_JSON a float that is inf or nan has no JSON form\n{\"day\":{\"type\":\"date-local\",\"value\":\"2020-01-01\"},\"t\":{\"k\":[{\"type\":\"integer\",\"value\":\"1\"},{\"type\":\"integer\",\"value\":\"2\"}]},\"x\":{\"type\":\"float\",\"value\":\"nan\"},\"y\":{\"type\":\"float\",\"value\":\"inf\"},\"z\":{\"type\":\"integer\",\"value\":\"255\"}}\nday = 2020-01-01\nx = nan\ny = inf\nz = 255\n\n[t]\nk = [1, 2]\n\n{\"a\":1,\"b\":[\"x\",2.5],\"c\":{\"d\":true}}\na = 1\nb = [\"x\", 2.5]\n\n[c]\nd = true\n\nE_TOML_TYPE\n"
    );
}

#[test]
fn edits_keep_every_byte_they_do_not_touch() {
    let out = stdout_of(
        "toml-edit",
        &format!(
            "{HEAD}fn main() -> Int:\n    let document = unwrap(toml_parse(\"# top\\ntitle = \\\"x\\\"  # t\\n\\n[[srv]]\\nname = \\\"a\\\"\\n\\n[[srv]]\\nname = \\\"b\\\"\\n\\n[opts]\\nflags = [1, 2]\\n\"))\n    let a = toml_put_json(document, [\"opts\", \"extra\"], unwrap(json_parse(\"{{\\\"a\\\": [1, {{\\\"b\\\": 2}}]}}\")))\n    let b = toml_put_datetime(document, [\"opts\", \"at\"], \"2020-01-02T03:04:05+09:00\")\n    let c = toml_put_float(document, [\"opts\", \"ratio\"], 0.25)\n    let d = toml_remove(document, [\"srv\", \"0\"])\n    let e = toml_put_json_inline(document, [\"opts\", \"inline\"], unwrap(json_parse(\"{{\\\"k\\\": 1}}\")))\n    let f = toml_put_json(document, [\"title\"], unwrap(json_parse(\"\\\"y\\\"\")))\n    let g = toml_put_array_of_tables(document, [\"people\"], [unwrap(json_parse(\"{{\\\"n\\\": 1}}\")), unwrap(json_parse(\"{{\\\"n\\\": 2}}\"))])\n    match toml_remove(document, [\"nothing\"]):\n        Ok(removed):\n            if removed:\n                print(\"removed\")\n            else:\n                print(\"removed nothing\")\n        Err(problem):\n            print(problem.code)\n    print(toml_render(document))\n    return 0\n"
        ),
    );
    assert_eq!(
        out,
        "removed nothing\n# top\ntitle = \"y\"  # t\n\n[[srv]]\nname = \"b\"\n\n[opts]\nflags = [1, 2]\nat = 2020-01-02T03:04:05+09:00\nratio = 0.25\ninline = { k = 1 }\n\n[opts.extra]\na = [1, { b = 2 }]\n\n[[people]]\nn = 1\n\n[[people]]\nn = 2\n\n"
    );
}

#[test]
fn errors_say_where_and_why() {
    let out = stdout_of(
        "toml-errors",
        &format!(
            "{HEAD}fn main() -> Int:\n    match toml_parse(\"a = 1\\nb = \\n\"):\n        Ok(document):\n            print(\"ok\")\n        Err(problem):\n            print(problem.code + \" @\" + int_to_text(problem.line) + \":\" + int_to_text(problem.column))\n    let document = unwrap(toml_parse(\"a = 1\\n[t]\\nx = 2\\n\"))\n    print(show(toml_get_text(document, [\"a\"])))\n    print(show(toml_get_datetime(document, [\"a\"])))\n    match toml_put_datetime(document, [\"t\", \"when\"], \"not a date\"):\n        Ok(done):\n            print(\"ok\")\n        Err(problem):\n            print(problem.code)\n    match toml_put_json(document, [\"a\", \"deeper\"], json_int(1)):\n        Ok(done):\n            print(\"ok\")\n        Err(problem):\n            print(problem.code)\n    match toml_put_json(document, [], json_int(1)):\n        Ok(done):\n            print(\"ok\")\n        Err(problem):\n            print(problem.code)\n    return 0\n"
        ),
    );
    assert_eq!(
        out,
        "E_TOML_PARSE @2:5\nERR E_TOML_TYPE @0:0\nERR E_TOML_TYPE @0:0\nE_TOML_DATETIME\nE_TOML_TYPE\nE_TOML_KEY\n"
    );
}

/// The artifact stamped one format below 102 is `E_ARTIFACT_VERSION` on write and on read, and an older
/// artifact that does not use the new functions still loads.
#[test]
fn the_new_instructions_need_format_102() {
    use guion_model::Artifact;
    let scratch = Scratch::new("toml-gate");
    std::fs::write(
        scratch.0.join("main.gu"),
        format!("{HEAD}fn main() -> Int:\n    let document = unwrap(toml_parse(\"a = 1\\n\"))\n    print(show(toml_kind(document, [\"a\"])))\n    return 0\n"),
    )
    .unwrap();
    let built = scratch.0.join("main.gub");
    let output = guion(
        &scratch,
        &["build", "main.gu", "--output", built.to_str().unwrap()],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let current = std::fs::read(&built).unwrap();
    let mut artifact = Artifact::from_bytes(&current).unwrap();
    assert_eq!(artifact.format_version, Artifact::CURRENT_VERSION);
    assert!(artifact.format_version >= 102);
    assert!(artifact.functions.iter().any(|function| function
        .code
        .iter()
        .any(|i| matches!(i.op, guion_model::Op::TomlKind))));
    artifact.format_version = 101;
    assert_eq!(artifact.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
    let mut old = current;
    old = before_labels(&old);
    old[4..8].copy_from_slice(&101u32.to_le_bytes());
    assert_eq!(
        Artifact::from_bytes(&old).unwrap_err().code,
        "E_ARTIFACT_VERSION"
    );
}

/// Format 106 added a label count to every record field. A test that patches an older format
/// number into a current artifact's header first re-encodes the body at format 105, the layout
/// the older formats share, so only the instruction gate it tests can refuse it.
fn before_labels(bytes: &[u8]) -> Vec<u8> {
    let mut artifact = guion_model::Artifact::from_bytes(bytes).expect("a current artifact");
    older_ops::replace_newer_ops(&mut artifact);
    artifact.format_version = 105;
    artifact
        .to_bytes()
        .expect("no labels and nothing newer than format 105")
}

/// The getters from before format 102 follow array positions like the newer ones, and a path that
/// leads nowhere says why instead of naming a type the value does have.
#[test]
fn every_getter_follows_array_positions() {
    let out = stdout_of(
        "toml-positions",
        &format!(
            "{HEAD}fn why(result: Result[Text, StdError]) -> Text:\n    match result:\n        Ok(text):\n            return text\n        Err(problem):\n            return problem.code + \": \" + problem.message\n\nfn main() -> Int:\n    let d = unwrap(toml_parse(\"a = [\\\"x\\\"]\\n\\n[[s]]\\nname = \\\"web\\\"\\nport = 80\\non = true\\ntags = [\\\"t\\\"]\\n\"))\n    print(why(toml_get_text(d, [\"a\", \"0\"])))\n    print(why(toml_get_text(d, [\"s\", \"0\", \"name\"])))\n    print(unwrap(toml_get_int(d, [\"s\", \"0\", \"port\"])))\n    print(unwrap(toml_get_bool(d, [\"s\", \"0\", \"on\"])))\n    print(len(unwrap(toml_get_text_list(d, [\"s\", \"0\", \"tags\"]))))\n    print(len(unwrap(toml_keys(d, [\"s\", \"0\"]))))\n    print(toml_has(d, [\"s\", \"0\", \"name\"]))\n    print(toml_has(d, [\"s\", \"1\", \"name\"]))\n    print(why(toml_get_text(d, [\"s\", \"1\", \"name\"])))\n    print(why(toml_get_text(d, [\"s\", \"name\"])))\n    print(why(toml_get_text(d, [\"a\", \"0\", \"b\"])))\n    print(why(toml_kind(d, [\"s\", \"0\", \"nope\"])))\n    print(unwrap(toml_put_text(d, [\"s\", \"0\", \"name\"], \"api\")) == unwrap(toml_put_int(d, [\"s\", \"0\", \"extra\"], 1)))\n    print(why(toml_get_text(d, [\"s\", \"0\", \"name\"])))\n    print(unwrap(toml_get_int(d, [\"s\", \"0\", \"extra\"])))\n    return 0\n"
        ),
    );
    assert_eq!(
        out,
        "x\nweb\n80\ntrue\n1\n4\ntrue\nfalse\nE_TOML_TYPE: there is no value at s.1.name: s has 1 item, counted from 0\nE_TOML_TYPE: there is no value at s.name: s is an array, so `name` must be a position such as `0`\nE_TOML_TYPE: there is no value at a.0.b: a.0 is a string, which holds no other values\nE_TOML_MISSING: there is no value at s.0.nope: s.0 has no key `nope`\ntrue\napi\n1\n"
    );
}
