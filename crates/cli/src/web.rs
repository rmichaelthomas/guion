//! The requests the registry and package commands make. They follow no redirect, and go through
//! the proxy the environment names (`HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`).

use guion_http::{Client, Config, Control, Error, Proxies, Request, Response, Url};
use std::fmt;
use std::time::{Duration, Instant};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Web {
    client: Client,
    /// The limit on a whole request, its body included.
    timeout: Duration,
}

/// A status code with its reason phrase, as error messages name it.
#[derive(Clone, Copy)]
pub struct Status(pub u16);

impl Status {
    pub fn is_success(self) -> bool {
        (200..300).contains(&self.0)
    }
}

impl fmt::Display for Status {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason = guion_http::reason_phrase(self.0).unwrap_or("<unknown status code>");
        write!(formatter, "{} {reason}", self.0)
    }
}

/// An answer whose body has not been read yet.
pub struct Answer {
    response: Response<'static>,
}

/// Why a body was not read.
pub enum BodyFailure {
    TooLarge,
    Unreadable,
}

impl fmt::Display for BodyFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            BodyFailure::TooLarge => "the response is larger than the allowed limit",
            BodyFailure::Unreadable => "error decoding response body",
        })
    }
}

fn never() -> bool {
    false
}

impl Web {
    pub fn new(timeout: Duration) -> Result<Web, String> {
        let client = Client::new(Config {
            proxies: Proxies::from_env(),
            connect_timeout: Some(CONNECT_TIMEOUT),
            ..Config::default()
        })
        .map_err(|error| error.to_string())?;
        Ok(Web { client, timeout })
    }

    pub fn send(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: &[u8],
    ) -> Result<Answer, String> {
        // A package URL may carry a token in its query.
        let shown = guion_http::secrets::redact_urls(url);
        let failed = |_| format!("error sending request for url ({shown})");
        let parsed = Url::parse(url).map_err(|_| "builder error".to_owned())?;
        let control = Control {
            deadline: Instant::now() + self.timeout,
            cancelled: &never,
        };
        let request = Request {
            method,
            url: &parsed,
            headers,
            body,
        };
        let response = self.client.send(&request, control).map_err(failed)?;
        if let Some(error) = response.framing_error() {
            return Err(failed(error.clone()));
        }
        Ok(Answer { response })
    }
}

impl Answer {
    pub fn status(&self) -> Status {
        Status(self.response.status())
    }

    pub fn content_length(&self) -> Option<u64> {
        self.response.content_length()
    }

    pub fn body(self, limit: usize) -> Result<Vec<u8>, BodyFailure> {
        self.response.read_body(limit).map_err(|error| match error {
            Error::TooLarge => BodyFailure::TooLarge,
            _ => BodyFailure::Unreadable,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_download_names_no_key() {
        let web = Web::new(Duration::from_secs(5)).unwrap();
        let Err(message) = web.send("GET", "http://127.0.0.1:1/a.tar?token=SECRET&v=1", &[], b"")
        else {
            panic!("nothing listens on port 1");
        };
        assert!(message.contains("v=1"), "{message}");
        assert!(!message.contains("SECRET"), "{message}");
    }
}
