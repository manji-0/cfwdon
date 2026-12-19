use time::{Duration, OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};
use worker::{Error, Result};

pub(crate) fn now_iso_string() -> Result<String> {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::new_0()
            .to_iso_string()
            .as_string()
            .ok_or_else(|| Error::RustError("failed to build ISO timestamp".to_owned()))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .map_err(|error| Error::RustError(format!("failed to format ISO timestamp: {error}")))
    }
}

pub(crate) fn now_unix_timestamp() -> i64 {
    #[cfg(target_arch = "wasm32")]
    {
        (js_sys::Date::now() / 1000.0).floor() as i64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        OffsetDateTime::now_utc().unix_timestamp()
    }
}

pub(crate) fn subtract_seconds_from_iso_string(value: &str, seconds: i64) -> Result<String> {
    let timestamp = OffsetDateTime::parse(value, &Rfc3339)
        .map_err(|error| Error::RustError(format!("invalid ISO timestamp {value}: {error}")))?;
    (timestamp - Duration::seconds(seconds))
        .format(&Rfc3339)
        .map_err(|error| Error::RustError(format!("failed to format ISO timestamp: {error}")))
}

pub(crate) fn add_seconds_to_iso_string(value: &str, seconds: u64) -> Result<String> {
    let timestamp = OffsetDateTime::parse(value, &Rfc3339)
        .map_err(|error| Error::RustError(format!("invalid ISO timestamp {value}: {error}")))?;
    let seconds = i64::try_from(seconds)
        .map_err(|_| Error::RustError("poll expiration is too large".to_owned()))?;
    (timestamp + Duration::seconds(seconds))
        .format(&Rfc3339)
        .map_err(|error| Error::RustError(format!("failed to format ISO timestamp: {error}")))
}

/// Normalize D1 / SQLite timestamps into ActivityPub-friendly RFC3339 UTC.
///
/// Accepts already-valid RFC3339 values, or `YYYY-MM-DD HH:MM:SS` (SQLite
/// `CURRENT_TIMESTAMP`) treated as UTC.
pub(crate) fn activitypub_datetime_string(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Ok(timestamp) = OffsetDateTime::parse(trimmed, &Rfc3339) {
        return timestamp
            .format(&Rfc3339)
            .unwrap_or_else(|_| trimmed.to_owned());
    }

    // SQLite CURRENT_TIMESTAMP: "2026-05-09 13:40:48"
    if trimmed.len() >= 19 && trimmed.as_bytes().get(10) == Some(&b' ') {
        let candidate = format!("{}T{}Z", &trimmed[..10], &trimmed[11..19]);
        if let Ok(timestamp) = OffsetDateTime::parse(&candidate, &Rfc3339) {
            return timestamp.format(&Rfc3339).unwrap_or(candidate);
        }
    }

    trimmed.to_owned()
}

/// Normalize an RFC3339 timestamp into one fixed-precision UTC shape.
///
/// Timeline ordering and cursor predicates compare persisted timestamps as
/// strings, so `2026-01-01T09:00:17+09:00`, `2026-01-01T00:00:17Z` and
/// `2026-01-01T00:00:17.5Z` must all collapse to the same UTC, millisecond
/// form. Returns `None` when the value is not RFC3339 so the caller can keep
/// the original instead of dropping it.
pub(crate) fn normalize_rfc3339_millis_utc(value: &str) -> Option<String> {
    let parsed = OffsetDateTime::parse(value.trim(), &Rfc3339).ok()?;
    let utc = parsed.to_offset(UtcOffset::UTC);
    Some(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        utc.year(),
        utc.month() as u8,
        utc.day(),
        utc.hour(),
        utc.minute(),
        utc.second(),
        utc.millisecond(),
    ))
}

pub(crate) fn is_iso_timestamp_in_past(value: &str) -> Result<bool> {
    let timestamp = OffsetDateTime::parse(value, &Rfc3339)
        .map_err(|error| Error::RustError(format!("invalid ISO timestamp {value}: {error}")))?;
    let now = OffsetDateTime::parse(&now_iso_string()?, &Rfc3339)
        .map_err(|error| Error::RustError(format!("invalid current ISO timestamp: {error}")))?;
    Ok(timestamp <= now)
}

pub(crate) fn render_status_html(text: &str) -> String {
    let escaped = escape_html(text.trim());
    let paragraphs = escaped
        .split("\n\n")
        .map(|paragraph| paragraph.replace('\n', "<br />"))
        .map(|paragraph| format!("<p>{paragraph}</p>"))
        .collect::<Vec<_>>();

    if paragraphs.is_empty() {
        "<p></p>".to_owned()
    } else {
        linkify_urls_in_html(&paragraphs.join(""))
    }
}

/// Wrap bare `http(s)://` URLs in escaped status HTML with Mastodon-style anchors.
///
/// Text inside an existing `<a>` is left alone, so the call is idempotent and
/// safe on stored `content_html` rendered before links were generated.
pub(crate) fn linkify_urls_in_html(html: &str) -> String {
    if !html.contains("http") {
        return html.to_owned();
    }
    let mut output = String::with_capacity(html.len() + 64);
    let mut anchor_depth = 0usize;
    let mut rest = html;
    while !rest.is_empty() {
        if rest.starts_with('<') {
            let end = rest.find('>').map_or(rest.len(), |index| index + 1);
            let tag = &rest[..end];
            if is_anchor_open_tag(tag) {
                anchor_depth += 1;
            } else if is_anchor_close_tag(tag) {
                anchor_depth = anchor_depth.saturating_sub(1);
            }
            output.push_str(tag);
            rest = &rest[end..];
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            let text = &rest[..end];
            if anchor_depth == 0 {
                linkify_escaped_text(text, &mut output);
            } else {
                output.push_str(text);
            }
            rest = &rest[end..];
        }
    }
    output
}

fn is_anchor_open_tag(tag: &str) -> bool {
    let bytes = tag.as_bytes();
    bytes.len() >= 3
        && bytes[1].eq_ignore_ascii_case(&b'a')
        && matches!(bytes[2], b' ' | b'>' | b'/' | b'\t' | b'\n')
}

fn is_anchor_close_tag(tag: &str) -> bool {
    let bytes = tag.as_bytes();
    bytes.len() >= 4
        && bytes[1] == b'/'
        && bytes[2].eq_ignore_ascii_case(&b'a')
        && matches!(bytes[3], b' ' | b'>' | b'\t' | b'\n')
}

/// Linkify one escaped text run. The only entity allowed inside a URL is
/// `&amp;`; `&quot;`, `&#39;`, `&lt;` and `&gt;` end it like their raw characters.
fn linkify_escaped_text(text: &str, output: &mut String) {
    let mut cursor = 0;
    while let Some(start) = next_url_start(text, cursor) {
        let raw_end = scan_url_end(text, start);
        let decoded = text[start..raw_end].replace("&amp;", "&");
        let url = trim_url_candidate(&decoded);
        if !is_linkable_url(url) {
            output.push_str(&text[cursor..raw_end]);
            cursor = raw_end;
            continue;
        }
        let escaped_url = escape_html(url);
        output.push_str(&text[cursor..start]);
        output.push_str("<a href=\"");
        output.push_str(&escaped_url);
        output.push_str(
            "\" target=\"_blank\" rel=\"nofollow noopener noreferrer\" translate=\"no\">",
        );
        output.push_str(&escaped_url);
        output.push_str("</a>");
        output.push_str(&escape_html(&decoded[url.len()..]));
        cursor = raw_end;
    }
    output.push_str(&text[cursor..]);
}

fn next_url_start(text: &str, from: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut index = from;
    while index < bytes.len() {
        let candidate = &bytes[index..];
        let has_scheme = starts_with_ignore_ascii_case(candidate, b"https://")
            || starts_with_ignore_ascii_case(candidate, b"http://");
        let at_boundary = index == 0 || !bytes[index - 1].is_ascii_alphanumeric();
        if has_scheme && at_boundary {
            return Some(index);
        }
        index += 1;
    }
    None
}

fn starts_with_ignore_ascii_case(haystack: &[u8], prefix: &[u8]) -> bool {
    haystack.len() >= prefix.len() && haystack[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn scan_url_end(text: &str, start: usize) -> usize {
    let bytes = text.as_bytes();
    let mut index = start;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'&' {
            if bytes[index..].starts_with(b"&amp;") {
                index += "&amp;".len();
                continue;
            }
            break;
        }
        if byte.is_ascii_alphanumeric() || b"-._~:/?#[]@!$%()*+,;=".contains(&byte) {
            index += 1;
        } else {
            break;
        }
    }
    index
}

/// Drop trailing sentence punctuation, unbalanced closing brackets, a lone
/// trailing `&`, and latin text glued after a numeric path segment
/// (`/pull/161106rust` written without a space before Japanese text).
fn trim_url_candidate(url: &str) -> &str {
    let mut end = url.len();
    loop {
        let trimmed = &url[..end];
        let Some(last) = trimmed.chars().last() else {
            break;
        };
        let unbalanced_close = match last {
            ')' => trimmed.matches('(').count() < trimmed.matches(')').count(),
            ']' => trimmed.matches('[').count() < trimmed.matches(']').count(),
            _ => false,
        };
        if unbalanced_close || matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '&') {
            end -= 1;
        } else {
            break;
        }
    }
    let trimmed = &url[..end];
    let path_end = trimmed.find(['?', '#']).unwrap_or(trimmed.len());
    if path_end < trimmed.len() {
        return trimmed;
    }
    let authority_start = trimmed.find("://").map_or(0, |index| index + 3);
    let Some(path_start) = trimmed[authority_start..]
        .find('/')
        .map(|index| authority_start + index)
    else {
        return trimmed;
    };
    let last_segment_start = trimmed.rfind('/').map_or(path_start, |index| index + 1);
    let segment = &trimmed[last_segment_start..];
    let digits = segment.bytes().take_while(u8::is_ascii_digit).count();
    let letters = &segment[digits..];
    if digits > 0 && letters.len() >= 2 && letters.bytes().all(|byte| byte.is_ascii_alphabetic()) {
        &trimmed[..last_segment_start + digits]
    } else {
        trimmed
    }
}

fn is_linkable_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|parsed| {
        matches!(parsed.scheme(), "http" | "https")
            && parsed.host_str().is_some_and(|host| !host.is_empty())
    })
}

pub(crate) fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// Normalize persisted timestamps into ISO-8601 for Mastodon API exposure.
///
/// Already-ISO values (containing `T`) are preserved as-is. SQLite
/// `YYYY-MM-DD HH:MM:SS` values are treated as UTC and rewritten with
/// Mastodon-style millisecond precision.
pub(crate) fn timestamp_to_mastodon_iso8601(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        return String::new();
    }
    if value.contains('T') {
        return value.to_owned();
    }
    let normalized = activitypub_datetime_string(value);
    if normalized.ends_with('Z') && !normalized.contains('.') {
        format!("{}.000Z", &normalized[..normalized.len() - 1])
    } else {
        normalized
    }
}

pub(crate) fn timestamp_to_mastodon_iso8601_opt(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(timestamp_to_mastodon_iso8601)
}

pub(crate) fn timestamp_to_mastodon_account_created_at(value: &str) -> String {
    let normalized = timestamp_to_mastodon_iso8601(value);
    let date = normalized.split(['T', ' ']).next().unwrap_or("1970-01-01");
    if date.len() >= 10 {
        format!("{}T00:00:00.000Z", &date[..10])
    } else {
        "1970-01-01T00:00:00.000Z".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        activitypub_datetime_string, linkify_urls_in_html, normalize_rfc3339_millis_utc,
        render_status_html,
    };
    use crate::time_html::timestamp_to_mastodon_iso8601;

    fn anchor(url: &str) -> String {
        format!(
            "<a href=\"{url}\" target=\"_blank\" rel=\"nofollow noopener noreferrer\" translate=\"no\">{url}</a>"
        )
    }

    #[test]
    fn render_status_html_links_bare_urls() {
        assert_eq!(
            render_status_html("see https://example.com/path and http://a.example"),
            format!(
                "<p>see {} and {}</p>",
                anchor("https://example.com/path"),
                anchor("http://a.example")
            )
        );
    }

    #[test]
    fn render_status_html_keeps_escaped_ampersand_inside_url() {
        assert_eq!(
            render_status_html("https://a.example/?x=1&y=2"),
            format!("<p>{}</p>", anchor("https://a.example/?x=1&amp;y=2"))
        );
    }

    #[test]
    fn render_status_html_ends_url_at_quotes_and_angle_brackets() {
        assert_eq!(
            render_status_html("\"https://a.example/x\" 'https://b.example' <https://c.example>"),
            format!(
                "<p>&quot;{}&quot; &#39;{}&#39; &lt;{}&gt;</p>",
                anchor("https://a.example/x"),
                anchor("https://b.example"),
                anchor("https://c.example")
            )
        );
    }

    #[test]
    fn render_status_html_trims_punctuation_and_japanese_text() {
        assert_eq!(
            render_status_html("見て(https://example.com/a)。https://example.com/b.だそうで"),
            format!(
                "<p>見て({})。{}.だそうで</p>",
                anchor("https://example.com/a"),
                anchor("https://example.com/b")
            )
        );
    }

    #[test]
    fn render_status_html_keeps_balanced_parentheses() {
        assert_eq!(
            render_status_html("https://en.wikipedia.org/wiki/Rust_(language)"),
            format!(
                "<p>{}</p>",
                anchor("https://en.wikipedia.org/wiki/Rust_(language)")
            )
        );
    }

    #[test]
    fn render_status_html_deglues_latin_text_after_numeric_segment() {
        assert_eq!(
            render_status_html("https://github.com/rust-lang/rust/pull/161106rust 1.100だそうで。"),
            format!(
                "<p>{}rust 1.100だそうで。</p>",
                anchor("https://github.com/rust-lang/rust/pull/161106")
            )
        );
        assert_eq!(
            render_status_html("https://123ab.example"),
            format!("<p>{}</p>", anchor("https://123ab.example"))
        );
    }

    #[test]
    fn render_status_html_ignores_non_urls() {
        assert_eq!(
            render_status_html("xhttps://example.com https:// ftp://example.com"),
            "<p>xhttps://example.com https:// ftp://example.com</p>"
        );
    }

    #[test]
    fn linkify_urls_in_html_is_idempotent_and_skips_anchors() {
        let once = render_status_html("a https://example.com/?q=1&r=2 b");
        assert_eq!(linkify_urls_in_html(&once), once);

        let existing = "<p><a href=\"https://example.com\">https://example.com</a></p>";
        assert_eq!(linkify_urls_in_html(existing), existing);
    }

    #[test]
    fn linkify_urls_in_html_links_legacy_stored_content() {
        assert_eq!(
            linkify_urls_in_html("<p>old<br />https://example.com/x</p>"),
            format!("<p>old<br />{}</p>", anchor("https://example.com/x"))
        );
    }

    #[test]
    fn activitypub_datetime_string_normalizes_sqlite_timestamp() {
        assert_eq!(
            activitypub_datetime_string("2026-05-09 13:40:48"),
            "2026-05-09T13:40:48Z"
        );
    }

    #[test]
    fn activitypub_datetime_string_keeps_rfc3339() {
        let normalized = activitypub_datetime_string("2026-05-09T13:40:48.000Z");
        assert!(
            normalized == "2026-05-09T13:40:48.000Z" || normalized == "2026-05-09T13:40:48Z",
            "unexpected normalized timestamp: {normalized}"
        );
    }

    #[test]
    fn activitypub_datetime_string_leaves_empty() {
        assert_eq!(activitypub_datetime_string(""), "");
        assert_eq!(activitypub_datetime_string("   "), "");
    }

    #[test]
    fn timestamp_to_mastodon_iso8601_normalizes_sqlite_timestamp() {
        assert_eq!(
            timestamp_to_mastodon_iso8601("2026-05-09 13:40:48"),
            "2026-05-09T13:40:48.000Z"
        );
        assert_eq!(
            timestamp_to_mastodon_iso8601("2026-05-09T13:40:48.000Z"),
            "2026-05-09T13:40:48.000Z"
        );
    }

    #[test]
    fn normalize_rfc3339_millis_utc_pins_one_shape() {
        assert_eq!(
            normalize_rfc3339_millis_utc("2026-01-01T09:00:17+09:00").as_deref(),
            Some("2026-01-01T00:00:17.000Z")
        );
        assert_eq!(
            normalize_rfc3339_millis_utc("2026-01-01T00:00:16Z").as_deref(),
            Some("2026-01-01T00:00:16.000Z")
        );
        assert_eq!(
            normalize_rfc3339_millis_utc("2026-01-01T00:00:16.5Z").as_deref(),
            Some("2026-01-01T00:00:16.500Z")
        );
        assert_eq!(
            normalize_rfc3339_millis_utc("2026-01-01T00:00:16.123456Z").as_deref(),
            Some("2026-01-01T00:00:16.123Z")
        );
        assert_eq!(normalize_rfc3339_millis_utc("not a timestamp"), None);
        assert_eq!(normalize_rfc3339_millis_utc(""), None);
    }

    #[test]
    fn normalized_timestamps_sort_chronologically_by_string() {
        let raw = [
            "2026-01-01T09:00:17+09:00",
            "2026-01-01T00:00:16Z",
            "2026-01-01T00:00:16.5Z",
            "2025-12-31T23:59:59Z",
        ];
        let mut normalized = raw
            .iter()
            .filter_map(|value| normalize_rfc3339_millis_utc(value))
            .collect::<Vec<_>>();
        normalized.sort();

        assert_eq!(
            normalized,
            vec![
                "2025-12-31T23:59:59.000Z",
                "2026-01-01T00:00:16.000Z",
                "2026-01-01T00:00:16.500Z",
                "2026-01-01T00:00:17.000Z",
            ]
        );
    }
}
