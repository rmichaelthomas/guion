//! Which header, query parameter and field names carry a secret, and text with those secrets taken
//! out. Everything that shows a request to a person or writes one to a file asks here.

use std::borrow::Cow;

/// What stands where a secret was.
pub const REDACTED: &str = "<redacted>";

/// Names that end like a secret's and are not one: they mark a page, a cache entry or a retry, and
/// a program needs them back as they were.
const NOT_SECRET: [&str; 16] = [
    "page-token",
    "pagetoken",
    "next-token",
    "nexttoken",
    "continuation-token",
    "continuationtoken",
    "sync-token",
    "synctoken",
    "idempotency-key",
    "sec-websocket-key",
    "surrogate-key",
    "cache-key",
    "partition-key",
    "partitionkey",
    "sort-key",
    "public-key",
];

/// Whole names that say "secret" on their own.
const SECRET: [&str; 19] = [
    "auth",
    "authentication",
    "cookie",
    "set-cookie",
    "cookie2",
    "set-cookie2",
    "key",
    "token",
    "secret",
    "password",
    "passwd",
    "pwd",
    "passphrase",
    "credential",
    "credentials",
    "sig",
    "signature",
    "session",
    "session-id",
];

/// Endings that say "secret" after another word, run together or not (`accessToken`, `apikey`).
const SECRET_ENDINGS: [&str; 18] = [
    "token",
    "secret",
    "password",
    "passwd",
    "passphrase",
    "credential",
    "credentials",
    "signature",
    "-key",
    "apikey",
    "accesskey",
    "secretkey",
    "privatekey",
    "subscriptionkey",
    "-auth",
    "-session",
    "session-id",
    "sessionid",
];

/// Whether a header or query parameter of this name carries a secret. Case does not matter, and `_`
/// is read as `-`.
pub fn is_secret_name(name: &str) -> bool {
    let name = name.trim().to_ascii_lowercase().replace('_', "-");
    if NOT_SECRET.iter().any(|known| name.ends_with(known)) {
        return false;
    }
    name.contains("authorization")
        || SECRET.contains(&name.as_str())
        || SECRET_ENDINGS.iter().any(|ending| name.ends_with(ending))
}

/// `text` with the user information and the secret query parameters of every URL in it taken out.
/// Doing it twice changes nothing more.
pub fn redact_urls(text: &str) -> Cow<'_, str> {
    if !text.contains("://") {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(found) = rest.find("://") {
        let (before, after) = rest.split_at(found + 3);
        out.push_str(before);
        let end = after
            .find(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '`'))
            .unwrap_or(after.len());
        // What is left out may hold the only `<` and `>`, so those do not end a URL there.
        let end = after[..end]
            .match_indices('>')
            .map(|(at, _)| at)
            .find(|&at| !after[..=at].ends_with(REDACTED))
            .unwrap_or(end);
        redact_after_scheme(&after[..end], &mut out);
        rest = &after[end..];
    }
    out.push_str(rest);
    if out == text {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(out)
    }
}

fn redact_after_scheme(url: &str, out: &mut String) {
    let authority_end = url.find(['/', '?', '#', '\\']).unwrap_or(url.len());
    let (authority, rest) = url.split_at(authority_end);
    match authority.rsplit_once('@') {
        Some((_, host)) => {
            out.push_str(REDACTED);
            out.push('@');
            out.push_str(host);
        }
        None => out.push_str(authority),
    }
    // OAuth answers put tokens in the fragment, written like a query.
    let Some(start) = rest.find(['?', '#']) else {
        out.push_str(rest);
        return;
    };
    out.push_str(&rest[..start]);
    for pair in rest[start..].split_inclusive(['&', ';', '#', '?']) {
        let (pair, separator) = match pair.char_indices().last() {
            Some((at, '&' | ';' | '#' | '?')) => pair.split_at(at),
            _ => (pair, ""),
        };
        match pair.split_once('=') {
            Some((name, value)) if !value.is_empty() && is_secret_name(&decoded(name)) => {
                out.push_str(name);
                out.push('=');
                out.push_str(REDACTED);
            }
            _ => out.push_str(pair),
        }
        out.push_str(separator);
    }
}

fn decoded(name: &str) -> Cow<'_, str> {
    if !name.contains('%') {
        return Cow::Borrowed(name);
    }
    let bytes = name.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let pair = bytes.get(at + 1..at + 3).and_then(|pair| {
            let high = (pair[0] as char).to_digit(16)?;
            let low = (pair[1] as char).to_digit(16)?;
            Some((high * 16 + low) as u8)
        });
        match pair {
            Some(byte) if bytes[at] == b'%' => {
                out.push(byte);
                at += 3;
            }
            _ => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    Cow::Owned(String::from_utf8_lossy(&out).into_owned())
}

/// `redact_urls`, and the values of secret headers written out as lines (`x-api-key: ...`).
pub fn redact_text(text: &str) -> Cow<'_, str> {
    let text = redact_urls(text);
    if !text.contains(':') {
        return text;
    }
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\r', '\n']);
        match body.split_once(':') {
            Some((name, value))
                if !value.trim().is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                    && is_secret_name(name) =>
            {
                out.push_str(name);
                out.push_str(": ");
                out.push_str(REDACTED);
                out.push_str(&line[body.len()..]);
            }
            _ => out.push_str(line),
        }
    }
    if out == *text {
        text
    } else {
        Cow::Owned(out)
    }
}

/// A `Set-Cookie` value, or several joined by commas, with each cookie's value taken out; its name
/// and attributes stay, so that a program can still read them.
fn redact_set_cookie(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for (index, part) in value.split(", ").enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        let (pair, attributes) = part.split_at(part.find(';').unwrap_or(part.len()));
        // The other thing after a comma is the rest of an `Expires` date.
        let inside_date = index > 0 && pair.bytes().next().is_some_and(|b| b.is_ascii_digit());
        match pair.split_once('=') {
            Some((name, _)) => {
                out.push_str(name);
                out.push('=');
                out.push_str(REDACTED);
            }
            None if inside_date => out.push_str(pair),
            None => out.push_str(REDACTED),
        }
        out.push_str(attributes);
    }
    out
}

/// A response header's value as a record of the response may keep it.
pub fn redact_response_header<'a>(name: &str, value: &'a str) -> Cow<'a, str> {
    if value.is_empty() {
        Cow::Borrowed(value)
    } else if name.eq_ignore_ascii_case("set-cookie") {
        Cow::Owned(redact_set_cookie(value))
    } else if is_secret_name(name) {
        Cow::Borrowed(REDACTED)
    } else if name.eq_ignore_ascii_case("location") && !value.contains("://") {
        // A redirect may name only a path and a query.
        let mut out = String::with_capacity(value.len());
        redact_after_scheme(value, &mut out);
        Cow::Owned(out)
    } else {
        redact_urls(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_services_use_for_secrets_are_known() {
        for name in [
            "Authorization",
            "Proxy-Authorization",
            "X-Forwarded-Authorization",
            "Cookie",
            "Set-Cookie",
            "x-api-key",
            "api-key",
            "api_key",
            "apiKey",
            "X-Goog-Api-Key",
            "Ocp-Apim-Subscription-Key",
            "x-functions-key",
            "X-Auth-Token",
            "X-Auth-Key",
            "X-Amz-Security-Token",
            "X-Amz-Signature",
            "X-Vault-Token",
            "PRIVATE-TOKEN",
            "X-CSRF-Token",
            "X-Shopify-Access-Token",
            "client_secret",
            "access_token",
            "accessToken",
            "refresh_token",
            "id_token",
            "token",
            "key",
            "sig",
            "password",
            "Mcp-Session-Id",
        ] {
            assert!(is_secret_name(name), "{name}");
        }
        for name in [
            "Accept",
            "Content-Type",
            "ETag",
            "X-Request-Id",
            "Idempotency-Key",
            "Sec-WebSocket-Key",
            "Surrogate-Key",
            "X-Next-Page-Token",
            "pageToken",
            "x-ms-continuation-token",
            "max_tokens",
            "monkey",
            "author",
            "WWW-Authenticate",
            "q",
        ] {
            assert!(!is_secret_name(name), "{name}");
        }
    }

    #[test]
    fn urls_lose_their_secrets_and_nothing_else() {
        for (given, expected) in [
            (
                "https://u:p@example.com/a?x=1&api_key=S&y=2#top",
                "https://<redacted>@example.com/a?x=1&api_key=<redacted>&y=2#top",
            ),
            (
                "see https://example.com/?access%5Ftoken=S, or <http://h/?key=S>; rel=next",
                "see https://example.com/?access%5Ftoken=<redacted> or <http://h/?key=<redacted>>; rel=next",
            ),
            ("http://h/cb#access_token=S&state=1", "http://h/cb#access_token=<redacted>&state=1"),
            ("http://h/?token=", "http://h/?token="),
            ("http://h/a@b?page_token=7", "http://h/a@b?page_token=7"),
            ("://", "://"),
            ("no url: key=1", "no url: key=1"),
        ] {
            // The comma after the first one could be part of the value.
            let once = redact_urls(given).into_owned();
            assert_eq!(once, expected);
            assert_eq!(redact_urls(&once), once, "twice");
        }
    }

    #[test]
    fn header_lines_and_cookies_lose_their_values() {
        assert_eq!(
            redact_text("GET / HTTP/1.1\r\nX-Api-Key: S\r\nAccept: a\r\n"),
            "GET / HTTP/1.1\r\nX-Api-Key: <redacted>\r\nAccept: a\r\n"
        );
        assert_eq!(
            redact_text("Authorization: Bearer S"),
            "Authorization: <redacted>"
        );
        assert_eq!(
            redact_response_header(
                "set-cookie",
                "a=S; Expires=Wed, 21 Oct 2026 07:28:00 GMT; Path=/, b=T; HttpOnly"
            ),
            "a=<redacted>; Expires=Wed, 21 Oct 2026 07:28:00 GMT; Path=/, b=<redacted>; HttpOnly"
        );
        assert_eq!(redact_response_header("x-auth-token", "S"), REDACTED);
        assert_eq!(
            redact_response_header("location", "/a?b=1&token=S"),
            "/a?b=1&token=<redacted>"
        );
    }

    #[test]
    fn odd_text_is_taken_without_a_panic() {
        for text in [
            "é://é@é?é=é&key=é",
            "://?key=<redacted>x",
            "a://b?=;;&&==#?",
            "x-key:\n:\n",
        ] {
            let once = redact_text(text).into_owned();
            assert_eq!(redact_text(&once), once, "{text}");
        }
    }
}
