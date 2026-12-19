//! Links in status HTML: bare URLs, `@mentions` and `#hashtags` become
//! Mastodon-style anchors, and remote HTML keeps its own anchors through an
//! allowlist sanitizer.
//!
//! Every linkify pass skips text inside an existing `<a>`, so passes are
//! idempotent and safe on stored `content_html` from before links existed.

use crate::identity::{instance_base_url, instance_host};
use crate::time_html::escape_html;
use cfwdon_core::AppConfig;

/// One resolvable mention: `acct` is `user@host`, lowercase, host always present.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MentionLink {
    pub(crate) acct: String,
    pub(crate) href: String,
}

impl MentionLink {
    /// Build from a Mastodon API mention (`{acct, url}`); local accts carry no host.
    pub(crate) fn from_mastodon_mention(
        mention: &serde_json::Value,
        config: &AppConfig,
    ) -> Option<Self> {
        let acct = mention.get("acct")?.as_str()?;
        let href = mention.get("url")?.as_str()?;
        Some(Self {
            acct: normalize_acct(acct, config),
            href: href.to_owned(),
        })
    }

    /// Build from an ActivityPub `Mention` tag (`{name: "@user[@host]", href}`).
    pub(crate) fn from_activitypub_tag(
        tag: &serde_json::Value,
        config: &AppConfig,
    ) -> Option<Self> {
        if tag.get("type")?.as_str()? != "Mention" {
            return None;
        }
        let name = tag.get("name")?.as_str()?.trim_start_matches('@');
        let href = tag.get("href")?.as_str()?;
        Some(Self {
            acct: normalize_acct(name, config),
            href: href.to_owned(),
        })
    }
}

fn normalize_acct(acct: &str, config: &AppConfig) -> String {
    let acct = acct.to_ascii_lowercase();
    if acct.contains('@') {
        acct
    } else {
        format!("{acct}@{}", instance_host(config).to_ascii_lowercase())
    }
}

/// What a full linkify pass may link besides bare URLs.
pub(crate) struct LinkTargets<'a> {
    instance_host: String,
    hashtag_base_url: Option<String>,
    mentions: &'a [MentionLink],
}

impl<'a> LinkTargets<'a> {
    pub(crate) fn new(config: &AppConfig, mentions: &'a [MentionLink]) -> Self {
        Self {
            instance_host: instance_host(config).to_ascii_lowercase(),
            hashtag_base_url: Some(format!("{}/tags/", instance_base_url(config))),
            mentions,
        }
    }

    pub(crate) fn mentions_only(config: &AppConfig, mentions: &'a [MentionLink]) -> Self {
        Self {
            hashtag_base_url: None,
            ..Self::new(config, mentions)
        }
    }

    fn mention_href(&self, username: &str, domain: Option<&str>) -> Option<&str> {
        let acct = format!(
            "{}@{}",
            username.to_ascii_lowercase(),
            domain.map_or_else(|| self.instance_host.clone(), str::to_ascii_lowercase)
        );
        self.mentions
            .iter()
            .find(|mention| mention.acct == acct)
            .map(|mention| mention.href.as_str())
    }
}

/// Link bare `http(s)://` URLs only.
pub(crate) fn linkify_urls_in_html(html: &str) -> String {
    if !html.contains("http") {
        return html.to_owned();
    }
    map_text_outside_anchors(html, |text, output| linkify_text(text, None, output))
}

/// Link bare URLs, then `#hashtags` and resolvable `@mentions`.
pub(crate) fn linkify_status_html(html: &str, targets: &LinkTargets<'_>) -> String {
    map_text_outside_anchors(html, |text, output| {
        linkify_text(text, Some(targets), output)
    })
}

fn map_text_outside_anchors(html: &str, mut on_text: impl FnMut(&str, &mut String)) -> String {
    let mut output = String::with_capacity(html.len() + 64);
    let mut anchor_depth = 0usize;
    let mut rest = html;
    while !rest.is_empty() {
        if rest.starts_with('<') {
            let end = rest.find('>').map_or(rest.len(), |index| index + 1);
            let tag = &rest[..end];
            match tag_name(tag) {
                Some(("a", false)) => anchor_depth += 1,
                Some(("a", true)) => anchor_depth = anchor_depth.saturating_sub(1),
                _ => {}
            }
            output.push_str(tag);
            rest = &rest[end..];
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            if anchor_depth == 0 {
                on_text(&rest[..end], &mut output);
            } else {
                output.push_str(&rest[..end]);
            }
            rest = &rest[end..];
        }
    }
    output
}

/// Lowercase tag name and whether it is a closing tag, for `<a ...>` / `</a>`.
fn tag_name(tag: &str) -> Option<(&'static str, bool)> {
    let inner = tag.strip_prefix('<')?;
    let (closing, inner) = match inner.strip_prefix('/') {
        Some(rest) => (true, rest),
        None => (false, inner),
    };
    let name_end = inner
        .find(|ch: char| !ch.is_ascii_alphanumeric())
        .unwrap_or(inner.len());
    let name = &inner[..name_end];
    ALLOWED_TAGS
        .iter()
        .find(|allowed| allowed.eq_ignore_ascii_case(name))
        .map(|allowed| (*allowed, closing))
}

/// Linkify one escaped text run. The only entity allowed inside a URL is
/// `&amp;`; `&quot;`, `&#39;`, `&lt;` and `&gt;` end it like their raw characters.
fn linkify_text(text: &str, targets: Option<&LinkTargets<'_>>, output: &mut String) {
    let mut cursor = 0;
    let mut plain_start = 0;
    while let Some(start) = next_url_start(text, cursor) {
        let raw_end = scan_url_end(text, start);
        let decoded = text[start..raw_end].replace("&amp;", "&");
        let url = trim_url_candidate(&decoded);
        if !is_linkable_url(url) {
            cursor = raw_end;
            continue;
        }
        link_handles(&text[plain_start..start], targets, output);
        let escaped_url = escape_html(url);
        output.push_str("<a href=\"");
        output.push_str(&escaped_url);
        output.push_str(
            "\" target=\"_blank\" rel=\"nofollow noopener noreferrer\" translate=\"no\">",
        );
        output.push_str(&escaped_url);
        output.push_str("</a>");
        let trailing = &decoded[url.len()..];
        cursor = raw_end;
        plain_start = raw_end;
        if !trailing.is_empty() {
            // Trimmed punctuation goes back to plain text so a following
            // `#tag` or `@user` is still seen.
            link_handles(&escape_html(trailing), targets, output);
        }
    }
    link_handles(&text[plain_start..], targets, output);
}

fn next_url_start(text: &str, from: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    (from..bytes.len()).find(|&index| {
        let candidate = &bytes[index..];
        let has_scheme = starts_with_ignore_ascii_case(candidate, b"https://")
            || starts_with_ignore_ascii_case(candidate, b"http://");
        has_scheme && (index == 0 || !bytes[index - 1].is_ascii_alphanumeric())
    })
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

/// Drop trailing sentence punctuation, unbalanced closing brackets, and a
/// lone trailing `&`.
fn trim_url_candidate(url: &str) -> &str {
    let mut end = url.len();
    while let Some(last) = url[..end].chars().last() {
        let trimmed = &url[..end];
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
    &url[..end]
}

fn is_linkable_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|parsed| {
        matches!(parsed.scheme(), "http" | "https")
            && parsed.host_str().is_some_and(|host| !host.is_empty())
    })
}

fn is_handle_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Link `#hashtags` and resolvable `@mentions` in escaped text with no URLs.
/// Grammar matches `extract_hashtags_from_text` and
/// `extract_account_handles_from_text`; `&#39;` is an entity, not a tag.
fn link_handles(text: &str, targets: Option<&LinkTargets<'_>>, output: &mut String) {
    let Some(targets) = targets else {
        output.push_str(text);
        return;
    };
    let bytes = text.as_bytes();
    let mut copied = 0;
    let mut index = 0;
    while index < bytes.len() {
        let sigil = bytes[index];
        let at_boundary =
            index == 0 || !(is_handle_char(bytes[index - 1]) || bytes[index - 1] == b'&');
        if !(matches!(sigil, b'#' | b'@') && at_boundary) {
            index += 1;
            continue;
        }
        let name_end = (index + 1..bytes.len())
            .find(|&end| !is_handle_char(bytes[end]))
            .unwrap_or(bytes.len());
        if name_end == index + 1 {
            index += 1;
            continue;
        }
        let name = &text[index + 1..name_end];
        let (anchor, end) = if sigil == b'#' {
            let all_digits = name.bytes().all(|byte| byte.is_ascii_digit());
            let base = targets.hashtag_base_url.as_deref().filter(|_| !all_digits);
            let anchor = base.map(|base| {
                format!(
                    "<a href=\"{base}{}\" class=\"mention hashtag\" rel=\"tag\">#<span>{name}</span></a>",
                    name.to_ascii_lowercase()
                )
            });
            (anchor, name_end)
        } else {
            let (domain, end) = mention_domain(text, name_end);
            let anchor = targets.mention_href(name, domain).map(|href| {
                format!(
                    "<span class=\"h-card\" translate=\"no\"><a href=\"{}\" class=\"u-url mention\">@<span>{name}</span></a></span>",
                    escape_html(href)
                )
            });
            (anchor, end)
        };
        if let Some(anchor) = anchor {
            output.push_str(&text[copied..index]);
            output.push_str(&anchor);
            copied = end;
        }
        index = end;
    }
    output.push_str(&text[copied..]);
}

/// The `@host` after a mention's username, without trailing dots or hyphens.
fn mention_domain(text: &str, name_end: usize) -> (Option<&str>, usize) {
    let bytes = text.as_bytes();
    if bytes.get(name_end) != Some(&b'@') {
        return (None, name_end);
    }
    let start = name_end + 1;
    let raw_end = (start..bytes.len())
        .find(|&end| !(bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'-' | b'.')))
        .unwrap_or(bytes.len());
    let domain = text[start..raw_end].trim_end_matches(['.', '-']);
    if domain.contains('.') {
        (Some(domain), start + domain.len())
    } else {
        (None, name_end)
    }
}

const ALLOWED_TAGS: [&str; 4] = ["a", "br", "p", "span"];
const DROPPED_CONTENT_TAGS: [&str; 5] = ["script", "style", "template", "noscript", "title"];
const ALLOWED_CLASSES: [&str; 6] = [
    "ellipsis",
    "h-card",
    "hashtag",
    "invisible",
    "mention",
    "u-url",
];

/// Convert untrusted federated HTML into safe markup that keeps `<p>`, `<br>`,
/// `<span>` and `<a href="http(s)://...">`, plus the Mastodon classes clients
/// use to shorten links and recognize mentions. Every other tag is dropped
/// (its text kept, escaped), and `<script>`-like elements lose their content.
pub(crate) fn sanitize_remote_status_html(html: &str) -> String {
    let mut output = String::with_capacity(html.len());
    let mut open: Vec<&'static str> = Vec::new();
    let mut anchors_kept: Vec<bool> = Vec::new();
    let mut rest = html;
    while !rest.is_empty() {
        let Some(tag_start) = rest.find('<') else {
            output.push_str(&escape_html(&decode_entities(rest)));
            break;
        };
        output.push_str(&escape_html(&decode_entities(&rest[..tag_start])));
        rest = &rest[tag_start..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.find("-->").map_or("", |end| &comment[end + 3..]);
            continue;
        }
        let Some(tag) = parse_tag(rest) else {
            output.push_str("&lt;");
            rest = &rest[1..];
            continue;
        };
        rest = &rest[tag.len..];
        if !tag.closing
            && let Some(dropped) = DROPPED_CONTENT_TAGS
                .iter()
                .find(|name| name.eq_ignore_ascii_case(&tag.name))
        {
            rest = skip_past_closing_tag(rest, dropped);
            continue;
        }
        let Some(name) = ALLOWED_TAGS
            .iter()
            .copied()
            .find(|name| name.eq_ignore_ascii_case(&tag.name))
        else {
            continue;
        };
        if name == "br" {
            if !tag.closing {
                output.push_str("<br />");
            }
            continue;
        }
        if tag.closing {
            if name == "a" && anchors_kept.pop() != Some(true) {
                continue;
            }
            if let Some(position) = open.iter().rposition(|open_name| *open_name == name) {
                for closed in open.drain(position..).rev() {
                    output.push_str("</");
                    output.push_str(closed);
                    output.push('>');
                }
            }
            continue;
        }
        match name {
            "a" => {
                let href = tag
                    .attribute("href")
                    .map(|href| decode_entities(href.trim()))
                    .filter(|href| is_linkable_url(href));
                anchors_kept.push(href.is_some());
                let Some(href) = href else {
                    continue;
                };
                output.push_str("<a href=\"");
                output.push_str(&escape_html(&href));
                output.push('"');
                push_class_attribute(&tag, &mut output);
                output.push_str(" target=\"_blank\" rel=\"nofollow noopener noreferrer\">");
            }
            "span" => {
                output.push_str("<span");
                push_class_attribute(&tag, &mut output);
                output.push('>');
            }
            _ => {
                output.push('<');
                output.push_str(name);
                output.push('>');
            }
        }
        open.push(name);
    }
    for closed in open.into_iter().rev() {
        output.push_str("</");
        output.push_str(closed);
        output.push('>');
    }
    if !output.contains("<p>") {
        output = format!("<p>{output}</p>");
    }
    linkify_urls_in_html(&output)
}

fn push_class_attribute(tag: &ParsedTag<'_>, output: &mut String) {
    let classes = tag
        .attribute("class")
        .map(|class| {
            class
                .split_ascii_whitespace()
                .filter(|class| ALLOWED_CLASSES.contains(class))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    if !classes.is_empty() {
        output.push_str(" class=\"");
        output.push_str(&classes);
        output.push('"');
    }
}

fn skip_past_closing_tag<'a>(rest: &'a str, name: &str) -> &'a str {
    let lower = rest.to_ascii_lowercase();
    let needle = format!("</{name}");
    match lower.find(&needle) {
        Some(start) => rest[start..]
            .find('>')
            .map_or("", |end| &rest[start + end + 1..]),
        None => "",
    }
}

struct ParsedTag<'a> {
    name: String,
    closing: bool,
    attributes: Vec<(String, &'a str)>,
    len: usize,
}

impl ParsedTag<'_> {
    fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| *value)
    }
}

/// Parse `<name attr="v" attr='v' attr=v attr>` or `</name>` at the start of
/// `input`. Quoted values may contain `>`.
fn parse_tag(input: &str) -> Option<ParsedTag<'_>> {
    let bytes = input.as_bytes();
    let mut index = 1;
    let closing = bytes.get(index) == Some(&b'/');
    if closing {
        index += 1;
    }
    let name_start = index;
    while index < bytes.len() && bytes[index].is_ascii_alphanumeric() {
        index += 1;
    }
    if index == name_start || !bytes[name_start].is_ascii_alphabetic() {
        return None;
    }
    let name = input[name_start..index].to_ascii_lowercase();
    let mut attributes = Vec::new();
    loop {
        while index < bytes.len() && (bytes[index].is_ascii_whitespace() || bytes[index] == b'/') {
            index += 1;
        }
        match bytes.get(index) {
            None => return None,
            Some(b'>') => {
                return Some(ParsedTag {
                    name,
                    closing,
                    attributes,
                    len: index + 1,
                });
            }
            Some(_) => {}
        }
        let key_start = index;
        while index < bytes.len()
            && !bytes[index].is_ascii_whitespace()
            && !matches!(bytes[index], b'=' | b'>' | b'/')
        {
            index += 1;
        }
        let key = input[key_start..index].to_ascii_lowercase();
        let mut value = "";
        if bytes.get(index) == Some(&b'=') {
            index += 1;
            match bytes.get(index) {
                Some(&quote @ (b'"' | b'\'')) => {
                    let value_start = index + 1;
                    let value_end = input[value_start..]
                        .find(quote as char)
                        .map(|end| value_start + end)?;
                    value = &input[value_start..value_end];
                    index = value_end + 1;
                }
                _ => {
                    let value_start = index;
                    while index < bytes.len()
                        && !bytes[index].is_ascii_whitespace()
                        && bytes[index] != b'>'
                    {
                        index += 1;
                    }
                    value = &input[value_start..index];
                }
            }
        }
        if !key.is_empty() {
            attributes.push((key, value));
        }
    }
}

pub(crate) fn decode_entities(value: &str) -> String {
    if !value.contains('&') {
        return value.to_owned();
    }
    let mut output = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(start) = rest.find('&') {
        output.push_str(&rest[..start]);
        rest = &rest[start..];
        let decoded = rest.find(';').filter(|end| *end <= 10).and_then(|end| {
            let entity = &rest[1..end];
            let ch = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => entity
                    .strip_prefix("#x")
                    .or_else(|| entity.strip_prefix("#X"))
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .or_else(|| entity.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                    .and_then(char::from_u32),
            }?;
            Some((ch, end + 1))
        });
        match decoded {
            Some((ch, len)) => {
                output.push(ch);
                rest = &rest[len..];
            }
            None => {
                output.push('&');
                rest = &rest[1..];
            }
        }
    }
    output.push_str(rest);
    output
}

#[cfg(test)]
#[path = "content_links/unit_tests.rs"]
mod unit_tests;
