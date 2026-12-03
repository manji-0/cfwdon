use futures_util::StreamExt;
use std::collections::HashSet;
use std::net::IpAddr;
use url::Url;
use worker::{
    Error, Fetch, Headers, Method, Request, RequestInit, RequestRedirect, Response, Result,
};

use super::{parse_remote_http_url, validate_remote_fetch_url};

const MAX_REMOTE_FETCH_REDIRECTS: usize = 5;
const REMOTE_FETCH_JSON_BODY_SNIPPET_LIMIT: usize = 200;

fn remote_fetch_json_body_snippet(body: &str) -> String {
    body.chars()
        .map(|character| match character {
            '\n' | '\r' | '\t' => ' ',
            _ => character,
        })
        .take(REMOTE_FETCH_JSON_BODY_SNIPPET_LIMIT)
        .collect()
}

pub(crate) fn parse_remote_fetch_json_body(
    url: &str,
    status: u16,
    content_type: Option<&str>,
    body: &str,
) -> Result<serde_json::Value> {
    serde_json::from_str(body).map_err(|error| {
        let content_type = content_type.unwrap_or("<missing>");
        Error::RustError(format!(
            "failed to parse remote JSON from {url}: HTTP {status}, content-type={content_type}, parse_error={error}, body={}",
            remote_fetch_json_body_snippet(body)
        ))
    })
}

pub(crate) async fn parse_remote_http_json_response(
    response: &mut Response,
    url: &str,
    status: u16,
) -> Result<serde_json::Value> {
    let content_type = response.headers().get("Content-Type")?;
    let body = response.text().await?;
    parse_remote_fetch_json_body(url, status, content_type.as_deref(), &body)
}

pub(crate) fn resolve_remote_redirect_location(base: &Url, location: &str) -> Result<Url> {
    let location = location.trim();
    if location.is_empty() {
        return Err(Error::RustError(
            "remote fetch redirect Location header is empty".to_owned(),
        ));
    }

    let resolved = if location.starts_with("http://") || location.starts_with("https://") {
        Url::parse(location).map_err(|error| {
            Error::RustError(format!("invalid remote redirect URL {location}: {error}"))
        })?
    } else {
        base.join(location).map_err(|error| {
            Error::RustError(format!(
                "failed to resolve remote redirect {location} against {}: {error}",
                base
            ))
        })?
    };

    match resolved.scheme() {
        "http" | "https" => Ok(resolved),
        scheme => Err(Error::RustError(format!(
            "unsupported remote redirect URL scheme {scheme}"
        ))),
    }
}

/// Follow redirects by hand, validating every hop against the SSRF guard, and
/// return the first 2xx response. `request_headers` are sent on each hop.
async fn fetch_remote_http_response(
    url: &str,
    request_headers: &[(&str, &str)],
) -> Result<Response> {
    let mut current_url = parse_remote_http_url(url)?;
    validate_remote_fetch_url(&current_url).await?;

    for redirect_count in 0..=MAX_REMOTE_FETCH_REDIRECTS {
        let headers = Headers::new();
        for (name, value) in request_headers {
            headers.set(name, value)?;
        }
        headers.set("User-Agent", "cfwdon (https://github.com/manji-0/cfwdon)")?;
        let mut init = RequestInit::new();
        init.with_method(Method::Get)
            .with_headers(headers)
            .with_redirect(RequestRedirect::Manual);
        let request = Request::new_with_init(current_url.as_str(), &init)?;
        let response = Fetch::Request(request).send().await?;
        let status = response.status_code();

        if (300..400).contains(&status) {
            if redirect_count == MAX_REMOTE_FETCH_REDIRECTS {
                return Err(Error::RustError(format!(
                    "remote fetch exceeded redirect limit for {url}"
                )));
            }
            let location = response.headers().get("Location")?.ok_or_else(|| {
                Error::RustError(format!(
                    "remote fetch redirect missing Location header for {}",
                    current_url
                ))
            })?;
            current_url = resolve_remote_redirect_location(&current_url, &location)?;
            validate_remote_fetch_url(&current_url).await?;
            continue;
        }

        if status / 100 != 2 {
            return Err(Error::RustError(format!(
                "failed to fetch remote document {}: HTTP {}",
                current_url, status
            )));
        }

        return Ok(response);
    }

    Err(Error::RustError(format!(
        "remote fetch exceeded redirect limit for {url}"
    )))
}

pub(crate) async fn fetch_remote_http_json(url: &str, accept: &str) -> Result<serde_json::Value> {
    let mut response = fetch_remote_http_response(url, &[("Accept", accept)]).await?;
    let status = response.status_code();
    parse_remote_http_json_response(&mut response, url, status).await
}

/// Append `chunk` to `prefix` without growing it past `max_bytes`; true once
/// the prefix is full and no more chunks are needed.
fn append_to_prefix(prefix: &mut Vec<u8>, chunk: &[u8], max_bytes: usize) -> bool {
    let room = max_bytes.saturating_sub(prefix.len());
    prefix.extend_from_slice(&chunk[..chunk.len().min(room)]);
    prefix.len() >= max_bytes
}

/// The first `max_bytes` of a remote file, fetched with the same redirect
/// guard as the JSON fetch. Asks for a byte range, but a server may ignore it
/// and answer 200 with the whole file, so the body is read only until the
/// prefix is full and the rest is dropped.
pub(crate) async fn fetch_remote_http_prefix(url: &str, max_bytes: usize) -> Result<Vec<u8>> {
    if max_bytes == 0 {
        return Ok(Vec::new());
    }
    let range = format!("bytes=0-{}", max_bytes - 1);
    let mut response = fetch_remote_http_response(url, &[("Range", &range)]).await?;
    let status = response.status_code();
    if status != 200 && status != 206 {
        return Err(Error::RustError(format!(
            "unexpected status fetching remote file prefix {url}: HTTP {status}"
        )));
    }
    let mut chunks = response.stream()?;
    let mut prefix = Vec::with_capacity(max_bytes);
    while let Some(chunk) = chunks.next().await {
        if append_to_prefix(&mut prefix, &chunk?, max_bytes) {
            break;
        }
    }
    Ok(prefix)
}

pub(crate) async fn validate_remote_actor_profile_url(
    raw_url: &str,
    validated_ip_hosts: &mut HashSet<IpAddr>,
) -> Result<()> {
    let parsed = parse_remote_http_url(raw_url)?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(Error::RustError(
            "remote URL must not include user info".to_owned(),
        ));
    }
    match parsed.host() {
        None => Err(Error::RustError("remote URL must include host".to_owned())),
        Some(url::Host::Domain(host)) => {
            let host = host.trim_end_matches('.').to_ascii_lowercase();
            if host == "localhost" || host.ends_with(".localhost") {
                return Err(Error::RustError("localhost is not allowed".to_owned()));
            }
            validate_remote_fetch_url(&parsed).await
        }
        Some(url::Host::Ipv4(v4)) => {
            let ip = IpAddr::V4(v4);
            if validated_ip_hosts.insert(ip) {
                validate_remote_fetch_url(&parsed).await?;
            }
            Ok(())
        }
        Some(url::Host::Ipv6(v6)) => {
            let ip = IpAddr::V6(v6);
            if validated_ip_hosts.insert(ip) {
                validate_remote_fetch_url(&parsed).await?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use url::Url;

    #[test]
    fn resolve_redirect_joins_relative_path() {
        let base = Url::parse("https://example.com/a/b").unwrap();
        let resolved = resolve_remote_redirect_location(&base, "/c").unwrap();
        assert_eq!(resolved.as_str(), "https://example.com/c");
    }

    #[test]
    fn resolve_redirect_joins_sibling_relative_path() {
        let base = Url::parse("https://example.com/a/b").unwrap();
        let resolved = resolve_remote_redirect_location(&base, "c").unwrap();
        assert_eq!(resolved.as_str(), "https://example.com/a/c");
    }

    #[test]
    fn resolve_redirect_accepts_absolute_https_url() {
        let base = Url::parse("https://example.com/a").unwrap();
        let resolved =
            resolve_remote_redirect_location(&base, "https://remote.example/object").unwrap();
        assert_eq!(resolved.as_str(), "https://remote.example/object");
    }

    #[test]
    fn resolve_redirect_rejects_empty_location() {
        let base = Url::parse("https://example.com/a").unwrap();
        assert!(resolve_remote_redirect_location(&base, "   ").is_err());
    }

    #[test]
    fn resolve_redirect_rejects_unsupported_scheme() {
        let base = Url::parse("https://example.com/a").unwrap();
        assert!(resolve_remote_redirect_location(&base, "ftp://example.com/x").is_err());
    }

    #[test]
    fn append_to_prefix_truncates_at_limit_and_signals_full() {
        let mut prefix = Vec::new();
        assert!(!append_to_prefix(&mut prefix, b"abc", 5));
        assert_eq!(prefix, b"abc");
        assert!(append_to_prefix(&mut prefix, b"defg", 5));
        assert_eq!(prefix, b"abcde");
    }

    #[test]
    fn append_to_prefix_signals_full_on_exact_fit() {
        let mut prefix = Vec::new();
        assert!(append_to_prefix(&mut prefix, b"abcde", 5));
        assert_eq!(prefix, b"abcde");
    }

    #[test]
    fn remote_fetch_json_body_snippet_collapses_whitespace_and_truncates() {
        let body = format!("{}\n{}", "a".repeat(150), "b".repeat(100));
        let snippet = remote_fetch_json_body_snippet(&body);
        assert_eq!(snippet.len(), REMOTE_FETCH_JSON_BODY_SNIPPET_LIMIT);
        assert!(!snippet.contains('\n'));
    }

    #[test]
    fn parse_remote_fetch_json_body_reports_diagnostics_on_invalid_json() {
        let error = parse_remote_fetch_json_body(
            "https://remote.example/note",
            200,
            Some("text/html"),
            "<html>not json</html>",
        )
        .unwrap_err();
        let message = error.to_string();
        assert!(message.contains("https://remote.example/note"));
        assert!(message.contains("HTTP 200"));
        assert!(message.contains("text/html"));
        assert!(message.contains("<html>not json</html>"));
    }

    #[test]
    fn parse_remote_fetch_json_body_accepts_valid_json() {
        let value = parse_remote_fetch_json_body(
            "https://remote.example/note",
            200,
            Some("application/activity+json"),
            r#"{"id":"https://remote.example/note"}"#,
        )
        .unwrap();
        assert_eq!(
            value.get("id").and_then(serde_json::Value::as_str),
            Some("https://remote.example/note")
        );
    }
}
