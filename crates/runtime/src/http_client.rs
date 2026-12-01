//! HTTP client plumbing for the native host.

use super::*;

#[derive(Debug)]
pub(crate) struct HostHttpClient {
    client: reqwest::Client,
    executor: tokio::runtime::Runtime,
}

impl HostHttpClient {
    pub(crate) fn new(max_parallelism: usize) -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| error.to_string())?;
        let executor = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(max_parallelism.clamp(1, 64))
            .enable_all()
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Self { client, executor })
    }
}

#[derive(Debug)]
pub(crate) struct HttpBytesResponse {
    pub(crate) status: u16,
    pub(crate) headers: BTreeMap<String, String>,
    pub(crate) body: Vec<u8>,
}

impl HttpBytesResponse {
    pub(crate) fn into_text_json(
        self,
        max_text_bytes: usize,
    ) -> Result<serde_json::Value, HttpErrorValue> {
        if self.body.len() > max_text_bytes {
            return Err(http_error(
                "R_HTTP_LIMIT",
                "HTTP response exceeds the configured text byte limit",
            ));
        }
        let body = String::from_utf8(self.body)
            .map_err(|_| http_error("R_HTTP_ENCODING", "HTTP response body is not valid UTF-8"))?;
        Ok(serde_json::json!({
            "status": self.status,
            "headers": self.headers,
            "body": body,
        }))
    }
}

pub(crate) fn validate_http_url(
    url: &reqwest::Url,
    policy: &HostPolicy,
) -> Result<String, HttpErrorValue> {
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(http_error(
            "R_HTTP_URL",
            "only HTTP and HTTPS URLs without embedded credentials are allowed",
        ));
    }
    let host = url
        .host_str()
        .map(|host| host.trim_end_matches('.').to_ascii_lowercase())
        .ok_or_else(|| http_error("R_HTTP_URL", "URL has no host"))?;
    let hint = GrantHint::network_host(&host);
    if !policy.authorize(
        GrantKind::HttpHost,
        &host,
        policy.allowed_http_hosts.contains(&host),
        &hint,
    ) {
        let message = format!(
            "fetching {host} is not granted; add `[network] hosts = [{host:?}]` to guion.toml or pass --allow-http-host {host}"
        );
        policy.record_denial("R_NETWORK_DENIED", &message, Some(&hint));
        return Err(http_error("R_NETWORK_DENIED", message));
    }
    Ok(host)
}

pub(crate) fn request_headers(
    headers: &BTreeMap<String, String>,
    policy: &HostPolicy,
) -> Result<reqwest::header::HeaderMap, HttpErrorValue> {
    let mut result = reqwest::header::HeaderMap::new();
    let mut header_bytes = 0usize;
    for (name, value) in headers {
        header_bytes = header_bytes
            .saturating_add(name.len())
            .saturating_add(value.len());
        if header_bytes > policy.max_http_request_bytes {
            return Err(http_error(
                "R_HTTP_LIMIT",
                "HTTP request headers exceed the configured byte limit",
            ));
        }
        let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| http_error("R_HTTP_HEADER", "request header name is invalid"))?;
        if matches!(
            name.as_str(),
            "host" | "content-length" | "connection" | "transfer-encoding"
        ) {
            return Err(http_error(
                "R_HTTP_HEADER",
                "request header is managed by the HTTP client",
            ));
        }
        let value = reqwest::header::HeaderValue::from_str(value)
            .map_err(|_| http_error("R_HTTP_HEADER", "request header value is invalid"))?;
        result.insert(name, value);
    }
    Ok(result)
}

/// The client advertises no `Accept-Encoding`, yet some hosts answer with a compressed body anyway
/// (their cache stores the compressed copy). A response sent with `Content-Encoding` `zstd`, `br`,
/// `gzip` (or `x-gzip`) or `deflate` is decoded here, so the program sees the body the host meant.
/// The header value is matched case-insensitively after trimming; `identity` tokens are ignored, and a
/// response with no `content-encoding`, only `identity`, or an empty body is passed through unchanged.
///
/// Every encoding gets the same checks:
/// - The decoded size is held to the same response limit as the wire size (`R_HTTP_LIMIT`). Decoding
///   is streamed and stops one byte past the limit, so a small body cannot expand in memory first.
/// - Data that is not valid for its encoding, a stream cut short, or bytes after the end of the
///   stream are `R_HTTP_ENCODING`, with a message naming the encoding. Checksums the format carries
///   are verified: gzip CRC-32 and length, zlib Adler-32, and the zstd content checksum when a frame
///   has one.
/// - On success `content-encoding` and `content-length` are dropped from the headers, because they no
///   longer describe the body.
///
/// zstd: every concatenated frame is decoded (skippable frames are skipped) and the limit covers their
/// total. gzip: every concatenated member is decoded. deflate: the zlib format RFC 9110 names, or a raw
/// deflate stream when the body has no zlib header (some servers send one). br: RFC 7932 brotli; the
/// non-standard large-window variant is refused.
///
/// Stacked encodings (`gzip, br`) are refused with `R_HTTP_ENCODING`, and so is any encoding not
/// listed above: compressed bytes never reach the program as if they were the body.
fn decode_content_encoding(
    mut headers: BTreeMap<String, String>,
    body: Vec<u8>,
    limit: usize,
) -> Result<(BTreeMap<String, String>, Vec<u8>), HttpErrorValue> {
    let Some(value) = headers.get("content-encoding") else {
        return Ok((headers, body));
    };
    let codings: Vec<String> = value
        .split(',')
        .map(|token| token.trim().to_ascii_lowercase())
        .filter(|token| !token.is_empty() && token != "identity")
        .collect();
    if codings.is_empty() || body.is_empty() {
        return Ok((headers, body));
    }
    if codings.len() > 1 {
        return Err(http_error(
            "R_HTTP_ENCODING",
            format!(
                "HTTP response uses stacked content encodings `{}`; only one encoding is decoded",
                codings.join(", ")
            ),
        ));
    }
    let decoded = match codings[0].as_str() {
        "zstd" => decode_zstd(&body, limit)?,
        "br" => decode_brotli(&body, limit)?,
        "gzip" | "x-gzip" => decode_gzip(&body, limit)?,
        "deflate" => decode_deflate(&body, limit)?,
        other => {
            return Err(http_error(
                "R_HTTP_ENCODING",
                format!(
                    "HTTP response uses content encoding `{other}`, which is not decoded (zstd, br, gzip and deflate are)"
                ),
            ));
        }
    };
    headers.remove("content-encoding");
    headers.remove("content-length");
    Ok((headers, decoded))
}

fn response_limit_error() -> HttpErrorValue {
    http_error(
        "R_HTTP_LIMIT",
        "HTTP response exceeds the configured byte limit",
    )
}

fn invalid_encoding(name: &str) -> HttpErrorValue {
    http_error(
        "R_HTTP_ENCODING",
        format!("HTTP response body is not valid {name} data"),
    )
}

/// Output is decoded through a buffer of this size and appended, so the decoded body never holds more
/// than one block past the limit before the check runs.
const DECODE_BLOCK: usize = 64 * 1024;

fn decode_zstd(body: &[u8], limit: usize) -> Result<Vec<u8>, HttpErrorValue> {
    let encoding_error = || invalid_encoding("zstd");
    // A body is one or more concatenated frames (RFC 8878 section 3.1), possibly with skippable frames
    // in between; every frame is decoded, the limit applies to the total, and anything after the last
    // frame that is not a frame is the same decode error as a corrupt frame.
    use std::io::Read as _;
    let mut rest: &[u8] = body;
    let mut decoded = Vec::new();
    let mut frames = 0usize;
    while !rest.is_empty() || frames == 0 {
        if let Some(after) = skip_skippable_frame(rest).map_err(|_| encoding_error())? {
            rest = after;
            continue;
        }
        let mut decoder =
            ruzstd::decoding::StreamingDecoder::new(rest).map_err(|_| encoding_error())?;
        // Read one byte past the limit so an over-limit body is told apart from one that fits exactly.
        let room = (limit as u64)
            .saturating_add(1)
            .saturating_sub(decoded.len() as u64);
        (&mut decoder)
            .take(room)
            .read_to_end(&mut decoded)
            .map_err(|_| encoding_error())?;
        if decoded.len() > limit {
            return Err(response_limit_error());
        }
        // The decoder reads the frame's content checksum but does not compare it. The frame has been
        // read to its end here (the output fit the limit), so the checksum calculated while decoding
        // and the one the frame carries are both final. A frame without a checksum has nothing to
        // compare.
        let (remaining, frame) = decoder.into_parts();
        if let Some(expected) = frame.get_checksum_from_data() {
            if frame.get_calculated_checksum() != Some(expected) {
                return Err(http_error(
                    "R_HTTP_ENCODING",
                    "HTTP response body failed the zstd content checksum",
                ));
            }
        }
        rest = remaining;
        frames += 1;
    }
    Ok(decoded)
}

/// RFC 7932 brotli, one stream. The decoder is driven one output block at a time; it must report the
/// end of the stream with every input byte consumed.
fn decode_brotli(body: &[u8], limit: usize) -> Result<Vec<u8>, HttpErrorValue> {
    use brotli_decompressor::{BrotliDecompressStream, BrotliResult, BrotliState, StandardAlloc};
    let mut state = BrotliState::new(
        StandardAlloc::default(),
        StandardAlloc::default(),
        StandardAlloc::default(),
    );
    // HTTP `br` is RFC 7932, whose window is at most 16 MiB; the large-window extension is not.
    state.large_window = false;
    let mut available_in = body.len();
    let mut input_offset = 0usize;
    let mut block = vec![0u8; DECODE_BLOCK];
    let mut decoded = Vec::new();
    let mut total_out = 0usize;
    loop {
        let mut available_out = block.len();
        let mut output_offset = 0usize;
        let result = BrotliDecompressStream(
            &mut available_in,
            &mut input_offset,
            body,
            &mut available_out,
            &mut output_offset,
            &mut block,
            &mut total_out,
            &mut state,
        );
        decoded.extend_from_slice(&block[..output_offset]);
        if decoded.len() > limit {
            return Err(response_limit_error());
        }
        match result {
            BrotliResult::ResultSuccess => break,
            BrotliResult::NeedsMoreOutput => continue,
            // All the input was given at once, so needing more means the stream was cut short.
            BrotliResult::NeedsMoreInput | BrotliResult::ResultFailure => {
                return Err(invalid_encoding("brotli"));
            }
        }
    }
    if available_in != 0 {
        return Err(invalid_encoding("brotli"));
    }
    Ok(decoded)
}

/// One or more gzip members (RFC 1952), each checked against its CRC-32 and length trailer.
fn decode_gzip(body: &[u8], limit: usize) -> Result<Vec<u8>, HttpErrorValue> {
    use std::io::Read as _;
    let mut decoded = Vec::new();
    flate2::bufread::MultiGzDecoder::new(body)
        .take((limit as u64).saturating_add(1))
        .read_to_end(&mut decoded)
        .map_err(|_| invalid_encoding("gzip"))?;
    if decoded.len() > limit {
        return Err(response_limit_error());
    }
    Ok(decoded)
}

/// HTTP `deflate` is the zlib format (RFC 9110 section 8.4.1.2, RFC 1950). Some servers send a raw
/// deflate stream (RFC 1951) instead, so a body without a valid zlib header is read as raw deflate.
fn decode_deflate(body: &[u8], limit: usize) -> Result<Vec<u8>, HttpErrorValue> {
    let zlib_header = body.len() >= 2
        && body[0] & 0x0F == 8
        && body[0] >> 4 <= 7
        && (u16::from(body[0]) << 8 | u16::from(body[1])) % 31 == 0;
    inflate(body, zlib_header, limit)
}

/// Inflates a whole zlib (`zlib_header`) or raw deflate stream. The stream must end (for zlib, after
/// its Adler-32 is checked) with every input byte consumed.
fn inflate(body: &[u8], zlib_header: bool, limit: usize) -> Result<Vec<u8>, HttpErrorValue> {
    use flate2::{Decompress, FlushDecompress, Status};
    let mut inflater = Decompress::new(zlib_header);
    let mut block = vec![0u8; DECODE_BLOCK];
    let mut decoded = Vec::new();
    loop {
        let consumed = inflater.total_in() as usize;
        let before_out = inflater.total_out();
        let status = inflater
            .decompress(&body[consumed..], &mut block, FlushDecompress::None)
            .map_err(|_| invalid_encoding("deflate"))?;
        let produced = (inflater.total_out() - before_out) as usize;
        decoded.extend_from_slice(&block[..produced]);
        if decoded.len() > limit {
            return Err(response_limit_error());
        }
        match status {
            Status::StreamEnd => break,
            Status::Ok | Status::BufError => {
                // No input taken and no output made: the stream is cut short.
                if produced == 0 && inflater.total_in() as usize == consumed {
                    return Err(invalid_encoding("deflate"));
                }
            }
        }
    }
    if inflater.total_in() as usize != body.len() {
        return Err(invalid_encoding("deflate"));
    }
    Ok(decoded)
}

/// When `data` starts with a skippable zstd frame (magic 0x184D2A50 to 0x184D2A5F, little endian, then a
/// 4-byte size and that many bytes), the bytes after it. `Ok(None)` when it starts with anything else;
/// an error for a skippable frame cut short.
fn skip_skippable_frame(data: &[u8]) -> Result<Option<&[u8]>, ()> {
    let Some(magic) = data.get(..4) else {
        return Ok(None);
    };
    let magic = u32::from_le_bytes([magic[0], magic[1], magic[2], magic[3]]);
    if magic & 0xFFFF_FFF0 != 0x184D_2A50 {
        return Ok(None);
    }
    let size = data.get(4..8).ok_or(())?;
    let size = u32::from_le_bytes([size[0], size[1], size[2], size[3]]) as usize;
    let end = 8usize.checked_add(size).ok_or(())?;
    data.get(end..).map(Some).ok_or(())
}

async fn execute_http_bytes(
    client: &reqwest::Client,
    policy: &HostPolicy,
    method: &str,
    input: &str,
    headers: &BTreeMap<String, String>,
    body: &[u8],
    deadline: Instant,
) -> Result<HttpBytesResponse, HttpErrorValue> {
    if body.len() > policy.max_http_request_bytes {
        return Err(http_error(
            "R_HTTP_LIMIT",
            "HTTP request body exceeds the configured byte limit",
        ));
    }
    let mut method = reqwest::Method::from_bytes(method.as_bytes())
        .map_err(|_| http_error("R_HTTP_METHOD", "HTTP method is invalid"))?;
    if !matches!(
        method.as_str(),
        "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS"
    ) {
        return Err(http_error("R_HTTP_METHOD", "HTTP method is not supported"));
    }
    let mut url =
        reqwest::Url::parse(input).map_err(|_| http_error("R_HTTP_URL", "URL is invalid"))?;
    let initial_host = validate_http_url(&url, policy)?;
    let initial_origin = url.origin().ascii_serialization();
    let mut headers = request_headers(headers, policy)?;
    let mut body = body.to_vec();

    for redirect_count in 0..=policy.max_http_redirects {
        let host = validate_http_url(&url, policy)?;
        if host != initial_host || url.origin().ascii_serialization() != initial_origin {
            return Err(http_error(
                "R_HTTP_REDIRECT",
                "redirect changed origin; credentials were not forwarded",
            ));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(http_error("R_HTTP_TIMEOUT", "HTTP request timed out"));
        }
        let response = client
            .request(method.clone(), url.clone())
            .headers(headers.clone())
            .timeout(remaining)
            .body(body.clone())
            .send()
            .await
            .map_err(|error| {
                if error.is_timeout() {
                    http_error("R_HTTP_TIMEOUT", "HTTP request timed out")
                } else {
                    http_error("R_HTTP_REQUEST", "HTTP request failed")
                }
            })?;

        let status = response.status();
        if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
            if let Some(location) = response.headers().get(reqwest::header::LOCATION) {
                if redirect_count == policy.max_http_redirects {
                    return Err(http_error(
                        "R_HTTP_REDIRECT",
                        "HTTP redirect limit exceeded",
                    ));
                }
                let location = location.to_str().map_err(|_| {
                    http_error("R_HTTP_REDIRECT", "HTTP redirect location is invalid")
                })?;
                let next_url = url
                    .join(location)
                    .map_err(|_| http_error("R_HTTP_REDIRECT", "HTTP redirect URL is invalid"))?;
                let next_host = validate_http_url(&next_url, policy)
                    .map_err(|_| http_error("R_HTTP_REDIRECT", "redirect host is not granted"))?;
                if next_host != initial_host
                    || next_url.origin().ascii_serialization() != initial_origin
                {
                    return Err(http_error(
                        "R_HTTP_REDIRECT",
                        "redirect changed origin; credentials were not forwarded",
                    ));
                }
                if (status.as_u16() == 303 && method != reqwest::Method::HEAD)
                    || (matches!(status.as_u16(), 301 | 302) && method == reqwest::Method::POST)
                {
                    method = reqwest::Method::GET;
                    body.clear();
                    for name in [
                        "content-type",
                        "content-encoding",
                        "content-language",
                        "content-location",
                    ] {
                        headers.remove(name);
                    }
                }
                url = next_url;
                continue;
            }
        }

        if response
            .content_length()
            .is_some_and(|length| length > policy.max_http_response_bytes as u64)
        {
            return Err(http_error(
                "R_HTTP_LIMIT",
                "HTTP response exceeds the configured byte limit",
            ));
        }
        let response_headers = response
            .headers()
            .iter()
            .filter_map(|(name, value)| {
                value
                    .to_str()
                    .ok()
                    .map(|value| (name.as_str().to_ascii_lowercase(), value.to_owned()))
            })
            .fold(
                BTreeMap::<String, String>::new(),
                |mut result, (name, value)| {
                    result
                        .entry(name)
                        .and_modify(|existing| {
                            existing.push_str(", ");
                            existing.push_str(&value);
                        })
                        .or_insert(value);
                    result
                },
            );
        let mut response = response;
        let reserve = response
            .content_length()
            .unwrap_or(0)
            .min(policy.max_http_response_bytes as u64)
            .min(64 * 1024) as usize;
        let mut bytes = Vec::with_capacity(reserve);
        while let Some(chunk) = response.chunk().await.map_err(|error| {
            if error.is_timeout() {
                http_error("R_HTTP_TIMEOUT", "HTTP request timed out")
            } else {
                http_error("R_HTTP_REQUEST", "could not read HTTP response")
            }
        })? {
            if bytes.len().saturating_add(chunk.len()) > policy.max_http_response_bytes {
                return Err(http_error(
                    "R_HTTP_LIMIT",
                    "HTTP response exceeds the configured byte limit",
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        let (response_headers, bytes) =
            decode_content_encoding(response_headers, bytes, policy.max_http_response_bytes)?;
        return Ok(HttpBytesResponse {
            status: status.as_u16(),
            headers: response_headers,
            body: bytes,
        });
    }
    Err(http_error(
        "R_HTTP_REDIRECT",
        "HTTP redirect limit exceeded",
    ))
}

pub(crate) struct HttpRequestBytes<'a> {
    pub(crate) method: &'a str,
    pub(crate) input: &'a str,
    pub(crate) headers: &'a BTreeMap<String, String>,
    pub(crate) body: &'a [u8],
    pub(crate) timeout: Duration,
}

pub(crate) fn perform_http_request_bytes(
    host: &HostHttpClient,
    policy: &HostPolicy,
    request: HttpRequestBytes<'_>,
    budget: &Budget,
) -> Result<HttpBytesResponse, HttpErrorValue> {
    let HttpRequestBytes {
        method,
        input,
        headers,
        body,
        timeout: request_timeout,
    } = request;
    let deadline = Instant::now().checked_add(request_timeout).ok_or_else(|| {
        http_error(
            "R_HTTP_TIMEOUT",
            "HTTP timeout is outside the supported range",
        )
    })?;
    host.executor.block_on(async {
        let request = execute_http_bytes(
            &host.client,
            policy,
            method,
            input,
            headers,
            body,
            deadline,
        );
        tokio::pin!(request);
        let cancellation = async {
            loop {
                if budget.is_cancelled() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::pin!(cancellation);
        tokio::select! {
            biased;
            _ = &mut cancellation => Err(http_error("R_HTTP_CANCELLED", "HTTP request was cancelled")),
            _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => {
                Err(http_error("R_HTTP_TIMEOUT", "HTTP request timed out"))
            },
            result = &mut request => result,
        }
    })
}

pub(crate) fn perform_http_get(
    host: &HostHttpClient,
    policy: &HostPolicy,
    input: &str,
    budget: &Budget,
) -> Result<String, HttpErrorValue> {
    let response = perform_http_request_bytes(
        host,
        policy,
        HttpRequestBytes {
            method: "GET",
            input,
            headers: &BTreeMap::new(),
            body: &[],
            timeout: policy.cap(policy.http_timeout),
        },
        budget,
    )?;
    if !(200..300).contains(&response.status) {
        return Err(http_error(
            "R_HTTP_STATUS",
            format!("HTTP server returned status {}", response.status),
        ));
    }
    if response.body.len() > policy.max_text_bytes {
        return Err(http_error(
            "R_HTTP_LIMIT",
            "HTTP response exceeds the configured text byte limit",
        ));
    }
    String::from_utf8(response.body)
        .map_err(|_| http_error("R_HTTP_ENCODING", "HTTP response body is not valid UTF-8"))
}
