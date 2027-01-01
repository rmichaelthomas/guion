//! `guion mcp`: the Model Context Protocol server over newline-delimited JSON-RPC on stdio.

use guion_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::thread;
use std::time::Duration;

const READ_TIMEOUT: Duration = Duration::from_secs(60);

struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<Option<String>>,
    folder: PathBuf,
    calls: u64,
}

impl Server {
    /// Starts the server in a fresh folder holding `files`.
    fn start(name: &str, files: &[(&str, &str)]) -> Server {
        let folder = std::env::temp_dir().join(format!("guion-mcp-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        for (file, text) in files {
            let path = folder.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let mut child = Command::new(env!("CARGO_BIN_EXE_guion"))
            .arg("mcp")
            .current_dir(&folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().unwrap();
        let (sender, lines) = channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => {
                        let _ = sender.send(None);
                        return;
                    }
                    Ok(_) => {
                        if sender.send(Some(line.trim_end().to_string())).is_err() {
                            return;
                        }
                    }
                }
            }
        });
        Server {
            child,
            stdin,
            lines,
            folder,
            calls: 0,
        }
    }

    fn send_bytes(&mut self, request: &[u8]) {
        let stdin = self.stdin.as_mut().unwrap();
        stdin.write_all(request).unwrap();
        stdin.write_all(b"\n").unwrap();
        stdin.flush().unwrap();
    }

    fn read(&self) -> Value {
        match self.lines.recv_timeout(READ_TIMEOUT) {
            Ok(Some(line)) => guion_json::from_str(&line)
                .unwrap_or_else(|error| panic!("not JSON ({error}): {line}")),
            Ok(None) => panic!("server closed its output before replying"),
            Err(_) => panic!("no reply within {READ_TIMEOUT:?}"),
        }
    }

    fn raw(&mut self, request: &[u8]) -> Value {
        self.send_bytes(request);
        self.read()
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.calls += 1;
        let request =
            json!({"jsonrpc": "2.0", "id": self.calls, "method": method, "params": params});
        let reply = self.raw(request.to_string().as_bytes());
        assert_eq!(reply["jsonrpc"], "2.0");
        assert_eq!(reply["id"], self.calls, "{reply}");
        reply
    }

    /// Calls a tool that answers, returning its text and whether it reported failure.
    fn tool(&mut self, name: &str, arguments: Value) -> (String, bool) {
        let reply = self.request("tools/call", json!({"name": name, "arguments": arguments}));
        let result = &reply["result"];
        assert_eq!(result["content"][0]["type"], "text", "{reply}");
        (
            result["content"][0]["text"].as_str().unwrap().to_owned(),
            result["isError"].as_bool().unwrap(),
        )
    }

    fn report(&mut self, name: &str, arguments: Value) -> Value {
        let (text, is_error) = self.tool(name, arguments);
        assert!(!is_error, "{text}");
        guion_json::from_str(&text).unwrap_or_else(|error| panic!("not JSON ({error}): {text}"))
    }

    /// What the command line prints for the same request.
    fn cli(&self, args: &[&str]) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_guion"))
            .args(args)
            .current_dir(&self.folder)
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

const GOOD: &str = "fn main() -> Int:\n    print(\"hi\")\n    return 0\n";
const BAD: &str = "fn main() -> Int:\n    return missing\n";

#[test]
fn handshake_lists_the_tools() {
    let mut server = Server::start("handshake", &[]);
    let init = server.request("initialize", json!({"protocolVersion": "2025-06-18"}));
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "guion");
    assert!(init["result"]["capabilities"]["tools"].is_object());
    let unknown = server.request("initialize", json!({"protocolVersion": "1999-01-01"}));
    assert_eq!(unknown["result"]["protocolVersion"], "2025-11-25");

    // A notification and a response have no reply: the next line belongs to the next request.
    server.send_bytes(br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    server.send_bytes(br#"{"jsonrpc":"2.0","id":99,"result":{}}"#);
    server.send_bytes(b"");
    assert!(server.request("ping", json!({}))["result"].is_object());

    let list = server.request("tools/list", json!({}));
    let names = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            "guion_reference",
            "guion_doc",
            "guion_check",
            "guion_fmt",
            "guion_inspect"
        ]
    );
}

#[test]
fn reference_and_doc() {
    let mut server = Server::start("doc", &[]);
    let (core, is_error) = server.tool("guion_reference", json!({}));
    assert!(
        !is_error && core.starts_with("# Guion core reference"),
        "{core}"
    );
    assert!(core.len() <= 32 * 1024);
    let (whole, is_error) = server.tool("guion_reference", json!({"section": "full"}));
    assert!(!is_error);
    assert!(whole.contains("## Builtin signatures"));
    let (section, _) = server.tool("guion_reference", json!({"section": "effects and grants"}));
    assert!(section.starts_with("## Effects and grants"), "{section}");
    assert!(section.len() < whole.len() / 10);
    let (missing, is_error) = server.tool("guion_reference", json!({"section": "Nope"}));
    assert!(is_error && missing.contains("Effects and grants"));

    let (modules, _) = server.tool("guion_doc", json!({}));
    assert!(modules.lines().any(|line| line == "std:json"), "{modules}");
    let (module, _) = server.tool("guion_doc", json!({"name": "std:json"}));
    assert_eq!(
        module.trim_end(),
        server.cli(&["doc", "std:json"]).trim_end()
    );
    let (symbol, _) = server.tool("guion_doc", json!({"name": "std:io.stdin_read_line"}));
    assert!(
        symbol.contains("stdin_read_line(")
            && symbol.ends_with("\n    import \"std:io\"")
            && symbol.lines().count() == 2,
        "{symbol}"
    );
    let (builtin, is_error) = server.tool("guion_doc", json!({"name": "args"}));
    assert!(
        !is_error && builtin.contains("args() -> List[Text]"),
        "{builtin}"
    );
    for name in ["match", "for", "?", "json_parse", "PdfRange", "--syntax"] {
        let (topic, is_error) = server.tool("guion_doc", json!({"name": name}));
        assert!(!is_error, "{topic}");
        assert_eq!(topic.trim_end(), server.cli(&["doc", name]).trim_end());
    }
    let (unknown, is_error) = server.tool("guion_doc", json!({"name": "std:nope"}));
    assert!(is_error && unknown.contains("std:json"));
    let (unknown, is_error) = server.tool("guion_doc", json!({"name": "no_such_name"}));
    assert!(is_error, "{unknown}");
}

#[test]
fn check_fmt_and_inspect() {
    let mut server = Server::start(
        "check",
        &[
            ("good.gu", GOOD),
            ("bad.gu", BAD),
            (
                "app/guion.toml",
                "[project]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"main.gu\"\n",
            ),
            (
                "app/main.gu",
                "import \"util.gu\"\n\nfn main() -> Int:\n    return one()\n",
            ),
            ("app/util.gu", "pub fn one() -> Int:\n    return 1\n"),
        ],
    );
    let passed = server.report("guion_check", json!({"source": GOOD}));
    assert_eq!(passed["kind"], "guion_check_report");
    assert_eq!(passed["status"], "passed");
    assert_eq!(passed["source"], "<source>");
    let failed = server.report("guion_check", json!({"source": BAD}));
    assert_eq!(failed["kind"], "guion_diagnostic");
    assert_eq!(failed["diagnostic"]["line"], 2);
    assert_eq!(failed["diagnostic"]["source"], "<source>");

    let project = server.report("guion_check", json!({"path": "app"}));
    assert_eq!(project["status"], "passed", "{project}");
    let by_path = server.report("guion_check", json!({"path": "good.gu"}));
    let command: Value =
        guion_json::from_str(&server.cli(&["check", "--json", "good.gu"])).unwrap();
    assert_eq!(by_path["function_count"], command["function_count"]);
    assert_eq!(by_path["writes_files"], command["writes_files"]);
    let (text, is_error) = server.tool("guion_check", json!({"path": "absent.gu"}));
    assert!(is_error && text.contains("absent.gu"), "{text}");

    let (formatted, is_error) = server.tool(
        "guion_fmt",
        json!({"source": "fn main()->Int:\n    return 1+2\n"}),
    );
    assert!(!is_error, "{formatted}");
    assert_eq!(formatted, "fn main() -> Int:\n    return 1 + 2\n");
    let (problem, is_error) = server.tool("guion_fmt", json!({"source": BAD}));
    assert!(
        is_error && problem.contains("guion_diagnostic"),
        "{problem}"
    );

    let inspected = server.report("guion_inspect", json!({"path": "good.gu"}));
    assert_eq!(inspected["kind"], "guion_inspection_report");
    assert!(inspected["package_effects"].is_object());
    let (problem, is_error) = server.tool("guion_inspect", json!({"path": "bad.gu"}));
    assert!(
        is_error && problem.contains("guion_diagnostic"),
        "{problem}"
    );
}

#[test]
fn bad_requests_get_errors_and_the_server_keeps_serving() {
    let mut server = Server::start("errors", &[]);
    for (line, code) in [
        (&b"{not json"[..], -32700),
        (&b"\xff\xfe"[..], -32700),
        (&b"[1,2]"[..], -32600),
        (&b"5"[..], -32600),
        (&br#"{"jsonrpc":"2.0","id":1,"method":5}"#[..], -32600),
        (&br#"{"id":1,"method":"ping"}"#[..], -32600),
        (&br#"{"jsonrpc":"2.0","id":1,"method":"nope"}"#[..], -32601),
        (
            &br#"{"jsonrpc":"2.0","id":1,"method":"ping","params":3}"#[..],
            -32602,
        ),
    ] {
        let reply = server.raw(line);
        assert_eq!(
            reply["error"]["code"],
            code,
            "{}: {reply}",
            String::from_utf8_lossy(line)
        );
    }
    let deep = "[".repeat(100_000);
    assert_eq!(server.raw(deep.as_bytes())["error"]["code"], -32700);
    let long = vec![b' '; 17 * 1024 * 1024];
    assert_eq!(server.raw(&long)["error"]["code"], -32600);

    for params in [
        json!({"name": "guion_run", "arguments": {}}),
        json!({"name": 3}),
        json!({"name": "guion_check", "arguments": {}}),
        json!({"name": "guion_check", "arguments": {"source": "a", "path": "b"}}),
        json!({"name": "guion_check", "arguments": {"source": 1}}),
        json!({"name": "guion_check", "arguments": {"sauce": "a"}}),
        json!({"name": "guion_inspect", "arguments": {}}),
        json!({"name": "guion_fmt", "arguments": "x"}),
    ] {
        let reply = server.request("tools/call", params.clone());
        assert_eq!(reply["error"]["code"], -32602, "{params}: {reply}");
    }
    assert!(server.request("ping", json!({}))["result"].is_object());

    server.stdin.take();
    let status = server.child.wait().unwrap();
    assert!(status.success(), "{status:?}");
}
