mod common;

use common::{free_port, output, spawn};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

fn fixtures() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tls")
}

fn project(name: &str, source: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("guion-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.gu"), source).unwrap();
    for file in [
        "ca.pem",
        "other-ca.pem",
        "server.pem",
        "server.key",
        "client-ca.pem",
        "client.pem",
        "client.key",
        "rogue-client.pem",
        "rogue-client.key",
    ] {
        std::fs::copy(fixtures().join(file), dir.join(file)).unwrap();
    }
    dir
}

fn guion(dir: &Path, flags: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_guion"));
    command
        .arg("run")
        .args(flags)
        .arg("main.gu")
        .current_dir(dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

const SERVER: &str = r#"import "std:net"
import "std:types"
fn main() -> Int:
    let chain = unwrap(read_text("server.pem"))
    let key = unwrap(read_text("server.key"))
    let listener = unwrap(tcp_listen("127.0.0.1", PORT))
    match tls_accept(listener, 8000, chain, key):
        Ok(conn):
            let request = unwrap(tcp_recv(conn, 64, 4000))
            let reply = bytes_from_text("echo:" + text_from_bytes_lossy(request))
            let sent = tcp_send(conn, reply)
            print("served")
        Err(problem):
            print("server-error " + problem.code)
    return 0
"#;

fn client(ca_file: &str, port: u16) -> String {
    format!(
        r#"import "std:net"
import "std:types"
fn main() -> Int:
    let ca = {ca}
    match tls_connect("127.0.0.1", {port}, 4000, ca):
        Ok(conn):
            let sent = unwrap(tcp_send_text(conn, "hello tls"))
            let reply = unwrap(tcp_recv(conn, 64, 4000))
            print(text_from_bytes_lossy(reply))
        Err(problem):
            print(problem.code)
    return 0
"#,
        ca = if ca_file.is_empty() {
            "\"\"".to_string()
        } else {
            format!("unwrap(read_text(\"{ca_file}\"))")
        }
    )
}

const SERVER_DIGEST: &str = "c5dffcbe95f5a64d047c1c507cae5e53ca156f71964fb469aa816d57893970a7";

/// Starts the TLS server program, then runs the client until it stops seeing a refused connect.
fn exchange(name: &str, ca_file: &str) -> (Output, Output) {
    exchange_with(SERVER, name, ca_file)
}

fn exchange_with(server_source: &str, name: &str, ca_file: &str) -> (Output, Output) {
    let port = free_port();
    let dir = project(name, &server_source.replace("PORT", &port.to_string()));
    let mut server =
        spawn(&mut guion(&dir, &["--allow-bind", "127.0.0.1:*"])).expect("server starts");
    let client_dir = project(&format!("{name}-client"), &client(ca_file, port));
    let mut result = None;
    for _ in 0..50 {
        let output = output(&mut guion(&client_dir, &["--allow-connect", "127.0.0.1:*"]))
            .expect("client starts");
        if !String::from_utf8_lossy(&output.stdout).contains("E_NET_REFUSED") {
            result = Some(output);
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let client_output = result.expect("server never accepted a connection");
    // A handshake that fails on the client side may leave the server waiting; end it.
    std::thread::sleep(Duration::from_millis(200));
    let _ = server.kill();
    let server_output = server.wait_with_output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&client_dir);
    (client_output, server_output)
}

#[test]
fn tls_round_trip_verifies_the_server_certificate_against_a_supplied_ca() {
    let (client, server) = exchange("tls-ok", "ca.pem");
    let client_out = String::from_utf8_lossy(&client.stdout);
    assert_eq!(client_out.trim(), "echo:hello tls", "{client:?}");
    assert!(
        String::from_utf8_lossy(&server.stdout).contains("served"),
        "{server:?}"
    );
}

/// A TLS-accepted connection is a `TcpConn`, so `tcp_peer` reports the client behind it.
#[test]
fn tcp_peer_works_on_a_tls_accepted_connection() {
    let server = SERVER.replace(
        "print(\"served\")",
        "let peer = unwrap(tcp_peer(conn))\n            print(\"peer \" + peer.host)",
    );
    let (client, server) = exchange_with(&server, "tls-peer", "ca.pem");
    assert_eq!(
        String::from_utf8_lossy(&client.stdout).trim(),
        "echo:hello tls",
        "{client:?}"
    );
    assert!(
        String::from_utf8_lossy(&server.stdout).contains("peer 127.0.0.1"),
        "{server:?}"
    );
}

#[test]
fn untrusted_issuers_are_rejected_with_a_certificate_error() {
    for (name, ca) in [("tls-other", "other-ca.pem"), ("tls-roots", "")] {
        let (client, _) = exchange(name, ca);
        assert_eq!(
            String::from_utf8_lossy(&client.stdout).trim(),
            "E_TLS_CERTIFICATE",
            "{name}: {client:?}"
        );
    }
}

#[test]
fn tls_needs_the_same_connect_grant_as_tcp() {
    let dir = project("tls-deny", &client("ca.pem", 9));
    let output = output(&mut guion(&dir, &[])).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "E_NET_DENIED"
    );
}

/// A client that opens a TCP connection first and starts TLS on it afterwards.
fn upgrade_client(port: u16, upgrade: &str) -> String {
    format!(
        r#"import "std:net"
import "std:encoding"
import "std:types"
fn main() -> Int:
    let ca = unwrap(read_text("ca.pem"))
    let other = unwrap(read_text("other-ca.pem"))
    let conn = unwrap(tcp_connect("127.0.0.1", {port}, 4000))
    match tls_server_end_point(conn):
        Ok(_digest):
            print("bound in the clear")
        Err(problem):
            print(problem.code)
    match {upgrade}:
        Ok(secured):
            let sent = unwrap(tcp_send_text(conn, "hello"))
            print(text_from_bytes_lossy(unwrap(tcp_recv(secured, 64, 4000))))
            print(hex_encode(unwrap(tls_server_end_point(secured))))
            match tls_upgrade(secured, "localhost", 4000, ca):
                Ok(_again):
                    print("twice")
                Err(problem):
                    print(problem.code)
        Err(problem):
            print(problem.code)
            print(is_ok(tcp_send_text(conn, "in the clear")))
    return 0
"#
    )
}

fn upgrade_exchange(name: &str, upgrade: &str) -> String {
    let port = free_port();
    let dir = project(name, &SERVER.replace("PORT", &port.to_string()));
    let mut server =
        spawn(&mut guion(&dir, &["--allow-bind", "127.0.0.1:*"])).expect("server starts");
    let client_dir = project(&format!("{name}-client"), &upgrade_client(port, upgrade));
    let mut said = String::new();
    for _ in 0..50 {
        let client = output(&mut guion(&client_dir, &["--allow-connect", "127.0.0.1:*"]))
            .expect("client starts");
        if client.status.success() {
            said = String::from_utf8_lossy(&client.stdout).into_owned();
            break;
        }
        // The server is not listening yet.
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = server.kill();
    let _ = server.wait();
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&client_dir);
    said
}

/// The digest is the SHA-256 of server.pem's DER, as `openssl x509 -outform der | shasum -a 256`
/// gives it.
#[test]
fn an_open_connection_is_upgraded_and_a_failed_upgrade_closes_it() {
    let good = format!("E_NET_HANDLE\necho:hello\n{SERVER_DIGEST}\nE_NET_HANDLE\n");
    let refused = "E_NET_HANDLE\nE_TLS_CERTIFICATE\nfalse\n";
    for (name, upgrade, wanted) in [
        (
            "tls-up",
            "tls_upgrade(conn, \"localhost\", 4000, ca)",
            good.as_str(),
        ),
        (
            "tls-up-any",
            "tls_upgrade_unverified(conn, \"elsewhere.example\", 4000)",
            good.as_str(),
        ),
        (
            "tls-up-name",
            "tls_upgrade(conn, \"elsewhere.example\", 4000, ca)",
            refused,
        ),
        (
            "tls-up-ca",
            "tls_upgrade(conn, \"localhost\", 4000, other)",
            refused,
        ),
    ] {
        assert_eq!(upgrade_exchange(name, upgrade), wanted, "{name}");
    }
}

const VERIFYING_SERVER: &str = r#"import "std:net"
import "std:types"
fn main() -> Int:
    let chain = unwrap(read_text("server.pem"))
    let key = unwrap(read_text("server.key"))
    let client_ca = unwrap(read_text("client-ca.pem"))
    let listener = unwrap(tcp_listen("127.0.0.1", PORT))
    match tls_accept_verified(listener, 8000, chain, key, client_ca):
        Ok(conn):
            let request = unwrap(tcp_recv(conn, 64, 4000))
            let sent = tcp_send(conn, bytes_from_text("mutual:" + text_from_bytes_lossy(request)))
            print("served")
        Err(problem):
            print("server-error " + problem.code)
    return 0
"#;

/// A client that presents `identity` (a certificate and key file prefix), or none when empty.
fn identity_client(identity: &str, port: u16) -> String {
    let connect = if identity.is_empty() {
        format!("tls_connect(\"127.0.0.1\", {port}, 4000, ca)")
    } else {
        format!("tls_connect_with_identity(\"127.0.0.1\", {port}, 4000, ca, unwrap(read_text(\"{identity}.pem\")), unwrap(read_text(\"{identity}.key\")))")
    };
    format!(
        r#"import "std:net"
import "std:types"
fn main() -> Int:
    let ca = unwrap(read_text("ca.pem"))
    match {connect}:
        Ok(conn):
            let sent = tcp_send_text(conn, "hello")
            match tcp_recv(conn, 64, 4000):
                Ok(reply):
                    print(text_from_bytes_lossy(reply))
                Err(problem):
                    print(problem.code)
        Err(problem):
            print(problem.code)
    return 0
"#
    )
}

fn mutual_exchange(name: &str, identity: &str) -> (Output, Output) {
    let port = free_port();
    let dir = project(name, &VERIFYING_SERVER.replace("PORT", &port.to_string()));
    let mut server =
        spawn(&mut guion(&dir, &["--allow-bind", "127.0.0.1:*"])).expect("server starts");
    let client_dir = project(&format!("{name}-client"), &identity_client(identity, port));
    let mut result = None;
    for _ in 0..50 {
        let output = output(&mut guion(&client_dir, &["--allow-connect", "127.0.0.1:*"]))
            .expect("client starts");
        if !String::from_utf8_lossy(&output.stdout).contains("E_NET_REFUSED") {
            result = Some(output);
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let client_output = result.expect("server never accepted a connection");
    for _ in 0..30 {
        if matches!(server.try_wait(), Ok(Some(_))) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = server.kill();
    let server_output = server.wait_with_output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&client_dir);
    (client_output, server_output)
}

#[test]
fn mutual_tls_accepts_a_client_certificate_from_the_trusted_issuer() {
    let (client, server) = mutual_exchange("mtls-ok", "client");
    assert_eq!(
        String::from_utf8_lossy(&client.stdout).trim(),
        "mutual:hello",
        "{client:?}"
    );
    assert!(
        String::from_utf8_lossy(&server.stdout).contains("served"),
        "{server:?}"
    );
}

#[test]
fn mutual_tls_rejects_missing_and_untrusted_client_certificates() {
    for (name, identity) in [("mtls-none", ""), ("mtls-rogue", "rogue-client")] {
        let (client, server) = mutual_exchange(name, identity);
        let served = String::from_utf8_lossy(&server.stdout);
        assert!(
            served.contains("server-error E_TLS"),
            "{name}: server {server:?} client {client:?}"
        );
        assert!(
            !String::from_utf8_lossy(&client.stdout).contains("mutual:"),
            "{name}: {client:?}"
        );
    }
}
