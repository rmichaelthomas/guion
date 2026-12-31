//! HTTP client plumbing for the native host.

use super::*;

const TEXT_LIMIT: &str = guion_vm_core::HTTP_TEXT_LIMIT;

/// The connections one program's requests share. No proxy is used: a request goes to the host
/// its grant names.
#[derive(Debug)]
pub(crate) struct HostHttpClient {
    pub(crate) client: guion_http::Client,
}

impl HostHttpClient {
    pub(crate) fn new() -> Result<Self, String> {
        Self::trusting(Vec::new())
    }

    /// A client that trusts these certificate authorities (DER) as well as the built-in web roots.
    pub(crate) fn trusting(extra_roots: Vec<Vec<u8>>) -> Result<Self, String> {
        let client = guion_http::Client::new(guion_http::Config {
            extra_roots,
            ..guion_http::Config::default()
        })
        .map_err(|error| error.to_string())?;
        Ok(Self { client })
    }
}

/// What to say of a value that a line of `guion.toml` can raise.
fn raised_by(key: &str, now: impl std::fmt::Display) -> String {
    format!("`{key}` in guion.toml sets it (now {now})")
}

fn timeout_error(policy: &HostPolicy) -> HttpErrorValue {
    http_error(
        "R_HTTP_TIMEOUT",
        format!(
            "HTTP request timed out; it may take the call's timeout_ms, or the project's limit when that is less: {}",
            network_timeout(policy)
        ),
    )
}

/// The end of a message about a wait that was too short.
pub(crate) fn network_timeout(policy: &HostPolicy) -> String {
    raised_by("[network].timeout_ms", policy.http_timeout.as_millis())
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
    ) -> Result<guion_json::Value, HttpErrorValue> {
        if self.body.len() > max_text_bytes {
            return Err(http_error("R_HTTP_LIMIT", TEXT_LIMIT));
        }
        let body = String::from_utf8(self.body)
            .map_err(|_| http_error("R_HTTP_ENCODING", "HTTP response body is not valid UTF-8"))?;
        Ok(guion_json::json!({
            "status": self.status,
            "headers": self.headers,
            "body": body,
        }))
    }
}

pub(crate) fn validate_http_url(
    url: &guion_http::Url,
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

/// The program's headers as they are sent: names in lowercase, a later spelling of a name
/// replacing an earlier one.
pub(crate) fn request_headers(
    headers: &BTreeMap<String, String>,
    policy: &HostPolicy,
) -> Result<BTreeMap<String, String>, HttpErrorValue> {
    let mut result = BTreeMap::new();
    let mut header_bytes = 0usize;
    for (name, value) in headers {
        header_bytes = header_bytes
            .saturating_add(name.len())
            .saturating_add(value.len());
        if header_bytes > policy.max_http_request_bytes {
            return Err(http_error(
                "R_HTTP_LIMIT",
                format!(
                    "HTTP request headers exceed the configured byte limit; {}",
                    raised_by("[network].max_request_bytes", policy.max_http_request_bytes)
                ),
            ));
        }
        if !is_token(name) {
            return Err(http_error(
                "R_HTTP_HEADER",
                "request header name is invalid",
            ));
        }
        let name = name.to_ascii_lowercase();
        if matches!(
            name.as_str(),
            "host" | "content-length" | "connection" | "transfer-encoding"
        ) {
            return Err(http_error(
                "R_HTTP_HEADER",
                "request header is managed by the HTTP client",
            ));
        }
        if !value
            .bytes()
            .all(|byte| byte == b'\t' || (0x20..0x7f).contains(&byte))
        {
            return Err(http_error(
                "R_HTTP_HEADER",
                "request header value is invalid",
            ));
        }
        result.insert(name, value.clone());
    }
    Ok(result)
}

fn is_token(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
}

/// A URL that holds a line break inside it is refused rather than joined up: it is the shape of
/// an attempt to write a second header or request. Surrounding white space is trimmed as usual.
fn parse_url(input: &str) -> Option<guion_http::Url> {
    if input
        .trim_matches(|c: char| c <= ' ')
        .contains(['\r', '\n'])
    {
        return None;
    }
    guion_http::Url::parse(input).ok()
}

/// What a failure to get a response head, or to read a body, is to the program.
pub(crate) fn transport_error(
    error: guion_http::Error,
    failed: &str,
    policy: &HostPolicy,
) -> HttpErrorValue {
    match error {
        guion_http::Error::Timeout => timeout_error(policy),
        guion_http::Error::Cancelled => {
            http_error("R_HTTP_CANCELLED", "HTTP request was cancelled")
        }
        guion_http::Error::TooLarge => response_limit_error(policy.max_http_response_bytes),
        guion_http::Error::Failed(_) => http_error("R_HTTP_REQUEST", failed),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Coding {
    Zstd,
    Brotli,
    Gzip,
    Deflate,
}

/// What a body with these headers has to be decoded with; `None` for nothing.
pub(crate) fn content_coding(
    headers: &BTreeMap<String, String>,
) -> Result<Option<Coding>, HttpErrorValue> {
    let codings: Vec<String> = headers
        .get("content-encoding")
        .map_or("", String::as_str)
        .split(',')
        .map(|token| token.trim().to_ascii_lowercase())
        .filter(|token| !token.is_empty() && token != "identity")
        .collect();
    match codings.as_slice() {
        [] => Ok(None),
        [one] => match one.as_str() {
            "zstd" => Ok(Some(Coding::Zstd)),
            "br" => Ok(Some(Coding::Brotli)),
            "gzip" | "x-gzip" => Ok(Some(Coding::Gzip)),
            "deflate" => Ok(Some(Coding::Deflate)),
            other => Err(http_error(
                "R_HTTP_ENCODING",
                format!(
                    "HTTP response uses content encoding `{other}`, which is not decoded (zstd, br, gzip and deflate are)"
                ),
            )),
        },
        several => Err(http_error(
            "R_HTTP_ENCODING",
            format!(
                "HTTP response uses stacked content encodings `{}`; only one encoding is decoded",
                several.join(", ")
            ),
        )),
    }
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
    if body.is_empty() {
        return Ok((headers, body));
    }
    let decoded = match content_coding(&headers)? {
        None => return Ok((headers, body)),
        Some(Coding::Zstd) => decode_zstd(&body, limit)?,
        Some(Coding::Brotli) => decode_brotli(&body, limit)?,
        Some(Coding::Gzip) => decode_gzip(&body, limit)?,
        Some(Coding::Deflate) => decode_deflate(&body, limit)?,
    };
    headers.remove("content-encoding");
    headers.remove("content-length");
    Ok((headers, decoded))
}

fn response_limit_error(limit: usize) -> HttpErrorValue {
    http_error(
        "R_HTTP_LIMIT",
        format!(
            "HTTP response exceeds the configured byte limit; {}",
            raised_by("[network].max_response_bytes", limit)
        ),
    )
}

pub(crate) fn invalid_encoding(name: &str) -> HttpErrorValue {
    http_error(
        "R_HTTP_ENCODING",
        format!("HTTP response body is not valid {name} data"),
    )
}

fn decode_zstd(body: &[u8], limit: usize) -> Result<Vec<u8>, HttpErrorValue> {
    // A body is one or more concatenated frames (RFC 8878 section 3.1), possibly with skippable
    // frames in between; the limit applies to the total, and anything after the last frame that is
    // not a frame is the same decode error as a corrupt frame.
    guion_vm_core::zstd::decompress(body, limit as u64).map_err(|found| {
        if found.code == "E_COMPRESS_LIMIT" {
            response_limit_error(limit)
        } else if found.message.contains("content checksum") {
            http_error(
                "R_HTTP_ENCODING",
                "HTTP response body failed the zstd content checksum",
            )
        } else {
            invalid_encoding("zstd")
        }
    })
}

/// RFC 7932 brotli, one stream, read by our own decoder: output past `limit` and any failure of
/// the stream (including bytes after its end) are refused. HTTP `br` is RFC 7932, whose window is
/// at most 16 MiB; the large-window extension is not accepted.
fn decode_brotli(body: &[u8], limit: usize) -> Result<Vec<u8>, HttpErrorValue> {
    match guion_vm_core::brotli::decompress(body, limit as u64) {
        Ok(decoded) => Ok(decoded),
        Err(found) if found.code == "E_COMPRESS_LIMIT" => Err(response_limit_error(limit)),
        Err(_) => Err(invalid_encoding("brotli")),
    }
}

/// One or more gzip members (RFC 1952), each checked against its CRC-32 and length trailer.
fn decode_gzip(body: &[u8], limit: usize) -> Result<Vec<u8>, HttpErrorValue> {
    match guion_vm_core::deflate::inflate_gzip(body, limit as u64) {
        Ok(decoded) => Ok(decoded),
        Err(found) if found.code == "E_COMPRESS_LIMIT" => Err(response_limit_error(limit)),
        Err(_) => Err(invalid_encoding("gzip")),
    }
}

/// HTTP `deflate` is the zlib format (RFC 9110 section 8.4.1.2, RFC 1950). Some servers send a raw
/// deflate stream (RFC 1951) instead, so a body without a valid zlib header is read as raw deflate.
/// The stream must end (for zlib, after its Adler-32 is checked) with every input byte consumed.
fn decode_deflate(body: &[u8], limit: usize) -> Result<Vec<u8>, HttpErrorValue> {
    let decoded = if has_zlib_header(body) {
        guion_vm_core::deflate::inflate_zlib(body, limit as u64)
    } else {
        guion_vm_core::deflate::inflate_raw(body, limit as u64)
    };
    match decoded {
        Ok(decoded) => Ok(decoded),
        Err(found) if found.code == "E_COMPRESS_LIMIT" => Err(response_limit_error(limit)),
        Err(_) => Err(invalid_encoding("deflate")),
    }
}

pub(crate) fn has_zlib_header(body: &[u8]) -> bool {
    body.len() >= 2
        && body[0] & 0x0F == 8
        && body[0] >> 4 <= 7
        && (u16::from(body[0]) << 8 | u16::from(body[1])) % 31 == 0
}

fn execute_http_bytes(
    client: &guion_http::Client,
    policy: &HostPolicy,
    request: &HttpRequestBytes<'_>,
    control: guion_http::Control<'_>,
) -> Result<HttpBytesResponse, HttpErrorValue> {
    let (response, headers) = open_response(client, policy, request, control)?;
    let status = response.status();
    let bytes = response
        .read_body(policy.max_http_response_bytes)
        .map_err(|error| transport_error(error, "could not read HTTP response", policy))?;
    let (headers, body) = decode_content_encoding(headers, bytes, policy.max_http_response_bytes)?;
    Ok(HttpBytesResponse {
        status,
        headers,
        body,
    })
}

/// Sends a request and follows its redirects: the response whose body is the answer, and its
/// headers as the program sees them.
pub(crate) fn open_response<'c>(
    client: &guion_http::Client,
    policy: &HostPolicy,
    request: &HttpRequestBytes<'_>,
    control: guion_http::Control<'c>,
) -> Result<(guion_http::Response<'c>, BTreeMap<String, String>), HttpErrorValue> {
    let HttpRequestBytes {
        method,
        input,
        headers,
        body,
        ..
    } = *request;
    if body.len() > policy.max_http_request_bytes {
        return Err(http_error(
            "R_HTTP_LIMIT",
            format!(
                "HTTP request body of {} bytes exceeds the configured byte limit; {}",
                body.len(),
                raised_by("[network].max_request_bytes", policy.max_http_request_bytes)
            ),
        ));
    }
    if !is_token(method) {
        return Err(http_error("R_HTTP_METHOD", "HTTP method is invalid"));
    }
    if !matches!(
        method,
        "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS"
    ) {
        return Err(http_error("R_HTTP_METHOD", "HTTP method is not supported"));
    }
    let mut method = method;
    let mut url = parse_url(input).ok_or_else(|| http_error("R_HTTP_URL", "URL is invalid"))?;
    let initial_host = validate_http_url(&url, policy)?;
    let initial_origin = url.origin();
    let mut headers: Vec<(String, String)> =
        request_headers(headers, policy)?.into_iter().collect();
    let mut body = body;

    for redirect_count in 0..=policy.max_http_redirects {
        let host = validate_http_url(&url, policy)?;
        if host != initial_host || url.origin() != initial_origin {
            return Err(http_error(
                "R_HTTP_REDIRECT",
                "redirect changed origin; credentials were not forwarded",
            ));
        }
        let response = client
            .send(
                &guion_http::Request {
                    method,
                    url: &url,
                    headers: &headers,
                    body,
                },
                control,
            )
            .map_err(|error| transport_error(error, "HTTP request failed", policy))?;
        if response.framing_error().is_some() {
            return Err(http_error("R_HTTP_REQUEST", "HTTP request failed"));
        }

        let status = response.status();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if let Some(location) = response.header("location") {
                if redirect_count == policy.max_http_redirects {
                    return Err(http_error(
                        "R_HTTP_REDIRECT",
                        "HTTP redirect limit exceeded",
                    ));
                }
                let location = visible(location).ok_or_else(|| {
                    http_error("R_HTTP_REDIRECT", "HTTP redirect location is invalid")
                })?;
                let next_url = url
                    .join(location)
                    .map_err(|_| http_error("R_HTTP_REDIRECT", "HTTP redirect URL is invalid"))?;
                // Said before the grant check, which would blame the host for this.
                if !next_url.username().is_empty() || next_url.password().is_some() {
                    return Err(http_error(
                        "R_HTTP_REDIRECT",
                        "redirect URL carries credentials; it was not followed",
                    ));
                }
                let next_host = validate_http_url(&next_url, policy)
                    .map_err(|_| http_error("R_HTTP_REDIRECT", "redirect host is not granted"))?;
                if next_host != initial_host || next_url.origin() != initial_origin {
                    return Err(http_error(
                        "R_HTTP_REDIRECT",
                        "redirect changed origin; credentials were not forwarded",
                    ));
                }
                if (status == 303 && method != "HEAD")
                    || (matches!(status, 301 | 302) && method == "POST")
                {
                    method = "GET";
                    body = &[];
                    headers.retain(|(name, _)| {
                        ![
                            "content-type",
                            "content-encoding",
                            "content-language",
                            "content-location",
                        ]
                        .contains(&name.as_str())
                    });
                }
                url = next_url;
                continue;
            }
        }

        // A value that is not visible ASCII is left out; repeated names are joined.
        let mut response_headers = BTreeMap::<String, String>::new();
        for (name, value) in response.headers() {
            if let Some(value) = visible(value) {
                response_headers
                    .entry(name.clone())
                    .and_modify(|existing| {
                        existing.push_str(", ");
                        existing.push_str(value);
                    })
                    .or_insert_with(|| value.to_owned());
            }
        }
        return Ok((response, response_headers));
    }
    Err(http_error(
        "R_HTTP_REDIRECT",
        "HTTP redirect limit exceeded",
    ))
}

fn visible(value: &[u8]) -> Option<&str> {
    value
        .iter()
        .all(|&byte| byte == b'\t' || (0x20..0x7f).contains(&byte))
        .then(|| std::str::from_utf8(value).ok())
        .flatten()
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
    let deadline = deadline_after(request.timeout)?;
    let cancelled = || budget.is_cancelled();
    execute_http_bytes(
        &host.client,
        policy,
        &request,
        guion_http::Control {
            deadline,
            cancelled: &cancelled,
        },
    )
}

pub(crate) fn deadline_after(wait: Duration) -> Result<Instant, HttpErrorValue> {
    Instant::now().checked_add(wait).ok_or_else(|| {
        http_error(
            "R_HTTP_TIMEOUT",
            "HTTP timeout is outside the supported range",
        )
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
        return Err(http_error("R_HTTP_LIMIT", TEXT_LIMIT));
    }
    String::from_utf8(response.body)
        .map_err(|_| http_error("R_HTTP_ENCODING", "HTTP response body is not valid UTF-8"))
}
