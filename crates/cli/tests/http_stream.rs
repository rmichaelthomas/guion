//! `http_request_stream`, `http_stream_read`, `http_stream_line` and `http_stream_close` in `std:http`
//! (artifact format 119), against local servers.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::time::Duration;

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("guion-httpstream-{name}-{}", std::process::id()));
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

fn guion(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(args)
        .current_dir(dir)
        .env("GUION_NO_PROMPT", "1")
        .output()
        .expect("guion starts")
}

fn stdout(output: &Output) -> String {
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

const GRANTS: [&str; 4] = [
    "--allow-http-host",
    "127.0.0.1",
    "--allow-http-host",
    "localhost",
];

/// Runs `source` after the helpers the tests share.
fn run(scratch: &Scratch, flags: &[&str], source: &str) -> Output {
    let program = format!("{HELPERS}\n{source}");
    std::fs::write(scratch.0.join("main.gu"), program).unwrap();
    guion(&scratch.0, &[&["run"], flags, &["main.gu"]].concat())
}

const HELPERS: &str = r#"import "std:http"
import "std:text"

fn none() -> Map[Text, Text]:
    let headers: Map[Text, Text] = {}
    return headers

fn open(url: Text) -> HttpStream:
    match http_request_stream("GET", url, none(), bytes_from_text(""), 5000):
        Ok(stream):
            return stream
        Err(problem):
            print("open " + http_error_code(problem) + " " + http_error_message(problem))
            return HttpStream(0, none(), 0)

# The next piece as text, "end", or the code of the error.
fn piece(stream: HttpStream, idle: Int) -> Text:
    match http_stream_read(stream, 100000, idle):
        Ok(data):
            if len(data) == 0:
                return "end"
            return unwrap(text_from_bytes(data))
        Err(problem):
            return http_error_code(problem)

fn line(stream: HttpStream, most: Int) -> Text:
    match http_stream_line(stream, most, 2000):
        Ok(found):
            match found:
                Some(text):
                    return "[" + text + "]"
                None:
                    return "end"
        Err(problem):
            return http_error_code(problem)
"#;

fn read_head(stream: &mut impl Read) -> Option<String> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(1) => head.push(byte[0]),
            _ => return None,
        }
    }
    Some(String::from_utf8_lossy(&head).into_owned())
}

fn content_length(head: &str) -> u64 {
    head.lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, length)| length.trim().parse().ok())
        .unwrap_or(0)
}

/// Hands each connection, with its number and the head of its request, to `answer` in a thread.
fn serve(
    answer: impl Fn(usize, String, &mut TcpStream) + Send + Sync + 'static,
) -> (u16, Arc<TcpListener>) {
    let listener = Arc::new(TcpListener::bind("127.0.0.1:0").unwrap());
    let port = listener.local_addr().unwrap().port();
    let accepting = Arc::clone(&listener);
    std::thread::spawn(move || {
        let answer = Arc::new(answer);
        for (number, stream) in accepting.incoming().enumerate() {
            let Ok(mut stream) = stream else { return };
            let answer = Arc::clone(&answer);
            std::thread::spawn(move || {
                stream.set_nodelay(true).unwrap();
                if let Some(head) = read_head(&mut stream) {
                    // Closing a socket that still holds an unread request resets the connection,
                    // and Windows then drops what the client has not read yet.
                    let _ = std::io::copy(
                        &mut (&mut stream).take(content_length(&head)),
                        &mut std::io::sink(),
                    );
                    answer(number, head, &mut stream);
                }
            });
        }
    });
    (port, listener)
}

fn chunk(data: &[u8]) -> Vec<u8> {
    let mut bytes = format!("{:x}\r\n", data.len()).into_bytes();
    bytes.extend_from_slice(data);
    bytes.extend_from_slice(b"\r\n");
    bytes
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

/// "one " and "two", written in `coding` as by a sender that flushes between them.
fn two_parts(coding: &str) -> [Vec<u8>; 2] {
    let stored = |text: &str, last: bool| {
        let length = text.len() as u16;
        let mut bytes = vec![u8::from(last)];
        bytes.extend_from_slice(&length.to_le_bytes());
        bytes.extend_from_slice(&(!length).to_le_bytes());
        bytes.extend_from_slice(text.as_bytes());
        bytes
    };
    let joined = |parts: &[&[u8]]| parts.concat();
    match coding {
        "gzip" => [
            joined(&[
                &[0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255],
                &stored("one ", false),
            ]),
            joined(&[
                &stored("two", true),
                &crc32(b"one two").to_le_bytes(),
                &7u32.to_le_bytes(),
            ]),
        ],
        "deflate-raw" => [stored("one ", false), stored("two", true)],
        "deflate" => {
            let (mut a, mut b) = (1u32, 0u32);
            for byte in b"one two" {
                a += u32::from(*byte);
                b += a;
            }
            [
                joined(&[&[0x78, 0x01], &stored("one ", false)]),
                joined(&[&stored("two", true), &(b << 16 | a).to_be_bytes()]),
            ]
        }
        "zstd" => {
            let block = |text: &str, last: bool| {
                let header = ((text.len() as u32) << 3) | u32::from(last);
                joined(&[&header.to_le_bytes()[..3], text.as_bytes()])
            };
            [
                joined(&[&[0x28, 0xb5, 0x2f, 0xfd, 0, 0], &block("one ", false)]),
                block("two", true),
            ]
        }
        "br" => {
            let bits = |text: &str| ((text.len() as u32 - 1) << 3) | 1 << 19;
            [
                joined(&[&(bits("one ") << 1).to_le_bytes()[..3], b"one "]),
                joined(&[&bits("two").to_le_bytes()[..3], b"two", &[3]]),
            ]
        }
        _ => [b"one ".to_vec(), b"two".to_vec()],
    }
}

/// The server sends its second part only after the client, having read the first, asks for `/go`:
/// a client that waited for more than had arrived would wait for ever.
#[test]
fn what_has_arrived_is_given_before_the_rest_is_sent() {
    let scratch = Scratch::new("prompt");
    let (go, went) = std::sync::mpsc::channel::<()>();
    let went = std::sync::Mutex::new(went);
    let (port, _listener) = serve(move |_, head, stream| {
        let path = head.split(' ').nth(1).unwrap().to_owned();
        if path == "/go" {
            go.send(()).unwrap();
            let _ = stream.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
            return;
        }
        let (framing, coding) = path[1..].split_once('/').unwrap();
        let parts = two_parts(coding);
        let named = match coding {
            "plain" => String::new(),
            other => format!("Content-Encoding: {}\r\n", other.trim_end_matches("-raw")),
        };
        let length: usize = parts.iter().map(Vec::len).sum();
        let head = match framing {
            "chunked" => "Transfer-Encoding: chunked\r\n".to_owned(),
            "length" => format!("Content-Length: {length}\r\n"),
            _ => String::new(),
        };
        let framed = |part: &[u8]| match framing {
            "chunked" => chunk(part),
            _ => part.to_vec(),
        };
        stream
            .write_all(
                format!("HTTP/1.1 200 OK\r\nX-Kind: a\r\n{named}{head}Connection: close\r\n\r\n")
                    .as_bytes(),
            )
            .unwrap();
        stream.write_all(&framed(&parts[0])).unwrap();
        went.lock().unwrap().recv().unwrap();
        stream.write_all(&framed(&parts[1])).unwrap();
        if framing == "chunked" {
            stream.write_all(b"0\r\n\r\n").unwrap();
        }
    });
    let source = format!(
        r#"
fn main() -> Int:
    let base = "http://127.0.0.1:{port}"
    for framing in ["chunked", "length", "close"]:
        for coding in ["plain", "gzip", "deflate", "deflate-raw", "br", "zstd"]:
            let stream = open(base + "/" + framing + "/" + coding)
            let first = piece(stream, 5000)
            assert(is_ok(http_request_bytes("GET", base + "/go", none(), bytes_from_text(""), 5000)))
            let second = piece(stream, 5000)
            let last = piece(stream, 5000)
            assert(not map_has(stream.headers, "content-encoding"))
            let kind = unwrap(map_get(stream.headers, "x-kind"))
            print(f"{{framing}} {{coding}} {{stream.status}} {{kind}} {{first}}|{{second}}|{{last}}")
            http_stream_close(stream)
    return 0
"#
    );
    let said = stdout(&run(&scratch, &GRANTS, &source));
    let mut expected = String::new();
    for framing in ["chunked", "length", "close"] {
        for coding in ["plain", "gzip", "deflate", "deflate-raw", "br", "zstd"] {
            expected.push_str(&format!("{framing} {coding} 200 a one |two|end\n"));
        }
    }
    assert_eq!(said, expected);
}

#[test]
fn a_wait_that_is_too_short_loses_nothing_and_a_cut_stream_is_an_error() {
    let scratch = Scratch::new("waits");
    let (port, _listener) = serve(|_, head, stream| {
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
            .unwrap();
        if head.starts_with("GET /slow") {
            // A byte at a time, in all far longer than one wait, and then a long pause.
            for byte in chunk(b"trickle\n") {
                stream.write_all(&[byte]).unwrap();
                std::thread::sleep(Duration::from_millis(40));
            }
            std::thread::sleep(Duration::from_millis(900));
            stream.write_all(&chunk(b"late")).unwrap();
            stream.write_all(b"0\r\n\r\n").unwrap();
        } else {
            stream.write_all(b"9\r\nhalf").unwrap();
        }
    });
    let source = format!(
        r#"
fn main() -> Int:
    let slow = open("http://127.0.0.1:{port}/slow")
    match http_stream_line(slow, 100, 400):
        Ok(found):
            print(unwrap(found))
        Err(problem):
            print(http_error_code(problem))
    match http_stream_read(slow, 100, 200):
        Ok(data):
            print("odd")
        Err(problem):
            print(http_error_code(problem) + " " + http_error_message(problem))
    print(piece(slow, 5000) + " " + piece(slow, 5000))
    let cut = open("http://127.0.0.1:{port}/cut")
    print(piece(cut, 5000) + " " + piece(cut, 5000) + " " + piece(cut, 5000))
    return 0
"#
    );
    assert_eq!(
        stdout(&run(&scratch, &GRANTS, &source)),
        "trickle\n\
         R_HTTP_TIMEOUT nothing arrived on the HTTP stream for 200 ms; a read waits its idle_timeout_ms, or the project's limit when that is less: `[network].timeout_ms` in guion.toml sets it (now 15000)\n\
         late end\n\
         half R_HTTP_REQUEST R_HTTP_REQUEST\n"
    );
    // The project's limit shortens a longer wait.
    std::fs::write(
        scratch.0.join("guion.toml"),
        "[project]\nname = \"waits\"\nentry = \"main.gu\"\n[network]\nhosts = [\"127.0.0.1\"]\ntimeout_ms = 200\n",
    )
    .unwrap();
    let source = format!(
        r#"
fn main() -> Int:
    let slow = open("http://127.0.0.1:{port}/slow")
    print(line(slow, 100))
    print(piece(slow, 60000))
    return 0
"#
    );
    assert_eq!(
        stdout(&run(&scratch, &[], &source)),
        "[trickle]\nR_HTTP_TIMEOUT\n"
    );
}

#[test]
fn lines_end_in_either_line_end_and_a_long_one_stays_unread() {
    let scratch = Scratch::new("lines");
    let (port, _listener) = serve(|_, _, stream| {
        stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
        for part in ["a\r", "\nb", "c\n\nex", "act\r\ntoo long\n", "last"] {
            stream.write_all(part.as_bytes()).unwrap();
            std::thread::sleep(Duration::from_millis(30));
        }
        stream.write_all(b"\n\xff\n\xc3").unwrap();
    });
    let source = format!(
        r#"
fn main() -> Int:
    let stream = open("http://127.0.0.1:{port}/")
    for n in range(0, 5):
        print(line(stream, 5))
    print(line(stream, 8) + line(stream, 8))
    print(line(stream, 8) + line(stream, 8) + line(stream, 8))
    match http_stream_line(stream, 0, 100):
        Ok(found):
            print("odd")
        Err(problem):
            print(http_error_code(problem) + " " + http_error_message(problem))
    match http_stream_read(stream, 10, 0):
        Ok(found):
            print("odd")
        Err(problem):
            print(http_error_code(problem) + " " + http_error_message(problem))
    return 0
"#
    );
    assert_eq!(
        stdout(&run(&scratch, &GRANTS, &source)),
        "[a]\n[bc]\n[]\n[exact]\nR_HTTP_LIMIT\n[too long][last]\nR_HTTP_ENCODINGR_HTTP_ENCODINGend\n\
         R_HTTP_LIMIT max_bytes must be at least 1\n\
         R_HTTP_TIMEOUT idle_timeout_ms must be a positive 64-bit integer\n"
    );
}

#[test]
fn redirects_come_before_the_body_and_the_grant_is_that_of_a_request() {
    let scratch = Scratch::new("redirects");
    let (port, _listener) = serve(|_, head, stream| {
        let answer = match head.split(' ').nth(1).unwrap() {
            "/first" => "HTTP/1.1 302 Found\r\nLocation: /second\r\nContent-Length: 5\r\nConnection: close\r\n\r\nmoved",
            "/away" => "HTTP/1.1 302 Found\r\nLocation: http://localhost:1/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            _ => "HTTP/1.1 418 No\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n3\r\nend\r\n0\r\n\r\n",
        };
        let _ = stream.write_all(answer.as_bytes());
    });
    let source = format!(
        r#"
fn main() -> Int:
    let stream = open("http://127.0.0.1:{port}/first")
    print(f"{{stream.status}} {{piece(stream, 5000)}}")
    let head = unwrap(http_request_stream("HEAD", "http://127.0.0.1:{port}/second", none(), bytes_from_text(""), 5000))
    print(f"{{head.status}} {{piece(head, 5000)}}")
    let away = open("http://127.0.0.1:{port}/away")
    let refused = open("http://example.com/")
    let odd = http_request_stream("BREW", "http://127.0.0.1:{port}/", none(), bytes_from_text(""), 5000)
    print(http_error_code(error(odd)))
    return 0
"#
    );
    let said = stdout(&run(&scratch, &GRANTS, &source));
    let lines: Vec<&str> = said.lines().collect();
    assert_eq!(lines[..2], ["418 end", "418 end"]);
    assert!(lines[2].starts_with("open R_HTTP_REDIRECT"), "{said}");
    assert!(lines[3].starts_with("open R_NETWORK_DENIED"), "{said}");
    assert!(lines[3].contains("--allow-http-host example.com"), "{said}");
    assert_eq!(lines[4], "R_HTTP_METHOD");
}

#[test]
fn the_whole_stream_has_a_limit_as_sent_and_as_decoded() {
    let scratch = Scratch::new("limits");
    let (port, _listener) = serve(|_, head, stream| {
        let zeros = vec![b'0'; 300_000];
        let (named, body) = match head.split(' ').nth(1).unwrap() {
            "/plain" => ("", zeros),
            "/gzip" => (
                "Content-Encoding: gzip\r\n",
                guion_vm_core::deflate::gzip_compress(&zeros, 6),
            ),
            "/br" => (
                "Content-Encoding: br\r\n",
                guion_vm_core::brotli::compress(&zeros, 5, 18),
            ),
            "/zstd" => (
                "Content-Encoding: zstd\r\n",
                guion_vm_core::zstd::compress(&zeros, 3),
            ),
            "/told" => ("Content-Length: 300000\r\n", zeros),
            _ => ("Content-Encoding: gzip, br\r\n", zeros),
        };
        let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\n{named}\r\n").as_bytes());
        let _ = stream.write_all(&body);
    });
    std::fs::write(
        scratch.0.join("guion.toml"),
        "[project]\nname = \"limits\"\nentry = \"main.gu\"\n[network]\nhosts = [\"127.0.0.1\"]\nmax_stream_bytes = 100000\nmax_request_bytes = 10\n",
    )
    .unwrap();
    let source = format!(
        r#"
fn drain(path: Text) -> Text:
    let stream = open("http://127.0.0.1:{port}" + path)
    var total = 0
    while true:
        match http_stream_read(stream, 5000, 5000):
            Ok(data):
                if len(data) == 0:
                    return "whole"
                assert(len(data) <= 5000)
                set total = total + len(data)
                assert(total <= 100000)
            Err(problem):
                return http_error_code(problem) + " " + http_error_message(problem)
    return ""

fn main() -> Int:
    for path in ["/plain", "/gzip", "/br", "/zstd"]:
        print(drain(path))
    let told = open("http://127.0.0.1:{port}/told")
    let stacked = open("http://127.0.0.1:{port}/stacked")
    let big = http_request_stream("POST", "http://127.0.0.1:{port}/", none(), bytes_from_text("more than ten"), 5000)
    print(http_error_message(error(big)))
    return 0
"#
    );
    let limit = "R_HTTP_LIMIT HTTP stream exceeds the configured byte limit; `[network].max_stream_bytes` in guion.toml sets it (now 100000)";
    let said = stdout(&run(&scratch, &[], &source));
    let lines: Vec<&str> = said.lines().collect();
    assert_eq!(lines[..4], [limit; 4]);
    assert_eq!(lines[4], format!("open {limit}"));
    assert!(lines[5].starts_with("open R_HTTP_ENCODING"), "{said}");
    assert_eq!(
        lines[6],
        "HTTP request body of 13 bytes exceeds the configured byte limit; `[network].max_request_bytes` in guion.toml sets it (now 10)"
    );
}

#[test]
fn a_handle_works_in_workers_and_tasks_and_ends_with_a_close() {
    let scratch = Scratch::new("handles");
    let (port, _listener) = serve(|number, _, stream| {
        let _ = stream.write_all(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
        );
        let _ = stream.write_all(&chunk(format!("number {number}").as_bytes()));
        let _ = stream.write_all(b"0\r\n\r\n");
    });
    let source = format!(
        r#"
fn fetch(n: Int) -> Text:
    return piece(open("http://127.0.0.1:{port}/"), 5000)

fn read_one(stream: HttpStream) -> Text:
    return piece(stream, 5000)

fn main() -> Int:
    # Opened here and read in workers.
    let streams = [open("http://127.0.0.1:{port}/"), open("http://127.0.0.1:{port}/")]
    print(text_join(unwrap(parallel_map(streams, read_one, 2)), ","))
    assert(piece(streams[0], 1000) == "end")
    # Opened in a task and read here.
    together:
        let task = start(open, "http://127.0.0.1:{port}/")
        let from_task = unwrap(wait(task))
        print(piece(from_task, 5000))
        http_stream_close(from_task)
    # Opened and read in workers.
    print(int_to_text(len(unwrap(parallel_map(list_range(0, 6), fetch, 3)))))
    http_stream_close(streams[0])
    http_stream_close(streams[0])
    print(piece(streams[0], 1000))
    # Of 64 places, 1 is held by `streams[1]` and 6 by the workers' streams.
    var opened = 0
    while opened < 57:
        set opened = opened + 1
        assert(open("http://127.0.0.1:{port}/").status == 200)
    let one_more = open("http://127.0.0.1:{port}/")
    http_stream_close(streams[1])
    print(piece(open("http://127.0.0.1:{port}/"), 1000))
    return 0
"#
    );
    assert_eq!(
        stdout(&run(&scratch, &GRANTS, &source)),
        "number 0,number 1\nnumber 2\n6\nR_HTTP_STREAM\n\
         open R_HTTP_LIMIT at most 64 HTTP streams may be open at once; close one with http_stream_close\n\
         number 66\n"
    );
}

fn certificate(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../http/tests/fixtures")
        .join(name)
}

#[test]
fn a_stream_over_tls_needs_an_authority_that_is_trusted() {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let scratch = Scratch::new("tls");
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![CertificateDer::from_pem_file(certificate("server.pem")).unwrap()],
        PrivateKeyDer::from_pem_file(certificate("server.key")).unwrap(),
    )
    .unwrap();
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let connection = rustls::ServerConnection::new(config.clone()).unwrap();
            let mut tls = rustls::StreamOwned::new(connection, stream.unwrap());
            if read_head(&mut tls).is_none() {
                continue;
            }
            tls.write_all(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Encoding: gzip\r\n\r\n",
            )
            .unwrap();
            let parts = two_parts("gzip");
            tls.write_all(&chunk(&parts[0])).unwrap();
            tls.flush().unwrap();
            std::thread::sleep(Duration::from_millis(200));
            tls.write_all(&chunk(&parts[1])).unwrap();
            tls.write_all(b"0\r\n\r\n").unwrap();
            tls.flush().unwrap();
        }
    });
    std::fs::copy(certificate("ca.pem"), scratch.0.join("ca.pem")).unwrap();
    let source = format!(
        r#"
fn main() -> Int:
    let url = "https://localhost:{port}/"
    let ca = unwrap(read_text("ca.pem"))
    for n in range(0, 2):
        let stream = unwrap(http_request_stream("GET", url, none(), bytes_from_text(""), 5000, ca))
        print(piece(stream, 5000) + "|" + piece(stream, 5000) + "|" + piece(stream, 5000))
    print(http_error_code(error(http_request_stream("GET", url, none(), bytes_from_text(""), 5000))))
    print(http_error_code(error(http_request_stream("GET", url, none(), bytes_from_text(""), 5000, "no certificate"))))
    return 0
"#
    );
    assert_eq!(
        stdout(&run(&scratch, &GRANTS, &source)),
        "one |two|end\none |two|end\nR_HTTP_REQUEST\nR_HTTP_CERTIFICATE\n"
    );
}

#[test]
fn a_recorded_stream_replays_its_pieces_without_the_network_or_the_key() {
    let scratch = Scratch::new("replay");
    let (port, listener) = serve(|_, head, stream| {
        assert!(head.contains("KEY-ONE-HEADER") && head.contains("KEY-ONE-QUERY"));
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nSet-Cookie: sid=KEY-SET\r\nTransfer-Encoding: chunked\r\n\r\n",
            )
            .unwrap();
        for part in ["first", "second", "a line\n", "another\n"] {
            stream.write_all(&chunk(part.as_bytes())).unwrap();
            std::thread::sleep(Duration::from_millis(60));
        }
        std::thread::sleep(Duration::from_millis(300));
        stream.write_all(b"0\r\n\r\n").unwrap();
    });
    let source = format!(
        r#"
fn main() -> Int:
    let headers = {{"x-api-key": "KEY-ONE-HEADER"}}
    let url = "http://127.0.0.1:{port}/v1?key=KEY-ONE-QUERY"
    let stream = unwrap(http_request_stream("POST", url, headers, bytes_from_text("ask"), 5000))
    print(piece(stream, 5000))
    print(piece(stream, 5000))
    print(line(stream, 100) + line(stream, 100))
    print(piece(stream, 100))
    print(piece(stream, 5000))
    http_stream_close(stream)
    return 0
"#
    );
    let recorded = run(
        &scratch,
        &[&GRANTS[..], &["--record", "run.tape"]].concat(),
        &source,
    );
    let said = stdout(&recorded);
    assert_eq!(
        said,
        "first\nsecond\n[a line][another]\nR_HTTP_TIMEOUT\nend\n"
    );
    drop(listener);
    let tape = std::fs::read_to_string(scratch.0.join("run.tape")).unwrap();
    assert!(!tape.contains("KEY-"), "{tape}");
    for mode in ["--replay", "--replay-changed"] {
        let replayed = run(
            &scratch,
            &[mode, "run.tape"],
            &source.replace("KEY-ONE", "KEY-TWO"),
        );
        assert_eq!(stdout(&replayed), said, "{mode}");
    }
    let report = run(
        &scratch,
        &["--replay", "run.tape", "--json"],
        &source.replace("KEY-ONE", "KEY-TWO"),
    );
    assert!(!format!("{report:?}").contains("KEY-"), "{report:?}");
    let other = run(
        &scratch,
        &["--replay", "run.tape"],
        &source.replace("\"ask\"", "\"tell\""),
    );
    assert!(String::from_utf8_lossy(&other.stderr).contains("R_TAPE_DIVERGED"));
}

#[test]
fn inspect_reports_a_stream_as_an_http_effect() {
    let scratch = Scratch::new("inspect");
    std::fs::write(
        scratch.0.join("main.gu"),
        "import \"std:http\"\n\nfn main() -> Int:\n    let headers: Map[Text, Text] = {}\n    match http_request_stream(\"GET\", \"https://api.example.com/v1\", headers, bytes_from_text(\"\"), 1000):\n        Ok(stream):\n            http_stream_close(stream)\n        Err(problem):\n            return 1\n    return 0\n",
    )
    .unwrap();
    let said = stdout(&guion(&scratch.0, &["inspect", "main.gu"]));
    assert!(said.contains("network.http"), "{said}");
    assert!(!said.contains("network.socket"), "{said}");
}

/// Responses with bytes changed, dropped and added: every one ends in an error or an end.
#[test]
fn three_thousand_damaged_responses_end_without_a_crash() {
    const COUNT: usize = 3000;
    let scratch = Scratch::new("damaged");
    let (port, _listener) = serve(|number, _, stream| {
        let coding = ["plain", "gzip", "deflate", "br", "zstd"][number % 5];
        let mut response = b"HTTP/1.1 200 OK\r\nConnection: close\r\n".to_vec();
        if coding != "plain" {
            response.extend_from_slice(format!("Content-Encoding: {coding}\r\n").as_bytes());
        }
        let parts = two_parts(coding);
        if number % 2 == 0 {
            response.extend_from_slice(b"Transfer-Encoding: chunked\r\n\r\n");
            response.extend_from_slice(&chunk(&parts[0]));
            response.extend_from_slice(&chunk(&parts[1]));
            response.extend_from_slice(b"0\r\n\r\n");
        } else {
            let length = parts[0].len() + parts[1].len();
            response.extend_from_slice(format!("Content-Length: {length}\r\n\r\n").as_bytes());
            response.extend_from_slice(&parts.concat());
        }
        let mut seed = (number as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut next = |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 16) as usize % below
        };
        // Mostly after the status line, which would only be refused.
        for _ in 0..1 + next(3) {
            let at = 17 + next(response.len() - 17);
            match next(4) {
                0 => response[at] ^= 1 << next(8),
                1 => response[at] = next(256) as u8,
                2 => drop(response.remove(at)),
                _ => response.insert(at, next(256) as u8),
            }
        }
        let _ = stream.write_all(&response);
    });
    let source = format!(
        r#"
fn one(n: Int) -> Text:
    match http_request_stream("GET", "http://127.0.0.1:{port}/", none(), bytes_from_text(""), 5000):
        Ok(stream):
            var result = "ended"
            while true:
                match http_stream_read(stream, 3, 5000):
                    Ok(data):
                        if len(data) == 0:
                            break
                    Err(problem):
                        set result = http_error_code(problem)
                        break
            http_stream_close(stream)
            return result
        Err(problem):
            return "head"

fn main() -> Int:
    var counts: Map[Text, Int] = {{}}
    for result in unwrap(parallel_map(list_range(0, {COUNT}), one, 4)):
        var seen = 1
        if map_has(counts, result):
            set seen = unwrap(map_get(counts, result)) + 1
        set counts = map_set(counts, result, seen)
    for name in map_keys(counts):
        print(f"{{name}} {{unwrap(map_get(counts, name))}}")
    return 0
"#
    );
    let said = stdout(&run(&scratch, &GRANTS, &source));
    let total: usize = said
        .lines()
        .map(|line| line.rsplit(' ').next().unwrap().parse::<usize>().unwrap())
        .sum();
    assert_eq!(total, COUNT, "{said}");
    assert!(!said.contains("R_HTTP_TIMEOUT"), "{said}");
    for expected in ["ended ", "R_HTTP_REQUEST ", "R_HTTP_ENCODING "] {
        assert!(said.contains(expected), "{said}");
    }
}
