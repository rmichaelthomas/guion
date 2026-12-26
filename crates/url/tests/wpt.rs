//! The web-platform-tests URL fixtures (`url/resources/` of github.com/web-platform-tests/wpt at
//! the commit in `fixtures/SOURCE`). Every case runs; a failure names the input.

use guion_json::Value;
use guion_url::{domain_to_ascii, Url};

fn fixture(name: &str) -> Vec<Value> {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read(path).unwrap();
    let value: Value = guion_json::from_slice(&text).unwrap_or_else(|error| {
        // The files hold lone surrogates, which a Rust string cannot; they become U+FFFD,
        // which is what a browser's URL parser receives.
        let text = replace_lone_surrogates(&String::from_utf8(text).unwrap());
        guion_json::from_str(&text).unwrap_or_else(|_| panic!("{name}: {error}"))
    });
    value
        .as_array()
        .unwrap()
        .iter()
        .filter(|case| !case.is_string())
        .cloned()
        .collect()
}

fn replace_lone_surrogates(text: &str) -> String {
    let code = |at: usize| {
        text.get(at..at + 6)
            .filter(|s| s.starts_with("\\u"))
            .and_then(|s| u32::from_str_radix(&s[2..], 16).ok())
    };
    let mut out = String::new();
    let mut at = 0;
    while at < text.len() {
        if text[at..].starts_with("\\\\") {
            out.push_str("\\\\");
            at += 2;
            continue;
        }
        match code(at) {
            Some(0xD800..=0xDBFF) if matches!(code(at + 6), Some(0xDC00..=0xDFFF)) => {
                out.push_str(&text[at..at + 12]);
                at += 12;
            }
            Some(0xD800..=0xDFFF) => {
                out.push_str("\\uFFFD");
                at += 6;
            }
            _ => {
                let c = text[at..].chars().next().unwrap();
                out.push(c);
                at += c.len_utf8();
            }
        }
    }
    out
}

fn check(case: &Value) -> Result<(), String> {
    let input = case["input"].as_str().unwrap();
    let parsed = match case["base"].as_str() {
        Some(base) => Url::parse(base).and_then(|base| base.join(input)),
        None => Url::parse(input),
    };
    if case["failure"].as_bool() == Some(true) {
        return match parsed {
            Err(_) => Ok(()),
            Ok(url) => Err(format!("parsed as {url}, expected failure")),
        };
    }
    let url = parsed.map_err(|error| format!("failed: {error}"))?;
    let port = url.port().map(|port| port.to_string()).unwrap_or_default();
    let prefixed = |mark: &str, text: Option<&str>| match text {
        Some(text) if !text.is_empty() => format!("{mark}{text}"),
        _ => String::new(),
    };
    let mut actual = vec![
        ("href", url.to_string()),
        ("protocol", format!("{}:", url.scheme())),
        ("username", url.username().to_owned()),
        ("password", url.password().unwrap_or_default().to_owned()),
        ("host", url.authority_host()),
        ("hostname", url.host_str().unwrap_or_default().to_owned()),
        ("port", port),
        ("pathname", url.path()),
        ("search", prefixed("?", url.query())),
        ("hash", prefixed("#", url.fragment())),
    ];
    if case.get("origin").is_some() {
        actual.push(("origin", url.origin()));
    }
    for (name, value) in actual {
        let expected = case[name].as_str().unwrap_or_default();
        if value != expected {
            return Err(format!("{name} is {value:?}, expected {expected:?}"));
        }
    }
    Ok(())
}

fn report(name: &str, total: usize, failures: Vec<String>) {
    println!("{name}: {} of {total} pass", total - failures.len());
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn urltestdata() {
    let cases = fixture("urltestdata.json");
    let failures = cases
        .iter()
        .filter_map(|case| {
            check(case)
                .err()
                .map(|why| format!("{:?} base {:?}: {why}", case["input"], case["base"]))
        })
        .collect();
    report("urltestdata.json", cases.len(), failures);
}

/// `toascii.json` and `IdnaTestV2.json` give a domain and its ASCII form, or `null`.
fn to_ascii(name: &str, through_url: bool) {
    let cases = fixture(name);
    let failures = cases
        .iter()
        .filter_map(|case| {
            let input = case["input"].as_str().unwrap();
            let mut expected = case["output"].as_str();
            // The one difference: the standard's domain to ASCII fails on an empty result, so
            // the empty domain has no ASCII form here, though UTS #46 alone gives it one.
            if input.is_empty() {
                expected = None;
            }
            let actual = if through_url {
                Url::parse(&format!("https://{input}/x"))
                    .ok()
                    .map(|url| url.host_str().unwrap_or_default().to_owned())
            } else {
                domain_to_ascii(input).ok()
            };
            (actual.as_deref() != expected)
                .then(|| format!("{input:?}: {actual:?}, expected {expected:?}"))
        })
        .collect();
    report(name, cases.len(), failures);
}

#[test]
fn toascii() {
    to_ascii("toascii.json", true);
}

#[test]
fn idna_test_v2() {
    to_ascii("IdnaTestV2.json", false);
}
