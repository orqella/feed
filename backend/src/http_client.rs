use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::{Duration, Instant};

use reqwest::header::{
    ACCEPT, CONTENT_TYPE, ETAG, HeaderMap, LAST_MODIFIED, LINK, LOCATION, RETRY_AFTER,
};
use serde::de::DeserializeOwned;
use tokio::sync::Mutex;
use url::{Host, Url};

const DEFAULT_MAX_BYTES: usize = 10 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

#[derive(Debug, thiserror::Error)]
pub enum HttpError {
    #[error("invalid URL: {0}")]
    InvalidUrl(String),
    #[error("blocked address: {0}")]
    BlockedAddress(String),
    #[error("response too large")]
    TooLarge,
    #[error("DNS lookup failed: {0}")]
    Dns(String),
    #[error("HTTP {status}")]
    Status {
        status: u16,
        retry_after: Option<String>,
    },
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
    #[error("parse error: {0}")]
    Parse(String),
}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub retry_after: Option<String>,
    pub content_type: Option<String>,
    /// The RFC 8288 Link header, used by pagination modes. No other arbitrary
    /// response headers are exposed.
    #[allow(dead_code)] // consumed by the pipeline pagination phase
    pub link: Option<String>,
    pub truncated: bool,
}

impl HttpResponse {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn is_not_modified(&self) -> bool {
        self.status == 304
    }
}

#[derive(Clone)]
pub struct SafeClient {
    user_agent: String,
    timeout: Duration,
    connect_timeout: Duration,
}

impl SafeClient {
    pub fn new(user_agent: impl Into<String>) -> Self {
        Self {
            user_agent: user_agent.into(),
            timeout: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(10),
        }
    }

    pub async fn get_json<T: DeserializeOwned>(
        &self,
        url: &str,
        headers: &[(&str, &str)],
    ) -> Result<(T, HttpResponse), HttpError> {
        let response = self.get(url, headers, DEFAULT_MAX_BYTES).await?;
        if !response.is_success() {
            return Err(HttpError::Status {
                status: response.status,
                retry_after: response.retry_after.clone(),
            });
        }
        let value = serde_json::from_slice(&response.body)
            .map_err(|error| HttpError::Parse(error.to_string()))?;
        Ok((value, response))
    }

    pub async fn get(
        &self,
        raw_url: &str,
        headers: &[(&str, &str)],
        max_bytes: usize,
    ) -> Result<HttpResponse, HttpError> {
        self.request(raw_url, headers, max_bytes, false).await
    }

    /// Read only the first `max_bytes` of a response and mark the result as
    /// truncated. This is for opt-in reader mode, where a partial article is
    /// more useful than a hard failure. Feed/API calls keep using `get`.
    pub async fn get_capped(
        &self,
        raw_url: &str,
        headers: &[(&str, &str)],
        max_bytes: usize,
    ) -> Result<HttpResponse, HttpError> {
        self.request(raw_url, headers, max_bytes, true).await
    }

    /// POST an application/x-www-form-urlencoded request. Used by provider
    /// token endpoints; the URL still goes through the same SSRF guard.
    pub async fn post_form(
        &self,
        raw_url: &str,
        headers: &[(&str, &str)],
        form: &[(&str, &str)],
        max_bytes: usize,
    ) -> Result<HttpResponse, HttpError> {
        let body = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form)
            .finish();
        self.request_with(
            raw_url,
            headers,
            max_bytes,
            false,
            reqwest::Method::POST,
            Some(body),
            Some("application/x-www-form-urlencoded"),
        )
        .await
    }

    /// POST a JSON document. Used by GraphQL endpoints such as AniList.
    pub async fn post_json(
        &self,
        raw_url: &str,
        body: &serde_json::Value,
        max_bytes: usize,
    ) -> Result<HttpResponse, HttpError> {
        self.post_json_with_headers(raw_url, body, &[], max_bytes)
            .await
    }

    /// POST JSON with caller-provided, allowlisted headers. The pipeline
    /// runner uses this for provider authentication without exposing a general
    /// header escape hatch.
    pub async fn post_json_with_headers(
        &self,
        raw_url: &str,
        body: &serde_json::Value,
        headers: &[(&str, &str)],
        max_bytes: usize,
    ) -> Result<HttpResponse, HttpError> {
        let body =
            serde_json::to_string(body).map_err(|error| HttpError::Parse(error.to_string()))?;
        let mut all_headers = Vec::with_capacity(headers.len() + 1);
        all_headers.push(("Accept", "application/json"));
        all_headers.extend_from_slice(headers);
        self.request_with(
            raw_url,
            &all_headers,
            max_bytes,
            false,
            reqwest::Method::POST,
            Some(body),
            Some("application/json"),
        )
        .await
    }

    async fn request(
        &self,
        raw_url: &str,
        headers: &[(&str, &str)],
        max_bytes: usize,
        allow_truncate: bool,
    ) -> Result<HttpResponse, HttpError> {
        self.request_with(
            raw_url,
            headers,
            max_bytes,
            allow_truncate,
            reqwest::Method::GET,
            None,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn request_with(
        &self,
        raw_url: &str,
        headers: &[(&str, &str)],
        max_bytes: usize,
        allow_truncate: bool,
        mut method: reqwest::Method,
        mut body: Option<String>,
        content_type: Option<&'static str>,
    ) -> Result<HttpResponse, HttpError> {
        let mut current = raw_url.to_string();
        for _ in 0..=MAX_REDIRECTS {
            let target = resolve_target(&current).await?;
            let client = self.client_for(&target)?;
            let mut request = if method == reqwest::Method::POST {
                client
                    .post(target.url.clone())
                    .header(
                        CONTENT_TYPE,
                        content_type.unwrap_or("application/x-www-form-urlencoded"),
                    )
                    .body(body.clone().unwrap_or_default())
            } else {
                client.get(target.url.clone())
            }
            .header(ACCEPT, "*/*");

            for (name, value) in headers {
                request = request.header(*name, *value);
            }

            let mut response = request.send().await?;
            let status = response.status().as_u16();
            let response_headers = response.headers().clone();
            let final_url = response.url().to_string();

            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                let location = header_string(&response_headers, LOCATION).ok_or_else(|| {
                    HttpError::InvalidUrl("redirect without Location".to_string())
                })?;
                let base = Url::parse(&final_url)
                    .map_err(|error| HttpError::InvalidUrl(error.to_string()))?;
                current = base
                    .join(&location)
                    .map_err(|error| HttpError::InvalidUrl(error.to_string()))?
                    .to_string();
                if status == 303 {
                    method = reqwest::Method::GET;
                    body = None;
                }
                continue;
            }

            let etag = header_string(&response_headers, ETAG);
            let last_modified = header_string(&response_headers, LAST_MODIFIED);
            let retry_after = header_string(&response_headers, RETRY_AFTER);
            let content_type = header_string(&response_headers, CONTENT_TYPE);
            let link = header_string(&response_headers, LINK);

            if let Some(length) = response.content_length()
                && length > max_bytes as u64
                && !allow_truncate
            {
                return Err(HttpError::TooLarge);
            }

            if status == 304 {
                return Ok(HttpResponse {
                    status,
                    body: Vec::new(),
                    etag,
                    last_modified,
                    retry_after,
                    content_type,
                    link,
                    truncated: false,
                });
            }

            let mut body = Vec::new();
            let mut truncated = false;
            while let Some(chunk) = response.chunk().await? {
                if body.len() + chunk.len() > max_bytes {
                    if !allow_truncate {
                        return Err(HttpError::TooLarge);
                    }
                    let remaining = max_bytes.saturating_sub(body.len());
                    body.extend_from_slice(&chunk[..remaining]);
                    truncated = true;
                    break;
                }
                body.extend_from_slice(&chunk);
            }

            return Ok(HttpResponse {
                status,
                body,
                etag,
                last_modified,
                retry_after,
                content_type,
                link,
                truncated,
            });
        }

        Err(HttpError::InvalidUrl("too many redirects".to_string()))
    }

    fn client_for(&self, target: &ResolvedTarget) -> Result<reqwest::Client, HttpError> {
        let mut builder = reqwest::Client::builder()
            .user_agent(&self.user_agent)
            .timeout(self.timeout)
            .connect_timeout(self.connect_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .gzip(true)
            .brotli(true)
            .deflate(true);

        if let Some(addr) = target.pin {
            builder = builder.resolve(&target.host, addr);
        }

        builder.build().map_err(HttpError::Network)
    }
}

struct ResolvedTarget {
    url: Url,
    host: String,
    pin: Option<SocketAddr>,
}

async fn resolve_target(raw_url: &str) -> Result<ResolvedTarget, HttpError> {
    let url = Url::parse(raw_url).map_err(|error| HttpError::InvalidUrl(error.to_string()))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(HttpError::InvalidUrl(
            "only http and https are allowed".to_string(),
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(HttpError::InvalidUrl(
            "URL credentials are not allowed".to_string(),
        ));
    }
    let host = url
        .host_str()
        .ok_or_else(|| HttpError::InvalidUrl("URL has no host".to_string()))?
        .to_string();
    let port = url
        .port_or_known_default()
        .ok_or_else(|| HttpError::InvalidUrl("URL has no port".to_string()))?;

    if let Some(ip) = host_ip(&url) {
        if is_blocked_ip(ip) {
            return Err(HttpError::BlockedAddress(host));
        }
        return Ok(ResolvedTarget {
            url,
            host,
            pin: None,
        });
    }

    let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|error| HttpError::Dns(error.to_string()))?
        .collect();
    if addresses.is_empty() {
        return Err(HttpError::Dns(format!("no addresses for {host}")));
    }

    let address = addresses
        .iter()
        .copied()
        .find(|addr| !is_blocked_ip(addr.ip()))
        .ok_or_else(|| HttpError::BlockedAddress(host.clone()))?;
    let resolved = SocketAddr::new(address.ip(), port);

    Ok(ResolvedTarget {
        url,
        host,
        pin: Some(resolved),
    })
}

fn host_ip(url: &Url) -> Option<IpAddr> {
    match url.host()? {
        Host::Ipv4(addr) => Some(IpAddr::V4(addr)),
        Host::Ipv6(addr) => Some(IpAddr::V6(addr)),
        Host::Domain(_) => None,
    }
}

fn header_string(headers: &HeaderMap, name: reqwest::header::HeaderName) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(ToOwned::to_owned)
}

/// Reject loopback, private, link-local, multicast, documentation, CGNAT,
/// benchmarking, and reserved ranges. This is intentionally conservative: a
/// feed URL that resolves to the user's LAN is a bug, not a feature.
pub(crate) fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_blocked_v4(ip),
        IpAddr::V6(ip) => is_blocked_v6(ip),
    }
}

fn is_blocked_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_unspecified()
        || a == 0
        || (a == 100 && (64..=127).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 0 && c == 2)
        || (a == 198 && (b == 18 || b == 19))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
        || a >= 240
}

fn is_blocked_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_blocked_v4(v4);
    }
    let segments = ip.segments();
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (segments[0] == 0
            && segments[1] == 0
            && segments[2] == 0
            && segments[3] == 0
            && segments[4] == 0
            && segments[5] == 0) // IPv4-compatible and ::/96
        || (segments[0] & 0xfe00) == 0xfc00 // unique local fc00::/7
        || (segments[0] & 0xffc0) == 0xfe80 // link local fe80::/10
        || (segments[0] & 0xffc0) == 0xfec0 // deprecated site local fec0::/10
        || segments[0] == 0x2002 // 6to4
        || (segments[0] == 0x0064
            && segments[1] == 0xff9b
            && segments[2] == 0
            && segments[3] == 0) // NAT64 64:ff9b::/96
        || (segments[0] == 0x2001 && segments[1] == 0) // Teredo
        || (segments[0] == 0x2001 && segments[1] == 0x0db8) // documentation
}

/// Per-host spacing. The ingestor asks the limiter before every outbound
/// request so a set of sources sharing one site cannot burst that host.
#[derive(Default)]
pub struct HostLimiter {
    next: Mutex<HashMap<String, Instant>>,
}

fn host_key(host: &str) -> String {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    for prefix in ["www.", "m.", "mobile.", "amp."] {
        if let Some(rest) = host.strip_prefix(prefix) {
            return rest.to_string();
        }
    }
    host
}

impl HostLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn wait(&self, host: &str, minimum: Duration) {
        if minimum.is_zero() {
            return;
        }
        let host = host_key(host);
        loop {
            let wait = {
                let mut next = self.next.lock().await;
                let now = Instant::now();
                let entry = next.entry(host.clone()).or_insert(now);
                if *entry <= now {
                    *entry = now + minimum;
                    return;
                }
                *entry - now
            };
            tokio::time::sleep(wait).await;
        }
    }

    /// Extend the next allowed request for a host after a 429. Other sources
    /// on the same site observe this before their next call.
    pub async fn cool_down(&self, host: &str, duration: Duration) {
        if duration.is_zero() {
            return;
        }
        let host = host_key(host);
        let until = Instant::now() + duration;
        let mut next = self.next.lock().await;
        let entry = next.entry(host).or_insert(until);
        if *entry < until {
            *entry = until;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cooldown_extends_the_same_host_bucket() {
        let limiter = HostLimiter::new();
        limiter
            .cool_down("www.youtube.com", Duration::from_secs(30))
            .await;
        let next = limiter
            .next
            .lock()
            .await
            .get("youtube.com")
            .copied()
            .expect("bucket");
        assert!(next > Instant::now() + Duration::from_secs(20));
    }

    #[test]
    fn groups_common_host_prefixes() {
        assert_eq!(host_key("WWW.YouTube.com."), "youtube.com");
        assert_eq!(host_key("m.youtube.com"), "youtube.com");
        assert_eq!(host_key("youtube.com"), "youtube.com");
        assert_eq!(host_key("old.example.com"), "old.example.com");
    }

    #[test]
    fn blocks_private_and_loopback_ranges() {
        for value in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.1.1",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fc00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "2002:7f00:1::1",
            "64:ff9b::7f00:1",
            "::7f00:1",
            "fec0::1",
            "2001:0:4136:e378:8000:63bf:3fff:fdd2",
        ] {
            let ip: IpAddr = value.parse().unwrap();
            assert!(is_blocked_ip(ip), "{value} should be blocked");
        }
        for value in ["1.1.1.1", "93.184.216.34", "2606:4700:4700::1111"] {
            let ip: IpAddr = value.parse().unwrap();
            assert!(!is_blocked_ip(ip), "{value} should be allowed");
        }
    }
}
