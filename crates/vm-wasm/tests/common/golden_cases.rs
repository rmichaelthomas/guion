/// ABI 1.0 requests whose responses were captured from the module before ABI 1.1 existed.
/// `tests/data/abi_1_0_golden.json` holds the exact response bytes.
fn golden_cases() -> Vec<(&'static str, &'static str, &'static str)> {
    const GREET: &str = "fn greet(name: Text) -> Text:\n    print(\"hi\")\n    return \"Hello, \" + name\n\nfn boom() -> Int:\n    return 1 / 0\n\nfn main() -> Int:\n    return 7\n";
    vec![
        (
            "greet",
            GREET,
            r#"{"abi":{"major":1,"minor":0},"entry":"greet","arguments":[{"type":"Text","value":"Ada"}],"capabilities":[],"limits":{"steps":1000,"outputBytes":1024}}"#,
        ),
        (
            "main",
            GREET,
            r#"{"abi":{"major":1,"minor":0},"entry":"main","arguments":[],"capabilities":[]}"#,
        ),
        (
            "capability",
            GREET,
            r#"{"abi":{"major":1,"minor":0},"entry":"main","arguments":[],"capabilities":["app:ask"]}"#,
        ),
        (
            "runtime-error",
            GREET,
            r#"{"abi":{"major":1,"minor":0},"entry":"boom","arguments":[],"capabilities":[]}"#,
        ),
        (
            "unknown-entry",
            GREET,
            r#"{"abi":{"major":1,"minor":0},"entry":"nope","arguments":[],"capabilities":[]}"#,
        ),
        (
            "version-2",
            GREET,
            r#"{"abi":{"major":2,"minor":0},"entry":"main","arguments":[],"capabilities":[]}"#,
        ),
        (
            "version-1-2",
            GREET,
            r#"{"abi":{"major":1,"minor":2},"entry":"main","arguments":[],"capabilities":[]}"#,
        ),
        ("malformed", GREET, "{not json"),
        (
            "unknown-field",
            GREET,
            r#"{"abi":{"major":1,"minor":0},"entry":"main","arguments":[],"capabilities":[],"extra":1}"#,
        ),
        (
            "limit",
            GREET,
            r#"{"abi":{"major":1,"minor":0},"entry":"main","arguments":[],"capabilities":[],"limits":{"steps":99999}}"#,
        ),
        (
            "bad-int",
            GREET,
            r#"{"abi":{"major":1,"minor":0},"entry":"main","arguments":[{"type":"Int","value":"01"}],"capabilities":[]}"#,
        ),
    ]
}
