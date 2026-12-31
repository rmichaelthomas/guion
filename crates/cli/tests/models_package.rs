//! The `models` package (packages/models) through the real package mechanism: its own tests, and an
//! application that depends on it by path and talks to a local stand-in for both model APIs
//! (packages/models/fixtures/server.py; needs python3). No real API is called.

mod common;

use common::{connect_to, free_port, output, spawn};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

const KEY: &str = "test-key-7f3a9c";

fn models_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/models")
        .canonicalize()
        .unwrap()
}

fn guion_in(dir: &Path, args: &[&str]) -> std::process::Output {
    output(
        Command::new(env!("CARGO_BIN_EXE_guion"))
            .args(args)
            .current_dir(dir),
    )
    .unwrap()
}

fn said(result: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    )
}

#[test]
fn the_models_package_passes_its_own_tests() {
    let result = guion_in(&models_dir(), &["test", "tests.gu"]);
    let text = said(&result);
    assert!(result.status.success(), "{text}");
    assert!(text.contains("tests passed"), "{text}");
}

struct Fixture {
    server: Child,
    port: u16,
    dir: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The package as a project finds it. It asks for the release after the one this toolchain says it
/// is, until that release is made, so a copy asks for this one.
fn package_for_this_guion(dir: &Path) -> PathBuf {
    let copy = dir.join("models");
    std::fs::create_dir_all(copy.join("src")).unwrap();
    for entry in std::fs::read_dir(models_dir().join("src")).unwrap() {
        let path = entry.unwrap().path();
        std::fs::copy(&path, copy.join("src").join(path.file_name().unwrap())).unwrap();
    }
    let manifest = std::fs::read_to_string(models_dir().join("guion.toml")).unwrap();
    let floor = manifest
        .lines()
        .find(|line| line.starts_with("guion = "))
        .expect("the package says which Guion it needs");
    let ours = format!("guion = \">={}\"", env!("CARGO_PKG_VERSION"));
    std::fs::write(copy.join("guion.toml"), manifest.replace(floor, &ours)).unwrap();
    copy
}

/// The stand-in server, and an application beside it that depends on the package.
fn fixture(name: &str, source: &str) -> Fixture {
    fixture_over(name, source, false)
}

fn fixture_over(name: &str, source: &str, tls: bool) -> Fixture {
    let dir = std::env::temp_dir().join(format!("guion-models-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("guion.toml"),
        "[project]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("src/main.gu"), source).unwrap();
    let package = package_for_this_guion(&dir);
    let added = guion_in(
        &dir,
        &[
            "add",
            "models",
            "--path",
            package.to_str().unwrap(),
            "--approve-capabilities",
        ],
    );
    assert!(added.status.success(), "{}", said(&added));
    let port = free_port();
    let manifest = std::fs::read_to_string(dir.join("guion.toml")).unwrap();
    std::fs::write(
        dir.join("guion.toml"),
        format!(
            "{manifest}\n[network]\nhosts = [\"127.0.0.1\", \"localhost\", \"models.example.invalid\"]\nmax_response_bytes = 200000\n"
        ),
    )
    .unwrap();
    let mut command = Command::new("python3");
    command
        .arg("-B")
        .arg(models_dir().join("fixtures/server.py"))
        .arg(port.to_string())
        .arg(dir.join("requests.jsonl"))
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    if tls {
        let certificates = Path::new(env!("CARGO_MANIFEST_DIR")).join("../http/tests/fixtures");
        std::fs::copy(certificates.join("ca.pem"), dir.join("ca.pem")).unwrap();
        // Connecting only to see whether it listens is, to a TLS server, a handshake that fails.
        command
            .arg(certificates.join("server.pem"))
            .arg(certificates.join("server.key"))
            .stderr(Stdio::null());
    }
    let server = spawn(&mut command).expect("python3 starts");
    let fixture = Fixture { server, port, dir };
    for _ in 0..200 {
        if connect_to(port).is_ok() {
            return fixture;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("the stand-in server did not start");
}

fn check_program() -> String {
    std::fs::read_to_string(models_dir().join("fixtures/check.gu")).unwrap()
}

#[test]
fn both_wire_formats_work_against_a_local_server() {
    let fixture = fixture("check", &check_program());
    let base = format!("http://127.0.0.1:{}", fixture.port);
    let result = guion_in(&fixture.dir, &["run", "--no-cache", "src/main.gu", &base]);
    let text = String::from_utf8_lossy(&result.stdout).into_owned();
    assert!(result.status.success(), "{}", said(&result));
    for expected in [
        "anthropic plain: stop=end text=Hello! in=25 out=15 cached=3",
        "anthropic tools: finished=true steps=2 messages=4 text=toolu_1=15 degrees in Paris; toolu_2=there is no tool named missing (error) thinking kept",
        "openai plain: stop=end text=Hello! in=19 out=10 cached=4",
        "openai tools: finished=true steps=2 messages=4 text=call_1=15 degrees in Paris; call_2=Error: the arguments were not a JSON object",
        "anthropic loop: finished=false steps=3 messages=6 text=",
        "anthropic flaky: stop=end text=after 2",
        "anthropic ratelimit: stop=end text=after 2",
        "anthropic ratelong: E_MODEL_RATE_LIMIT status=429 type=rate_limit_error retry_after=7200000 request_id=req_fixture",
        "anthropic overloaded: E_MODEL_OVERLOADED status=529 type=overloaded_error",
        "overloaded was asked 3 times",
        "openai overloaded: E_MODEL_OVERLOADED status=503 type=service_unavailable_error retry_after=1",
        "anthropic unauthorized: E_MODEL_HTTP status=401 type=authentication_error retry_after=-1 request_id=req_fixture message=invalid key <key>",
        "openai unauthorized: E_MODEL_HTTP status=401",
        "spendcap was asked 1 times",
        "noretry was asked 1 times",
        "anthropic badrequest: E_MODEL_HTTP status=400 type=invalid_request_error",
        "anthropic html: E_MODEL_HTTP status=502 type= retry_after=-1 request_id= message=HTTP 502: <html>bad gateway</html>",
        "anthropic malformed: E_MODEL_MALFORMED",
        "anthropic huge: E_MODEL_TOO_LARGE",
        "anthropic slow: E_MODEL_TIMEOUT",
        "openai nokey: stop=end text=no key needed",
        "  thinking 0 [Weather, then.]",
        "  tool_start 2 toolu_01T get_weather",
        "  tool_input 2 [ \"San Francisco, CA\"}]",
        "anthropic stream: events=6 stop=tool_use text=Okay, checking é☃. calls=toolu_01T get_weather {\"location\":\"San Francisco, CA\"} true in=472 out=89",
        "openai stream: events=7 stop=tool_use text=Okay, checking é☃. calls=call_a get_weather {\"location\":\"Paris\"} true | call_b get_time {} true in=9 out=12",
        "anthropic streamcrlf: events=6 stop=tool_use",
        "openai streamcrlf: events=7 stop=tool_use",
        "openai nodone: events=7 stop=tool_use",
        "anthropic cut: after 2 events: E_MODEL_STREAM",
        "anthropic short: after 3 events: E_MODEL_STREAM",
        "openai short: after 2 events: E_MODEL_STREAM",
        "anthropic errorevent: after 2 events: E_MODEL_OVERLOADED status=0 type=overloaded_error",
        "openai errorevent: after 1 events: E_MODEL_HTTP status=0 type=server_error",
        "anthropic baddata: after 0 events: E_MODEL_MALFORMED",
        "anthropic streambusy: events=6 stop=tool_use",
        "anthropic unauthorized: open: E_MODEL_HTTP status=401 type=authentication_error retry_after=-1 request_id=req_fixture message=invalid key <key>",
        "E_MODEL_TOO_LARGE status=0 type= retry_after=-1 request_id= message=the stream is over 500 bytes",
        "E_MODEL_TIMEOUT status=0 type= retry_after=-1 request_id= message=nothing arrived on the HTTP stream for 200 ms",
        "each: stop=tool_use",
        "anthropic plain-http: E_MODEL_REQUEST",
        "anthropic newline-key: E_MODEL_KEY",
        "temperature: E_MODEL_REQUEST",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }
    assert!(!said(&result).contains(KEY), "the key was printed:\n{text}");
}

/// One non-streaming call and one streamed one, recorded and replayed: the key is not on the tape.
#[test]
fn a_recorded_tape_does_not_hold_the_key() {
    let source = r#"import "pkg:models/src/lib.gu"

fn main() -> Int:
    let base = args()[0]
    let request = request_user(model_request("fixture-model", 100), "Hi")
    let client = anthropic_client("test-key-7f3a9c")
    var plain = client
    set plain.base_url = base + "/plain"
    var streamed = client
    set streamed.base_url = base + "/stream"
    match model_complete(plain, request):
        Ok(response):
            print(response.text)
        Err(failure):
            print(failure.code)
    match model_stream(streamed, request):
        Ok(first):
            var stream = first
            while true:
                match model_next(stream):
                    Ok(step):
                        set stream = step.stream
                        if step.event.kind == "done":
                            break
                        if step.event.kind == "text":
                            print(step.event.text)
                    Err(failure):
                        print(failure.code)
                        return 1
        Err(failure):
            print(failure.code)
    return 0
"#;
    let fixture = fixture("tape", source);
    let base = format!("http://127.0.0.1:{}", fixture.port);
    let recorded = guion_in(
        &fixture.dir,
        &["run", "--record", "tape", "src/main.gu", &base],
    );
    assert!(recorded.status.success(), "{}", said(&recorded));
    let tape = std::fs::read_to_string(fixture.dir.join("tape")).unwrap();
    assert!(!tape.contains(KEY), "the key is on the tape");
    let replayed = guion_in(
        &fixture.dir,
        &["run", "--replay", "tape", "src/main.gu", &base],
    );
    assert!(replayed.status.success(), "{}", said(&replayed));
    assert_eq!(recorded.stdout, replayed.stdout);
    assert!(said(&replayed).contains("Hello!"));

    // Neither the server nor the same key is needed to replay it.
    let mut fixture = fixture;
    let _ = fixture.server.kill();
    let _ = fixture.server.wait();
    std::fs::write(
        fixture.dir.join("src/main.gu"),
        source.replace(KEY, "another-key-entirely"),
    )
    .unwrap();
    let rotated = guion_in(
        &fixture.dir,
        &["run", "--replay", "tape", "src/main.gu", &base],
    );
    assert!(rotated.status.success(), "{}", said(&rotated));
    assert_eq!(recorded.stdout, rotated.stdout);
}

/// The same stream over TLS, with nothing but the server's host granted.
#[test]
fn a_stream_over_tls_is_read_as_over_plain_http() {
    let source = r#"import "pkg:models/src/lib.gu"

fn show(event: ModelEvent) -> Unit:
    if event.kind == "text":
        print(event.text)

fn main() -> Int:
    var client = model_client(args()[1], args()[0], "test-key-7f3a9c")
    let request = request_user(model_request("fixture-model", 100), "Hi")
    # The server's certificate is not one the built-in authorities vouch for.
    match model_stream(client, request):
        Ok(stream):
            print("odd")
        Err(failure):
            print(failure.code)
    set client.extra_ca_pem = unwrap(read_text("ca.pem"))
    match model_stream_each(client, request, show):
        Ok(response):
            print(f"{response.stop} {len(response.tool_calls)}")
        Err(failure):
            print(failure.code + " " + failure.message)
    return 0
"#;
    let fixture = fixture_over("tls", source, true);
    let base = format!("https://localhost:{}/stream", fixture.port);
    for (format, calls) in [("anthropic", 1), ("openai", 2)] {
        let result = guion_in(&fixture.dir, &["run", "src/main.gu", &base, format]);
        assert!(result.status.success(), "{}", said(&result));
        assert_eq!(
            String::from_utf8_lossy(&result.stdout),
            format!("E_MODEL_NETWORK\nOkay, \nchecking é☃.\ntool_use {calls}\n"),
            "{}",
            said(&result)
        );
    }
}

#[test]
fn a_client_cannot_be_printed() {
    let fixture = fixture(
        "print",
        "import \"pkg:models/src/lib.gu\"\n\nfn main() -> Unit:\n    print(anthropic_client(\"secret\"))\n",
    );
    let checked = guion_in(&fixture.dir, &["check", "src/main.gu"]);
    assert!(!checked.status.success(), "{}", said(&checked));
    assert!(
        said(&checked).contains("E_FN_NOT_SERIALIZABLE"),
        "{}",
        said(&checked)
    );
}

#[test]
fn inspect_reports_the_effects_of_each_way_of_calling() {
    for (program, wanted, unwanted) in [
        ("live_ask.gu", "network.http", "network.socket"),
        ("live_stream.gu", "network.http", "network.socket"),
        ("live_tools.gu", "network.http", "network.socket"),
    ] {
        let result = guion_in(&models_dir(), &["inspect", "--json", program]);
        assert!(result.status.success(), "{}", said(&result));
        let report: guion_json::Value = guion_json::from_slice(&result.stdout).unwrap();
        let effects = report["required_effects"].to_string();
        assert!(effects.contains(wanted), "{program}: {effects}");
        assert!(!effects.contains(unwanted), "{program}: {effects}");
    }
}
