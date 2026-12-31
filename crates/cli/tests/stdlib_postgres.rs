//! `std:postgres`, and the PBKDF2 and MD5 of `std:crypto` it signs in with.
//!
//! Talks recorded from a real server are played again by `replay.py`, cut, ended and damaged at
//! every byte, together with answers no server should give and a SCRAM server written from
//! RFC 5802 on Python's hashlib. Python is `$GUION_TEST_PYTHON`, else `python3`.
//!
//! `a_real_server` runs only where `GUION_TEST_POSTGRES` names one started by `server.sh`, which
//! prints the three variables it needs.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn postgres_dir() -> PathBuf {
    root().join("evaluation/development/postgres")
}

fn text(output: Output) -> String {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn expect(name: &str, actual: &str) {
    let expected = std::fs::read_to_string(postgres_dir().join("expected").join(name)).unwrap();
    let differs = expected
        .lines()
        .zip(actual.lines())
        .find(|(left, right)| left != right);
    assert!(expected == actual, "{name} differs: {differs:?}\n{actual}");
}

fn guion(args: &[&str], dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(args)
        .current_dir(dir)
        .env("GUION_NO_PROMPT", "1")
        .output()
        .expect("guion starts")
}

/// Runs a program of a few lines from a folder of its own.
fn program(name: &str, source: &str, command: &[&str]) -> Output {
    let dir = std::env::temp_dir().join(format!("guion-postgres-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.gu"), source).unwrap();
    let mut args = command.to_vec();
    args.push("main.gu");
    let output = guion(&args, &dir);
    std::fs::remove_dir_all(&dir).unwrap();
    output
}

#[test]
fn servers_answers_are_read_or_refused() {
    let python = std::env::var("GUION_TEST_PYTHON").unwrap_or_else(|_| "python3".to_owned());
    let output = Command::new(python)
        .arg("-I")
        .arg(postgres_dir().join("replay.py"))
        .arg(env!("CARGO_BIN_EXE_guion"))
        .output()
        .expect("python starts");
    expect("transcripts.txt", &text(output).replace("\r\n", "\n"));
}

/// Every reader of a value, over texts no server should send.
#[test]
fn values_are_read_or_refused() {
    let program = postgres_dir().join("values.gu");
    let program = program.to_str().unwrap();
    let output = guion(&["run", "--no-cache", program], &postgres_dir());
    expect("values.txt", &text(output));
}

/// RFC 1321, appendix A.5, RFC 7914, section 11, and lengths around MD5's block.
#[test]
fn pbkdf2_and_md5_give_the_published_answers() {
    let source = r#"import "std:crypto"
import "std:encoding"
import "std:text"

fn key(password: Text, salt: Text, rounds: Int, length: Int) -> Unit:
    match crypto_pbkdf2_sha256(bytes_from_text(password), bytes_from_text(salt), rounds, length):
        Ok(made):
            print(hex_encode(made))
        Err(problem):
            print(problem.code)

fn main() -> Int:
    for given in ["", "a", "abc", "message digest", "abcdefghijklmnopqrstuvwxyz", "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789", "12345678901234567890123456789012345678901234567890123456789012345678901234567890"]:
        print(hex_encode(crypto_md5(bytes_from_text(given))))
    for size in [55, 56, 64]:
        print(hex_encode(crypto_md5(bytes_from_text(text_repeat("x", size)))))
    key("passwd", "salt", 1, 64)
    key("Password", "NaCl", 80000, 64)
    key("a", "b", 0, 32)
    key("a", "b", 1, 0)
    key("a", "b", 1, 1025)
    return 0
"#;
    assert_eq!(
        text(program("digests", source, &["run"])),
        "d41d8cd98f00b204e9800998ecf8427e\n\
         0cc175b9c0f1b6a831c399e269772661\n\
         900150983cd24fb0d6963f7d28e17f72\n\
         f96b697d7cb7938d525a2f31aaf161d0\n\
         c3fcd3d76192e4007dfb496cca67e13b\n\
         d174ab98d277d9f5a5611c2c9f419d9f\n\
         57edf4a22be3c955ac49da2e2107b67a\n\
         04364420e25c512fd958a70738aa8f72\n\
         668a72d5ba17f08e62dabcafad6db14b\n\
         c1bb4f81d892b2d57947682aeb252456\n\
         55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc\
         49ca9cccf179b645991664b39d77ef317c71b845b1e30bd509112041d3a19783\n\
         4ddcd8f60b98be21830cee5ef22701f9641a4418d04c0414aeff08876b34ab56\
         a1d425a1225833549adb841b51c9b3176a272bdebba1d078478f62b397f33c8d\n\
         E_CRYPTO_INPUT\n\
         E_CRYPTO_INPUT\n\
         E_CRYPTO_INPUT\n"
    );
}

const CONNECTS: &str = r#"import "std:postgres"

fn main() -> Int:
    match postgres_connect(postgres_options("127.0.0.1", "guion", "anna")):
        Ok(_db):
            print("connected")
        Err(problem):
            print(problem.code)
    return 0
"#;

#[test]
fn a_server_needs_a_grant_and_inspect_says_so() {
    assert_eq!(
        text(program("denied", CONNECTS, &["run"])),
        "E_NET_DENIED\n"
    );
    let other = ["run", "--allow-connect", "127.0.0.1:5433"];
    assert_eq!(
        text(program("elsewhere", CONNECTS, &other)),
        "E_NET_DENIED\n"
    );
    let report = text(program("inspect", CONNECTS, &["inspect", "--json"]));
    let report: guion_json::Value = guion_json::from_str(&report).unwrap();
    assert_eq!(
        guion_json::to_string(&report["required_effects"]).unwrap(),
        r#"["network.socket","output.write"]"#
    );
}

#[test]
fn a_real_server() {
    let Ok(address) = std::env::var("GUION_TEST_POSTGRES") else {
        eprintln!("skipped: GUION_TEST_POSTGRES names no server");
        return;
    };
    let port = address.rsplit(':').next().unwrap();
    let dir = std::env::var("GUION_TEST_POSTGRES_DIR").unwrap();
    let grant = format!("127.0.0.1:{port}");
    let by_name = format!("localhost:{port}");
    let program = postgres_dir().join("live.gu");
    let output = guion(
        &[
            "run",
            "--no-cache",
            "--file-root",
            &dir,
            "--allow-connect",
            &grant,
            "--allow-connect",
            &by_name,
            program.to_str().unwrap(),
            port,
            ".",
        ],
        Path::new(&dir),
    );
    expect("live.txt", &text(output));
    // What Guion wrote, as PostgreSQL's own client reads it.
    let psql = PathBuf::from(std::env::var("PG_BIN").unwrap()).join("psql");
    let read = Command::new(psql)
        .args(["-X", "-A", "-t", "-h", "127.0.0.1", "-p", port])
        .args(["-U", "postgres", "-d", "guion", "-P", "null=NULL", "-c"])
        .arg("set timezone = 'UTC'; select * from kept order by id")
        .env("PGCLIENTENCODING", "UTF8")
        .output()
        .expect("psql starts");
    expect("psql.txt", &text(read));
    // The example, and what docs/reference.md says it prints.
    let examples = root().join("language/examples");
    let url = format!("postgres://scram:p%C3%A4ssword%201@{address}/guion");
    let printed = text(guion(
        &[
            "run",
            "--no-cache",
            "--allow-connect",
            &grant,
            "postgres_orders.gu",
            &url,
        ],
        &examples,
    ));
    let reference = std::fs::read_to_string(root().join("docs/reference.md")).unwrap();
    assert!(reference.contains(&format!("```text\n{printed}```")));
}

#[test]
fn the_reference_shows_the_example() {
    let examples = root().join("language/examples");
    let source = std::fs::read_to_string(examples.join("postgres_orders.gu")).unwrap();
    let reference = std::fs::read_to_string(root().join("docs/reference.md")).unwrap();
    assert!(reference.contains(&format!("```guion\n{}\n```", source.trim_end())));
    text(guion(&["check", "postgres_orders.gu"], &examples));
}
