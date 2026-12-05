//! Equivalence for the typed request and resume readers (build 5, lane A): every request and
//! resume text below, valid, mutated or cut short, must get the response that was recorded from
//! the `serde`-based reader on `main`, including the error message, line and column.
//!
//! `GUION_JSON_RECORD=1` rewrites the fixture instead of checking it. Module state is per
//! thread, so everything runs in one test.

use guion_compiler::compile;
use guion_vm_wasm::*;
use std::path::{Path, PathBuf};

fn fixture_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../evaluation/development/json/fixtures/baseline-wasm-requests.tsv")
}

const PROGRAM: &str = "extern host \"app:ask\" fn ask(id: Int) -> Text\n\nfn echo(value: Int) -> Int:\n    return value\n\nfn greet(name: Text) -> Text:\n    return \"Hello, \" + name\n\nfn pause() -> Text:\n    return ask(1)\n\nfn main() -> Int:\n    return 0\n";

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }

    /// One of the first `good` items four times in five, otherwise any item.
    fn lean<'a, T>(&mut self, items: &'a [T], good: usize) -> &'a T {
        if self.below(5) < 4 {
            &items[self.below(good)]
        } else {
            self.pick(items)
        }
    }
}

fn wire_values() -> Vec<&'static str> {
    vec![
        r#"{"type":"Int","value":"12"}"#,
        r#"{"type":"Int","value":12}"#,
        r#"{"type":"Float64","value":"1.5"}"#,
        r#"{"type":"Bool","value":true}"#,
        r#"{"type":"Bool","value":"true"}"#,
        r#"{"type":"Text","value":"Ada"}"#,
        r#"{"type":"Text","value":null}"#,
        r#"{"type":"Bytes","value":"AAEC"}"#,
        r#"{"type":"Unit"}"#,
        r#"{"type":"Unit","value":null}"#,
        r#"{"type":"Unit","value":1}"#,
        r#"{"value":"Ada","type":"Text"}"#,
        r#"{"type":"List","value":[{"type":"Int","value":"1"},{"type":"Text","value":"x"}]}"#,
        r#"{"type":"List","value":{}}"#,
        r#"{"type":"Map","value":[{"key":"a","value":{"type":"Int","value":"1"}}]}"#,
        r#"{"type":"Map","value":[{"key":"a"}]}"#,
        r#"{"type":"Map","value":[{"key":"a","value":{"type":"Unit"},"extra":1}]}"#,
        r#"{"type":"Record","value":{"name":"P","fields":[{"name":"x","value":{"type":"Int","value":"1"}}]}}"#,
        r#"{"type":"Record","value":{"name":"P"}}"#,
        r#"{"type":"Record","value":{"name":"P","fields":[],"more":0}}"#,
        r#"{"type":"OptionNone"}"#,
        r#"{"type":"OptionSome","value":{"type":"Int","value":"3"}}"#,
        r#"{"type":"ResultOk","value":{"type":"Unit"}}"#,
        r#"{"type":"ResultErr","value":{"type":"Text","value":"bad"}}"#,
        r#"{"type":"Json","value":{"a":[1,2.50,{"b":null}],"c":12345678901234567890}}"#,
        r#"{"type":"Json","value":null}"#,
        r#"{"type":"Nope","value":1}"#,
        r#"{"type":"Int","value":"1","value":"2"}"#,
        r#"{"type":"Int","type":"Int","value":"1"}"#,
        r#"{"type":"Int","value":"1","extra":2}"#,
        r#"{"value":"1"}"#,
        r#"{"type":"Int"}"#,
        r#"{}"#,
        r#"[]"#,
        r#""Int""#,
        r#"7"#,
        r#"null"#,
    ]
}

fn requests() -> Vec<String> {
    let mut rng = Rng(0x7761_736d_0001);
    let mut out: Vec<String> = Vec::new();
    let abis = [
        r#"{"major":1,"minor":0}"#,
        r#"{"major":1,"minor":1}"#,
        r#"{"major":2,"minor":0}"#,
        r#"{"major":1}"#,
        r#"{"major":1,"minor":0,"patch":1}"#,
        r#"{"major":-1,"minor":0}"#,
        r#"{"major":70000,"minor":0}"#,
        r#"{"major":1.0,"minor":0}"#,
        r#"{"major":"1","minor":0}"#,
        r#"[1,0]"#,
        r#"1"#,
    ];
    let entries = [
        r#""echo""#,
        r#""greet""#,
        r#""pause""#,
        r#""main""#,
        r#""""#,
        r#""nope""#,
        "5",
        "null",
    ];
    let limits = [
        "",
        r#","limits":{"steps":1000,"outputBytes":1024}"#,
        r#","limits":{"steps":1000}"#,
        r#","limits":null"#,
        r#","limits":{}"#,
        r#","limits":{"steps":-1}"#,
        r#","limits":{"steps":4294967296}"#,
        r#","limits":{"steps":1.5}"#,
        r#","limits":{"steps":"1"}"#,
        r#","limits":{"outputBytes":1,"allowRaisedSteps":true}"#,
        r#","limits":{"allowRaisedSizes":true,"steps":10}"#,
        r#","limits":{"allowRaisedSizes":1}"#,
        r#","limits":{"output_bytes":1}"#,
        r#","limits":{"steps":1,"steps":2}"#,
        r#","limits":{"steps":1,"extra":2}"#,
        r#","limits":[]"#,
    ];
    let capabilities = [
        "[]",
        r#"["app:ask"]"#,
        r#"["app:ask","app:ask"]"#,
        r#"["document.read"]"#,
        "[1]",
        "{}",
        "null",
        r#"[""]"#,
    ];
    for index in 0..4000 {
        let abi = *rng.lean(&abis, 2);
        let entry = *rng.lean(&entries, 4);
        let argument_count = rng.below(3);
        let values = wire_values();
        let arguments: Vec<&str> = (0..argument_count)
            .map(|_| *rng.lean(&values, 26))
            .collect();
        let arguments = if rng.below(12) == 0 {
            "{}".to_owned()
        } else {
            format!("[{}]", arguments.join(","))
        };
        let capability = *rng.lean(&capabilities, 2);
        let limit = *rng.lean(&limits, 3);
        let mut text = match rng.below(9) {
            0 => format!(r#"{{"entry":{entry},"abi":{abi},"arguments":{arguments},"capabilities":{capability}{limit}}}"#),
            1 => format!(r#"{{"abi":{abi},"entry":{entry},"arguments":{arguments}{limit}}}"#),
            2 => format!(r#"{{"abi":{abi},"entry":{entry},"capabilities":{capability}{limit}}}"#),
            3 => format!(r#"{{"abi":{abi},"entry":{entry},"arguments":{arguments},"capabilities":{capability},"extra":true{limit}}}"#),
            4 => format!(" {{ \"abi\" : {abi} ,\n \"entry\" : {entry} ,\n \"arguments\" : {arguments} ,\n \"capabilities\" : {capability} {limit} }} "),
            _ => format!(r#"{{"abi":{abi},"entry":{entry},"arguments":{arguments},"capabilities":{capability}{limit}}}"#),
        };
        if index % 3 == 1 {
            text = mutate(&mut rng, &text);
        }
        out.push(text);
    }
    // Every cut of two representative requests.
    for base in [
        r#"{"abi":{"major":1,"minor":1},"entry":"greet","arguments":[{"type":"Text","value":"Ada"},{"type":"Map","value":[{"key":"k","value":{"type":"Unit"}}]}],"capabilities":["app:ask"],"limits":{"steps":1000,"outputBytes":64,"allowRaisedSteps":false}}"#,
        "{\n  \"abi\": {\"major\": 1, \"minor\": 0},\n  \"entry\": \"echo\",\n  \"arguments\": [{\"type\": \"Int\", \"value\": \"5\"}],\n  \"capabilities\": []\n}\n",
    ] {
        for end in 0..=base.len() {
            if base.is_char_boundary(end) {
                out.push(base[..end].to_owned());
            }
        }
    }
    out.push(String::new());
    out.push("not json".to_owned());
    out
}

fn resumes() -> Vec<String> {
    let mut rng = Rng(0x7761_736d_0002);
    let mut out = Vec::new();
    let values = wire_values();
    let errors = [
        r#"{"message":"quota exceeded"}"#,
        r#"{"message":1}"#,
        r#"{}"#,
        r#"{"message":"x","code":1}"#,
        r#"null"#,
        r#""x""#,
    ];
    let ids = [
        "1",
        "2",
        "0",
        "-1",
        "1.0",
        r#""1""#,
        "18446744073709551615",
        "18446744073709551616",
        "null",
    ];
    for index in 0..2000 {
        let id = *rng.lean(&ids, 1);
        let mut text = match rng.below(6) {
            0 => format!(r#"{{"id":{id},"result":{}}}"#, rng.lean(&values, 26)),
            1 => format!(r#"{{"id":{id},"error":{}}}"#, rng.lean(&errors, 1)),
            2 => format!(r#"{{"id":{id}}}"#),
            3 => format!(
                r#"{{"id":{id},"result":{},"error":{}}}"#,
                rng.lean(&values, 26),
                rng.lean(&errors, 1)
            ),
            4 => format!(
                r#"{{"result":{},"id":{id},"extra":0}}"#,
                rng.lean(&values, 26)
            ),
            _ => format!(r#"{{"id":{id},"result":null}}"#),
        };
        if index % 3 == 1 {
            text = mutate(&mut rng, &text);
        }
        out.push(text);
    }
    out.push(String::new());
    out.push("{".to_owned());
    out
}

fn mutate(rng: &mut Rng, text: &str) -> String {
    let mut bytes = text.as_bytes().to_vec();
    for _ in 0..=rng.below(2) {
        if bytes.is_empty() {
            break;
        }
        let at = rng.below(bytes.len());
        match rng.below(5) {
            0 => bytes[at] = *rng.pick(b"{}[],:\"\\0e.-xn 1tf"),
            1 => {
                bytes.remove(at);
            }
            2 => bytes.insert(at, *rng.pick(b"{}[],:\"\\0e.-1 \n")),
            3 => bytes.truncate(at),
            _ => {
                let end = (at + 1 + rng.below(12)).min(bytes.len());
                let copy = bytes[at..end].to_vec();
                bytes.splice(at..at, copy);
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn clean(text: &[u8]) -> String {
    String::from_utf8_lossy(text)
        .replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
}

fn render(label: &str, index: usize, outcome: std::thread::Result<(Vec<u8>, u32)>) -> String {
    match outcome {
        Err(_) => format!("{label}/{index:05}\tPANIC"),
        Ok((response, status)) => format!("{label}/{index:05}\t{status}\t{}", clean(&response)),
    }
}

#[test]
fn requests_match_the_recorded_responses() {
    let artifact = compile("wire.gu", PROGRAM)
        .expect("program compiles")
        .to_bytes()
        .expect("artifact serializes");
    let mut lines = Vec::new();
    for (index, request) in requests().iter().enumerate() {
        cancel_waiting_run();
        let outcome = std::panic::catch_unwind(|| {
            execute_artifact_request_with_status(&artifact, request.as_bytes())
        });
        lines.push(render("execute", index, outcome));
    }
    let waiting = br#"{"abi":{"major":1,"minor":1},"entry":"pause","arguments":[],"capabilities":["app:ask"],"limits":{"steps":5000,"outputBytes":4096}}"#;
    for (index, resume) in resumes().iter().enumerate() {
        cancel_waiting_run();
        let (_, status) = execute_artifact_request_with_status(&artifact, waiting);
        assert_eq!(status, 2);
        let outcome = std::panic::catch_unwind(|| resume_artifact_request(resume.as_bytes()));
        lines.push(render("resume", index, outcome));
    }
    cancel_waiting_run();
    // Raw bytes that are not UTF-8.
    for (index, bytes) in [&b"\xff"[..], b"{\"abi\":\xff}", b"\xef\xbb\xbf{}"]
        .iter()
        .enumerate()
    {
        cancel_waiting_run();
        let outcome =
            std::panic::catch_unwind(|| execute_artifact_request_with_status(&artifact, bytes));
        lines.push(render("bytes", index, outcome));
    }

    let mut body = lines.join("\n");
    body.push('\n');
    let path = fixture_path();
    if std::env::var_os("GUION_JSON_RECORD").is_some() {
        std::fs::write(&path, body).unwrap();
        return;
    }
    let recorded = std::fs::read_to_string(&path).expect("wasm request fixture");
    assert_eq!(recorded.lines().count(), lines.len());
    let mismatches: Vec<(&str, &String)> = recorded
        .lines()
        .zip(&lines)
        .filter(|(want, got)| want != got)
        .collect();
    assert!(
        mismatches.is_empty(),
        "{} responses differ; first:\n{}",
        mismatches.len(),
        mismatches
            .iter()
            .take(10)
            .map(|(want, got)| format!("recorded: {want}\n     got: {got}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
}
