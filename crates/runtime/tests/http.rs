use guion_compiler::{compile, compile_project_with_roots};
use guion_model::{BigInt, ShareAcrossThreads, SharedJson, Value};
use guion_runtime::{CancellationToken, EffectKind, EffectOutcome, HostPolicy, Runtime};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    net::TcpListener,
    path::PathBuf,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

fn serve_once(response: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 1024];
        let _ = stream.read(&mut request);
        stream.write_all(response.as_bytes()).unwrap();
    });
    format!("http://{address}/feed")
}

fn serve_sequence(responses: Vec<&'static str>) -> (String, thread::JoinHandle<usize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let mut count = 0;
        for response in responses {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut request = [0; 1024];
            let _ = stream.read(&mut request);
            stream.write_all(response.as_bytes()).unwrap();
            count += 1;
        }
        count
    });
    (format!("http://{address}/feed"), server)
}

fn serve_request(response: &'static str) -> (String, thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = Vec::new();
        let mut buffer = [0; 1024];
        loop {
            let read = stream.read(&mut buffer).unwrap();
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            if let Some(body_start) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&request[..body_start]).to_ascii_lowercase();
                let body_length = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(0);
                if request.len() >= body_start + 4 + body_length {
                    break;
                }
            }
        }
        stream.write_all(response.as_bytes()).unwrap();
        String::from_utf8(request).unwrap()
    });
    (format!("http://{address}/sync"), server)
}

fn serve_delayed(response: &'static str) -> (String, mpsc::Receiver<()>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (started_tx, started_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 1024];
        let _ = stream.read(&mut request);
        started_tx.send(()).unwrap();
        thread::sleep(Duration::from_millis(200));
        let _ = stream.write_all(response.as_bytes());
    });
    (format!("http://{address}/slow"), started_rx, server)
}

#[test]
fn http_is_denied_by_default_with_a_typed_result() {
    let source = "fn response() -> Result[Text, HttpError]:\n    return http_get(\"http://127.0.0.1:1/not-contacted\")\n\nfn main() -> Int:\n    return 0\n";
    let artifact = compile("http-denied.gu", source)
        .expect("http_get and HttpError are part of the public language surface");
    let mut instance = Runtime::new()
        .load(artifact, HostPolicy::default())
        .unwrap();

    let response = instance.invoke("response", vec![]).unwrap();
    let Value::ResultErr(error) = response else {
        panic!("expected typed network error");
    };
    let Value::HttpError(error) = *error else {
        panic!("expected HttpError payload");
    };
    assert_eq!(error.code, "R_NETWORK_DENIED");
    assert_eq!(error.trace.first().map(|span| span.line), Some(2));
    assert_eq!(
        instance.invoke("main", vec![]).unwrap(),
        Value::Int(BigInt::zero())
    );
}

#[test]
fn allowed_http_get_runs_through_a_serialized_artifact() {
    let url = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello");
    let source = format!(
        "fn response() -> Result[Text, HttpError]:\n    return http_get({url:?})\n\nfn main() -> Int:\n    return 0\n"
    );
    let artifact = compile("http-success.gu", &source).unwrap();
    let artifact = guion_model::Artifact::from_bytes(&artifact.to_bytes().unwrap()).unwrap();
    let policy =
        HostPolicy::default().with_network_hosts(["127.0.0.1"], Duration::from_secs(2), 64);
    let mut instance = Runtime::new().load(artifact, policy).unwrap();

    assert_eq!(
        instance.invoke("response", vec![]).unwrap(),
        Value::ResultOk(Box::new(Value::Text("hello".into())))
    );
    assert_eq!(
        instance.invoke("main", vec![]).unwrap(),
        Value::Int(BigInt::zero())
    );
}

#[test]
fn http_cancellation_interrupts_in_flight_requests_and_marks_the_effect_interrupted() {
    for general_request in [false, true] {
        let (url, request_started, server) =
            serve_delayed("HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello");
        let source = if general_request {
            format!(
                "fn response() -> Result[Json, HttpError]:\n    let headers: Map[Text, Text] = {{}}\n    return http_request(\"GET\", {url:?}, headers, \"\")\n\nfn main() -> Int:\n    let result = response()\n    return 0\n"
            )
        } else {
            format!(
                "fn response() -> Result[Text, HttpError]:\n    return http_get({url:?})\n\nfn main() -> Int:\n    let result = response()\n    return 0\n"
            )
        };
        let artifact = compile("http-cancel-boundary.gu", &source).unwrap();
        let policy =
            HostPolicy::default().with_network_hosts(["127.0.0.1"], Duration::from_secs(2), 64);
        let cancellation = CancellationToken::new();
        let task_cancellation = cancellation.clone();
        // The artifact is loaded on another thread, which reads its constants.
        artifact.share_across_threads();
        let invocation = thread::spawn(move || {
            let mut instance = Runtime::new().load(artifact, policy).unwrap();
            let result = instance.invoke_with_cancellation("main", vec![], task_cancellation);
            (result, instance.effect_report().to_vec())
        });

        request_started
            .recv_timeout(Duration::from_secs(2))
            .expect("the HTTP request should be in flight before cancellation");
        let cancelled_at = Instant::now();
        cancellation.cancel();
        let (result, effects) = invocation.join().unwrap();
        let cancellation_wait = cancelled_at.elapsed();
        server.join().unwrap();

        assert_eq!(result.unwrap_err().code, "R_CANCELLED");
        assert!(cancellation_wait < Duration::from_millis(150));
        assert_eq!(effects.len(), 1);
        assert_eq!(effects[0].kind, EffectKind::HttpRequest);
        assert_eq!(effects[0].outcome, EffectOutcome::Interrupted);
    }
}

#[test]
fn http_get_returns_typed_status_and_body_limit_errors() {
    let status_url = serve_once(
        "HTTP/1.1 404 Not Found\r\nContent-Length: 7\r\nConnection: close\r\n\r\nmissing",
    );
    let body_url = serve_once(
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\nhello\r\n0\r\n\r\n",
    );
    let redirect_url = serve_once(
        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.2/redirected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    );
    for (url, cap, expected_code) in [
        (status_url, 64, "R_HTTP_STATUS"),
        (body_url, 4, "R_HTTP_LIMIT"),
        (redirect_url, 64, "R_HTTP_REDIRECT"),
    ] {
        let source = format!(
            "fn response() -> Result[Text, HttpError]:\n    return http_get({url:?})\n\nfn main() -> Int:\n    return 0\n"
        );
        let artifact = compile("http-errors.gu", &source).unwrap();
        let policy =
            HostPolicy::default().with_network_hosts(["127.0.0.1"], Duration::from_secs(2), cap);
        let mut instance = Runtime::new().load(artifact, policy).unwrap();
        let error = instance.invoke("response", vec![]).unwrap();
        assert!(matches!(error, Value::ResultErr(_)));
        assert!(format!("{error:?}").contains(expected_code));
    }
}

#[test]
fn http_redirect_limit_allows_only_the_configured_number_of_hops() {
    let (url, server) = serve_sequence(vec![
        "HTTP/1.1 302 Found\r\nLocation: /second\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        "HTTP/1.1 302 Found\r\nLocation: /third\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    ]);
    let source = format!(
        "fn response() -> Result[Text, HttpError]:\n    return http_get({url:?})\n\nfn main() -> Int:\n    return 0\n"
    );
    let artifact = compile("http-redirect-limit.gu", &source).unwrap();
    let mut policy =
        HostPolicy::default().with_network_hosts(["127.0.0.1"], Duration::from_secs(2), 64);
    policy.max_http_redirects = 1;
    let mut instance = Runtime::new().load(artifact, policy).unwrap();
    let result = instance.invoke("response", vec![]).unwrap();
    assert!(format!("{result:?}").contains("R_HTTP_REDIRECT"));
    assert_eq!(server.join().unwrap(), 2);
}

#[test]
fn general_http_request_sends_method_headers_and_runtime_body_and_returns_status() {
    let (url, server) = serve_request(
        "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nContent-Length: 13\r\nConnection: close\r\n\r\n{\"next\":null}",
    );
    let source = r#"fn send(token: Text, url: Text) -> Result[Json, HttpError]:
    let headers = {"authorization": "Bearer " + token, "content-type": "application/json"}
    return http_request("POST", url, headers, "{\"page\":2}")

fn main() -> Int:
    return 0
"#;
    let artifact = compile("http-request.gu", source).unwrap();
    let artifact = guion_model::Artifact::from_bytes(&artifact.to_bytes().unwrap()).unwrap();
    let policy =
        HostPolicy::default().with_network_hosts(["127.0.0.1"], Duration::from_secs(2), 1024);
    let mut instance = Runtime::new().load(artifact, policy).unwrap();

    let response = instance
        .invoke(
            "send",
            vec![
                Value::Text("session-secret".into()),
                Value::Text(url.into()),
            ],
        )
        .unwrap();
    let Value::ResultOk(response) = response else {
        panic!("expected a successful HTTP response");
    };
    let Value::Json(response) = *response else {
        panic!("expected a JSON response envelope");
    };
    let response = response.to_value();
    assert_eq!(response["status"], 429);
    assert_eq!(response["body"], "{\"next\":null}");
    assert_eq!(response["headers"]["content-type"], "application/json");
    let request = server.join().unwrap();
    let request_lower = request.to_ascii_lowercase();
    assert!(request.starts_with("POST /sync HTTP/1.1\r\n"));
    assert!(request_lower.contains("authorization: bearer session-secret\r\n"));
    assert!(request.contains("{\"page\":2}"));
}

#[test]
fn general_http_request_rejects_oversized_request_body_before_network_access() {
    let source = "fn send() -> Result[Json, HttpError]:\n    return http_request(\"POST\", \"http://127.0.0.1:1/sync\", {\"content-type\": \"application/json\"}, \"12345\")\n\nfn main() -> Int:\n    return 0\n";
    let artifact = compile("http-request-limit.gu", source).unwrap();
    let mut policy =
        HostPolicy::default().with_network_hosts(["127.0.0.1"], Duration::from_secs(2), 1024);
    policy.max_http_request_bytes = 4;
    let mut instance = Runtime::new().load(artifact, policy).unwrap();
    let response = instance.invoke("send", vec![]).unwrap();
    assert!(format!("{response:?}").contains("R_HTTP_LIMIT"));
}

#[test]
fn per_request_http_timeout_is_enforced_below_the_manifest_ceiling() {
    let (url, started, server) =
        serve_delayed("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
    let source = r#"fn send(url: Text) -> Result[Json, HttpError]:
    let headers: Map[Text, Text] = {}
    return http_request_with_timeout("GET", url, headers, "", 30)

fn main() -> Int:
    return 0
"#;
    let artifact = compile("http-request-timeout.gu", source).unwrap();
    let artifact = guion_model::Artifact::from_bytes(&artifact.to_bytes().unwrap()).unwrap();
    let policy =
        HostPolicy::default().with_network_hosts(["127.0.0.1"], Duration::from_secs(1), 1024);
    let mut instance = Runtime::new().load(artifact, policy).unwrap();

    let started_at = Instant::now();
    let response = instance
        .invoke("send", vec![Value::Text(url.into())])
        .unwrap();
    assert!(started.recv_timeout(Duration::from_secs(1)).is_ok());
    assert!(matches!(response, Value::ResultErr(_)));
    assert!(format!("{response:?}").contains("R_HTTP_TIMEOUT"));
    assert!(started_at.elapsed() < Duration::from_millis(150));
    server.join().unwrap();
}

#[test]
fn per_request_http_timeout_cannot_exceed_the_manifest_ceiling() {
    let (url, started, server) =
        serve_delayed("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
    let source = r#"fn send(url: Text) -> Result[Json, HttpError]:
    let headers: Map[Text, Text] = {}
    return http_request_with_timeout("GET", url, headers, "", 500)

fn main() -> Int:
    return 0
"#;
    let artifact = compile("http-request-timeout-cap.gu", source).unwrap();
    let policy =
        HostPolicy::default().with_network_hosts(["127.0.0.1"], Duration::from_millis(40), 1024);
    let mut instance = Runtime::new().load(artifact, policy).unwrap();

    let started_at = Instant::now();
    let response = instance
        .invoke("send", vec![Value::Text(url.into())])
        .unwrap();
    assert!(started.recv_timeout(Duration::from_secs(1)).is_ok());
    assert!(matches!(response, Value::ResultErr(_)));
    assert!(format!("{response:?}").contains("R_HTTP_TIMEOUT"));
    assert!(started_at.elapsed() < Duration::from_millis(150));
    server.join().unwrap();
}

#[test]
fn byte_http_preserves_binary_request_and_response_bodies() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        let mut buffer = [0; 1024];
        loop {
            let read = stream.read(&mut buffer).unwrap();
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            if let Some(body_start) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                let header_end = body_start + 4;
                let headers = String::from_utf8_lossy(&request[..body_start]).to_ascii_lowercase();
                let content_length = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(0);
                if request.len() >= header_end + content_length {
                    break;
                }
            }
        }
        let response_body = [0x00, 0xff, 0x80, b'v'];
        let mut response = b"HTTP/1.1 201 Created\r\nContent-Type: application/octet-stream\r\nContent-Length: 4\r\nConnection: close\r\n\r\n".to_vec();
        response.extend_from_slice(&response_body);
        stream.write_all(&response).unwrap();
        request
    });
    let url = format!("http://{address}/webhook");
    let source = "record HttpResponse:\n    status: Int\n    headers: Map[Text, Text]\n    body: Bytes\n\nfn send(url: Text, payload: Bytes) -> Result[HttpResponse, HttpError]:\n    let headers: Map[Text, Text] = {\"content-type\": \"application/octet-stream\"}\n    return http_request_bytes(\"POST\", url, headers, payload, 1000)\n\nfn main() -> Int:\n    return 0\n".to_string();
    let artifact = compile("http-bytes.gu", &source).expect("byte HTTP is a typed builtin");
    let policy =
        HostPolicy::default().with_network_hosts(["127.0.0.1"], Duration::from_secs(2), 64);
    let mut instance = Runtime::new().load(artifact, policy).unwrap();
    let payload = vec![0x00, 0xff, 0x80, b'h', b'o', b'o', b'k'];
    let result = instance
        .invoke(
            "send",
            vec![
                Value::Text(url.into()),
                Value::Bytes(guion_model::Shared::new(payload.clone())),
            ],
        )
        .unwrap();
    let Value::ResultOk(response) = result else {
        panic!("expected successful byte response: {result:?}");
    };
    let Value::Record(name, fields) = *response else {
        panic!("expected HttpResponse record");
    };
    assert_eq!(name, "HttpResponse");
    assert_eq!(fields[0], Value::Int(BigInt::from_i64(201)));
    assert!(
        matches!(&fields[1], Value::Map(headers) if headers.get("content-type") == Some(&Value::Text("application/octet-stream".into())))
    );
    assert_eq!(
        fields[2],
        Value::Bytes(guion_model::Shared::new(vec![0x00, 0xff, 0x80, b'v']))
    );
    let request = server.join().unwrap();
    assert!(request
        .windows(payload.len())
        .any(|window| window == payload));
}

#[test]
fn byte_http_cancellation_interrupts_during_response_body_read() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (body_started_tx, body_started_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = [0; 1024];
        let _ = stream.read(&mut request);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: keep-alive\r\n\r\nxy")
            .unwrap();
        stream.flush().unwrap();
        body_started_tx.send(()).unwrap();
        let mut byte = [0; 1];
        // A closed socket reads as end of stream, or as a reset when the client closed it with
        // response bytes still unread. Either way the client has closed it; only the 2 s read
        // timeout means it stayed open.
        match stream.read(&mut byte) {
            Ok(0) => true,
            Err(error) => matches!(
                error.kind(),
                std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
            ),
            Ok(_) => false,
        }
    });
    let url = format!("http://{address}/trickle");
    let source = format!(
        "record HttpResponse:\n    status: Int\n    headers: Map[Text, Text]\n    body: Bytes\n\nfn response(url: Text) -> Result[HttpResponse, HttpError]:\n    return http_request_bytes(\"GET\", url, {{}}, bytes_from_text(\"\"), 5000)\n\nfn main() -> Int:\n    let result = response({url:?})\n    return 0\n"
    );
    let artifact = compile("http-body-cancel.gu", &source).unwrap();
    let policy =
        HostPolicy::default().with_network_hosts(["127.0.0.1"], Duration::from_secs(5), 1024);
    let cancellation = CancellationToken::new();
    let task_cancellation = cancellation.clone();
    // The artifact is loaded on another thread, which reads its constants.
    artifact.share_across_threads();
    let invocation = thread::spawn(move || {
        let mut instance = Runtime::new().load(artifact, policy).unwrap();
        let result = instance.invoke_with_cancellation("main", vec![], task_cancellation);
        (result, instance.effect_report().to_vec())
    });
    body_started_rx
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    let cancelled_at = Instant::now();
    cancellation.cancel();
    let (result, effects) = invocation.join().unwrap();
    assert_eq!(result.unwrap_err().code, "R_CANCELLED");
    // The request timeout is 5000 ms. Returning well before it shows cancellation interrupted the
    // body read; the bound is loose so a loaded machine does not fail it.
    assert!(cancelled_at.elapsed() < Duration::from_millis(2500));
    assert_eq!(effects.len(), 1);
    assert_eq!(effects[0].outcome, EffectOutcome::Interrupted);
    assert!(
        server.join().unwrap(),
        "cancelled response socket closes promptly"
    );
}

#[test]
fn parallel_worker_failure_cancels_in_flight_http_sibling_and_closes_socket() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let server = thread::spawn(move || {
        let accept_deadline = Instant::now() + Duration::from_secs(3);
        let mut connections = Vec::new();
        while connections.len() < 2 {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut request = Vec::new();
                    let mut buffer = [0; 512];
                    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                        let count = stream.read(&mut buffer).unwrap();
                        assert_ne!(count, 0, "HTTP request ended before its headers");
                        request.extend_from_slice(&buffer[..count]);
                    }
                    let request_line = String::from_utf8_lossy(&request);
                    let path = request_line
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .expect("HTTP request has a path")
                        .to_string();
                    connections.push((path, stream));
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        Instant::now() < accept_deadline,
                        "both HTTP workers must start"
                    );
                    thread::sleep(Duration::from_millis(1));
                }
                Err(error) => panic!("accepting HTTP worker request: {error}"),
            }
        }

        let (slow_started_tx, slow_started_rx) = mpsc::channel();
        let mut slow_started_rx = Some(slow_started_rx);
        let mut handlers = Vec::new();
        for (path, mut stream) in connections {
            if path == "/slow" {
                let slow_started_tx = slow_started_tx.clone();
                handlers.push(thread::spawn(move || {
                    stream
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: keep-alive\r\n\r\nxy",
                        )
                        .unwrap();
                    stream.flush().unwrap();
                    slow_started_tx.send(()).unwrap();
                    let mut byte = [0; 1];
                    let outcome = match stream.read(&mut byte) {
                        Ok(0) => "eof".to_string(),
                        Ok(count) => format!("still open: read {count} bytes"),
                        // Unread bytes make the close an RST: that is closed too.
                        Err(error)
                            if matches!(
                                error.kind(),
                                std::io::ErrorKind::ConnectionReset
                                    | std::io::ErrorKind::ConnectionAborted
                            ) =>
                        {
                            "eof".to_string()
                        }
                        Err(error) => format!("read error: {:?}", error.kind()),
                    };
                    (path, outcome)
                }));
            } else if path == "/fail" {
                let slow_started_rx = slow_started_rx.take().unwrap();
                handlers.push(thread::spawn(move || {
                    let slow_is_in_flight =
                        slow_started_rx.recv_timeout(Duration::from_secs(2)).is_ok();
                    let response_sent = slow_is_in_flight
                        && stream
                            .write_all(
                                b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            )
                            .is_ok();
                    let _ = stream.flush();
                    (path, format!("failure response sent: {response_sent}"))
                }));
            } else {
                handlers.push(thread::spawn(move || {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    (path, "unexpected path".to_string())
                }));
            }
        }
        handlers
            .into_iter()
            .map(|handler| handler.join().unwrap())
            .collect::<Vec<_>>()
    });

    let slow_url = format!("http://{address}/slow");
    let failing_url = format!("http://{address}/fail");
    let source = format!(
        "fn fetch(url: Text) -> Int:\n    let headers: Map[Text, Text] = {{}}\n    let response = http_request_with_timeout(\"GET\", url, headers, \"\", 3000)\n    if not is_ok(response):\n        return 0\n    let envelope = unwrap(response)\n    assert(json_as_int(json_get(envelope, \"status\")) == 200)\n    return 1\n\nfn fetch_all() -> Result[List[Int], TaskError]:\n    return parallel_map([{failing_url:?}, {slow_url:?}], fetch, 2)\n\nfn main() -> Int:\n    return 0\n"
    );
    let artifact = compile("parallel-http-failure.gu", &source).unwrap();
    let policy =
        HostPolicy::default().with_network_hosts(["127.0.0.1"], Duration::from_secs(3), 1024);
    let mut instance = Runtime::new().load(artifact, policy).unwrap();

    let Value::ResultErr(error) = instance.invoke("fetch_all", vec![]).unwrap() else {
        panic!("the failing HTTP worker must return a TaskError");
    };
    let Value::TaskError(error) = *error else {
        panic!("parallel_map Err contains a TaskError");
    };
    // The failing item is the lower one: only items after a failure are stopped, as the items
    // before it must run to completion for the outcome not to depend on timing.
    assert_eq!(error.index, BigInt::from_usize(0));
    assert_eq!(error.code, "R_ASSERTION");
    assert!(instance.parallel_threads_used() > 1);

    let outcomes = server.join().unwrap();
    assert!(
        outcomes.contains(&("/slow".to_string(), "eof".to_string())),
        "server outcomes: {outcomes:?}"
    );
    assert!(
        outcomes.contains(&(
            "/fail".to_string(),
            "failure response sent: true".to_string()
        )),
        "server outcomes: {outcomes:?}"
    );
}

#[test]
fn byte_http_total_deadline_applies_across_trickled_body_chunks() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 1024];
        let _ = stream.read(&mut request);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\na")
            .unwrap();
        stream.flush().unwrap();
        for _ in 1..8 {
            thread::sleep(Duration::from_millis(35));
            if stream.write_all(b"b").is_err() {
                break;
            }
            let _ = stream.flush();
        }
    });
    let url = format!("http://{address}/trickle");
    let source = "record HttpResponse:\n    status: Int\n    headers: Map[Text, Text]\n    body: Bytes\n\nfn response(url: Text) -> Result[HttpResponse, HttpError]:\n    return http_request_bytes(\"GET\", url, {}, bytes_from_text(\"\"), 120)\n\nfn main() -> Int:\n    return 0\n".to_string();
    let artifact = compile("http-total-deadline.gu", &source).unwrap();
    let policy =
        HostPolicy::default().with_network_hosts(["127.0.0.1"], Duration::from_secs(1), 1024);
    let mut instance = Runtime::new().load(artifact, policy).unwrap();
    let started = Instant::now();
    let result = instance
        .invoke("response", vec![Value::Text(url.into())])
        .unwrap();
    assert!(
        format!("{result:?}").contains("R_HTTP_TIMEOUT"),
        "{result:?}"
    );
    assert!(started.elapsed() < Duration::from_millis(250));
    server.join().unwrap();
}

#[test]
fn byte_http_rejects_oversized_response_before_returning_partial_bytes() {
    let url = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\n12345");
    let source = "record HttpResponse:\n    status: Int\n    headers: Map[Text, Text]\n    body: Bytes\n\nfn response(url: Text) -> Result[HttpResponse, HttpError]:\n    return http_request_bytes(\"GET\", url, {}, bytes_from_text(\"\"), 1000)\n\nfn main() -> Int:\n    return 0\n".to_string();
    let artifact = compile("http-byte-response-limit.gu", &source).unwrap();
    let policy = HostPolicy::default().with_network_hosts(["127.0.0.1"], Duration::from_secs(2), 4);
    let mut instance = Runtime::new().load(artifact, policy).unwrap();
    let result = instance
        .invoke("response", vec![Value::Text(url.into())])
        .unwrap();
    assert!(format!("{result:?}").contains("R_HTTP_LIMIT"));
}

fn compile_http_project(name: &str, source: &str) -> guion_model::Artifact {
    let root =
        std::env::temp_dir().join(format!("guion-http-project-{name}-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let entry = root.join("main.gu");
    fs::write(&entry, source).unwrap();
    let stdlib = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib");
    let artifact = compile_project_with_roots(&entry, &root, Some(&stdlib), &HashMap::new())
        .unwrap_or_else(|error| panic!("HTTP project compilation failed: {error:?}"));
    let _ = fs::remove_dir_all(root);
    artifact
}

fn http_response_value(status: i64, body: &[u8]) -> Value {
    Value::Record(
        "HttpResponse".into(),
        guion_model::Shared::new(vec![
            Value::Int(BigInt::from_i64(status)),
            Value::Map(guion_model::Shared::new(guion_model::TextMap::new())),
            Value::Bytes(guion_model::Shared::new(body.to_vec())),
        ]),
    )
}

#[test]
fn http_response_text_decodes_utf8_and_preserves_non_2xx_response() {
    let url = serve_once(
        "HTTP/1.1 418 I'm a teapot\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
    );
    let source = "record HttpResponse:\n    status: Int\n    headers: Map[Text, Text]\n    body: Bytes\n\nfn request(url: Text) -> Result[HttpResponse, HttpError]:\n    return http_request_bytes(\"GET\", url, {}, bytes_from_text(\"\"), 1000)\n\nfn decode(response: HttpResponse) -> Result[Text, HttpError]:\n    return http_response_text(response)\n\nfn main() -> Int:\n    return 0\n";
    let artifact =
        compile("http-response-text.gu", source).expect("typed HTTP response text helper compiles");
    let policy =
        HostPolicy::default().with_network_hosts(["127.0.0.1"], Duration::from_secs(2), 64);
    let mut instance = Runtime::new().load(artifact, policy).unwrap();
    let response = instance
        .invoke("request", vec![Value::Text(url.into())])
        .unwrap();
    let Value::ResultOk(response) = response else {
        panic!("non-2xx HTTP status remains a response value: {response:?}");
    };
    let Value::Record(name, fields) = response.as_ref() else {
        panic!("expected HttpResponse record");
    };
    assert_eq!(name, "HttpResponse");
    assert_eq!(fields[0], Value::Int(BigInt::from_i64(418)));
    assert_eq!(
        instance.invoke("decode", vec![*response]).unwrap(),
        Value::ResultOk(Box::new(Value::Text("hello".into())))
    );
}

#[test]
fn http_response_text_returns_recoverable_error_for_invalid_utf8() {
    let source = "record HttpResponse:\n    status: Int\n    headers: Map[Text, Text]\n    body: Bytes\n\nfn decode(response: HttpResponse) -> Result[Text, HttpError]:\n    return http_response_text(response)\n\nfn main() -> Int:\n    return 0\n";
    let artifact = compile("http-response-invalid-utf8.gu", source)
        .expect("typed HTTP response text helper compiles");
    let mut instance = Runtime::new()
        .load(artifact, HostPolicy::default())
        .unwrap();
    let result = instance
        .invoke("decode", vec![http_response_value(200, &[b'a', 0xff])])
        .unwrap();
    let Value::ResultErr(error) = result else {
        panic!("invalid UTF-8 must return a recoverable error: {result:?}");
    };
    let Value::HttpError(error) = *error else {
        panic!("invalid UTF-8 must return HttpError");
    };
    assert_eq!(error.code, "R_HTTP_ENCODING");
    assert_eq!(error.message, "HTTP response body is not valid UTF-8");
}

#[test]
fn http_response_text_observes_configured_text_limit() {
    let source = "record HttpResponse:\n    status: Int\n    headers: Map[Text, Text]\n    body: Bytes\n\nfn decode(response: HttpResponse) -> Result[Text, HttpError]:\n    return http_response_text(response)\n\nfn main() -> Int:\n    return 0\n";
    let artifact = compile("http-response-text-limit.gu", source)
        .expect("typed HTTP response text helper compiles");
    let policy = HostPolicy {
        max_text_bytes: 1,
        ..HostPolicy::default()
    };
    let mut instance = Runtime::new().load(artifact, policy).unwrap();
    let result = instance
        .invoke("decode", vec![http_response_value(200, b"ok")])
        .unwrap();
    let Value::ResultErr(error) = result else {
        panic!("text-size limit must return a recoverable error: {result:?}");
    };
    let Value::HttpError(error) = *error else {
        panic!("text-size limit must return HttpError");
    };
    assert_eq!(error.code, "R_HTTP_LIMIT");
}

#[test]
fn http_response_json_parses_valid_json_body() {
    let source = "import \"std:types\"\nimport \"std:http\"\n\nfn parse_response(response: HttpResponse) -> Result[Json, StdError]:\n    return http_response_json(response)\n\nfn main() -> Int:\n    return 0\n";
    let artifact = compile_http_project("http-response-json", source);
    let mut instance = Runtime::vm_only()
        .with_runtime_profile()
        .load(artifact, HostPolicy::default())
        .unwrap();
    let result = instance
        .invoke(
            "parse_response",
            vec![http_response_value(200, br#"{"ok":true,"count":42}"#)],
        )
        .unwrap();
    assert_eq!(
        result,
        Value::ResultOk(Box::new(Value::Json(SharedJson::from_value(
            guion_json::json!({"ok": true, "count": 42}),
        ))))
    );
    let profile = instance.runtime_profile().expect("profile is enabled");
    assert_eq!(
        profile["host_operations"]["counts"]["HttpResponseJson"].as_u64(),
        Some(1),
        "typed JSON response should parse directly from the response bytes"
    );
    assert_eq!(
        profile["host_operations"]["counts"]["HttpResponseText"].as_u64(),
        None,
        "the typed JSON path must not construct an intermediate Text value"
    );
}

#[test]
fn http_response_json_maps_http_decode_error_to_std_error() {
    let source = "import \"std:types\"\nimport \"std:http\"\n\nfn parse_response(response: HttpResponse) -> Result[Json, StdError]:\n    return http_response_json(response)\n\nfn main() -> Int:\n    return 0\n";
    let artifact = compile_http_project("http-response-invalid-json-encoding", source);
    let mut instance = Runtime::new()
        .load(artifact, HostPolicy::default())
        .unwrap();
    let result = instance
        .invoke("parse_response", vec![http_response_value(200, &[0xff])])
        .unwrap();
    let Value::ResultErr(error) = result else {
        panic!("invalid response encoding must be a recoverable error: {result:?}");
    };
    let Value::Record(name, fields) = *error else {
        panic!("JSON response errors are normalized to StdError");
    };
    assert_eq!(name, "StdError");
    assert_eq!(fields[0], Value::Text("R_HTTP_ENCODING".into()));
    assert_eq!(
        fields[1],
        Value::Text("HTTP response body is not valid UTF-8".into())
    );
}

#[test]
fn http_response_json_returns_recoverable_error_for_malformed_json() {
    let source = "import \"std:json\"\nimport \"std:types\"\nimport \"std:http\"\n\nfn parse_response(response: HttpResponse) -> Result[Json, StdError]:\n    return http_response_json(response)\n\nfn expected_parse_code() -> Text:\n    let result = json_parse(\"{\")\n    return json_error_code(error(result))\n\nfn expected_parse_message() -> Text:\n    let result = json_parse(\"{\")\n    return json_error_message(error(result))\n\nfn main() -> Int:\n    return 0\n";
    let artifact = compile_http_project("http-response-malformed-json", source);
    let mut instance = Runtime::new()
        .load(artifact, HostPolicy::default())
        .unwrap();
    let result = instance
        .invoke("parse_response", vec![http_response_value(200, b"{")])
        .unwrap();
    let Value::ResultErr(error) = result else {
        panic!("malformed JSON must return a recoverable error: {result:?}");
    };
    let Value::Record(name, fields) = *error else {
        panic!("JSON response errors are normalized to StdError");
    };
    assert_eq!(name, "StdError");
    assert_eq!(
        fields[0],
        instance.invoke("expected_parse_code", vec![]).unwrap()
    );
    assert_eq!(
        fields[1],
        instance.invoke("expected_parse_message", vec![]).unwrap()
    );
    assert_eq!(fields[0], Value::Text("R_JSON_PARSE".into()));
}

#[test]
fn http_response_json_preserves_duplicate_key_errors() {
    let source = "import \"std:types\"\nimport \"std:http\"\n\nfn parse_response(response: HttpResponse) -> Result[Json, StdError]:\n    return http_response_json(response)\n\nfn main() -> Int:\n    return 0\n";
    let artifact = compile_http_project("http-response-duplicate-json-key", source);
    let mut instance = Runtime::new()
        .load(artifact, HostPolicy::default())
        .unwrap();
    let result = instance
        .invoke(
            "parse_response",
            vec![http_response_value(200, br#"{"ok":1,"ok":2}"#)],
        )
        .unwrap();
    let Value::ResultErr(error) = result else {
        panic!("duplicate JSON object keys must remain errors: {result:?}");
    };
    let Value::Record(name, fields) = *error else {
        panic!("JSON response errors are normalized to StdError");
    };
    assert_eq!(name, "StdError");
    assert_eq!(fields[0], Value::Text("R_JSON_DUPLICATE_KEY".into()));
    assert_eq!(
        fields[1],
        Value::Text("JSON object contains duplicate key `ok`".into())
    );
}

#[test]
fn http_response_json_observes_configured_text_limit() {
    let source = "import \"std:types\"\nimport \"std:http\"\n\nfn parse_response(response: HttpResponse) -> Result[Json, StdError]:\n    return http_response_json(response)\n\nfn main() -> Int:\n    return 0\n";
    let artifact = compile_http_project("http-response-json-text-limit", source);
    let policy = HostPolicy {
        max_text_bytes: 80,
        ..HostPolicy::default()
    };
    let mut instance = Runtime::new().load(artifact, policy).unwrap();
    let oversized_body = vec![b'a'; 100];
    let result = instance
        .invoke(
            "parse_response",
            vec![http_response_value(200, &oversized_body)],
        )
        .unwrap();
    let Value::ResultErr(error) = result else {
        panic!("HTTP JSON body over the text ceiling must return a typed error");
    };
    let Value::Record(name, fields) = *error else {
        panic!("HTTP JSON response errors are normalized to StdError");
    };
    assert_eq!(name, "StdError");
    assert_eq!(fields[0], Value::Text("R_HTTP_LIMIT".into()));
    assert_eq!(
        fields[1],
        Value::Text("HTTP response exceeds the text byte limit, `[runtime].max_text_bytes`".into())
    );
}

fn serve_raw_once(response: Vec<u8>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 1024];
        let _ = stream.read(&mut request);
        stream.write_all(&response).unwrap();
    });
    format!("http://{address}/zstd")
}

/// A zstd frame holding `hello` as one raw block (single segment, content size 5).
const ZSTD_HELLO: [u8; 14] = [
    0x28, 0xB5, 0x2F, 0xFD, 0x20, 0x05, 0x29, 0x00, 0x00, b'h', b'e', b'l', b'l', b'o',
];

fn zstd_response(frame: &[u8]) -> Vec<u8> {
    let mut response = format!(
        "HTTP/1.1 200 OK\r\nContent-Encoding: zstd\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        frame.len()
    )
    .into_bytes();
    response.extend_from_slice(frame);
    response
}

fn fetch_text_with_cap(url: &str, cap: usize) -> Value {
    let source = format!(
        "fn response() -> Result[Text, HttpError]:\n    return http_get({url:?})\n\nfn main() -> Int:\n    return 0\n"
    );
    let artifact = compile("http-zstd.gu", &source).unwrap();
    let policy =
        HostPolicy::default().with_network_hosts(["127.0.0.1"], Duration::from_secs(2), cap);
    let mut instance = Runtime::new().load(artifact, policy).unwrap();
    instance.invoke("response", vec![]).unwrap()
}

#[test]
fn http_get_decodes_a_zstd_response_the_server_sent_unasked() {
    let url = serve_raw_once(zstd_response(&ZSTD_HELLO));
    assert_eq!(
        fetch_text_with_cap(&url, 64),
        Value::ResultOk(Box::new(Value::Text("hello".into())))
    );
}

#[test]
fn zstd_decoding_is_bounded_by_the_response_byte_limit() {
    let url = serve_raw_once(zstd_response(&ZSTD_HELLO));
    let error = fetch_text_with_cap(&url, 4);
    assert!(format!("{error:?}").contains("R_HTTP_LIMIT"), "{error:?}");
}

#[test]
fn a_corrupt_zstd_body_is_a_typed_error_not_a_panic() {
    let url = serve_raw_once(zstd_response(&[0x28, 0xB5, 0x2F, 0xFD, 0x20, 0x05, 0xFF]));
    let error = fetch_text_with_cap(&url, 64);
    assert!(
        format!("{error:?}").contains("R_HTTP_ENCODING"),
        "{error:?}"
    );
}

/// The same frame with the content-checksum flag set and the checksum (low 32 bits of XXH64) appended.
fn zstd_hello_with_checksum(checksum: [u8; 4]) -> Vec<u8> {
    let mut frame = vec![
        0x28, 0xB5, 0x2F, 0xFD, 0x24, 0x05, 0x29, 0x00, 0x00, b'h', b'e', b'l', b'l', b'o',
    ];
    frame.extend_from_slice(&checksum);
    frame
}

#[test]
fn a_zstd_frame_with_a_correct_content_checksum_decodes() {
    let url = serve_raw_once(zstd_response(&zstd_hello_with_checksum([
        0xA3, 0x6D, 0x9F, 0x88,
    ])));
    assert_eq!(
        fetch_text_with_cap(&url, 64),
        Value::ResultOk(Box::new(Value::Text("hello".into())))
    );
}

#[test]
fn a_zstd_frame_with_a_corrupted_content_checksum_is_an_encoding_error() {
    let url = serve_raw_once(zstd_response(&zstd_hello_with_checksum([
        0xA3, 0x6D, 0x9F, 0x89,
    ])));
    let error = fetch_text_with_cap(&url, 64);
    assert!(
        format!("{error:?}").contains("R_HTTP_ENCODING"),
        "{error:?}"
    );
}

#[test]
fn a_zstd_body_of_several_frames_decodes_every_frame() {
    // hello, a skippable frame (magic 0x184D2A50, 3 bytes of data), then hello again.
    let mut body = ZSTD_HELLO.to_vec();
    body.extend_from_slice(&[0x50, 0x2A, 0x4D, 0x18, 0x03, 0x00, 0x00, 0x00, 1, 2, 3]);
    body.extend_from_slice(&ZSTD_HELLO);
    let url = serve_raw_once(zstd_response(&body));
    assert_eq!(
        fetch_text_with_cap(&url, 64),
        Value::ResultOk(Box::new(Value::Text("hellohello".into())))
    );
}

/// A frame holding 100 `a` bytes as one RLE block: 10 bytes on the wire.
const ZSTD_100_A: [u8; 10] = [0x28, 0xB5, 0x2F, 0xFD, 0x20, 0x64, 0x23, 0x03, 0x00, b'a'];

#[test]
fn the_response_limit_covers_all_zstd_frames_together() {
    let mut body = ZSTD_100_A.to_vec();
    body.extend_from_slice(&ZSTD_100_A);
    // 20 bytes on the wire, 200 decoded: each frame alone is under the limit, the total is not.
    let url = serve_raw_once(zstd_response(&body));
    assert_eq!(
        fetch_text_with_cap(&url, 200),
        Value::ResultOk(Box::new(Value::Text("a".repeat(200).as_str().into())))
    );
    let url = serve_raw_once(zstd_response(&body));
    let error = fetch_text_with_cap(&url, 199);
    assert!(format!("{error:?}").contains("R_HTTP_LIMIT"), "{error:?}");
}

#[test]
fn trailing_bytes_after_the_last_zstd_frame_are_an_encoding_error() {
    for tail in [&[0u8][..], b"junk", &[0x28, 0xB5, 0x2F][..]] {
        let mut body = ZSTD_HELLO.to_vec();
        body.extend_from_slice(tail);
        let url = serve_raw_once(zstd_response(&body));
        let error = fetch_text_with_cap(&url, 64);
        assert!(
            format!("{error:?}").contains("R_HTTP_ENCODING"),
            "{tail:?}: {error:?}"
        );
    }
}

#[test]
fn a_truncated_skippable_zstd_frame_is_an_encoding_error() {
    let mut body = ZSTD_HELLO.to_vec();
    body.extend_from_slice(&[0x50, 0x2A, 0x4D, 0x18, 0x09, 0x00, 0x00, 0x00, 1]);
    let url = serve_raw_once(zstd_response(&body));
    let error = fetch_text_with_cap(&url, 64);
    assert!(
        format!("{error:?}").contains("R_HTTP_ENCODING"),
        "{error:?}"
    );
}

// ---- brotli, gzip and deflate response bodies ----

fn encoded_response(encoding: &str, body: &[u8]) -> Vec<u8> {
    let mut response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Encoding: {encoding}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    response.extend_from_slice(body);
    response
}

fn fetch_encoded(encoding: &str, body: &[u8], cap: usize) -> Value {
    fetch_text_with_cap(&serve_raw_once(encoded_response(encoding, body)), cap)
}

fn assert_text(value: Value, expected: &str) {
    assert_eq!(
        value,
        Value::ResultOk(Box::new(Value::Text(expected.into()))),
        "{expected:?}"
    );
}

fn assert_error(value: Value, code: &str, message: &str) {
    let debug = format!("{value:?}");
    assert!(debug.contains(code), "{code}: {debug}");
    assert!(debug.contains(message), "{message}: {debug}");
}

/// `brotli.compress(b"hello")` (Python brotli 1.2.0).
const BR_HELLO: [u8; 9] = [0x0B, 0x02, 0x80, 0x68, 0x65, 0x6C, 0x6C, 0x6F, 0x03];
/// `brotli.compress(b"a" * 1000)`: 11 bytes on the wire, 1000 decoded.
const BR_1000_A: [u8; 11] = [
    0x1B, 0xE7, 0x03, 0xF8, 0x25, 0xC2, 0xA2, 0xB1, 0x40, 0x20, 0x34,
];
/// `brotli.compress(b"\0" * (64 * 1024 * 1024))`: 106 bytes on the wire, 64 MiB decoded.
const BR_64_MIB_ZEROS: [u8; 106] = [
    0xCB, 0xFF, 0xFF, 0x3F, 0xF8, 0x27, 0x00, 0xE2, 0xB1, 0x40, 0x20, 0xF7, 0xFE, 0x8F, 0xFF, 0xFF,
    0x7F, 0xF0, 0x4F, 0x00, 0xC4, 0x61, 0x11, 0x80, 0xEE, 0xFD, 0x1F, 0xFF, 0xFF, 0xFF, 0xE0, 0x9F,
    0x00, 0x88, 0xC3, 0x02, 0x00, 0xDD, 0xFB, 0x3F, 0xFE, 0xFF, 0xFF, 0xC1, 0x3F, 0x01, 0x10, 0x87,
    0x05, 0x00, 0xBA, 0xF7, 0x7F, 0xFC, 0xFF, 0xFF, 0x83, 0x7F, 0x02, 0x20, 0x0E, 0x0B, 0x00, 0x74,
    0xEF, 0xFF, 0xF8, 0xFF, 0xFF, 0x07, 0xFF, 0x04, 0x40, 0x1C, 0x16, 0x00, 0xE8, 0xDE, 0xFF, 0xF1,
    0xFF, 0xFF, 0x0F, 0xFE, 0x09, 0x80, 0x38, 0x2C, 0x00, 0xD0, 0xBD, 0xFF, 0xE3, 0xFF, 0xFF, 0x1F,
    0xFC, 0x13, 0x00, 0x71, 0x58, 0x00, 0xA0, 0x7B, 0xFF, 0x37,
];

fn gzip(data: &[u8]) -> Vec<u8> {
    guion_vm_core::deflate::gzip_compress(data, 6)
}

fn zlib(data: &[u8]) -> Vec<u8> {
    guion_vm_core::deflate::zlib_compress(data, 6)
}

fn raw_deflate(data: &[u8]) -> Vec<u8> {
    guion_vm_core::deflate::deflate_compress(data, 6)
}

// One short text written by Python's `gzip`, `zlib` and a raw `zlib.compressobj` at level 6:
// streams another implementation wrote.
const PYTHON_TEXT: &[u8] = b"hello world, hello world, hello world";
const PYTHON_GZIP: [u8; 36] = [
    0x1F, 0x8B, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xCB, 0x48, 0xCD, 0xC9, 0xC9, 0x57,
    0x28, 0xCF, 0x2F, 0xCA, 0x49, 0xD1, 0x51, 0xC8, 0xC0, 0xC1, 0x01, 0x00, 0x07, 0x4E, 0x6A, 0x2B,
    0x25, 0x00, 0x00, 0x00,
];
const PYTHON_ZLIB: [u8; 24] = [
    0x78, 0x9C, 0xCB, 0x48, 0xCD, 0xC9, 0xC9, 0x57, 0x28, 0xCF, 0x2F, 0xCA, 0x49, 0xD1, 0x51, 0xC8,
    0xC0, 0xC1, 0x01, 0x00, 0x03, 0x8C, 0x0D, 0xAD,
];
const PYTHON_RAW: [u8; 18] = [
    0xCB, 0x48, 0xCD, 0xC9, 0xC9, 0x57, 0x28, 0xCF, 0x2F, 0xCA, 0x49, 0xD1, 0x51, 0xC8, 0xC0, 0xC1,
    0x01, 0x00,
];

#[test]
fn bodies_written_by_python_decode_to_the_original_text() {
    let text = std::str::from_utf8(PYTHON_TEXT).unwrap();
    assert_text(fetch_encoded("gzip", &PYTHON_GZIP, 64), text);
    assert_text(fetch_encoded("deflate", &PYTHON_ZLIB, 64), text);
    assert_text(fetch_encoded("deflate", &PYTHON_RAW, 64), text);
}

#[test]
fn br_gzip_and_deflate_bodies_decode_to_the_original_text() {
    assert_text(fetch_encoded("br", &BR_HELLO, 64), "hello");
    assert_text(fetch_encoded("gzip", &gzip(b"hello"), 64), "hello");
    assert_text(fetch_encoded("x-gzip", &gzip(b"hello"), 64), "hello");
    assert_text(fetch_encoded("deflate", &zlib(b"hello"), 64), "hello");
    // Some servers send raw deflate (no zlib header) as `deflate`.
    assert_text(
        fetch_encoded("deflate", &raw_deflate(b"hello"), 64),
        "hello",
    );
}

#[test]
fn the_content_encoding_value_is_matched_case_insensitively_after_trimming() {
    assert_text(fetch_encoded("  BR ", &BR_HELLO, 64), "hello");
    assert_text(fetch_encoded("GZip", &gzip(b"hello"), 64), "hello");
    assert_text(fetch_encoded("Deflate", &zlib(b"hello"), 64), "hello");
}

#[test]
fn identity_is_passed_through_unchanged() {
    assert_text(fetch_encoded("identity", b"hello", 64), "hello");
}

#[test]
fn gzip_bodies_of_several_members_decode_every_member() {
    let mut body = gzip(b"hello");
    body.extend_from_slice(&gzip(b" world"));
    assert_text(fetch_encoded("gzip", &body, 64), "hello world");
}

#[test]
fn a_corrupt_body_is_an_encoding_error_naming_the_encoding() {
    assert_error(
        fetch_encoded("br", &[0x0B, 0x02, 0x80, 0xFF, 0xFF], 64),
        "R_HTTP_ENCODING",
        "not valid brotli data",
    );
    assert_error(
        fetch_encoded("br", b"definitely not brotli", 64),
        "R_HTTP_ENCODING",
        "not valid brotli data",
    );
    let mut bad_gzip = gzip(b"hello");
    let crc = bad_gzip.len() - 8;
    bad_gzip[crc] ^= 0xFF;
    assert_error(
        fetch_encoded("gzip", &bad_gzip, 64),
        "R_HTTP_ENCODING",
        "not valid gzip data",
    );
    assert_error(
        fetch_encoded("gzip", b"not gzip at all", 64),
        "R_HTTP_ENCODING",
        "not valid gzip data",
    );
    let mut bad_zlib = zlib(b"hello");
    let adler = bad_zlib.len() - 1;
    bad_zlib[adler] ^= 0xFF;
    assert_error(
        fetch_encoded("deflate", &bad_zlib, 64),
        "R_HTTP_ENCODING",
        "not valid deflate data",
    );
    assert_error(
        fetch_encoded("deflate", &[0xFF, 0xFF, 0xFF, 0xFF], 64),
        "R_HTTP_ENCODING",
        "not valid deflate data",
    );
}

#[test]
fn a_body_cut_short_is_an_encoding_error() {
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("br", BR_HELLO[..BR_HELLO.len() - 1].to_vec(), "brotli"),
        ("gzip", gzip(b"hello")[..10].to_vec(), "gzip"),
        (
            "gzip",
            {
                let g = gzip(b"hello");
                g[..g.len() - 4].to_vec()
            },
            "gzip",
        ),
        (
            "deflate",
            {
                let z = zlib(b"hello");
                z[..z.len() - 2].to_vec()
            },
            "deflate",
        ),
        (
            "deflate",
            {
                let d = raw_deflate(b"hello world");
                d[..d.len() - 1].to_vec()
            },
            "deflate",
        ),
    ];
    for (encoding, body, name) in cases {
        assert_error(
            fetch_encoded(encoding, &body, 64),
            "R_HTTP_ENCODING",
            &format!("not valid {name} data"),
        );
    }
}

#[test]
fn bytes_after_the_end_of_the_stream_are_an_encoding_error() {
    let mut br = BR_HELLO.to_vec();
    br.extend_from_slice(b"junk");
    let mut gz = gzip(b"hello");
    gz.extend_from_slice(b"junk");
    let mut zl = zlib(b"hello");
    zl.extend_from_slice(b"junk");
    for (encoding, body, name) in [
        ("br", br, "brotli"),
        ("gzip", gz, "gzip"),
        ("deflate", zl, "deflate"),
    ] {
        assert_error(
            fetch_encoded(encoding, &body, 64),
            "R_HTTP_ENCODING",
            &format!("not valid {name} data"),
        );
    }
}

#[test]
fn decoding_is_bounded_by_the_response_byte_limit_for_every_encoding() {
    let a1000 = "a".repeat(1000);
    assert_text(fetch_encoded("br", &BR_1000_A, 1000), &a1000);
    assert_error(
        fetch_encoded("br", &BR_1000_A, 999),
        "R_HTTP_LIMIT",
        "byte limit",
    );
    assert_text(fetch_encoded("gzip", &gzip(a1000.as_bytes()), 1000), &a1000);
    assert_error(
        fetch_encoded("gzip", &gzip(a1000.as_bytes()), 999),
        "R_HTTP_LIMIT",
        "byte limit",
    );
    assert_text(
        fetch_encoded("deflate", &zlib(a1000.as_bytes()), 1000),
        &a1000,
    );
    assert_error(
        fetch_encoded("deflate", &zlib(a1000.as_bytes()), 999),
        "R_HTTP_LIMIT",
        "byte limit",
    );
    assert_error(
        fetch_encoded("deflate", &raw_deflate(a1000.as_bytes()), 999),
        "R_HTTP_LIMIT",
        "byte limit",
    );
}

#[test]
fn a_small_body_that_expands_far_past_the_limit_is_refused() {
    // 106 bytes of brotli and about 64 KiB of gzip that would each decode to 64 MiB of zeros.
    assert_error(
        fetch_encoded("br", &BR_64_MIB_ZEROS, 1024 * 1024),
        "R_HTTP_LIMIT",
        "byte limit",
    );
    let zeros = vec![0u8; 64 * 1024 * 1024];
    let gz = gzip(&zeros);
    let zl = zlib(&zeros);
    drop(zeros);
    assert_error(
        fetch_encoded("gzip", &gz, 1024 * 1024),
        "R_HTTP_LIMIT",
        "byte limit",
    );
    assert_error(
        fetch_encoded("deflate", &zl, 1024 * 1024),
        "R_HTTP_LIMIT",
        "byte limit",
    );
}

#[test]
fn unknown_and_stacked_encodings_are_refused_not_passed_through() {
    assert_error(
        fetch_encoded("compress", b"\x1f\x9d\x90hello", 64),
        "R_HTTP_ENCODING",
        "content encoding `compress`, which is not decoded",
    );
    let stacked = gzip(&BR_HELLO);
    assert_error(
        fetch_encoded("br, gzip", &stacked, 64),
        "R_HTTP_ENCODING",
        "stacked content encodings `br, gzip`",
    );
}

fn fetch_envelope(response: Vec<u8>) -> guion_json::Value {
    let url = serve_raw_once(response);
    let source = format!(
        "fn response() -> Result[Json, HttpError]:\n    let headers: Map[Text, Text] = {{}}\n    return http_request(\"GET\", {url:?}, headers, \"\")\n\nfn main() -> Int:\n    return 0\n"
    );
    let artifact = compile("http-encoded-headers.gu", &source).unwrap();
    let policy =
        HostPolicy::default().with_network_hosts(["127.0.0.1"], Duration::from_secs(2), 1024);
    let mut instance = Runtime::new().load(artifact, policy).unwrap();
    let Value::ResultOk(response) = instance.invoke("response", vec![]).unwrap() else {
        panic!("expected a successful HTTP response");
    };
    let Value::Json(response) = *response else {
        panic!("expected a JSON response envelope");
    };
    response.to_value()
}

#[test]
fn decoded_responses_drop_content_encoding_and_content_length() {
    let bodies: Vec<(&str, Vec<u8>)> = vec![
        ("br", BR_HELLO.to_vec()),
        ("gzip", gzip(b"hello")),
        ("deflate", zlib(b"hello")),
        ("zstd", ZSTD_HELLO.to_vec()),
    ];
    for (encoding, body) in bodies {
        let response = fetch_envelope(encoded_response(encoding, &body));
        assert_eq!(response["body"], "hello", "{encoding}");
        assert_eq!(
            response["headers"]["content-type"], "text/plain",
            "{encoding}"
        );
        assert!(
            response["headers"].get("content-encoding").is_none(),
            "{encoding}: {response}"
        );
        assert!(
            response["headers"].get("content-length").is_none(),
            "{encoding}: {response}"
        );
    }
}

/// A server that answers every request with `response` and keeps the request heads. `localhost`
/// reaches it too: the client falls back from `::1`.
fn serve_recording(
    respond: impl Fn(u16) -> String + Send + 'static,
) -> (u16, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut request = [0; 2048];
            let count = stream.read(&mut request).unwrap_or(0);
            let _ = sender.send(String::from_utf8_lossy(&request[..count]).into_owned());
            let _ = stream.write_all(respond(port).as_bytes());
        }
    });
    (port, receiver)
}

fn get_with_grant(url: &str, granted: &str) -> String {
    let source = format!(
        "fn response() -> Result[Text, HttpError]:\n    return http_get({url:?})\n\nfn main() -> Int:\n    return 0\n"
    );
    let artifact = compile("http-grant.gu", &source).unwrap();
    let policy = HostPolicy::default().with_network_hosts([granted], Duration::from_secs(5), 64);
    let mut instance = Runtime::new().load(artifact, policy).unwrap();
    format!("{:?}", instance.invoke("response", vec![]).unwrap())
}

#[test]
fn a_redirect_to_the_dotted_name_or_to_credentials_is_not_followed() {
    for (location, why) in [
        ("http://localhost.:{port}/next", "changed origin"),
        (
            "http://user:secret@localhost:{port}/next",
            "redirect URL carries credentials",
        ),
        (
            "http://user@localhost:{port}/next",
            "redirect URL carries credentials",
        ),
    ] {
        let (port, requests) = serve_recording(move |port| {
            let location = location.replace("{port}", &port.to_string());
            format!(
                "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
        });
        let result = get_with_grant(&format!("http://localhost:{port}/"), "localhost");
        assert!(
            result.contains("R_HTTP_REDIRECT") && result.contains(why),
            "{location}: {result}"
        );
        assert!(!result.contains("secret"), "{result}");
        assert_eq!(requests.try_iter().count(), 1, "{location}");
    }
}

/// However a URL spells its host, the host the grant is checked against is the one connected to.
#[test]
fn every_spelling_of_a_host_is_granted_as_the_host_that_is_connected_to() {
    for (written, host) in [
        ("0x7f.1", "127.0.0.1"),
        ("2130706433", "127.0.0.1"),
        ("127.0.0.1.", "127.0.0.1"),
        ("%6c%6f%63alhost", "localhost"),
        ("LOCALHOST", "localhost"),
        ("[::ffff:127.0.0.1]", "[::ffff:7f00:1]"),
    ] {
        let (port, requests) = serve_recording(|_| {
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_owned()
        });
        let url = format!("http://{written}:{port}/");
        let other = if host == "127.0.0.1" {
            "localhost"
        } else {
            "127.0.0.1"
        };
        let denied = get_with_grant(&url, other);
        assert!(
            denied.contains("R_NETWORK_DENIED") && denied.contains(host),
            "{written}: {denied}"
        );
        assert_eq!(requests.try_iter().count(), 0, "{written}");
        let allowed = get_with_grant(&url, host);
        assert!(allowed.contains("ResultOk"), "{written}: {allowed}");
        let sent = requests.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            sent.contains(&format!("\r\nhost: {host}:{port}\r\n")),
            "{written}: {sent}"
        );
    }
}

/// Cancelling stops a read that waits for the next bytes of a stream, within milliseconds, and closes
/// the connection with the program.
#[test]
fn cancellation_interrupts_a_stream_that_is_waiting() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (started, waiting) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 1024];
        let _ = stream.read(&mut request);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\none\r\n")
            .unwrap();
        started.send(()).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        // The end of the connection, once the client has gone.
        matches!(stream.read(&mut request), Ok(0) | Err(_))
    });
    let artifact = compile_http_project(
        "stream-cancel",
        &format!(
            r#"import "std:http"

fn main() -> Int:
    let headers: Map[Text, Text] = {{}}
    let stream = unwrap(http_request_stream("GET", "http://127.0.0.1:{port}/", headers, bytes_from_text(""), 60000))
    let first = unwrap(http_stream_read(stream, 100, 60000))
    let second = http_stream_read(stream, 100, 60000)
    return len(first)
"#
        ),
    );
    artifact.share_across_threads();
    let policy =
        HostPolicy::default().with_network_hosts(["127.0.0.1"], Duration::from_secs(60), 1024);
    let cancellation = CancellationToken::new();
    let token = cancellation.clone();
    let invocation = thread::spawn(move || {
        let mut instance = Runtime::new().load(artifact, policy).unwrap();
        let result = instance.invoke_with_cancellation("main", vec![], token);
        (result, instance.effect_report().to_vec())
    });
    waiting.recv_timeout(Duration::from_secs(10)).unwrap();
    thread::sleep(Duration::from_millis(100));
    let cancelled_at = Instant::now();
    cancellation.cancel();
    let (result, effects) = invocation.join().unwrap();
    assert!(cancelled_at.elapsed() < Duration::from_secs(1));
    assert_eq!(result.unwrap_err().code, "R_CANCELLED");
    assert!(server.join().unwrap());
    let last = effects.last().unwrap();
    assert_eq!(last.kind, EffectKind::HttpRequest);
    assert_eq!(last.outcome, EffectOutcome::Interrupted);
}
