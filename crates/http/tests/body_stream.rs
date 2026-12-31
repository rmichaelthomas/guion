//! Reading a response body as it arrives, against local servers. Nothing here leaves the machine.

use guion_http::{Body, Client, Config, Control, Error, Request, Url};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

fn never() -> bool {
    false
}

fn within(millis: u64) -> Control<'static> {
    Control {
        deadline: Instant::now() + Duration::from_millis(millis),
        cancelled: &never,
    }
}

fn read_request(stream: &mut TcpStream) -> bool {
    let mut seen = Vec::new();
    let mut byte = [0];
    while !seen.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(1) => seen.push(byte[0]),
            _ => return false,
        }
    }
    true
}

/// A server for one connection that sends what the test hands it, when it hands it, and hangs up
/// when the test drops the sender.
fn fed() -> (Url, Sender<Vec<u8>>, Receiver<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let (sender, pieces) = channel::<Vec<u8>>();
    let (gone, closed) = channel();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_nodelay(true).unwrap();
        assert!(read_request(&mut stream));
        for piece in pieces {
            if stream.write_all(&piece).is_err() {
                break;
            }
        }
        let _ = stream.shutdown(std::net::Shutdown::Write);
        // Whether the client let go of the connection.
        let _ = stream.read(&mut [0]);
        let _ = gone.send(());
    });
    (Url::parse(&url).unwrap(), sender, closed)
}

fn open(client: &Client, url: &Url, limit: u64) -> Result<Body, Error> {
    let request = Request {
        method: "GET",
        url,
        headers: &[],
        body: b"",
    };
    client.send(&request, within(5000))?.into_body(limit)
}

fn client() -> Client {
    Client::new(Config::default()).unwrap()
}

fn next(body: &mut Body, most: usize, millis: u64) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    let count = body.read(&mut out, most, within(millis))?;
    assert_eq!(count, out.len());
    assert!(count <= most);
    Ok(out)
}

const CHUNKED: &[u8] = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";

#[test]
fn each_chunk_is_read_when_it_arrives() {
    let (url, send, _closed) = fed();
    send.send(CHUNKED.to_vec()).unwrap();
    let mut body = open(&client(), &url, 1000).unwrap();
    for word in ["one", "two!", "three"] {
        let chunk = format!("{:x}\r\n{word}\r\n", word.len());
        send.send(chunk.into_bytes()).unwrap();
        assert_eq!(next(&mut body, 100, 5000).unwrap(), word.as_bytes());
    }
    // Two chunks at once are one read, and a small read takes part of them.
    send.send(b"3\r\nabc\r\n3\r\ndef\r\n".to_vec()).unwrap();
    assert_eq!(next(&mut body, 4, 5000).unwrap(), b"abcd");
    assert_eq!(next(&mut body, 100, 5000).unwrap(), b"ef");
    assert!(!body.is_done());
    send.send(b"0\r\nT: v\r\n\r\n".to_vec()).unwrap();
    assert_eq!(next(&mut body, 100, 5000).unwrap(), b"");
    assert!(body.is_done());
    assert_eq!(next(&mut body, 100, 5000).unwrap(), b"");
}

#[test]
fn a_body_that_ends_with_the_connection() {
    let (url, send, _closed) = fed();
    send.send(b"HTTP/1.1 200 OK\r\n\r\nfirst".to_vec()).unwrap();
    let mut body = open(&client(), &url, 1000).unwrap();
    assert_eq!(next(&mut body, 100, 5000).unwrap(), b"first");
    send.send(b"second".to_vec()).unwrap();
    assert_eq!(next(&mut body, 100, 5000).unwrap(), b"second");
    drop(send);
    assert_eq!(next(&mut body, 100, 5000).unwrap(), b"");
}

#[test]
fn a_silence_times_out_and_loses_nothing() {
    let (url, send, _closed) = fed();
    send.send([CHUNKED, b"5\r\nhe"].concat()).unwrap();
    let mut body = open(&client(), &url, 1000).unwrap();
    assert_eq!(next(&mut body, 100, 5000).unwrap(), b"he");
    let started = Instant::now();
    assert_eq!(next(&mut body, 100, 100), Err(Error::Timeout));
    assert!(started.elapsed() < Duration::from_secs(3));
    // Cut inside the line end and the next size.
    send.send(b"llo\r".to_vec()).unwrap();
    assert_eq!(next(&mut body, 100, 5000).unwrap(), b"llo");
    assert_eq!(next(&mut body, 100, 50), Err(Error::Timeout));
    send.send(b"\n0000".to_vec()).unwrap();
    assert_eq!(next(&mut body, 100, 50), Err(Error::Timeout));
    send.send(b"1\r\n!\r\n0\r\n\r\n".to_vec()).unwrap();
    assert_eq!(next(&mut body, 100, 5000).unwrap(), b"!");
    assert_eq!(next(&mut body, 100, 5000).unwrap(), b"");
}

#[test]
fn a_waiting_read_can_be_cancelled() {
    let (url, send, _closed) = fed();
    send.send(CHUNKED.to_vec()).unwrap();
    let mut body = open(&client(), &url, 1000).unwrap();
    let started = Instant::now();
    let after = || started.elapsed() > Duration::from_millis(80);
    let control = Control {
        deadline: Instant::now() + Duration::from_secs(20),
        cancelled: &after,
    };
    assert_eq!(
        body.read(&mut Vec::new(), 10, control),
        Err(Error::Cancelled)
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_body_cut_short_gives_what_came_and_then_an_error() {
    for (sent, came) in [
        ([CHUNKED, b"5\r\nhel"].concat(), &b"hel"[..]),
        ([CHUNKED, b"3\r\nhel\r\n"].concat(), b"hel"),
        (
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhel".to_vec(),
            b"hel",
        ),
        ([CHUNKED, b"3\r\nhel\r\nzz\r\n"].concat(), b"hel"),
    ] {
        let (url, send, _closed) = fed();
        send.send(sent).unwrap();
        drop(send);
        let mut body = open(&client(), &url, 1000).unwrap();
        assert_eq!(next(&mut body, 100, 5000).unwrap(), came);
        for _ in 0..2 {
            assert!(matches!(next(&mut body, 100, 5000), Err(Error::Failed(_))));
        }
    }
}

#[test]
fn the_limit_covers_the_whole_stream() {
    let (url, send, _closed) = fed();
    send.send(b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n".to_vec())
        .unwrap();
    assert_eq!(open(&client(), &url, 10).unwrap_err(), Error::TooLarge);
    for (head, first, second) in [
        (CHUNKED, &b"6\r\nabcdef\r\n"[..], &b"5\r\nabcde\r\n"[..]),
        (b"HTTP/1.1 200 OK\r\n\r\n", b"abcdef", b"ghijk"),
    ] {
        let (url, send, _closed) = fed();
        send.send([head, first].concat()).unwrap();
        let mut body = open(&client(), &url, 10).unwrap();
        assert_eq!(next(&mut body, 100, 5000).unwrap(), b"abcdef");
        send.send(second.to_vec()).unwrap();
        let mut found = next(&mut body, 100, 5000);
        if found == Ok(b"ghij".to_vec()) {
            found = next(&mut body, 100, 5000);
        }
        assert_eq!(found, Err(Error::TooLarge));
    }
}

/// A body read to its end leaves its connection for the next request; one dropped before closes it.
#[test]
fn connections_after_a_stream() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let (opened, connections) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            opened.send(()).unwrap();
            std::thread::spawn(move || {
                let mut stream = stream.unwrap();
                while read_request(&mut stream) {
                    let _ = stream.write_all(&[CHUNKED, b"2\r\nhi\r\n0\r\n\r\n"].concat());
                }
            });
        }
    });
    let client = client();
    for _ in 0..3 {
        let mut body = open(&client, &url, 100).unwrap();
        assert_eq!(next(&mut body, 100, 5000).unwrap(), b"hi");
        while !next(&mut body, 100, 5000).unwrap().is_empty() {}
    }
    assert_eq!(connections.try_iter().count(), 1);

    let (url, send, closed) = fed();
    send.send([CHUNKED, b"2\r\nhi\r\n"].concat()).unwrap();
    let body = open(&client, &url, 100).unwrap();
    drop(body);
    drop(send);
    closed.recv_timeout(Duration::from_secs(5)).unwrap();
}

/// Read in pieces of every size, a mutated response gives the same bytes and the same outcome as it
/// does whole, and nothing panics or hangs.
#[test]
fn three_thousand_mutated_streams_match_the_whole_read() {
    const SEEDS: &[&[u8]] = &[
        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5;a=b\r\nhello\r\nb\r\n, wide world\r\n0\r\nT: v\r\n\r\n",
        b"HTTP/1.0 200 OK\r\n\r\nuntil the end",
    ];
    const PIECES: &[&[u8]] = &[
        b"\r\n",
        b"\n",
        b"\r",
        b";",
        b"0",
        b"f",
        b"ffffffffffffffff",
        b"-",
        b"\0",
        b"\xff",
    ];
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut below = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let (give, given) = channel::<Vec<u8>>();
    std::thread::spawn(move || {
        for response in given {
            let (mut stream, _) = listener.accept().unwrap();
            if read_request(&mut stream) {
                let _ = stream.write_all(&response);
            }
        }
    });
    let mut read = 0;
    for round in 0..3000 {
        let mut response = SEEDS[below(SEEDS.len())].to_vec();
        let body_at = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        for _ in 0..=below(3) {
            let at = body_at + below(response.len() - body_at + 1);
            match below(4) {
                0 => response.truncate(at),
                1 => {
                    let piece = PIECES[below(PIECES.len())];
                    response.splice(at..at, piece.iter().copied());
                }
                2 if at < response.len() => response[at] = below(256) as u8,
                _ if at < response.len() => {
                    response.remove(at);
                }
                _ => {}
            }
        }
        let limit = if below(8) == 0 { 7 } else { 1000 };
        let client = client();
        let request = Request {
            method: "GET",
            url: &url,
            headers: &[],
            body: b"",
        };
        give.send(response.clone()).unwrap();
        let whole = client
            .send(&request, within(5000))
            .and_then(|answer| answer.read_body(limit));
        give.send(response.clone()).unwrap();
        let most = 1 + below(9);
        let mut out = Vec::new();
        let pieces = open(&client, &url, limit as u64).and_then(|mut body| {
            while body.read(&mut out, most, within(5000))? > 0 {}
            Ok(())
        });
        match (whole, pieces) {
            (Ok(whole), Ok(())) => {
                assert_eq!(whole, out, "round {round}");
                read += 1;
            }
            (Err(whole), Err(pieces)) => {
                assert_ne!(whole, Error::Timeout, "round {round}");
                // A close with bytes unread may reach the client as a reset, whose words differ.
                assert_eq!(
                    std::mem::discriminant(&whole),
                    std::mem::discriminant(&pieces),
                    "round {round}: {whole:?} {pieces:?}"
                );
            }
            other => panic!("round {round}: {other:?} for {response:?}"),
        }
    }
    assert!(read > 500, "only {read} were whole");
}
