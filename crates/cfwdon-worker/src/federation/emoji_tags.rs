//! ActivityPub `Emoji` tags: the custom emojis a remote object or actor declares.

use crate::content_helpers::sanitize_remote_http_url;
use cfwdon_core::{CustomEmoji, is_custom_emoji_shortcode};
use std::collections::HashMap;

pub(crate) type FederatedEmojiMap = HashMap<String, CustomEmoji>;

pub(crate) fn extract_federated_emojis_from_activitypub_object(
    object: &serde_json::Value,
) -> FederatedEmojiMap {
    let mut emojis = FederatedEmojiMap::new();
    for tag in activitypub_tag_entries(object) {
        let Some(emoji) = parse_activitypub_emoji_tag(tag) else {
            continue;
        };
        emojis.insert(emoji.shortcode.clone(), emoji);
    }
    emojis
}

fn activitypub_tag_entries<'a>(
    object: &'a serde_json::Value,
) -> Box<dyn Iterator<Item = &'a serde_json::Value> + 'a> {
    match object.get("tag") {
        Some(serde_json::Value::Array(tags)) => Box::new(tags.iter()),
        Some(tag @ serde_json::Value::Object(_)) => Box::new(std::iter::once(tag)),
        _ => Box::new(std::iter::empty()),
    }
}

fn parse_activitypub_emoji_tag(tag: &serde_json::Value) -> Option<CustomEmoji> {
    let tag_type = tag
        .get("type")
        .or_else(|| tag.get("@type"))
        .and_then(serde_json::Value::as_str)?;
    if !tag_type.eq_ignore_ascii_case("emoji") {
        return None;
    }

    let shortcode = normalize_activitypub_shortcode(tag.get("name").and_then(|v| v.as_str())?)?;
    let url = emoji_icon_url(tag.get("icon")?)?;
    let static_url = tag
        .get("icon")
        .and_then(emoji_static_icon_url)
        .unwrap_or_else(|| url.clone());

    Some(CustomEmoji {
        shortcode,
        url,
        static_url,
        visible_in_picker: false,
        category: None,
    })
}

fn normalize_activitypub_shortcode(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let shortcode = trimmed
        .strip_prefix(':')
        .and_then(|value| value.strip_suffix(':'))
        .unwrap_or(trimmed);
    if shortcode.is_empty() || !is_custom_emoji_shortcode(shortcode) {
        return None;
    }
    Some(shortcode.to_owned())
}

fn emoji_icon_url(icon: &serde_json::Value) -> Option<String> {
    let raw = icon
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            icon.get("url")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        })?;
    sanitize_remote_http_url(Some(raw.as_str()))
}

fn emoji_static_icon_url(icon: &serde_json::Value) -> Option<String> {
    let raw = icon
        .get("staticUrl")
        .or_else(|| icon.get("static_url"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    sanitize_remote_http_url(Some(raw))
}
