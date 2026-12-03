//! Diagnostic log of each served timeline page.
//!
//! SocialHub stops paging the home timeline: it re-requests the same
//! `max_id` a few times and never moves on, although every response carries
//! the same statuses and a correct `next` link. Its Mastodon library takes
//! the next `max_id` from the link as an opaque string, so id ordering is
//! ruled out; re-sending the old cursor is what it does when decoding or
//! mapping a page throws. One `timeline_page` line per page records the ids
//! and Link; a page re-requested three times within a minute is dumped once
//! (`timeline_page_repeated`) with, per status, the field types and the
//! values that library rejects (see [`client_checks`]). No text is logged.
//! Remove once the cause is found.
use super::TimelineEntry;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use worker::{Cache, Request, Response};

/// A page requested this many times within [`REPEAT_WINDOW_MS`] is dumped.
const REPEAT_THRESHOLD: u32 = 3;
const REPEAT_WINDOW_MS: u64 = 60_000;
/// Keeps the "already dumped" mark, so each page is dumped once per hour.
const REPEAT_STATE_TTL_SECONDS: u32 = 3600;

/// Nested objects whose presence the page summary counts.
const ATTACHED: [&str; 6] = [
    "reblog",
    "quote",
    "account",
    "media_attachments",
    "card",
    "poll",
];

pub(super) struct ServedPage<'a> {
    pub(super) viewer_id: Option<&'a str>,
    pub(super) limit: u32,
    pub(super) entries: &'a [TimelineEntry],
    pub(super) first_id: Option<&'a str>,
    pub(super) next_id: Option<&'a str>,
    pub(super) link: Option<&'a str>,
}

/// How Mastodon clients order ids: a longer id is newer, and ids of equal
/// length compare as strings.
fn mastodon_id_cmp(left: &str, right: &str) -> Ordering {
    left.len().cmp(&right.len()).then_with(|| left.cmp(right))
}

fn client_id(value: &Value) -> Option<&str> {
    value.get("id").and_then(Value::as_str)
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Present means non-null, and for an array non-empty.
fn is_attached(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Array(items)) => !items.is_empty(),
        Some(_) => true,
    }
}

/// Adjacent pairs, in served (newest-first) order, whose ids the Mastodon
/// ordering does not rank newer-then-older. A pair with a missing id counts.
fn order_inversions(ids: &[Option<&str>]) -> usize {
    ids.windows(2)
        .filter(|pair| match (pair[0], pair[1]) {
            (Some(newer), Some(older)) => mastodon_id_cmp(newer, older) != Ordering::Greater,
            _ => true,
        })
        .count()
}

/// Ids the Mastodon ordering ranks above the requested `max_id`, which a
/// client treating `max_id` as an exclusive upper bound would discard.
fn ids_above(ids: &[Option<&str>], max_id: &str) -> usize {
    ids.iter()
        .flatten()
        .filter(|id| mastodon_id_cmp(id, max_id) == Ordering::Greater)
        .count()
}

/// Per page, how many statuses carry each nested object and how many hold
/// `null` in each top-level field.
fn page_shape_counts(entries: &[TimelineEntry]) -> (Map<String, Value>, Map<String, Value>) {
    let mut attached = Map::new();
    for key in ATTACHED {
        let count = entries
            .iter()
            .filter(|(_, _, value)| is_attached(value.get(key)))
            .count();
        attached.insert(key.to_owned(), json!(count));
    }
    let mut nulls = Map::new();
    for (_, _, value) in entries {
        let Some(fields) = value.as_object() else {
            continue;
        };
        for (key, field) in fields {
            if field.is_null() {
                let count = nulls.get(key).and_then(Value::as_u64).unwrap_or(0);
                nulls.insert(key.clone(), json!(count + 1));
            }
        }
    }
    (attached, nulls)
}

fn field_types(value: &Value) -> Value {
    value
        .as_object()
        .map(|fields| {
            fields
                .iter()
                .map(|(key, field)| (key.clone(), json!(type_name(field))))
                .collect::<Map<_, _>>()
        })
        .map_or(json!(type_name(value)), Value::Object)
}

/// Visibility values SocialHub's Mastodon library maps; any other throws.
const KNOWN_VISIBILITIES: [&str; 4] = ["public", "unlisted", "private", "direct"];

/// Account fields SocialHub's Mastodon library requires as non-null strings.
const ACCOUNT_REQUIRED_STRINGS: [&str; 9] = [
    "id",
    "username",
    "acct",
    "url",
    "display_name",
    "note",
    "avatar",
    "header",
    "created_at",
];

/// Account counters the same library decodes as integers.
const ACCOUNT_COUNTS: [&str; 3] = ["followers_count", "following_count", "statuses_count"];

/// Status fields the same library requires as non-null strings.
const STATUS_REQUIRED_STRINGS: [&str; 6] = [
    "id",
    "uri",
    "created_at",
    "content",
    "visibility",
    "spoiler_text",
];

/// `YYYY-MM-DDTHH:MM:SS`, optional fraction, then `Z` or `+HH:MM`: the
/// RFC 3339 form an ISO 8601 instant parser accepts.
fn is_rfc3339_instant(text: &str) -> bool {
    let bytes = text.as_bytes();
    let digits = |range: std::ops::Range<usize>| {
        bytes
            .get(range)
            .is_some_and(|part| part.iter().all(u8::is_ascii_digit))
    };
    let at = |index: usize, byte: u8| bytes.get(index) == Some(&byte);
    if !(digits(0..4)
        && at(4, b'-')
        && digits(5..7)
        && at(7, b'-')
        && digits(8..10)
        && at(10, b'T')
        && digits(11..13)
        && at(13, b':')
        && digits(14..16)
        && at(16, b':')
        && digits(17..19))
    {
        return false;
    }
    let mut rest = &text[19..];
    if let Some(fraction) = rest.strip_prefix('.') {
        let length = fraction.bytes().take_while(u8::is_ascii_digit).count();
        if length == 0 {
            return false;
        }
        rest = &fraction[length..];
    }
    if rest == "Z" {
        return true;
    }
    let offset = rest.as_bytes();
    offset.len() == 6
        && matches!(offset[0], b'+' | b'-')
        && offset[1..3].iter().all(u8::is_ascii_digit)
        && offset[3] == b':'
        && offset[4..6].iter().all(u8::is_ascii_digit)
}

/// Keys of `object` from `required` whose value is missing or not a string.
fn not_strings(object: &Value, required: &[&str]) -> Vec<String> {
    required
        .iter()
        .filter(|key| !object.get(**key).is_some_and(Value::is_string))
        .map(|key| (*key).to_owned())
        .collect()
}

/// Every key seen across the elements of an array, with the types it held.
fn element_types(value: Option<&Value>) -> Value {
    let mut types = Map::new();
    for element in value.and_then(Value::as_array).into_iter().flatten() {
        let Some(fields) = element.as_object() else {
            types.insert("(element)".to_owned(), json!(type_name(element)));
            continue;
        };
        for (key, field) in fields {
            let seen = types.entry(key.clone()).or_insert_with(|| json!([]));
            let name = json!(type_name(field));
            if let Some(list) = seen.as_array_mut()
                && !list.contains(&name)
            {
                list.push(name);
            }
        }
    }
    Value::Object(types)
}

/// Elements of an array whose `key` is missing or not a string.
fn elements_missing_string(value: Option<&Value>, key: &str) -> usize {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|element| !element.get(key).is_some_and(Value::is_string))
        .count()
}

/// Lowercase names of the HTML elements in `html`, without attributes or
/// text, so a parser failure can be tied to markup without logging content.
fn html_tag_names(html: &str) -> Vec<String> {
    let mut names = Vec::new();
    for (index, _) in html.match_indices('<') {
        let after = html[index + 1..].trim_start_matches('/');
        let name = after
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase();
        let name = if name.is_empty() {
            "(bare <)".to_owned()
        } else {
            name
        };
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.sort();
    names
}

/// The values SocialHub's Mastodon library (kmastodon decoding, planetlink
/// mapping) rejects, for one status. Enum values and type names only.
fn client_checks(status: &Value) -> Value {
    let account = status.get("account").unwrap_or(&Value::Null);
    let visibility = status.get("visibility").and_then(Value::as_str);
    let content = status.get("content").and_then(Value::as_str);
    let account_counts = ACCOUNT_COUNTS
        .iter()
        .map(|key| {
            (
                (*key).to_owned(),
                json!(account.get(*key).map_or("missing", type_name)),
            )
        })
        .collect::<Map<_, _>>();
    json!({
        "status_not_string": not_strings(status, &STATUS_REQUIRED_STRINGS),
        "visibility": visibility,
        "visibility_known": visibility.is_some_and(|value| KNOWN_VISIBILITIES.contains(&value)),
        "created_at_rfc3339": status
            .get("created_at")
            .and_then(Value::as_str)
            .is_some_and(is_rfc3339_instant),
        "account_type": type_name(account),
        "account_not_string": not_strings(account, &ACCOUNT_REQUIRED_STRINGS),
        "account_field_values_not_string": elements_missing_string(account.get("fields"), "value"),
        "account_emoji_shortcodes_not_string": elements_missing_string(account.get("emojis"), "shortcode"),
        "account_counts": account_counts,
        "emoji_shortcodes_not_string": elements_missing_string(status.get("emojis"), "shortcode"),
        "media_types": status
            .get("media_attachments")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|media| media.get("type").cloned().unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
        "mentions": element_types(status.get("mentions")),
        "tags": element_types(status.get("tags")),
        "filtered": element_types(status.get("filtered")),
        "application": status.get("application").map(field_types),
        "card": status.get("card").filter(|card| !card.is_null()).map(field_types),
        "poll": status.get("poll").filter(|poll| !poll.is_null()).map(field_types),
        "content_chars": content.map(|text| text.chars().count()),
        "content_tags": content.map(html_tag_names),
        "spoiler_text_chars": status.get("spoiler_text").and_then(Value::as_str).map(|text| text.chars().count()),
    })
}

/// One status of a repeated page, without its text: ids, timestamps, the
/// type of every top-level field, and the same for a boosted status.
fn status_shape((sort_key, cursor_id, value): &TimelineEntry) -> Value {
    let reblog = value.get("reblog").filter(|reblog| !reblog.is_null());
    json!({
        "id": value.get("id"),
        "id_type": value.get("id").map_or("missing", type_name),
        "cursor_id": cursor_id,
        "sort_key": sort_key,
        "created_at": value.get("created_at"),
        "attached": ATTACHED
            .iter()
            .map(|key| ((*key).to_owned(), json!(is_attached(value.get(*key)))))
            .collect::<Map<_, _>>(),
        "media_count": value.get("media_attachments").and_then(Value::as_array).map(Vec::len),
        "fields": field_types(value),
        "checks": client_checks(value),
        "reblog": reblog.map(|reblog| json!({
            "id": reblog.get("id"),
            "created_at": reblog.get("created_at"),
            "fields": field_types(reblog),
            "checks": client_checks(reblog),
        })),
    })
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct RepeatState {
    count: u32,
    first_seen_ms: u64,
    dumped: bool,
}

/// Counts one more request for a page. Returns the state to store and
/// whether this request is the one that dumps the page.
fn record_request(previous: Option<RepeatState>, now_ms: u64) -> (RepeatState, bool) {
    match previous {
        Some(state) if state.dumped => (state, false),
        Some(state) if now_ms.saturating_sub(state.first_seen_ms) <= REPEAT_WINDOW_MS => {
            let count = state.count + 1;
            let dump = count >= REPEAT_THRESHOLD;
            let state = RepeatState {
                count,
                dumped: dump,
                ..state
            };
            (state, dump)
        }
        _ => (
            RepeatState {
                count: 1,
                first_seen_ms: now_ms,
                dumped: false,
            },
            false,
        ),
    }
}

pub(super) fn log_served_page(req: &Request, page: ServedPage<'_>) {
    let Ok(url) = req.url() else {
        return;
    };
    let param = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    let max_id = param("max_id").filter(|value| !value.trim().is_empty());
    let user_agent = req.headers().get("User-Agent").ok().flatten();
    let ids = page
        .entries
        .iter()
        .map(|(_, _, value)| client_id(value))
        .collect::<Vec<_>>();
    let cursor_id_mismatches = page
        .entries
        .iter()
        .filter(|(_, cursor_id, value)| client_id(value) != Some(cursor_id.as_str()))
        .count();
    let (attached, nulls) = page_shape_counts(page.entries);
    let path = url.path().to_owned();

    crate::observability::log_json_event(json!({
        "event": "timeline_page",
        "path": path,
        "account_id": page.viewer_id,
        "user_agent": user_agent,
        "limit": page.limit,
        "items": page.entries.len(),
        "max_id": max_id,
        "min_id": param("min_id"),
        "first_id": page.first_id,
        "next_id": page.next_id,
        "link": page.link,
        "ids": ids,
        "cursor_id_mismatches": cursor_id_mismatches,
        "mastodon_order_inversions": order_inversions(&ids),
        "ids_above_max_id": max_id.as_deref().map(|max_id| ids_above(&ids, max_id)),
        "attached": attached,
        "null_fields": nulls,
    }));

    let Some(max_id) = max_id else {
        return;
    };
    let account = page.viewer_id.unwrap_or("anonymous");
    let digest = Sha256::digest(format!("{account}\n{path}\n{max_id}").as_bytes());
    let state_key = format!(
        "{}/__diagnostics/timeline-repeat/{}",
        url.origin().ascii_serialization(),
        digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    let dump = json!({
        "event": "timeline_page_repeated",
        "path": path,
        "account_id": page.viewer_id,
        "user_agent": user_agent,
        "max_id": max_id,
        "link": page.link,
        "statuses": page.entries.iter().map(status_shape).collect::<Vec<_>>(),
    });
    crate::deferred::defer(async move {
        let _ = count_and_maybe_dump(&state_key, dump).await;
    });
}

async fn count_and_maybe_dump(state_key: &str, dump: Value) -> worker::Result<()> {
    let cache = Cache::default();
    let previous = match cache.get(state_key, true).await? {
        Some(mut stored) => stored.json::<RepeatState>().await.ok(),
        None => None,
    };
    let now_ms = js_sys::Date::now().max(0.0) as u64;
    let (state, dump_now) = record_request(previous, now_ms);
    if dump_now {
        let mut dump = dump;
        if let Some(object) = dump.as_object_mut() {
            object.insert("requests_in_window".to_owned(), json!(state.count));
        }
        crate::observability::log_json_event(dump);
    }
    if previous != Some(state) {
        let mut response = Response::from_json(&state)?;
        response.headers_mut().set(
            "Cache-Control",
            &format!("max-age={REPEAT_STATE_TTL_SECONDS}"),
        )?;
        cache.put(state_key, response).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(sort_key: &str, id: &str, value: Value) -> TimelineEntry {
        let mut value = value;
        value["id"] = json!(id);
        (sort_key.to_owned(), id.to_owned(), value)
    }

    #[test]
    fn mastodon_ordering_ranks_longer_ids_newer() {
        assert_eq!(mastodon_id_cmp("100", "99"), Ordering::Greater);
        assert_eq!(mastodon_id_cmp("ab", "aa"), Ordering::Greater);
        assert_eq!(mastodon_id_cmp("aa", "aa"), Ordering::Equal);
    }

    #[test]
    fn inversions_count_pairs_not_descending_by_mastodon_order() {
        let ids = [Some("f0"), Some("a0"), Some("c0"), Some("b0")];
        // f0 > a0 holds; a0 > c0 fails; c0 > b0 holds.
        assert_eq!(order_inversions(&ids), 1);
        assert_eq!(order_inversions(&[Some("9"), None, Some("1")]), 2);
        assert_eq!(order_inversions(&[Some("3"), Some("2"), Some("1")]), 0);
    }

    #[test]
    fn ids_above_max_id_use_mastodon_order() {
        let ids = [Some("ff"), Some("0a"), Some("123"), Some("80")];
        assert_eq!(ids_above(&ids, "80"), 2);
    }

    #[test]
    fn third_request_within_the_window_dumps_once() {
        let (first, dump) = record_request(None, 1_000);
        assert!(!dump);
        let (second, dump) = record_request(Some(first), 20_000);
        assert!(!dump);
        let (third, dump) = record_request(Some(second), 40_000);
        assert!(dump);
        let (fourth, dump) = record_request(Some(third), 50_000);
        assert!(!dump);
        let (_, dump) = record_request(Some(fourth), 500_000);
        assert!(!dump, "a dumped page stays dumped");
    }

    #[test]
    fn the_window_starts_at_the_first_request() {
        let (first, _) = record_request(None, 0);
        let (second, _) = record_request(Some(first), 59_000);
        let (third, dump) = record_request(Some(second), 61_000);
        assert!(!dump);
        assert_eq!(third.count, 1);
        assert_eq!(third.first_seen_ms, 61_000);
    }

    #[test]
    fn page_counts_attached_objects_and_null_fields() {
        let entries = vec![
            entry(
                "2",
                "b",
                json!({ "reblog": { "id": "x" }, "card": null, "media_attachments": [] }),
            ),
            entry(
                "1",
                "a",
                json!({ "reblog": null, "card": null, "media_attachments": [{}] }),
            ),
        ];
        let (attached, nulls) = page_shape_counts(&entries);
        assert_eq!(attached["reblog"], json!(1));
        assert_eq!(attached["media_attachments"], json!(1));
        assert_eq!(attached["card"], json!(0));
        assert_eq!(nulls["card"], json!(2));
        assert_eq!(nulls["reblog"], json!(1));
    }

    #[test]
    fn status_shape_keeps_types_not_text() {
        let shape = status_shape(&entry(
            "2026-01-01T00:00:00Z",
            "abc",
            json!({ "content": "<p>secret</p>", "created_at": "2026-01-01T00:00:00.000Z", "poll": null }),
        ));
        assert_eq!(shape["fields"]["content"], json!("string"));
        assert_eq!(shape["fields"]["poll"], json!("null"));
        assert_eq!(shape["id_type"], json!("string"));
        assert!(!shape.to_string().contains("secret"));
    }

    #[test]
    fn rfc3339_instants_accept_what_an_iso_parser_reads() {
        assert!(is_rfc3339_instant("2026-12-02T10:11:11.007Z"));
        assert!(is_rfc3339_instant("2026-12-02T10:11:11Z"));
        assert!(is_rfc3339_instant("2026-12-02T10:11:11.123456+09:00"));
        assert!(!is_rfc3339_instant("2026-12-02 10:11:11"));
        assert!(!is_rfc3339_instant("2026-12-02T10:11:11"));
        assert!(!is_rfc3339_instant("2026-12-02T10:11:11.Z"));
        assert!(!is_rfc3339_instant(""));
    }

    #[test]
    fn client_checks_flag_values_the_client_rejects_without_text() {
        let checks = client_checks(&json!({
            "id": "a",
            "uri": "https://example.com/a",
            "created_at": "2026-12-02 10:11:11",
            "content": "<p>secret <a href=\"x\">link</a><br/>3 < 4</p>",
            "visibility": "local",
            "spoiler_text": null,
            "account": {
                "id": "1", "username": "alice", "acct": "alice", "url": null,
                "display_name": "Alice", "note": "", "avatar": "a", "header": "h",
                "created_at": "2026-01-01T00:00:00.000Z",
                "fields": [{ "name": "web", "value": null }, { "name": "x", "value": "y" }],
                "emojis": [{ "shortcode": null }],
                "followers_count": "3",
            },
            "emojis": [],
            "media_attachments": [{ "type": "image" }, { "type": null }],
            "tags": [{ "name": "t", "history": [{ "uses": "1" }] }],
        }));
        assert_eq!(checks["status_not_string"], json!(["spoiler_text"]));
        assert_eq!(checks["visibility_known"], json!(false));
        assert_eq!(checks["created_at_rfc3339"], json!(false));
        assert_eq!(checks["account_not_string"], json!(["url"]));
        assert_eq!(checks["account_field_values_not_string"], json!(1));
        assert_eq!(checks["account_emoji_shortcodes_not_string"], json!(1));
        assert_eq!(checks["account_counts"]["followers_count"], json!("string"));
        assert_eq!(checks["account_counts"]["statuses_count"], json!("missing"));
        assert_eq!(checks["media_types"], json!(["image", null]));
        assert_eq!(checks["tags"]["history"], json!(["array"]));
        assert_eq!(checks["content_tags"], json!(["(bare <)", "a", "br", "p"]));
        let text = checks.to_string();
        assert!(!text.contains("secret") && !text.contains("Alice") && !text.contains("link"));
    }
}
