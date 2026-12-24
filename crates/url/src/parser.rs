//! The standard's basic URL parser, as the state machine it describes.

use crate::percent::{push_encoded, Set};
use crate::{default_port, host, is_special, ParseError, Path, Url};

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    SchemeStart,
    Scheme,
    NoScheme,
    SpecialRelativeOrAuthority,
    PathOrAuthority,
    Relative,
    RelativeSlash,
    SpecialAuthoritySlashes,
    SpecialAuthorityIgnoreSlashes,
    Authority,
    Host,
    Port,
    File,
    FileSlash,
    FileHost,
    PathStart,
    Path,
    OpaquePath,
    Query,
    Fragment,
}

fn is_drive_letter(text: &[char]) -> bool {
    text.len() == 2 && text[0].is_ascii_alphabetic() && matches!(text[1], ':' | '|')
}

fn starts_with_drive_letter(text: &[char]) -> bool {
    text.len() >= 2
        && is_drive_letter(&text[..2])
        && matches!(text.get(2), None | Some('/' | '\\' | '?' | '#'))
}

fn is_normalized_drive_letter(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn is_single_dot(segment: &str) -> bool {
    segment == "." || segment.eq_ignore_ascii_case("%2e")
}

fn is_double_dot(segment: &str) -> bool {
    segment == ".."
        || [".%2e", "%2e.", "%2e%2e"]
            .iter()
            .any(|form| segment.eq_ignore_ascii_case(form))
}

fn segments(url: &mut Url) -> &mut Vec<String> {
    if let Path::Opaque(_) = url.path {
        url.path = Path::Segments(Vec::new());
    }
    match &mut url.path {
        Path::Segments(segments) => segments,
        Path::Opaque(_) => unreachable!("replaced above"),
    }
}

fn shorten(url: &mut Url) {
    let file = url.scheme == "file";
    let path = segments(url);
    if file && path.len() == 1 && is_normalized_drive_letter(&path[0]) {
        return;
    }
    path.pop();
}

fn copy_authority(url: &mut Url, base: &Url) {
    url.username.clone_from(&base.username);
    url.password.clone_from(&base.password);
    url.host.clone_from(&base.host);
    url.port = base.port;
}

pub(crate) fn parse(input: &str, base: Option<&Url>) -> Result<Url, ParseError> {
    let input: Vec<char> = input
        .trim_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let mut url = Url {
        scheme: String::new(),
        username: String::new(),
        password: String::new(),
        host: None,
        port: None,
        path: Path::Segments(Vec::new()),
        query: None,
        fragment: None,
    };
    let mut state = State::SchemeStart;
    // The text being collected; `start` is where the authority began.
    let mut buffer = String::new();
    let mut start = 0usize;
    let mut at_sign = false;
    let mut brackets = false;
    let mut password_seen = false;
    let mut pointer = 0usize;

    loop {
        let c = input.get(pointer).copied();
        let next = input.get(pointer + 1).copied();
        let special = is_special(&url.scheme);
        let slash = c == Some('/') || (special && c == Some('\\'));
        // What ends an authority, host or port.
        let ends = matches!(c, None | Some('?' | '#')) || slash;
        match state {
            State::SchemeStart => match c {
                Some(c) if c.is_ascii_alphabetic() => {
                    buffer.push(c.to_ascii_lowercase());
                    state = State::Scheme;
                }
                _ => {
                    state = State::NoScheme;
                    continue;
                }
            },
            State::Scheme => match c {
                Some(c) if c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.') => {
                    buffer.push(c.to_ascii_lowercase());
                }
                Some(':') => {
                    url.scheme = std::mem::take(&mut buffer);
                    if url.scheme == "file" {
                        state = State::File;
                    } else if is_special(&url.scheme)
                        && base.is_some_and(|base| base.scheme == url.scheme)
                    {
                        state = State::SpecialRelativeOrAuthority;
                    } else if is_special(&url.scheme) {
                        state = State::SpecialAuthoritySlashes;
                    } else if next == Some('/') {
                        state = State::PathOrAuthority;
                        pointer += 1;
                    } else {
                        url.path = Path::Opaque(String::new());
                        state = State::OpaquePath;
                    }
                }
                _ => {
                    buffer.clear();
                    state = State::NoScheme;
                    pointer = 0;
                    continue;
                }
            },
            State::NoScheme => {
                let base = base.ok_or(ParseError::RelativeUrlWithoutBase)?;
                if let Path::Opaque(_) = base.path {
                    if c != Some('#') {
                        return Err(ParseError::RelativeUrlWithOpaqueBase);
                    }
                    url.scheme.clone_from(&base.scheme);
                    url.path = base.path.clone();
                    url.query.clone_from(&base.query);
                    url.fragment = Some(String::new());
                    state = State::Fragment;
                } else {
                    state = if base.scheme == "file" {
                        State::File
                    } else {
                        State::Relative
                    };
                    continue;
                }
            }
            State::SpecialRelativeOrAuthority => {
                if c == Some('/') && next == Some('/') {
                    state = State::SpecialAuthorityIgnoreSlashes;
                    pointer += 1;
                } else {
                    state = State::Relative;
                    continue;
                }
            }
            State::PathOrAuthority => {
                if c == Some('/') {
                    state = State::Authority;
                    start = pointer + 1;
                } else {
                    state = State::Path;
                    continue;
                }
            }
            State::Relative => {
                let base = base.ok_or(ParseError::RelativeUrlWithoutBase)?;
                url.scheme.clone_from(&base.scheme);
                if c == Some('/') || (is_special(&url.scheme) && c == Some('\\')) {
                    state = State::RelativeSlash;
                } else {
                    copy_authority(&mut url, base);
                    url.path = base.path.clone();
                    url.query.clone_from(&base.query);
                    match c {
                        Some('?') => {
                            url.query = Some(String::new());
                            state = State::Query;
                        }
                        Some('#') => {
                            url.fragment = Some(String::new());
                            state = State::Fragment;
                        }
                        Some(_) => {
                            url.query = None;
                            shorten(&mut url);
                            state = State::Path;
                            continue;
                        }
                        None => {}
                    }
                }
            }
            State::RelativeSlash => {
                if special && matches!(c, Some('/' | '\\')) {
                    state = State::SpecialAuthorityIgnoreSlashes;
                } else if c == Some('/') {
                    state = State::Authority;
                    start = pointer + 1;
                } else {
                    if let Some(base) = base {
                        copy_authority(&mut url, base);
                    }
                    state = State::Path;
                    continue;
                }
            }
            State::SpecialAuthoritySlashes => {
                state = State::SpecialAuthorityIgnoreSlashes;
                if c == Some('/') && next == Some('/') {
                    pointer += 1;
                } else {
                    continue;
                }
            }
            State::SpecialAuthorityIgnoreSlashes => {
                if !matches!(c, Some('/' | '\\')) {
                    state = State::Authority;
                    start = pointer;
                    continue;
                }
            }
            State::Authority => {
                if c == Some('@') {
                    if at_sign {
                        buffer.insert_str(0, "%40");
                    }
                    at_sign = true;
                    for c in buffer.chars() {
                        if c == ':' && !password_seen {
                            password_seen = true;
                            continue;
                        }
                        let target = if password_seen {
                            &mut url.password
                        } else {
                            &mut url.username
                        };
                        push_encoded(target, c, Set::Userinfo);
                    }
                    buffer.clear();
                    start = pointer + 1;
                } else if ends {
                    if at_sign && buffer.is_empty() {
                        return Err(ParseError::EmptyHost);
                    }
                    // Read the host again, from after the last `@`.
                    buffer.clear();
                    pointer = start;
                    state = State::Host;
                    continue;
                } else if let Some(c) = c {
                    buffer.push(c);
                }
            }
            State::Host => {
                if c == Some(':') && !brackets {
                    if buffer.is_empty() {
                        return Err(ParseError::EmptyHost);
                    }
                    url.host = Some(host::parse(&buffer, special)?);
                    buffer.clear();
                    state = State::Port;
                } else if ends {
                    if special && buffer.is_empty() {
                        return Err(ParseError::EmptyHost);
                    }
                    url.host = Some(host::parse(&buffer, special)?);
                    buffer.clear();
                    state = State::PathStart;
                    continue;
                } else if let Some(c) = c {
                    brackets = match c {
                        '[' => true,
                        ']' => false,
                        _ => brackets,
                    };
                    buffer.push(c);
                }
            }
            State::Port => match c {
                Some(c) if c.is_ascii_digit() => buffer.push(c),
                _ if ends => {
                    if !buffer.is_empty() {
                        let port: u16 = buffer.parse().map_err(|_| ParseError::InvalidPort)?;
                        url.port = Some(port).filter(|&p| default_port(&url.scheme) != Some(p));
                        buffer.clear();
                    }
                    state = State::PathStart;
                    continue;
                }
                _ => return Err(ParseError::InvalidPort),
            },
            State::File => {
                url.scheme = "file".to_owned();
                url.host = Some(String::new());
                if matches!(c, Some('/' | '\\')) {
                    state = State::FileSlash;
                } else if let Some(base) = base.filter(|base| base.scheme == "file") {
                    url.host.clone_from(&base.host);
                    url.path = base.path.clone();
                    url.query.clone_from(&base.query);
                    match c {
                        Some('?') => {
                            url.query = Some(String::new());
                            state = State::Query;
                        }
                        Some('#') => {
                            url.fragment = Some(String::new());
                            state = State::Fragment;
                        }
                        Some(_) => {
                            url.query = None;
                            if starts_with_drive_letter(&input[pointer..]) {
                                url.path = Path::Segments(Vec::new());
                            } else {
                                shorten(&mut url);
                            }
                            state = State::Path;
                            continue;
                        }
                        None => {}
                    }
                } else {
                    state = State::Path;
                    continue;
                }
            }
            State::FileSlash => {
                if matches!(c, Some('/' | '\\')) {
                    state = State::FileHost;
                } else {
                    if let Some(base) = base.filter(|base| base.scheme == "file") {
                        url.host.clone_from(&base.host);
                        let rest = input.get(pointer..).unwrap_or_default();
                        if let Path::Segments(path) = &base.path {
                            if !starts_with_drive_letter(rest) {
                                if let Some(first) =
                                    path.first().filter(|s| is_normalized_drive_letter(s))
                                {
                                    segments(&mut url).push(first.clone());
                                }
                            }
                        }
                    }
                    state = State::Path;
                    continue;
                }
            }
            State::FileHost => {
                if matches!(c, None | Some('/' | '\\' | '?' | '#')) {
                    let letters: Vec<char> = buffer.chars().take(3).collect();
                    if is_drive_letter(&letters) {
                        // A drive letter is a path segment; the path state takes the buffer on.
                        state = State::Path;
                    } else {
                        if !buffer.is_empty() {
                            let parsed = host::parse(&buffer, true)?;
                            url.host = Some(if parsed == "localhost" {
                                String::new()
                            } else {
                                parsed
                            });
                            buffer.clear();
                        }
                        state = State::PathStart;
                    }
                    continue;
                } else if let Some(c) = c {
                    buffer.push(c);
                }
            }
            State::PathStart => {
                if special {
                    state = State::Path;
                    if !matches!(c, Some('/' | '\\')) {
                        continue;
                    }
                } else {
                    match c {
                        Some('?') => {
                            url.query = Some(String::new());
                            state = State::Query;
                        }
                        Some('#') => {
                            url.fragment = Some(String::new());
                            state = State::Fragment;
                        }
                        Some(c) => {
                            state = State::Path;
                            if c != '/' {
                                continue;
                            }
                        }
                        None => {}
                    }
                }
            }
            State::Path => {
                if ends {
                    if is_double_dot(&buffer) {
                        shorten(&mut url);
                        if !slash {
                            segments(&mut url).push(String::new());
                        }
                    } else if is_single_dot(&buffer) {
                        if !slash {
                            segments(&mut url).push(String::new());
                        }
                    } else {
                        let file = url.scheme == "file";
                        let path = segments(&mut url);
                        let letters: Vec<char> = buffer.chars().take(3).collect();
                        if file && path.is_empty() && is_drive_letter(&letters) {
                            buffer = format!("{}:", letters[0]);
                        }
                        path.push(std::mem::take(&mut buffer));
                    }
                    buffer.clear();
                    match c {
                        Some('?') => {
                            url.query = Some(String::new());
                            state = State::Query;
                        }
                        Some('#') => {
                            url.fragment = Some(String::new());
                            state = State::Fragment;
                        }
                        _ => {}
                    }
                } else if let Some(c) = c {
                    push_encoded(&mut buffer, c, Set::Path);
                }
            }
            State::OpaquePath => match c {
                Some('?') => {
                    url.query = Some(String::new());
                    state = State::Query;
                }
                Some('#') => {
                    url.fragment = Some(String::new());
                    state = State::Fragment;
                }
                Some(c) => {
                    if let Path::Opaque(path) = &mut url.path {
                        // A space before the query or fragment is kept visible.
                        if c == ' ' && matches!(next, Some('?' | '#')) {
                            path.push_str("%20");
                        } else {
                            push_encoded(path, c, Set::C0Control);
                        }
                    }
                }
                None => {}
            },
            State::Query => match c {
                Some('#') => {
                    url.fragment = Some(String::new());
                    state = State::Fragment;
                }
                Some(c) => {
                    let set = if special {
                        Set::SpecialQuery
                    } else {
                        Set::Query
                    };
                    if let Some(query) = &mut url.query {
                        push_encoded(query, c, set);
                    }
                }
                None => {}
            },
            State::Fragment => {
                if let (Some(c), Some(fragment)) = (c, &mut url.fragment) {
                    push_encoded(fragment, c, Set::Fragment);
                }
            }
        }
        if pointer >= input.len() {
            return Ok(url);
        }
        pointer += 1;
    }
}
