use crate::content_links::linkify_urls_in_html;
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
    use super::{activitypub_datetime_string, normalize_rfc3339_millis_utc};
    use crate::time_html::timestamp_to_mastodon_iso8601;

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
