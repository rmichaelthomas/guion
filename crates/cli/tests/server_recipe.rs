//! The server and its test script in `docs/agents/recipes.md`, run as they are written there, and
//! what they say about waiting for a client and stopping.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("guion-server-{name}-{}", std::process::id()));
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

/// The recipe's code blocks: the program, the script and the expected output.
fn recipe() -> [String; 3] {
    let page = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/agents/recipes.md");
    let page = std::fs::read_to_string(page).unwrap();
    let (_, section) = page
        .split_once("## Write a small HTTP server and test it")
        .unwrap();
    ["guion", "sh", "text"].map(|kind| {
        let (_, rest) = section.split_once(&format!("```{kind}\n")).unwrap();
        rest.split_once("```").unwrap().0.to_owned()
    })
}

#[test]
fn the_recipe_gives_the_output_it_shows() {
    let scratch = Scratch::new("recipe");
    let [program, script, expected] = recipe();
    std::fs::write(scratch.0.join("server.gu"), program).unwrap();
    std::fs::write(scratch.0.join("test_server.sh"), script).unwrap();
    let guion = Path::new(env!("CARGO_BIN_EXE_guion")).parent().unwrap();
    let path = format!("{}:{}", guion.display(), std::env::var("PATH").unwrap());
    let output = Command::new("sh")
        .arg("test_server.sh")
        .current_dir(&scratch.0)
        .env("PATH", path)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        expected,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The recipe's server on `port`, its output a pipe, and the port it says it listens on.
fn start(scratch: &Scratch, port: u16) -> (Child, u16) {
    let grant = format!("127.0.0.1:{port}");
    let mut server = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "--no-prompt", "--allow-bind", &grant, "server.gu"])
        .arg(port.to_string())
        .current_dir(&scratch.0)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(server.stdout.as_mut().unwrap())
        .read_line(&mut line)
        .unwrap();
    let port = line.trim().strip_prefix("listening on ").unwrap();
    (server, port.parse().unwrap())
}

fn health(port: u16) -> String {
    let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    client
        .write_all(b"GET /health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut answer = String::new();
    client.read_to_string(&mut answer).unwrap();
    answer
}

/// The line is read from a pipe while the server waits for a client, a client that only connects
/// does not stop it, TERM ends it while it waits, and the port is free again at once.
#[test]
fn a_waiting_server_says_so_answers_stops_and_frees_its_port() {
    let scratch = Scratch::new("stop");
    std::fs::write(scratch.0.join("server.gu"), &recipe()[0]).unwrap();
    let (mut server, port) = start(&scratch, 0);
    drop(TcpStream::connect(("127.0.0.1", port)).unwrap());
    assert!(health(port).ends_with("{\"status\":\"ok\"}"));
    let asked = Instant::now();
    let told = Command::new("kill")
        .arg(server.id().to_string())
        .status()
        .unwrap();
    assert!(told.success());
    server.wait().unwrap();
    assert!(asked.elapsed() < Duration::from_secs(5));
    let (mut again, same) = start(&scratch, port);
    assert_eq!(same, port);
    assert!(health(port).ends_with("{\"status\":\"ok\"}"));
    again.kill().unwrap();
    again.wait().unwrap();
}
