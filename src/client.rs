use std::fmt::{self, Write as _};
use std::io;
use std::thread;
use std::time::Duration;

use serde_json::Value;
use ureq::Agent;
use ureq::http::Uri;
use ureq::tls::{RootCerts, TlsConfig};

use crate::error::Error;
use crate::model::{self, Account, Transaction, TransactionFilter};

/// Up's API, as Up publishes it.
pub const UP_API: &str = "https://api.up.com.au/api/v1";

const USER_AGENT: &str = concat!("up-banking/", env!("CARGO_PKG_VERSION"));
const READ_LIMIT: u64 = 64 << 20;
const MAX_RETRY_AFTER: f64 = 30.0;
const MAX_PAGE_SIZE: u32 = 100;

/// A personal access token, made in the Up app.
///
/// Its `Debug` output never shows it.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    /// Checks a token: printable ASCII characters alone, with no space, as
    /// Up makes them.
    pub fn new(token: impl Into<String>) -> Result<Token, InvalidToken> {
        let token = token.into();
        if !token.is_empty() && token.bytes().all(|b| b.is_ascii_graphic()) {
            Ok(Token(token))
        } else {
            Err(InvalidToken)
        }
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(..)")
    }
}

/// A token that is empty, or holds a character Up's tokens never do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidToken;

impl fmt::Display for InvalidToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a token is printable ASCII characters alone, with no space")
    }
}

impl std::error::Error for InvalidToken {}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Origin {
    secure: bool,
    host: String,
    port: u16,
}

impl Origin {
    fn of(uri: &Uri) -> Option<Origin> {
        let secure = match uri.scheme_str()? {
            s if s.eq_ignore_ascii_case("https") => true,
            s if s.eq_ignore_ascii_case("http") => false,
            _ => return None,
        };
        let authority = uri.authority()?;
        if authority.as_str().contains('@') || authority.host().is_empty() {
            return None;
        }
        Some(Origin {
            secure,
            host: authority.host().to_ascii_lowercase(),
            port: authority
                .port_u16()
                .unwrap_or(if secure { 443 } else { 80 }),
        })
    }

    /// The host as a URL's `host` names it: with its port when that is not
    /// the scheme's own.
    fn label(&self) -> String {
        if self.port == if self.secure { 443 } else { 80 } {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

/// Where the API is: Up's own, or a stand-in on this machine's loopback for
/// tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BaseUrl {
    url: String,
    origin: Origin,
}

impl BaseUrl {
    /// Checks a base URL, which the token is sent to: https to any host, or
    /// http to 127.0.0.1 on a port given, where a test's stand-in listens.
    /// Trailing slashes are dropped. A query or credentials are refused.
    pub fn parse(url: &str) -> Result<BaseUrl, InvalidBaseUrl> {
        let url = url.trim_end_matches('/');
        let uri = Uri::try_from(url).map_err(|_| InvalidBaseUrl)?;
        let origin = Origin::of(&uri).ok_or(InvalidBaseUrl)?;
        let loopback = origin.host == "127.0.0.1" && uri.port_u16().is_some();
        if uri.query().is_some() || !(origin.secure || loopback) {
            return Err(InvalidBaseUrl);
        }
        Ok(BaseUrl {
            url: url.to_owned(),
            origin,
        })
    }

    /// The base, without a trailing slash.
    pub fn as_str(&self) -> &str {
        &self.url
    }
}

impl Default for BaseUrl {
    fn default() -> Self {
        BaseUrl::parse(UP_API).expect("Up's own base URL is valid")
    }
}

impl fmt::Display for BaseUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.url)
    }
}

/// A base URL that is neither https nor this machine's loopback, or that
/// carries a query or credentials.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidBaseUrl;

impl fmt::Display for InvalidBaseUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "a base URL is https, or http to 127.0.0.1 with a port, with no query or credentials",
        )
    }
}

impl std::error::Error for InvalidBaseUrl {}

/// Settings for a [`Client`], from [`Client::builder`].
#[derive(Clone, Debug)]
pub struct ClientBuilder {
    token: Token,
    base: BaseUrl,
    timeout: Duration,
    tries: u32,
    retry_delay: Duration,
    page_size: u32,
    max_pages: u32,
}

impl ClientBuilder {
    /// The API's base URL. Up's own by default.
    pub fn base_url(mut self, base: BaseUrl) -> Self {
        self.base = base;
        self
    }

    /// How long one request may take, from connecting to reading the whole
    /// answer. 30 seconds by default.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// How often a request is tried when Up does not answer, asks the client
    /// to slow down (429) or fails on its side (5xx). 3 by default, and
    /// never fewer than 1.
    pub fn tries(mut self, tries: u32) -> Self {
        self.tries = tries.max(1);
        self
    }

    /// The wait after a failed try, multiplied by the tries so far, unless
    /// Up's `Retry-After` asks for a wait of its own, which is kept to 30
    /// seconds. 1 second by default.
    pub fn retry_delay(mut self, delay: Duration) -> Self {
        self.retry_delay = delay;
        self
    }

    /// How many items one page of a listing holds, from 1 to 100, Up's
    /// largest. 100 by default.
    pub fn page_size(mut self, size: u32) -> Self {
        self.page_size = size.clamp(1, MAX_PAGE_SIZE);
        self
    }

    /// How many pages of one listing are read before the listing fails, a
    /// guard against a next link that never ends. 200 by default, and never
    /// fewer than 1.
    pub fn max_pages(mut self, pages: u32) -> Self {
        self.max_pages = pages.max(1);
        self
    }

    /// The client. It sends requests to the base URL's origin alone: a next
    /// link to another origin is refused and a redirect is never followed.
    /// Proxy variables in the environment are ignored, and Mozilla's roots,
    /// built in, verify Up's certificate.
    pub fn build(self) -> Client {
        let tls = TlsConfig::builder().root_certs(RootCerts::WebPki).build();
        let config = Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .proxy(None)
            .timeout_global(Some(self.timeout))
            .user_agent(USER_AGENT)
            .accept("application/json")
            .tls_config(tls)
            .build();
        Client {
            agent: Agent::new_with_config(config),
            bearer: format!("Bearer {}", self.token.0),
            base: self.base,
            tries: self.tries,
            retry_delay: self.retry_delay,
            page_size: self.page_size,
            max_pages: self.max_pages,
        }
    }
}

/// A blocking client for Up's API, for one token.
///
/// It reads with GET requests alone, and checks every field it returns
/// against Up's published API: a field that differs fails the request,
/// naming its path.
#[derive(Clone)]
pub struct Client {
    agent: Agent,
    bearer: String,
    base: BaseUrl,
    tries: u32,
    retry_delay: Duration,
    page_size: u32,
    max_pages: u32,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("base", &self.base.url)
            .field("tries", &self.tries)
            .field("retry_delay", &self.retry_delay)
            .field("page_size", &self.page_size)
            .field("max_pages", &self.max_pages)
            .finish_non_exhaustive()
    }
}

impl Client {
    /// A client for Up's own API, with the default settings.
    pub fn new(token: Token) -> Client {
        Client::builder(token).build()
    }

    /// Settings for a client, starting from the defaults.
    pub fn builder(token: Token) -> ClientBuilder {
        ClientBuilder {
            token,
            base: BaseUrl::default(),
            timeout: Duration::from_secs(30),
            tries: 3,
            retry_delay: Duration::from_secs(1),
            page_size: MAX_PAGE_SIZE,
            max_pages: 200,
        }
    }

    /// Every account the token sees, joint ones such as 2Up among them.
    pub fn accounts(&self) -> Result<Vec<Account>, Error> {
        self.list("/accounts", &[])?
            .iter()
            .enumerate()
            .map(|(i, a)| model::read_account(a, i))
            .collect()
    }

    /// An account's transactions that the filter lets through, newest first,
    /// as Up lists them.
    pub fn transactions(
        &self,
        account_id: &str,
        filter: &TransactionFilter,
    ) -> Result<Vec<Transaction>, Error> {
        let path = format!("/accounts/{}/transactions", component(account_id));
        let mut query = Vec::new();
        if let Some(status) = filter.status {
            query.push(("filter[status]", status.as_str()));
        }
        if let Some(since) = &filter.since {
            query.push(("filter[since]", since.as_str()));
        }
        let mut kept = Vec::new();
        for (i, item) in self.list(&path, &query)?.iter().enumerate() {
            let t = model::read_transaction(item, i)?;
            if filter.status.is_none_or(|s| s == t.status) {
                kept.push(t);
            }
        }
        Ok(kept)
    }

    /// Every item of a listing, following each page's next link.
    fn list(&self, path: &str, query: &[(&str, &str)]) -> Result<Vec<Value>, Error> {
        let size = self.page_size.to_string();
        let mut params = vec![("page[size]", size.as_str())];
        params.extend_from_slice(query);
        let first = format!("{}{path}?{}", self.base.url, form(&params));
        let mut uri = Uri::try_from(first).expect("a checked base and encoded parts make a URL");
        let mut items = Vec::new();
        for _ in 0..self.max_pages {
            let mut body = self.get(&uri)?;
            let Some(Value::Array(data)) = body.get_mut("data").map(Value::take) else {
                return Err(Error::unexpected(format!("{path}: data")));
            };
            let next = match body.get("links").and_then(|l| l.get("next")) {
                Some(Value::Null) => None,
                Some(Value::String(next)) => Some(next),
                _ => return Err(Error::unexpected(format!("{path}: links.next"))),
            };
            items.extend(data);
            let Some(next) = next else {
                return Ok(items);
            };
            uri = Uri::try_from(next.as_str())
                .ok()
                .filter(|u| Origin::of(u).is_some())
                .ok_or_else(|| Error::unexpected(format!("{path}: links.next")))?;
        }
        Err(Error::too_many_pages(path, self.max_pages))
    }

    /// One answer, as JSON, tried again while Up does not answer, asks the
    /// client to slow down or fails on its side.
    fn get(&self, uri: &Uri) -> Result<Value, Error> {
        match Origin::of(uri) {
            Some(origin) if origin == self.base.origin => {}
            other => {
                return Err(Error::off_host(
                    &other.map(|o| o.label()).unwrap_or_default(),
                ));
            }
        }
        let mut last = None;
        for attempt in 1..=self.tries {
            let mut wait = self.retry_delay * attempt;
            match self
                .agent
                .get(uri)
                .header("authorization", &self.bearer)
                .call()
            {
                Err(e) => last = Some(unreachable(e)),
                Ok(mut response) => {
                    let status = response.status().as_u16();
                    if response.status().is_success() {
                        match response
                            .body_mut()
                            .with_config()
                            .limit(READ_LIMIT)
                            .read_to_vec()
                        {
                            Ok(body) => {
                                return serde_json::from_slice(&body)
                                    .map_err(|_| Error::not_json(uri.path()));
                            }
                            Err(ureq::Error::BodyExceedsLimit(_)) => {
                                return Err(Error::too_large(uri.path(), READ_LIMIT));
                            }
                            Err(e) => last = Some(unreachable(e)),
                        }
                    } else if status == 401 {
                        return Err(Error::token_refused());
                    } else if status != 429 && status < 500 {
                        return Err(Error::status_of(status));
                    } else {
                        last = Some(Error::status_of(status));
                        wait = retry_after(&response).unwrap_or(wait);
                    }
                }
            }
            if attempt < self.tries {
                thread::sleep(wait);
            }
        }
        Err(last.expect("at least one try was made"))
    }
}

/// Up's own wait, from a numeric `Retry-After`, kept to 30 seconds.
fn retry_after(response: &ureq::http::Response<ureq::Body>) -> Option<Duration> {
    let seconds: f64 = response
        .headers()
        .get("retry-after")?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()?;
    (seconds.is_finite() && seconds > 0.0)
        .then(|| Duration::from_secs_f64(seconds.min(MAX_RETRY_AFTER)))
}

/// A failure to reach Up, named by its errno where the system gives one.
fn unreachable(e: ureq::Error) -> Error {
    let reason = match &e {
        ureq::Error::Io(io) => match io.kind() {
            io::ErrorKind::ConnectionRefused => "ECONNREFUSED".into(),
            io::ErrorKind::ConnectionReset => "ECONNRESET".into(),
            io::ErrorKind::ConnectionAborted => "ECONNABORTED".into(),
            io::ErrorKind::TimedOut => "ETIMEDOUT".into(),
            io::ErrorKind::HostUnreachable => "EHOSTUNREACH".into(),
            io::ErrorKind::NetworkUnreachable => "ENETUNREACH".into(),
            io::ErrorKind::AddrNotAvailable => "EADDRNOTAVAIL".into(),
            io::ErrorKind::BrokenPipe => "EPIPE".into(),
            io::ErrorKind::UnexpectedEof => "the connection closed early".into(),
            _ => io.to_string(),
        },
        ureq::Error::Timeout(_) => "timed out".into(),
        ureq::Error::HostNotFound => "ENOTFOUND".into(),
        ureq::Error::ConnectionFailed => "the connection failed".into(),
        ureq::Error::Tls(m) => format!("TLS: {m}"),
        ureq::Error::Rustls(r) => format!("TLS: {r}"),
        ureq::Error::Protocol(p) => format!("HTTP: {p}"),
        other => other.to_string(),
    };
    Error::unreachable(&reason, e)
}

/// A path segment, encoded as JavaScript's `encodeURIComponent` encodes it.
fn component(s: &str) -> String {
    encode(s, |b| {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            )
    })
}

/// A query, encoded as a form is, as `URLSearchParams` encodes it.
fn form(params: &[(&str, &str)]) -> String {
    let field = |s: &str| {
        encode(s, |b| {
            b.is_ascii_alphanumeric() || matches!(b, b'*' | b'-' | b'.' | b'_' | b' ')
        })
        .replace(' ', "+")
    };
    params
        .iter()
        .map(|(k, v)| format!("{}={}", field(k), field(v)))
        .collect::<Vec<_>>()
        .join("&")
}

fn encode(s: &str, keep: impl Fn(u8) -> bool) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if keep(b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_printable_ascii_and_never_shown() {
        assert!(Token::new("up:yeah:abc123").is_ok());
        for bad in ["", "up:yeah:abc def", "up:yeah:abc\n", "up:yeah:é"] {
            assert_eq!(Token::new(bad), Err(InvalidToken), "{bad:?}");
        }
        let token = Token::new("up:yeah:secret").unwrap();
        assert_eq!(format!("{token:?}"), "Token(..)");
        let client = Client::new(token);
        assert!(!format!("{client:?}").contains("secret"));
    }

    #[test]
    fn base_urls_are_https_or_the_loopback() {
        assert_eq!(BaseUrl::default().as_str(), UP_API);
        assert_eq!(
            BaseUrl::parse("https://api.up.com.au/api/v1//")
                .unwrap()
                .as_str(),
            UP_API
        );
        assert!(BaseUrl::parse("http://127.0.0.1:8080/api/v1").is_ok());
        assert!(BaseUrl::parse("http://127.0.0.1:8080").is_ok());
        for bad in [
            "http://api.up.com.au/api/v1",
            "http://127.0.0.1/api/v1",
            "http://localhost:8080/api/v1",
            "https://api.up.com.au/api/v1?x=1",
            "https://user:pass@api.up.com.au/api/v1",
            "https://api.up.com.au/api v1",
            "ftp://api.up.com.au/api/v1",
            "api.up.com.au/api/v1",
            "https://",
            "",
        ] {
            assert_eq!(BaseUrl::parse(bad), Err(InvalidBaseUrl), "{bad}");
        }
    }

    #[test]
    fn queries_and_paths_are_encoded_as_javascript_does() {
        assert_eq!(
            form(&[
                ("page[size]", "100"),
                ("filter[since]", "2026-12-01T00:00:00.000Z")
            ]),
            "page%5Bsize%5D=100&filter%5Bsince%5D=2026-12-01T00%3A00%3A00.000Z"
        );
        assert_eq!(form(&[("a b", "c+d~")]), "a+b=c%2Bd%7E");
        assert_eq!(component("a/b c~(x)é"), "a%2Fb%20c~(x)%C3%A9");
    }

    #[test]
    fn hosts_are_named_as_a_url_names_them() {
        let label = |u: &str| Origin::of(&Uri::try_from(u).unwrap()).unwrap().label();
        assert_eq!(label("https://API.up.com.au:443/x"), "api.up.com.au");
        assert_eq!(label("https://api.up.com.au:8443/x"), "api.up.com.au:8443");
        assert_eq!(label("http://up.example:8080/x"), "up.example:8080");
        assert_eq!(label("http://up.example/x"), "up.example");
    }
}
