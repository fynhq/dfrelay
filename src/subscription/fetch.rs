use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use reqwest::Client;
use url::Host;

use super::SubscriptionUserinfo;

pub const DEFAULT_USER_AGENT: &str = "clash.meta";
pub const DEFAULT_MAX_BYTES: usize = 10 * 1024 * 1024;
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_REDIRECTS: usize = 5;
const MAX_RETRY_AFTER_SECS: u64 = 24 * 60 * 60;
const MAX_USERINFO_BYTES: usize = 1024;
const MAX_USERINFO_DIGITS: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyFallback {
    pub port: u16,
    pub auth: Option<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct FetchOptions {
    pub user_agent: String,
    pub timeout: Duration,
    pub max_bytes: usize,
    pub proxy_fallback: Option<ProxyFallback>,
}

impl Default for FetchOptions {
    fn default() -> Self {
        Self {
            user_agent: DEFAULT_USER_AGENT.to_string(),
            timeout: Duration::from_secs(30),
            max_bytes: DEFAULT_MAX_BYTES,
            proxy_fallback: None,
        }
    }
}

#[derive(Debug)]
pub struct FetchResult {
    pub body: String,
    pub userinfo: Option<SubscriptionUserinfo>,
    pub via_proxy: bool,
}

#[derive(Debug)]
struct FetchedPayload {
    body: String,
    userinfo: Option<SubscriptionUserinfo>,
}

#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    #[error("invalid subscription URL")]
    InvalidUrl,
    #[error("HTTP {status}")]
    Http {
        status: u16,
        retry_after_secs: Option<u64>,
    },
    #[error("subscription body is too large")]
    TooLarge,
    #[error("subscription body is empty")]
    Empty,
    #[error("DNS resolution failed: {0}")]
    Resolve(String),
    #[error("request timed out")]
    Timeout,
    #[error("redirect to a non-public address is not allowed")]
    BlockedRedirect,
    #[error("redirect to a non-HTTPS URL is not allowed")]
    InsecureRedirect,
    #[error("request failed: {0}")]
    Request(#[from] reqwest::Error),
    #[error("direct request failed ({direct}); retry via local proxy failed ({proxy})")]
    Fallback { direct: String, proxy: String },
}

impl FetchError {
    pub fn retry_after_secs(&self) -> Option<u64> {
        match self {
            Self::Http {
                retry_after_secs, ..
            } => *retry_after_secs,
            _ => None,
        }
    }

    fn allows_proxy_fallback(&self) -> bool {
        matches!(self, Self::Request(_) | Self::Resolve(_) | Self::Timeout)
    }
}

fn redirect_scheme_allowed(current_scheme: &str, next_scheme: &str) -> bool {
    match next_scheme {
        "https" => true,
        "http" => current_scheme == "http",
        _ => false,
    }
}

pub async fn fetch_subscription(
    url: &str,
    options: &FetchOptions,
) -> Result<FetchResult, FetchError> {
    match fetch_attempt(url, options, false).await {
        Ok(fetched) => Ok(FetchResult {
            body: fetched.body,
            userinfo: fetched.userinfo,
            via_proxy: false,
        }),
        Err(err) if err.allows_proxy_fallback() && options.proxy_fallback.is_some() => {
            match fetch_attempt(url, options, true).await {
                Ok(fetched) => Ok(FetchResult {
                    body: fetched.body,
                    userinfo: fetched.userinfo,
                    via_proxy: true,
                }),
                Err(proxy_err) => Err(FetchError::Fallback {
                    direct: err.to_string(),
                    proxy: proxy_err.to_string(),
                }),
            }
        }
        Err(err) => Err(err),
    }
}

async fn fetch_attempt(
    url: &str,
    options: &FetchOptions,
    via_proxy: bool,
) -> Result<FetchedPayload, FetchError> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(FetchError::InvalidUrl);
    }
    let mut current = url::Url::parse(url).map_err(|_| FetchError::InvalidUrl)?;
    let deadline = tokio::time::Instant::now() + options.timeout;

    // SECURITY: resolve once and pin IPs; validate every redirect hop against private ranges (SSRF/DNS rebinding).
    // Through the local proxy the proxy resolves names, so only literal IP targets can be checked locally.
    for hop in 0..=MAX_REDIRECTS {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(FetchError::Timeout);
        }
        if !matches!(current.scheme(), "http" | "https") {
            return Err(FetchError::InvalidUrl);
        }
        let host = current.host().ok_or(FetchError::InvalidUrl)?;
        let port = current
            .port_or_known_default()
            .ok_or(FetchError::InvalidUrl)?;
        let addrs = match &host {
            Host::Ipv4(ip) => vec![SocketAddr::new(IpAddr::V4(*ip), port)],
            Host::Ipv6(ip) => vec![SocketAddr::new(IpAddr::V6(*ip), port)],
            Host::Domain(domain) => {
                if via_proxy {
                    Vec::new()
                } else {
                    resolve_host(domain, port, remaining).await?
                }
            }
        };
        if hop > 0 && addrs.iter().any(|addr| is_blocked_target(&addr.ip())) {
            return Err(FetchError::BlockedRedirect);
        }
        let response = fetch_hop(&current, options, host, &addrs, via_proxy, remaining).await?;
        if response.status().is_redirection() {
            let retry_after_secs = retry_after_secs(response.headers());
            if hop == MAX_REDIRECTS {
                return Err(FetchError::Http {
                    status: response.status().as_u16(),
                    retry_after_secs,
                });
            }
            let Some(location) = response.headers().get(reqwest::header::LOCATION) else {
                return Err(FetchError::Http {
                    status: response.status().as_u16(),
                    retry_after_secs,
                });
            };
            let target = current
                .join(location.to_str().map_err(|_| FetchError::InvalidUrl)?)
                .map_err(|_| FetchError::InvalidUrl)?;
            if !redirect_scheme_allowed(current.scheme(), target.scheme()) {
                return if target.scheme() == "http" && current.scheme() == "https" {
                    Err(FetchError::InsecureRedirect)
                } else {
                    Err(FetchError::InvalidUrl)
                };
            }
            current = target;
            continue;
        }
        let status = response.status();
        if !status.is_success() {
            return Err(FetchError::Http {
                status: status.as_u16(),
                retry_after_secs: retry_after_secs(response.headers()),
            });
        }
        let userinfo = parse_userinfo(response.headers());
        let body = read_body(response, options).await?;
        return Ok(FetchedPayload { body, userinfo });
    }
    Err(FetchError::InvalidUrl)
}

fn parse_userinfo(headers: &reqwest::header::HeaderMap) -> Option<SubscriptionUserinfo> {
    headers
        .get_all("subscription-userinfo")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find_map(parse_userinfo_value)
}

fn parse_userinfo_value(raw: &str) -> Option<SubscriptionUserinfo> {
    if raw.len() > MAX_USERINFO_BYTES {
        return None;
    }
    let mut info = SubscriptionUserinfo::default();
    let mut found = false;
    for part in raw.split(';') {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() || value.len() > MAX_USERINFO_DIGITS {
            continue;
        }
        let Ok(value) = value.parse::<u64>() else {
            continue;
        };
        match key.trim().to_ascii_lowercase().as_str() {
            "upload" => {
                info.upload = Some(value);
                found = true;
            }
            "download" => {
                info.download = Some(value);
                found = true;
            }
            "total" => {
                info.total = Some(value);
                found = true;
            }
            "expire" => {
                info.expire = Some(value);
                found = true;
            }
            _ => {}
        }
    }
    found.then_some(info)
}

async fn fetch_hop(
    url: &url::Url,
    options: &FetchOptions,
    host: Host<&str>,
    addrs: &[SocketAddr],
    via_proxy: bool,
    timeout: Duration,
) -> Result<reqwest::Response, FetchError> {
    let mut builder = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .user_agent(&options.user_agent);
    if via_proxy {
        let fallback = options
            .proxy_fallback
            .as_ref()
            .ok_or(FetchError::InvalidUrl)?;
        let mut proxy = reqwest::Proxy::all(format!("http://127.0.0.1:{}", fallback.port))
            .map_err(|_| FetchError::InvalidUrl)?;
        if let Some((username, password)) = &fallback.auth {
            proxy = proxy.basic_auth(username, password);
        }
        builder = builder.proxy(proxy);
    } else {
        builder = builder.no_proxy();
    }
    if let Host::Domain(domain) = host {
        if !addrs.is_empty() {
            builder = builder.resolve_to_addrs(domain, addrs);
        }
    }
    let client = builder.build()?;
    client
        .get(url.clone())
        .send()
        .await
        .map_err(redact_request_error)
}

fn retry_after_secs(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|raw| {
            let value = raw.trim();
            if let Ok(seconds) = value.parse::<u64>() {
                return Some(seconds.min(MAX_RETRY_AFTER_SECS));
            }
            http_date_secs_until(value).map(|seconds| seconds.min(MAX_RETRY_AFTER_SECS))
        })
}

fn http_date_secs_until(value: &str) -> Option<u64> {
    let day: i64 = value.get(5..7)?.parse().ok()?;
    let month = i64::from(month_number(value.get(8..11)?)?);
    let year: i64 = value.get(12..16)?.parse().ok()?;
    let hour: i64 = value.get(17..19)?.parse().ok()?;
    let minute: i64 = value.get(20..22)?.parse().ok()?;
    let second: i64 = value.get(23..25)?.parse().ok()?;
    if !(1..=31).contains(&day)
        || !(0..24).contains(&hour)
        || !(0..60).contains(&minute)
        || !(0..=60).contains(&second)
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let timestamp = days
        .checked_mul(86_400)?
        .checked_add(hour * 3_600 + minute * 60 + second)?;
    let now = jiff::Timestamp::now().as_second();
    Some(timestamp.saturating_sub(now).max(0) as u64)
}

// Howard Hinnant's days_from_civil: proleptic Gregorian days since 1970-01-01.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn month_number(month: &str) -> Option<i8> {
    [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|name| name.eq_ignore_ascii_case(month))
    .map(|index| index as i8 + 1)
}

async fn read_body(
    mut response: reqwest::Response,
    options: &FetchOptions,
) -> Result<String, FetchError> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(redact_request_error)? {
        if bytes.len().saturating_add(chunk.len()) > options.max_bytes {
            return Err(FetchError::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    let text = String::from_utf8(bytes)
        .unwrap_or_else(|err| String::from_utf8_lossy(&err.into_bytes()).into_owned());
    if text.trim().is_empty() {
        return Err(FetchError::Empty);
    }
    Ok(text)
}

pub(crate) fn is_blocked_target(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let octets = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || octets[0] == 0 // 0.0.0.0/8 ("this network")
                || (octets[0] & 0xf0) == 0xf0 // 240.0.0.0/4
                || (octets[0] == 192 && octets[1] == 0 && octets[2] == 0) // 192.0.0.0/24
                || (octets[0] == 198 && (octets[1] == 18 || octets[1] == 19)) // 198.18.0.0/15
                || (octets[0] == 100 && (64..=127).contains(&octets[1])) // CGNAT (RFC 6598)
        }
        IpAddr::V6(v6) => {
            let segments = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (segments[0] & 0xfe00) == 0xfc00 // unique local (fc00::/7)
                || (segments[0] & 0xffc0) == 0xfe80 // link-local (fe80::/10)
                || (segments[0] & 0xffc0) == 0xfec0 // site-local (fec0::/10)
                || (segments[0] == 0x0064
                    && segments[1] == 0xff9b
                    && segments[2..6].iter().all(|segment| *segment == 0)) // NAT64 (64:ff9b::/96)
                || v6.to_ipv4()
                    .is_some_and(|v4| is_blocked_target(&IpAddr::V4(v4)))
        }
    }
}

fn redact_request_error(err: reqwest::Error) -> FetchError {
    FetchError::Request(err.without_url())
}

async fn resolve_host(
    host: &str,
    port: u16,
    budget: Duration,
) -> Result<Vec<SocketAddr>, FetchError> {
    let lookup = tokio::time::timeout(
        budget.min(RESOLVE_TIMEOUT),
        tokio::net::lookup_host((host, port)),
    )
    .await
    .map_err(|_| FetchError::Resolve(format!("{host}: timeout")))?
    .map_err(|err| FetchError::Resolve(format!("{host}: {err}")))?;
    let addrs: Vec<SocketAddr> = lookup.collect();
    if addrs.is_empty() {
        return Err(FetchError::Resolve(format!("{host}: no address")));
    }
    Ok(addrs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_mixed_proxy_can_carry_a_request() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = [0u8; 4096];
            let _ = tokio::io::AsyncReadExt::read(&mut stream, &mut buffer)
                .await
                .unwrap();
            tokio::io::AsyncWriteExt::write_all(
                &mut stream,
                b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello",
            )
            .await
            .unwrap();
        });
        let options = FetchOptions {
            proxy_fallback: Some(ProxyFallback { port, auth: None }),
            ..FetchOptions::default()
        };
        let url = url::Url::parse("http://example.com/sub").unwrap();
        let addrs = [SocketAddr::from(([192, 0, 2, 1], 80))];
        let response = fetch_hop(
            &url,
            &options,
            Host::Domain("example.com"),
            &addrs,
            true,
            Duration::from_secs(30),
        )
        .await
        .unwrap();
        assert_eq!(response.status().as_u16(), 200);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn https_requests_use_the_configured_proxy() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let (request_tx, request_rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = [0u8; 4096];
            let read = tokio::io::AsyncReadExt::read(&mut stream, &mut buffer)
                .await
                .unwrap();
            let _ = request_tx.send(String::from_utf8_lossy(&buffer[..read]).into_owned());
            tokio::io::AsyncWriteExt::write_all(
                &mut stream,
                b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n",
            )
            .await
            .unwrap();
        });
        let options = FetchOptions {
            proxy_fallback: Some(ProxyFallback { port, auth: None }),
            ..FetchOptions::default()
        };
        let url = url::Url::parse("https://example.com/sub").unwrap();
        let addrs = [SocketAddr::from(([192, 0, 2, 1], 443))];
        let _ = tokio::time::timeout(
            Duration::from_secs(3),
            fetch_hop(
                &url,
                &options,
                Host::Domain("example.com"),
                &addrs,
                true,
                Duration::from_secs(30),
            ),
        )
        .await;
        let request = request_rx.await.expect("proxy request");
        assert!(request.starts_with("CONNECT example.com:443 "), "{request}");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn proxy_hop_connects_by_domain_without_local_addresses() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let (request_tx, request_rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = [0u8; 4096];
            let read = tokio::io::AsyncReadExt::read(&mut stream, &mut buffer)
                .await
                .unwrap();
            let _ = request_tx.send(String::from_utf8_lossy(&buffer[..read]).into_owned());
            let _ = tokio::io::AsyncWriteExt::write_all(
                &mut stream,
                b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n",
            )
            .await;
        });
        let options = FetchOptions {
            proxy_fallback: Some(ProxyFallback { port, auth: None }),
            ..FetchOptions::default()
        };
        let url = url::Url::parse("https://example.com/sub").unwrap();
        let _ = tokio::time::timeout(
            Duration::from_secs(3),
            fetch_hop(
                &url,
                &options,
                Host::Domain("example.com"),
                &[],
                true,
                Duration::from_secs(30),
            ),
        )
        .await;
        let request = request_rx.await.expect("proxy request");
        assert!(request.starts_with("CONNECT example.com:443 "), "{request}");
        server.await.unwrap();
    }

    #[test]
    fn proxy_fallback_covers_transport_dns_and_timeout_failures() {
        assert!(FetchError::Resolve("host: timeout".to_string()).allows_proxy_fallback());
        assert!(FetchError::Timeout.allows_proxy_fallback());
        assert!(!FetchError::Http {
            status: 404,
            retry_after_secs: None
        }
        .allows_proxy_fallback());
        assert!(!FetchError::TooLarge.allows_proxy_fallback());
    }

    #[tokio::test]
    async fn stalling_server_is_bounded_by_the_request_timeout() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let _server = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let options = FetchOptions {
            timeout: Duration::from_millis(200),
            ..FetchOptions::default()
        };
        let started = std::time::Instant::now();
        let err = fetch_attempt(&format!("http://127.0.0.1:{port}/sub"), &options, false)
            .await
            .unwrap_err();
        assert!(
            matches!(err, FetchError::Request(_) | FetchError::Timeout),
            "{err:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn parses_retry_after_seconds_with_a_cap() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::RETRY_AFTER,
            reqwest::header::HeaderValue::from_static("120"),
        );
        assert_eq!(retry_after_secs(&headers), Some(120));
        headers.insert(
            reqwest::header::RETRY_AFTER,
            reqwest::header::HeaderValue::from_static("9999999"),
        );
        assert_eq!(retry_after_secs(&headers), Some(MAX_RETRY_AFTER_SECS));
    }

    #[test]
    fn parses_retry_after_http_dates() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::RETRY_AFTER,
            reqwest::header::HeaderValue::from_static("Sun, 06 Nov 2094 08:49:37 GMT"),
        );
        assert_eq!(retry_after_secs(&headers), Some(MAX_RETRY_AFTER_SECS));
        headers.insert(
            reqwest::header::RETRY_AFTER,
            reqwest::header::HeaderValue::from_static("Sun, 06 Nov 1994 08:49:37 GMT"),
        );
        assert_eq!(retry_after_secs(&headers), Some(0));
        headers.insert(
            reqwest::header::RETRY_AFTER,
            reqwest::header::HeaderValue::from_static("not a date"),
        );
        assert_eq!(retry_after_secs(&headers), None);
    }

    #[test]
    fn civil_day_conversion_matches_known_dates() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 1, 1), 10_957);
    }

    #[tokio::test]
    async fn rejects_non_http_url() {
        let err = fetch_subscription("file:///etc/passwd", &FetchOptions::default())
            .await
            .unwrap_err();
        assert!(matches!(err, FetchError::InvalidUrl));
    }

    #[tokio::test]
    async fn request_errors_do_not_leak_the_url() {
        let options = FetchOptions {
            timeout: Duration::from_millis(500),
            ..FetchOptions::default()
        };
        let err = fetch_subscription("http://127.0.0.1:1/sub?token=secret", &options)
            .await
            .unwrap_err();
        let text = err.to_string();
        assert!(!text.contains("secret"), "{text}");
        assert!(!text.contains("/sub"), "{text}");
    }

    #[test]
    fn parses_subscription_userinfo_pairs() {
        let info = parse_userinfo_value(
            " Upload = 1024 ; download=2048; total=10737418240; expire=1893499200; extra=x",
        )
        .unwrap();
        assert_eq!(
            info,
            SubscriptionUserinfo {
                upload: Some(1024),
                download: Some(2048),
                total: Some(10_737_418_240),
                expire: Some(1_893_499_200),
            }
        );
        let partial = parse_userinfo_value("upload=oops; TOTAL=10; expire=-1").unwrap();
        assert_eq!(
            partial,
            SubscriptionUserinfo {
                total: Some(10),
                ..SubscriptionUserinfo::default()
            }
        );
        assert_eq!(parse_userinfo_value(""), None);
        assert_eq!(parse_userinfo_value("garbage"), None);
        assert_eq!(
            parse_userinfo_value("total=abc; expire=18446744073709551616"),
            None
        );
        let oversized = format!("upload=1; {}", "x".repeat(MAX_USERINFO_BYTES));
        assert_eq!(parse_userinfo_value(&oversized), None);
    }

    async fn serve_http(response: &'static str) -> SocketAddr {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = [0u8; 4096];
            let _ = tokio::io::AsyncReadExt::read(&mut stream, &mut buffer).await;
            let _ = tokio::io::AsyncWriteExt::write_all(&mut stream, response.as_bytes()).await;
        });
        addr
    }

    #[tokio::test]
    async fn fetch_captures_subscription_userinfo_header() {
        let addr = serve_http(
            "HTTP/1.1 200 OK\r\nSubscription-Userinfo: upload=1024; download=2048; total=10485760; expire=1893499200\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
        )
        .await;
        let result = fetch_subscription(&format!("http://{addr}/sub"), &FetchOptions::default())
            .await
            .unwrap();
        assert_eq!(result.body, "hello");
        assert!(!result.via_proxy);
        assert_eq!(
            result.userinfo,
            Some(SubscriptionUserinfo {
                upload: Some(1024),
                download: Some(2048),
                total: Some(10 * 1024 * 1024),
                expire: Some(1_893_499_200),
            })
        );
    }

    #[tokio::test]
    async fn malformed_subscription_userinfo_header_does_not_fail_the_fetch() {
        let addr = serve_http(
            "HTTP/1.1 200 OK\r\nsubscription-userinfo: upload=bad; total=-1\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
        )
        .await;
        let result = fetch_subscription(&format!("http://{addr}/sub"), &FetchOptions::default())
            .await
            .unwrap();
        assert_eq!(result.body, "hello");
        assert_eq!(result.userinfo, None);
    }

    #[test]
    fn rejects_https_to_http_downgrade() {
        assert!(redirect_scheme_allowed("https", "https"));
        assert!(!redirect_scheme_allowed("https", "http"));
        assert!(redirect_scheme_allowed("http", "https"));
        assert!(redirect_scheme_allowed("http", "http"));
        assert!(!redirect_scheme_allowed("http", "ftp"));
    }

    #[test]
    fn blocks_private_and_special_redirect_targets() {
        use std::net::{Ipv4Addr, Ipv6Addr};
        let blocked = [
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(172, 16, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)),
            IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
            IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)),
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            IpAddr::V4(Ipv4Addr::new(0, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(240, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(192, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(198, 18, 0, 1)),
            IpAddr::V6(Ipv6Addr::LOCALHOST),
            IpAddr::V6(Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 1)),
            IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1)),
            IpAddr::V6(Ipv6Addr::new(0xfec0, 0, 0, 0, 0, 0, 0, 1)),
            IpAddr::V6(Ipv6Addr::new(0x64, 0xff9b, 0, 0, 0, 0, 0x7f00, 1)),
            IpAddr::V6(Ipv6Addr::new(0, 0, 0, 0, 0, 0xffff, 0, 1)),
        ];
        for ip in blocked {
            assert!(is_blocked_target(&ip), "{ip} should be blocked");
        }
    }

    #[test]
    fn allows_public_redirect_targets() {
        use std::net::{Ipv4Addr, Ipv6Addr};
        let allowed = [
            IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)),
            IpAddr::V4(Ipv4Addr::new(198, 51, 100, 7)),
            IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9)),
            IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1)),
        ];
        for ip in allowed {
            assert!(!is_blocked_target(&ip), "{ip} should be allowed");
        }
    }
}
