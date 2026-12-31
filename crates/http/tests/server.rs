//! The client against local servers that answer correctly, wrongly and slowly. Nothing here
//! leaves the machine.

use guion_http::{Client, Config, Control, Error, Proxies, Request, Url};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const LIMIT: usize = 1 << 20;

/// A server running `handle` on every connection. It counts them and keeps what was asked.
struct Server {
    port: u16,
    connections: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<String>>>,
}

/// Reads one request, head and body; `None` when the client has gone.
fn read_request(stream: &mut impl Read) -> Option<String> {
    let mut bytes = Vec::new();
    let mut byte = [0];
    while !bytes.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).ok()? == 0 {
            return None;
        }
        bytes.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&bytes).into_owned();
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .map_or(0, |value| value.parse::<usize>().unwrap());
    let mut body = vec![0; length];
    stream.read_exact(&mut body).ok()?;
    Some(head + &String::from_utf8_lossy(&body))
}

fn serve(handle: impl Fn(TcpStream, Arc<Mutex<Vec<String>>>) + Send + Sync + 'static) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = Server {
        port: listener.local_addr().unwrap().port(),
        connections: Arc::default(),
        requests: Arc::default(),
    };
    let (connections, requests) = (server.connections.clone(), server.requests.clone());
    let handle = Arc::new(handle);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            connections.fetch_add(1, Ordering::SeqCst);
            let (handle, requests) = (handle.clone(), requests.clone());
            std::thread::spawn(move || handle(stream, requests));
        }
    });
    server
}

/// Answers each request on a connection with `response`; `close` hangs up after the first.
fn answering(response: &[u8], close: bool) -> Server {
    let response = response.to_vec();
    serve(move |mut stream, requests| {
        while let Some(request) = read_request(&mut stream) {
            requests.lock().unwrap().push(request);
            if stream.write_all(&response).is_err() || close {
                break;
            }
        }
    })
}

impl Server {
    fn url(&self) -> Url {
        Url::parse(&format!("http://127.0.0.1:{}/p?q", self.port)).unwrap()
    }
}

fn client() -> Client {
    Client::new(Config::default()).unwrap()
}

fn never() -> bool {
    false
}

fn within(seconds: u64) -> Control<'static> {
    Control {
        deadline: Instant::now() + Duration::from_secs(seconds),
        cancelled: &never,
    }
}

type Answer = (u16, Vec<(String, Vec<u8>)>, Vec<u8>);

fn request(client: &Client, method: &str, url: &Url, body: &[u8]) -> Result<Answer, Error> {
    let request = Request {
        method,
        url,
        headers: &[],
        body,
    };
    let response = client.send(&request, within(10))?;
    let (status, headers) = (response.status(), response.headers().to_vec());
    Ok((status, headers, response.read_body(LIMIT)?))
}

fn get(client: &Client, server: &Server) -> Result<Answer, Error> {
    request(client, "GET", &server.url(), b"")
}

fn body_of(response: &[u8], close: bool) -> Result<Vec<u8>, Error> {
    get(&client(), &answering(response, close)).map(|answer| answer.2)
}

fn refused(response: &[u8], why: &str) {
    match body_of(response, true) {
        Err(Error::Failed(found)) => {
            assert!(found.contains(why), "{found:?} does not mention {why:?}")
        }
        other => panic!(
            "{:?} gave {other:?}",
            String::from_utf8_lossy(&response[..response.len().min(200)])
        ),
    }
}

#[test]
fn a_request_is_written_as_http_1_1() {
    let server = answering(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n", false);
    let client = client();
    let headers = [("X-Thing".to_owned(), "v".to_owned())];
    let url = server.url();
    let request = Request {
        method: "POST",
        url: &url,
        headers: &headers,
        body: b"hello",
    };
    client.send(&request, within(10)).unwrap();
    assert_eq!(
        server.requests.lock().unwrap()[0],
        format!(
            "POST /p?q HTTP/1.1\r\naccept: */*\r\nx-thing: v\r\nhost: 127.0.0.1:{}\r\ncontent-length: 5\r\n\r\nhello",
            server.port
        )
    );
}

#[test]
fn length_chunked_and_close_delimited_bodies_are_read() {
    let length = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nX-A: 1\r\nx-a:  2 \r\n\r\nhello";
    let (status, headers, body) = get(&client(), &answering(length, false)).unwrap();
    assert_eq!((status, body.as_slice()), (200, &b"hello"[..]));
    assert_eq!(headers[1], ("x-a".to_owned(), b"1".to_vec()));
    assert_eq!(headers[2], ("x-a".to_owned(), b"2".to_vec()));

    let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: Chunked\r\n\r\n3;ext=1\r\nhel\r\n2 \r\nlo\r\n0\r\nX-Trailer: t\r\n\r\n";
    assert_eq!(body_of(chunked, false).unwrap(), b"hello");

    assert_eq!(
        body_of(b"HTTP/1.0 200 OK\r\n\r\nhello", true).unwrap(),
        b"hello"
    );
    assert_eq!(
        body_of(b"HTTP/1.1 200\nContent-Length: 2\n\nhi", false).unwrap(),
        b"hi"
    );
    let blank = b"\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi";
    assert_eq!(body_of(blank, false).unwrap(), b"hi");
}

#[test]
fn head_204_304_and_interim_responses() {
    let full = b"HTTP/1.1 200 OK\r\nContent-Length: 99999999999\r\n\r\n";
    let server = answering(full, false);
    let client = client();
    let head = request(&client, "HEAD", &server.url(), b"").unwrap();
    assert!(head.2.is_empty());
    for status in ["204 No Content", "304 Not Modified"] {
        let response = format!("HTTP/1.1 {status}\r\nContent-Length: 7\r\n\r\n");
        assert!(body_of(response.as_bytes(), false).unwrap().is_empty());
    }
    let interim = b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 103 Early Hints\r\nLink: x\r\n\r\nHTTP/1.1 201 Created\r\nContent-Length: 2\r\n\r\nok";
    let (status, _, body) = get(&client, &answering(interim, false)).unwrap();
    assert_eq!((status, body.as_slice()), (201, &b"ok"[..]));
}

#[test]
fn connections_are_reused_until_told_otherwise() {
    let ok = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
    let server = answering(ok, false);
    let shared = client();
    for _ in 0..20 {
        get(&shared, &server).unwrap();
    }
    assert_eq!(server.connections.load(Ordering::SeqCst), 1);

    for head in [
        "HTTP/1.1 200 OK\r\nConnection: close",
        "HTTP/1.0 200 OK\r\nX: y",
    ] {
        let response = format!("{head}\r\nContent-Length: 2\r\n\r\nok");
        let server = answering(response.as_bytes(), false);
        get(&shared, &server).unwrap();
        get(&shared, &server).unwrap();
        assert_eq!(server.connections.load(Ordering::SeqCst), 2, "{head}");
    }
    // Bytes past the body make the connection unfit for another request.
    let server = answering(
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nokEXTRA",
        false,
    );
    assert_eq!(get(&shared, &server).unwrap().2, b"ok");
    assert_eq!(get(&shared, &server).unwrap().2, b"ok");
    assert_eq!(server.connections.load(Ordering::SeqCst), 2);
}

/// A connection the server drops while it waits is replaced, and a request that fails on a kept
/// connection is sent again only when that is harmless.
#[test]
fn a_connection_closed_by_the_server_is_replaced() {
    let ok = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
    let server = answering(ok, true);
    let shared = client();
    get(&shared, &server).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    request(&shared, "POST", &server.url(), b"x").unwrap();
    assert_eq!(server.connections.load(Ordering::SeqCst), 2);

    // The server reads the second request on a connection and hangs up without answering.
    let server = serve(|mut stream, requests| {
        let mut answered = false;
        while let Some(request) = read_request(&mut stream) {
            requests.lock().unwrap().push(request);
            if answered {
                return;
            }
            answered = true;
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .unwrap();
        }
    });
    let shared = client();
    get(&shared, &server).unwrap();
    assert_eq!(get(&shared, &server).unwrap().2, b"ok");
    assert_eq!(server.requests.lock().unwrap().len(), 3);
    assert!(request(&shared, "POST", &server.url(), b"once").is_err());
    assert_eq!(server.requests.lock().unwrap().len(), 4);
}

#[test]
fn oversized_and_endless_heads_are_refused() {
    let mut long = b"HTTP/1.1 200 OK\r\nX: ".to_vec();
    long.extend(vec![b'a'; 600_000]);
    long.extend_from_slice(b"\r\n\r\n");
    refused(&long, "too large");
    let many = format!("HTTP/1.1 200 OK\r\n{}\r\n", "X: y\r\n".repeat(101));
    refused(many.as_bytes(), "too many headers");

    let endless = serve(|mut stream, _| {
        read_request(&mut stream);
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\n");
        while stream.write_all(&b"X: y\r\n".repeat(1000)).is_ok() {}
    });
    assert!(matches!(get(&client(), &endless), Err(Error::Failed(_))));

    let interim = serve(|mut stream, _| {
        read_request(&mut stream);
        while stream
            .write_all(&b"HTTP/1.1 100 Continue\r\n\r\n".repeat(1000))
            .is_ok()
        {}
    });
    assert!(matches!(get(&client(), &interim), Err(Error::Failed(_))));
}

#[test]
fn malformed_responses_are_refused() {
    refused(b"", "without a response");
    refused(b"HTTP/2 200\r\n\r\n", "invalid HTTP response");
    refused(b"HTTP/1.1 20 OK\r\n\r\n", "invalid HTTP response");
    refused(b"HTTP/1.1 2000 OK\r\n\r\n", "invalid HTTP response");
    refused(b"HTTP/1.1 200 OK\r\nA : b\r\n\r\n", "invalid HTTP response");
    refused(
        b"HTTP/1.1 200 OK\r\nA: b\r\n folded\r\n\r\n",
        "invalid HTTP response",
    );
    refused(
        b"HTTP/1.1 200 OK\r\nA: b\0c\r\n\r\n",
        "invalid HTTP response",
    );
    refused(
        b"HTTP/1.1 200 OK\r\nA: b\rc: d\r\n\r\n",
        "invalid HTTP response",
    );
}

#[test]
fn ambiguous_lengths_are_refused() {
    for value in ["-1", "+1", "1x", "", "1, 1", "99999999999999999999999"] {
        let response = format!("HTTP/1.1 200 OK\r\nContent-Length: {value}\r\n\r\nx");
        refused(response.as_bytes(), "Content-Length");
    }
    refused(
        b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nxx",
        "conflicting",
    );
    // The same length twice has one reading.
    let twice = b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\nx";
    assert_eq!(body_of(twice, false).unwrap(), b"x");
    refused(
        b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
        "both",
    );
    for coding in [
        "gzip",
        "gzip, chunked",
        "chunked, chunked",
        "xchunked",
        "identity",
    ] {
        let response = format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: {coding}\r\n\r\n0\r\n\r\n");
        refused(response.as_bytes(), "Transfer-Encoding");
    }
    refused(
        b"HTTP/1.0 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
        "Transfer-Encoding",
    );
}

#[test]
fn bad_chunks_are_refused() {
    let chunked = |body: &str| {
        format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{body}").into_bytes()
    };
    for body in [
        "z\r\n",
        "-1\r\n",
        "0x1\r\na\r\n",
        "\r\n",
        "1\na\n0\n\n",
        "1\r\nab\r\n0\r\n\r\n",
    ] {
        match body_of(&chunked(body), true) {
            Err(Error::Failed(_)) => {}
            other => panic!("{body:?} gave {other:?}"),
        }
    }
    refused(&chunked("10000000000000000\r\nx"), "overflow");
    assert_eq!(
        body_of(&chunked("ffffffffffffffff\r\nx"), true),
        Err(Error::TooLarge)
    );
    refused(
        &chunked(&format!("1;{}\r\n", "a".repeat(10_000))),
        "chunked",
    );
    refused(
        &chunked(&format!("0\r\n{}\r\n", "T: v\r\n".repeat(4000))),
        "trailers",
    );
}

#[test]
fn a_body_cut_short_is_an_error() {
    refused(
        b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nshort",
        "inside the body",
    );
    refused(
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhel",
        "inside the body",
    );
    refused(
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\na\r\n",
        "inside the body",
    );
    refused(b"HTTP/1.1 200 OK\r\nContent-Len", "without a response");
}

#[test]
fn a_body_over_the_limit_is_refused() {
    let big = "x".repeat(LIMIT + 1);
    for response in [
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{big}",
            LIMIT + 1
        ),
        format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{big}\r\n0\r\n\r\n",
            LIMIT + 1
        ),
        format!("HTTP/1.0 200 OK\r\n\r\n{big}"),
    ] {
        assert_eq!(body_of(response.as_bytes(), true), Err(Error::TooLarge));
    }
}

/// A server that trickles bytes cannot hold a request past its deadline.
#[test]
fn slow_servers_meet_the_deadline_and_the_cancel_check() {
    let trickle = |start: &'static [u8]| {
        serve(move |mut stream, _| {
            read_request(&mut stream);
            let _ = stream.write_all(start);
            while stream.write_all(b"1").is_ok() {
                std::thread::sleep(Duration::from_millis(1));
            }
        })
    };
    for start in [
        &b"HTTP/1.1 200 OK\r\nX: "[..],
        b"HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n",
        b"",
    ] {
        let server = trickle(start);
        let client = client();
        let url = server.url();
        let request = Request {
            method: "GET",
            url: &url,
            headers: &[],
            body: b"",
        };
        let run = |control: Control<'_>| {
            client
                .send(&request, control)
                .and_then(|response| response.read_body(LIMIT))
        };
        let started = Instant::now();
        let deadline = Control {
            deadline: started + Duration::from_millis(200),
            cancelled: &never,
        };
        let outcome = run(deadline);
        // A chunk line of digits only is refused for its length if that comes first.
        assert!(
            matches!(outcome, Err(Error::Timeout | Error::Failed(_))),
            "{outcome:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(5));

        let started = Instant::now();
        let after = move || started.elapsed() > Duration::from_millis(100);
        let control = Control {
            deadline: started + Duration::from_secs(60),
            cancelled: &after,
        };
        let outcome = run(control);
        assert!(
            matches!(outcome, Err(Error::Cancelled | Error::Failed(_))),
            "{outcome:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}

/// A server that never reads cannot hold a large upload past its deadline, and one that answers
/// early is heard.
#[test]
fn uploads_to_servers_that_do_not_read() {
    let body = vec![0u8; 16 << 20];
    let silent = serve(|stream, _| {
        std::thread::sleep(Duration::from_secs(5));
        drop(stream);
    });
    let started = Instant::now();
    let url = silent.url();
    let upload = Request {
        method: "PUT",
        url: &url,
        headers: &[],
        body: &body,
    };
    let control = Control {
        deadline: started + Duration::from_millis(200),
        cancelled: &never,
    };
    assert_eq!(client().send(&upload, control).unwrap_err(), Error::Timeout);

    let early = serve(|mut stream, _| {
        let mut byte = [0];
        let _ = stream.read(&mut byte);
        let _ = stream.write_all(b"HTTP/1.1 413 Payload Too Large\r\nContent-Length: 0\r\n\r\n");
        std::thread::sleep(Duration::from_secs(2));
    });
    let answer = request(&client(), "PUT", &early.url(), &body).unwrap();
    assert_eq!(answer.0, 413);
}

#[test]
fn line_breaks_never_reach_the_wire() {
    let server = answering(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n", false);
    let client = client();
    let url = server.url();
    for (method, name, value) in [
        ("GET", "x", "a\r\nevil: 1"),
        ("GET", "x", "a\nevil: 1"),
        ("GET", "x\r\nevil", "a"),
        ("GET", "x y", "a"),
        ("GET /x HTTP/1.1\r\n", "x", "a"),
        ("GET", "Host", "evil"),
        ("GET", "Content-Length", "0"),
        ("GET", "Transfer-Encoding", "chunked"),
    ] {
        let headers = [(name.to_owned(), value.to_owned())];
        let request = Request {
            method,
            url: &url,
            headers: &headers,
            body: b"",
        };
        assert!(matches!(
            client.send(&request, within(10)),
            Err(Error::Failed(_))
        ));
    }
    assert_eq!(server.connections.load(Ordering::SeqCst), 0);
    // A URL cannot carry them: the parser drops or encodes them.
    let url = Url::parse(&format!(
        "http://127.0.0.1:{}/a\r\n b HTTP/1.1?c d",
        server.port
    ))
    .unwrap();
    request(&client, "GET", &url, b"").unwrap();
    assert!(
        server.requests.lock().unwrap()[0].starts_with("GET /a%20b%20HTTP/1.1?c%20d HTTP/1.1\r\n")
    );
}

#[test]
fn a_name_that_does_not_resolve_and_a_closed_port() {
    let closed = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let url = Url::parse(&format!("http://127.0.0.1:{closed}/")).unwrap();
    assert!(matches!(
        request(&client(), "GET", &url, b""),
        Err(Error::Failed(_))
    ));
    let url = Url::parse("http://name.invalid/").unwrap();
    assert!(matches!(
        request(&client(), "GET", &url, b""),
        Err(Error::Failed(_))
    ));
}

// TLS and proxies.

fn pem(name: &str) -> Vec<u8> {
    use rustls::pki_types::pem::PemObject;
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    rustls::pki_types::CertificateDer::from_pem_file(path)
        .unwrap()
        .to_vec()
}

fn tls_config() -> Arc<rustls::ServerConfig> {
    use rustls::pki_types::pem::PemObject;
    let key = rustls::pki_types::PrivateKeyDer::from_pem_file(format!(
        "{}/tests/fixtures/server.key",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![pem("server.pem").into()], key)
        .unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Arc::new(config)
}

/// Answers over TLS; `clean` says goodbye with `close_notify` before hanging up.
fn tls_server(response: Vec<u8>, close: bool, clean: bool) -> Server {
    let config = tls_config();
    serve(move |stream, requests| {
        let connection = rustls::ServerConnection::new(config.clone()).unwrap();
        let mut tls = rustls::StreamOwned::new(connection, stream);
        while let Some(request) = read_request(&mut tls) {
            assert_eq!(tls.conn.alpn_protocol(), Some(&b"http/1.1"[..]));
            requests.lock().unwrap().push(request);
            if tls.write_all(&response).and_then(|()| tls.flush()).is_err() {
                break;
            }
            if close {
                if clean {
                    tls.conn.send_close_notify();
                    let _ = tls.flush();
                }
                break;
            }
        }
    })
}

fn trusting() -> Config {
    Config {
        extra_roots: vec![pem("ca.pem")],
        ..Config::default()
    }
}

fn https(port: u16) -> Url {
    Url::parse(&format!("https://localhost:{port}/s")).unwrap()
}

#[test]
fn https_with_reuse_and_certificate_checks() {
    let ok = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec();
    let server = tls_server(ok, false, true);
    let client = Client::new(trusting()).unwrap();
    for _ in 0..3 {
        let answer = request(&client, "GET", &https(server.port), b"").unwrap();
        assert_eq!(answer.2, b"ok");
    }
    assert_eq!(server.connections.load(Ordering::SeqCst), 1);
    let untrusting = Client::new(Config::default()).unwrap();
    let error = request(&untrusting, "GET", &https(server.port), b"").unwrap_err();
    assert!(error.to_string().contains("TLS"), "{error}");

    let big = vec![b'z'; 700_000];
    let mut response =
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", big.len()).into_bytes();
    response.extend_from_slice(&big);
    let server = tls_server(response, false, true);
    assert_eq!(
        request(&client, "PUT", &https(server.port), &big)
            .unwrap()
            .2,
        big
    );
}

/// A TLS connection cut without `close_notify` never passes for the end of a body.
#[test]
fn a_truncated_tls_body_is_an_error() {
    let response = b"HTTP/1.1 200 OK\r\n\r\nall of it".to_vec();
    let client = Client::new(trusting()).unwrap();
    let server = tls_server(response.clone(), true, true);
    let answer = request(&client, "GET", &https(server.port), b"").unwrap();
    assert_eq!(answer.2, b"all of it");
    let server = tls_server(response, true, false);
    assert!(request(&client, "GET", &https(server.port), b"").is_err());
}

fn through(proxy: String) -> Config {
    Config {
        proxies: Proxies::from_variables(|name| {
            matches!(name, "HTTP_PROXY" | "HTTPS_PROXY").then(|| proxy.clone())
        }),
        ..trusting()
    }
}

#[test]
fn plain_requests_go_through_a_proxy_whole() {
    let proxy = answering(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok", false);
    let client = Client::new(through(format!(
        "http://me:s%40crt@127.0.0.1:{}",
        proxy.port
    )))
    .unwrap();
    let url = Url::parse("http://elsewhere.invalid:81/x?y").unwrap();
    assert_eq!(request(&client, "GET", &url, b"").unwrap().2, b"ok");
    assert_eq!(
        proxy.requests.lock().unwrap()[0],
        "GET http://elsewhere.invalid:81/x?y HTTP/1.1\r\naccept: */*\r\nproxy-authorization: Basic bWU6c0BjcnQ=\r\nhost: elsewhere.invalid:81\r\n\r\n"
    );
}

#[test]
fn https_is_tunnelled_through_a_proxy() {
    let target = tls_server(
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec(),
        false,
        true,
    );
    let target_port = target.port;
    let proxy = serve(move |mut stream, requests| {
        let connect = read_request(&mut stream).unwrap();
        requests.lock().unwrap().push(connect);
        let mut server = TcpStream::connect(("127.0.0.1", target_port)).unwrap();
        stream
            .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
            .unwrap();
        let (mut up, mut down) = (stream.try_clone().unwrap(), server.try_clone().unwrap());
        std::thread::spawn(move || std::io::copy(&mut up, &mut down));
        let _ = std::io::copy(&mut server, &mut stream);
    });
    let client = Client::new(through(format!("127.0.0.1:{}", proxy.port))).unwrap();
    assert_eq!(
        request(&client, "GET", &https(target.port), b"").unwrap().2,
        b"ok"
    );
    assert_eq!(
        proxy.requests.lock().unwrap()[0],
        format!(
            "CONNECT localhost:{0} HTTP/1.1\r\nHost: localhost:{0}\r\n\r\n",
            target.port
        )
    );
    assert!(target.requests.lock().unwrap()[0].starts_with("GET /s HTTP/1.1\r\n"));

    // The same way, a body read as it arrives.
    let url = https(target.port);
    let asked = Request {
        method: "GET",
        url: &url,
        headers: &[],
        body: b"",
    };
    let mut body = client
        .send(&asked, within(10))
        .and_then(|response| response.into_body(10))
        .unwrap();
    let mut out = Vec::new();
    assert_eq!(body.read(&mut out, 1, within(10)), Ok(1));
    assert_eq!(body.read(&mut out, 9, within(10)), Ok(1));
    assert_eq!(body.read(&mut out, 9, within(10)), Ok(0));
    assert_eq!(out, b"ok");

    let refusing = answering(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n", true);
    let client = Client::new(through(format!("127.0.0.1:{}", refusing.port))).unwrap();
    let error = request(&client, "GET", &https(target.port), b"").unwrap_err();
    assert!(
        error.to_string().contains("authorization required"),
        "{error}"
    );
}

/// Mutated responses end in a body or an error, never a panic or a hang.
#[test]
fn mutated_responses_never_panic() {
    const SEEDS: &[&[u8]] = &[
        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: keep-alive\r\n\r\nhello",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5;a=b\r\nhello\r\n0\r\nT: v\r\n\r\n",
        b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.0 302 Found\r\nLocation: /x\r\n\r\nbody",
    ];
    const PIECES: &[&[u8]] = &[
        b"\r\n",
        b"\n",
        b"\r",
        b":",
        b" ",
        b";",
        b"0",
        b"f",
        b"ffffffffffffffff",
        b"-",
        b"\0",
        b"\xff",
        b"HTTP/1.1 ",
        b"Content-Length: ",
        b"Transfer-Encoding: chunked\r\n",
        b"101",
        b"204",
    ];
    let next: Arc<Mutex<Vec<u8>>> = Arc::default();
    let serving = next.clone();
    let server = serve(move |mut stream, _| {
        while read_request(&mut stream).is_some() {
            let response = serving.lock().unwrap().clone();
            if stream.write_all(&response).is_err() {
                return;
            }
            // Half-close: the client sees the end and nothing waits.
            let _ = stream.shutdown(std::net::Shutdown::Write);
        }
    });
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut below = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    let client = client();
    for round in 0..3000 {
        let mut response = SEEDS[below(SEEDS.len())].to_vec();
        for _ in 0..1 + below(6) {
            let at = below(response.len() + 1);
            match below(4) {
                0 => {
                    let piece = PIECES[below(PIECES.len())];
                    response.splice(at..at, piece.iter().copied());
                }
                1 => response.truncate(at),
                2 => {
                    let end = (at + below(8)).min(response.len());
                    response.drain(at..end);
                }
                _ => {
                    if at < response.len() {
                        response[at] = below(256) as u8;
                    }
                }
            }
        }
        *next.lock().unwrap() = response.clone();
        let started = Instant::now();
        let outcome = get(&client, &server);
        assert!(
            !matches!(outcome, Err(Error::Timeout | Error::Cancelled))
                && started.elapsed().as_secs() < 5,
            "round {round}: {:?} gave {outcome:?}",
            String::from_utf8_lossy(&response)
        );
    }
}

/// A TLS server that handshakes and then sends what `after` makes of the connection a piece at a
/// time, never pausing long enough for a socket wait to time out.
fn dripping_server(tickets: usize, plaintext: usize, piece: usize, pause: Duration) -> Server {
    let mut config = (*tls_config()).clone();
    config.send_tls13_tickets = tickets;
    let config = Arc::new(config);
    serve(move |mut stream, _| {
        stream.set_nodelay(true).unwrap();
        let mut tls = rustls::ServerConnection::new(config.clone()).unwrap();
        while tls.is_handshaking() {
            while tls.is_handshaking() && tls.wants_write() {
                if tls.write_tls(&mut stream).is_err() {
                    return;
                }
            }
            if !tls.is_handshaking() {
                break;
            }
            if tls.read_tls(&mut stream).unwrap_or(0) == 0 || tls.process_new_packets().is_err() {
                return;
            }
        }
        if plaintext > 0 {
            let mut response = b"HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\n\r\n".to_vec();
            response.resize(plaintext, b'x');
            tls.writer().write_all(&response).unwrap();
        }
        let mut wire = Vec::new();
        while tls.wants_write() {
            tls.write_tls(&mut wire).unwrap();
        }
        for part in wire.chunks(piece) {
            if stream.write_all(part).is_err() {
                return;
            }
            std::thread::sleep(pause);
        }
        std::thread::sleep(Duration::from_secs(20));
    })
}

fn ends_in_time(server: &Server) {
    let client = Client::new(trusting()).unwrap();
    let url = https(server.port);
    let request = Request {
        method: "GET",
        url: &url,
        headers: &[],
        body: b"",
    };
    let run = |control: Control<'_>| {
        client
            .send(&request, control)
            .and_then(|response| response.read_body(LIMIT))
    };
    let started = Instant::now();
    let outcome = run(Control {
        deadline: started + Duration::from_millis(500),
        cancelled: &never,
    });
    assert_eq!(outcome.unwrap_err(), Error::Timeout);
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "{:?}",
        started.elapsed()
    );
    let started = Instant::now();
    let after = move || started.elapsed() > Duration::from_millis(300);
    let outcome = run(Control {
        deadline: started + Duration::from_secs(60),
        cancelled: &after,
    });
    assert_eq!(outcome.unwrap_err(), Error::Cancelled);
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "{:?}",
        started.elapsed()
    );
}

/// One byte of a record at a time, each sooner than a socket wait times out.
#[test]
fn a_dripped_tls_record_meets_the_deadline_and_the_cancel_check() {
    ends_in_time(&dripping_server(0, 16_000, 1, Duration::from_millis(1)));
}

/// Records that carry no plaintext: a stream of session tickets.
#[test]
fn a_stream_of_empty_records_meets_the_deadline_and_the_cancel_check() {
    ends_in_time(&dripping_server(300, 0, 16, Duration::from_millis(1)));
}

/// Plaintext that TLS has decrypted and nothing has read makes a connection unfit to keep, though
/// the socket under it is quiet.
#[test]
fn extra_plaintext_behind_a_body_is_not_kept_for_the_next_request() {
    // The head is read 8,192 bytes at a time: the response fills that exactly.
    let head = "HTTP/1.1 200 OK\r\nContent-Length: ";
    let length = 8192 - head.len() - "0000\r\n\r\n".len();
    let mut response = format!("{head}{length}\r\n\r\n").into_bytes();
    response.resize(8192, b'y');
    response.extend_from_slice(b"EXTRA");
    let server = tls_server(response, false, true);
    let client = Client::new(trusting()).unwrap();
    for _ in 0..2 {
        let answer = request(&client, "GET", &https(server.port), b"").unwrap();
        assert_eq!(answer.2.len(), length);
    }
    let posted = request(&client, "POST", &https(server.port), b"x").unwrap();
    assert_eq!(posted.2.len(), length);
    assert_eq!(server.connections.load(Ordering::SeqCst), 3);
}

/// Many tiny chunks cost time in proportion to their number.
#[test]
fn a_body_of_one_byte_chunks_is_read_in_linear_time() {
    let chunks = LIMIT;
    let mut response = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    response.extend_from_slice(&b"1\r\na\r\n".repeat(chunks));
    response.extend_from_slice(b"0\r\n\r\n");
    let server = answering(&response, false);
    let client = client();
    let started = Instant::now();
    let body = get(&client, &server).unwrap().2;
    assert_eq!(body.len(), chunks);
    // The connection is left clean.
    assert_eq!(get(&client, &server).unwrap().2.len(), chunks);
    // Moving the rest of a read for every chunk took twice this.
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(server.connections.load(Ordering::SeqCst), 1);
}

#[test]
fn an_empty_body_of_a_method_that_takes_one_has_a_length_of_zero() {
    let server = answering(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n", false);
    let client = client();
    for method in ["POST", "PUT", "PATCH", "GET", "DELETE", "HEAD", "OPTIONS"] {
        request(&client, method, &server.url(), b"").unwrap();
        let sent = server.requests.lock().unwrap().pop().unwrap();
        assert_eq!(
            sent.contains("\r\ncontent-length: 0\r\n"),
            matches!(method, "POST" | "PUT" | "PATCH"),
            "{sent:?}"
        );
    }
}

#[test]
fn a_certificate_for_another_name_is_refused_direct_and_through_connect() {
    let config = tls_config();
    let listener = TcpListener::bind("[::1]:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut tls = rustls::ServerConnection::new(config.clone()).unwrap();
            while tls.is_handshaking() && tls.complete_io(&mut stream).is_ok() {}
        }
    });
    let client = Client::new(trusting()).unwrap();
    let url = Url::parse(&format!("https://[::1]:{port}/")).unwrap();
    let error = request(&client, "GET", &url, b"").unwrap_err();
    assert!(error.to_string().contains("certificate"), "{error}");

    let target = tls_server(
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec(),
        false,
        true,
    );
    let proxy = tunnelling(target.port, b"");
    let client = Client::new(through(format!("127.0.0.1:{}", proxy.port))).unwrap();
    let url = Url::parse("https://elsewhere.invalid/").unwrap();
    let error = request(&client, "GET", &url, b"").unwrap_err();
    assert!(error.to_string().contains("certificate"), "{error}");
    assert!(target.requests.lock().unwrap().is_empty());
}

/// A proxy that answers CONNECT with a 200, `extra` in the same write, and then carries bytes.
fn tunnelling(target: u16, extra: &'static [u8]) -> Server {
    serve(move |mut stream, requests| {
        let connect = read_request(&mut stream).unwrap();
        requests.lock().unwrap().push(connect);
        let mut server = TcpStream::connect(("127.0.0.1", target)).unwrap();
        let mut answer = b"HTTP/1.1 200 Connection established\r\n\r\n".to_vec();
        answer.extend_from_slice(extra);
        stream.write_all(&answer).unwrap();
        let (mut up, mut down) = (stream.try_clone().unwrap(), server.try_clone().unwrap());
        std::thread::spawn(move || std::io::copy(&mut up, &mut down));
        let _ = std::io::copy(&mut server, &mut stream);
    })
}

#[test]
fn a_connect_proxy_that_answers_wrongly_ends_the_request() {
    let ok = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec();
    let target = tls_server(ok, false, true);
    let via = |port: u16| Client::new(through(format!("127.0.0.1:{port}"))).unwrap();

    // Bytes behind the reply are the tunnel's: TLS reads them, and these are not TLS.
    let proxy = tunnelling(target.port, b"not a TLS record");
    let started = Instant::now();
    let error = request(&via(proxy.port), "GET", &https(target.port), b"").unwrap_err();
    assert!(error.to_string().contains("TLS"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(5));

    let mut head = b"HTTP/1.1 200 OK\r\nX: ".to_vec();
    head.extend(vec![b'a'; 20_000]);
    head.extend_from_slice(b"\r\n\r\n");
    let proxy = answering(&head, false);
    let error = request(&via(proxy.port), "GET", &https(target.port), b"").unwrap_err();
    assert!(error.to_string().contains("too long"), "{error}");

    let silent = serve(|mut stream, _| {
        read_request(&mut stream);
        std::thread::sleep(Duration::from_secs(20));
    });
    let client = via(silent.port);
    let url = https(target.port);
    let request = Request {
        method: "GET",
        url: &url,
        headers: &[],
        body: b"",
    };
    let started = Instant::now();
    let control = Control {
        deadline: started + Duration::from_millis(300),
        cancelled: &never,
    };
    assert_eq!(client.send(&request, control).unwrap_err(), Error::Timeout);
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn a_truncated_chunked_body_over_tls_is_an_error() {
    let head = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
    let client = Client::new(trusting()).unwrap();
    for body in ["5\r\nhel", "5\r\nhello\r\n", "5\r\nhello\r\n0\r\n"] {
        for clean in [true, false] {
            let response = format!("{head}{body}").into_bytes();
            let server = tls_server(response, true, clean);
            assert!(
                request(&client, "GET", &https(server.port), b"").is_err(),
                "{body:?} {clean}"
            );
        }
    }
}
