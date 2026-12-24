//! Proxies named by the environment, by the rules curl follows: `HTTP_PROXY`, `HTTPS_PROXY`,
//! `ALL_PROXY` and `NO_PROXY`, in either case. A CGI program (`REQUEST_METHOD` set) uses none.

use crate::{failed, Error, Url};
use std::net::IpAddr;

#[derive(Debug, Clone)]
pub(crate) struct Proxy {
    pub(crate) scheme: String,
    pub(crate) host: String,
    pub(crate) port: u16,
    /// The `Proxy-Authorization` value from the proxy URL's user and password.
    pub(crate) authorization: Option<String>,
}

impl Proxy {
    pub(crate) fn key(&self) -> String {
        format!(
            "{}://{}:{} {}",
            self.scheme,
            self.host,
            self.port,
            self.authorization.as_deref().unwrap_or_default()
        )
    }

    pub(crate) fn usable(&self) -> Result<(), Error> {
        if matches!(self.scheme.as_str(), "http" | "https") {
            Ok(())
        } else {
            Err(failed(format!(
                "{} proxies are not supported; use an http or https proxy",
                self.scheme
            )))
        }
    }

    /// A proxy variable's value; `None` when it does not name one.
    fn parse(value: &str) -> Option<Proxy> {
        let value = value.trim();
        let (scheme, rest) = match value.split_once("://") {
            Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
            None => ("http".to_owned(), value),
        };
        if !matches!(
            scheme.as_str(),
            "http" | "https" | "socks4" | "socks4a" | "socks5" | "socks5h"
        ) {
            return None;
        }
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let (userinfo, address) = match authority.rsplit_once('@') {
            Some((userinfo, address)) => (Some(userinfo), address),
            None => (None, authority),
        };
        // The URL parser reads the host and port; a scheme with no default port keeps any.
        let url = Url::parse(&format!("proxy://{address}")).ok()?;
        let host = url.host_str()?.to_owned();
        let port = url.port().unwrap_or(match scheme.as_str() {
            "http" => 80,
            "https" => 443,
            _ => 1080,
        });
        let authorization = userinfo.map(|userinfo| {
            let (user, password) = userinfo.split_once(':').unwrap_or((userinfo, ""));
            let mut pair = percent_decode(user);
            pair.push(b':');
            pair.extend(percent_decode(password));
            format!("Basic {}", base64(&pair))
        });
        Some(Proxy {
            scheme,
            host,
            port,
            authorization,
        })
    }
}

fn percent_decode(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let pair = bytes
            .get(at + 1..at + 3)
            .filter(|pair| pair.iter().all(u8::is_ascii_hexdigit))
            .and_then(|pair| std::str::from_utf8(pair).ok())
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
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
    out
}

fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let mut group = [0u8; 4];
        group[1..1 + chunk.len()].copy_from_slice(chunk);
        let group = u32::from_be_bytes(group);
        for index in 0..4 {
            out.push(if index <= chunk.len() {
                ALPHABET[(group >> (18 - 6 * index)) as usize & 63] as char
            } else {
                '='
            });
        }
    }
    out
}

/// An address with the number of leading bits that must agree.
#[derive(Debug, Clone)]
struct Network(IpAddr, u32);

impl Network {
    fn parse(text: &str) -> Option<Network> {
        let (address, prefix) = match text.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix)),
            None => (text, None),
        };
        let address: IpAddr = address.parse().ok()?;
        let width = if address.is_ipv4() { 32 } else { 128 };
        let prefix = match prefix {
            Some(prefix) => prefix.parse().ok().filter(|&p| p <= width)?,
            None => width,
        };
        Some(Network(address, prefix))
    }

    fn contains(&self, other: IpAddr) -> bool {
        let (ours, theirs, width) = match (self.0, other) {
            (IpAddr::V4(a), IpAddr::V4(b)) => {
                (u128::from(u32::from(a)), u128::from(u32::from(b)), 32)
            }
            (IpAddr::V6(a), IpAddr::V6(b)) => (u128::from(a), u128::from(b), 128),
            _ => return false,
        };
        (ours ^ theirs)
            .checked_shr(width - self.1)
            .is_none_or(|different| different == 0)
    }
}

/// Which requests go through which proxy.
#[derive(Debug, Clone, Default)]
pub struct Proxies {
    http: Option<Proxy>,
    https: Option<Proxy>,
    no_networks: Vec<Network>,
    no_domains: Vec<String>,
}

impl Proxies {
    pub fn from_env() -> Proxies {
        Proxies::from_variables(|name| std::env::var(name).ok())
    }

    /// As [`Proxies::from_env`], reading each variable through `variable`.
    pub fn from_variables(variable: impl Fn(&str) -> Option<String>) -> Proxies {
        if variable("REQUEST_METHOD").is_some() {
            return Proxies::default();
        }
        let first = |upper: &str, lower: &str| {
            variable(upper)
                .or_else(|| variable(lower))
                .unwrap_or_default()
        };
        let all = Proxy::parse(&first("ALL_PROXY", "all_proxy"));
        let mut proxies = Proxies {
            http: Proxy::parse(&first("HTTP_PROXY", "http_proxy")).or_else(|| all.clone()),
            https: Proxy::parse(&first("HTTPS_PROXY", "https_proxy")).or(all),
            ..Proxies::default()
        };
        for part in first("NO_PROXY", "no_proxy").split(',').map(str::trim) {
            match Network::parse(part) {
                Some(network) => proxies.no_networks.push(network),
                None if !part.is_empty() => proxies.no_domains.push(part.to_ascii_lowercase()),
                None => {}
            }
        }
        proxies
    }

    /// Whether `NO_PROXY` names `host`: an address by address or network, a name by itself or any
    /// domain above it, and `*` for every name.
    fn excluded(&self, host: &str) -> bool {
        let host = host.trim_start_matches('[').trim_end_matches(']');
        if let Ok(address) = host.parse::<IpAddr>() {
            return self.no_networks.iter().any(|n| n.contains(address));
        }
        let host = host.to_ascii_lowercase();
        // A trailing dot names the same host.
        let host = host.strip_suffix('.').unwrap_or(&host);
        self.no_domains.iter().any(|domain| {
            let bare = domain.strip_suffix('.').unwrap_or(domain);
            let bare = bare.strip_prefix('.').unwrap_or(bare);
            domain == "*"
                || host == bare
                || host
                    .strip_suffix(bare)
                    .is_some_and(|above| above.ends_with('.'))
        })
    }

    pub(crate) fn for_url(&self, url: &Url) -> Result<Option<&Proxy>, Error> {
        let proxy = match url.scheme() {
            "http" => self.http.as_ref(),
            "https" => self.https.as_ref(),
            _ => None,
        };
        Ok(proxy.filter(|_| !self.excluded(url.host_str().unwrap_or_default())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proxies(pairs: &[(&str, &str)]) -> Proxies {
        Proxies::from_variables(|name| {
            pairs
                .iter()
                .find(|(have, _)| *have == name)
                .map(|(_, value)| (*value).to_owned())
        })
    }

    fn via(proxies: &Proxies, url: &str) -> Option<String> {
        let url = Url::parse(url).unwrap();
        proxies.for_url(&url).unwrap().map(Proxy::key)
    }

    #[test]
    fn variables_choose_by_scheme_with_all_proxy_behind() {
        let set = proxies(&[
            ("http_proxy", "one:3128"),
            ("ALL_PROXY", "https://u%40x:p@two"),
        ]);
        assert_eq!(via(&set, "http://a/").unwrap(), "http://one:3128 ");
        assert_eq!(
            via(&set, "https://a/").unwrap(),
            "https://two:443 Basic dUB4OnA="
        );
        assert_eq!(
            via(&proxies(&[("HTTP_PROXY", "ftp://x")]), "http://a/"),
            None
        );
        let cgi = proxies(&[("HTTP_PROXY", "x:1"), ("REQUEST_METHOD", "GET")]);
        assert_eq!(via(&cgi, "http://a/"), None);
    }

    #[test]
    fn no_proxy_matches_domains_addresses_and_networks() {
        let set = proxies(&[
            ("HTTP_PROXY", "p:1"),
            ("NO_PROXY", "example.com, .test.org,10.0.0.0/8, ::1"),
        ]);
        for direct in [
            "http://example.com/",
            "http://A.Example.COM/",
            "http://test.org/",
            "http://x.test.org/",
            "http://10.9.8.7/",
            "http://[::1]/",
        ] {
            assert_eq!(via(&set, direct), None, "{direct}");
        }
        for proxied in ["http://notexample.com/", "http://11.0.0.1/", "http://org/"] {
            assert!(via(&set, proxied).is_some(), "{proxied}");
        }
        let every = proxies(&[("HTTP_PROXY", "p:1"), ("no_proxy", "*")]);
        assert_eq!(via(&every, "http://any/"), None);
    }

    #[test]
    fn no_proxy_ignores_a_trailing_dot_and_case_and_takes_ipv6_networks() {
        let set = proxies(&[
            ("HTTPS_PROXY", "p:1"),
            ("NO_PROXY", "Internal.Corp,dotted.example.,fd00::/8"),
        ]);
        for direct in [
            "https://internal.corp./",
            "https://INTERNAL.corp/",
            "https://a.Internal.CORP./",
            "https://dotted.example/",
            "https://x.dotted.example./",
            "https://[fd12::1]/",
        ] {
            assert_eq!(via(&set, direct), None, "{direct}");
        }
        for proxied in ["https://[fe80::1]/", "https://internal.corp.evil./"] {
            assert!(via(&set, proxied).is_some(), "{proxied}");
        }
    }

    #[test]
    fn base64_pads() {
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(
            base64(b"Aladdin:open sesame"),
            "QWxhZGRpbjpvcGVuIHNlc2FtZQ=="
        );
    }
}
