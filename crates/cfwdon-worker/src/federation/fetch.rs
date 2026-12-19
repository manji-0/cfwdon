use crate::content_links::sanitize_remote_status_html;
use cfwdon_domain::{
    AccountHandle, RemoteActorAuthorityIssue, remote_actor_id_authority_allowed,
    remote_actor_public_key_owner_allowed, remote_actor_related_uri_authority_allowed,
    remote_actor_uri_matches_acct_domain, remote_http_authority,
    webfinger_link_is_activitypub_type,
};
use futures_util::future::LocalBoxFuture;
use std::cell::RefCell;
use std::collections::HashSet;
use std::net::IpAddr;
use std::rc::Rc;
use url::Url;
use worker::{Error, Result};

use super::{
    FederatedEmojiMap, extract_federated_emojis_from_activitypub_object, fetch_remote_http_json,
    validate_remote_actor_profile_url,
};

#[derive(Debug, Clone)]
#[cfg_attr(test, derive(Default))]
pub(crate) struct RemoteActorProfile {
    pub(crate) actor_uri: String,
    pub(crate) username: String,
    pub(crate) domain: String,
    pub(crate) locked: bool,
    pub(crate) bot: bool,
    pub(crate) discoverable: bool,
    pub(crate) indexable: bool,
    pub(crate) inbox_uri: String,
    pub(crate) shared_inbox_uri: Option<String>,
    pub(crate) public_key_id: String,
    pub(crate) public_key_pem: String,
    pub(crate) display_name: String,
    pub(crate) summary_html: String,
    pub(crate) profile_url: Option<String>,
    pub(crate) avatar_url: Option<String>,
    pub(crate) header_url: Option<String>,
    /// Custom emojis used in `display_name` / `summary_html`, as a JSON
    /// `{shortcode: CustomEmoji}` map (`{}` when none).
    pub(crate) emojis_json: String,
}

#[derive(Debug)]
pub(crate) struct FetchedRemoteActorProfile {
    pub(crate) document: serde_json::Value,
    pub(crate) profile: RemoteActorProfile,
}

pub(crate) async fn resolve_webfinger_actor_uri(handle: &AccountHandle) -> Result<String> {
    let domain = handle
        .domain
        .as_deref()
        .ok_or_else(|| Error::RustError("remote handle is missing domain".to_owned()))?;
    let resource = format!("acct:{}@{}", handle.username, domain);
    let encoded_resource =
        url::form_urlencoded::byte_serialize(resource.as_bytes()).collect::<String>();
    let webfinger_url = format!(
        "https://{}/.well-known/webfinger?resource={}",
        domain, encoded_resource
    );
    let webfinger_url = parse_remote_http_url(&webfinger_url)?;
    let webfinger: serde_json::Value = fetch_remote_http_json(
        webfinger_url.as_str(),
        "application/jrd+json, application/json",
    )
    .await?;
    let actor_uri = webfinger
        .get("links")
        .and_then(serde_json::Value::as_array)
        .and_then(|links| select_webfinger_self_link(links))
        .ok_or_else(|| {
            Error::RustError("webfinger response did not include a self link".to_owned())
        })?;
    if remote_http_authority(&actor_uri).is_none() {
        return Err(Error::RustError(
            "webfinger self link is not a valid http(s) URL".to_owned(),
        ));
    }
    if !remote_actor_uri_matches_acct_domain(&actor_uri, domain) {
        return Err(Error::RustError(
            "webfinger self link authority did not match account domain".to_owned(),
        ));
    }
    Ok(actor_uri)
}

fn select_webfinger_self_link(links: &[serde_json::Value]) -> Option<String> {
    let typed = links.iter().find_map(|link| {
        let rel = link.get("rel").and_then(serde_json::Value::as_str)?;
        let href = link.get("href").and_then(serde_json::Value::as_str)?;
        let link_type = link.get("type").and_then(serde_json::Value::as_str);
        (rel == "self" && webfinger_link_is_activitypub_type(link_type)).then(|| href.to_owned())
    });
    typed.or_else(|| {
        links.iter().find_map(|link| {
            let rel = link.get("rel").and_then(serde_json::Value::as_str)?;
            let href = link.get("href").and_then(serde_json::Value::as_str)?;
            (rel == "self").then(|| href.to_owned())
        })
    })
}

pub(crate) async fn fetch_remote_actor_profile(actor_uri: &str) -> Result<RemoteActorProfile> {
    Ok(fetch_remote_actor_profile_with_document(actor_uri)
        .await?
        .profile)
}

pub(crate) async fn fetch_remote_actor_profile_with_document(
    actor_uri: &str,
) -> Result<FetchedRemoteActorProfile> {
    let actor_url = parse_remote_http_url(actor_uri)?;
    let document = fetch_remote_activitypub_document(actor_url.as_str()).await?;
    let profile = parse_remote_actor_profile_document(&document, actor_uri)?;
    validate_remote_actor_profile_urls(&profile).await?;
    Ok(FetchedRemoteActorProfile { document, profile })
}

pub(crate) fn parse_remote_actor_profile_document(
    actor: &serde_json::Value,
    fetched_actor_uri: &str,
) -> Result<RemoteActorProfile> {
    let canonical_actor_uri = remote_actor_canonical_uri(actor, fetched_actor_uri);
    remote_actor_id_authority_allowed(fetched_actor_uri, &canonical_actor_uri)
        .map_err(remote_actor_authority_error)?;
    let actor_url = parse_remote_http_url(&canonical_actor_uri)?;
    let (public_key_id, public_key_pem) = remote_actor_public_key(actor)?;
    let public_key_owner = actor
        .get("publicKey")
        .and_then(|value| value.get("owner"))
        .and_then(serde_json::Value::as_str);
    remote_actor_public_key_owner_allowed(&canonical_actor_uri, public_key_owner)
        .map_err(remote_actor_authority_error)?;
    let flags = remote_actor_profile_flags(actor);
    let media = remote_actor_profile_media(actor);
    let inbox_uri =
        required_remote_actor_string(actor, "inbox", "remote actor document is missing inbox")?;
    let shared_inbox_uri = remote_actor_shared_inbox_uri(actor);
    ensure_remote_actor_endpoint_authorities(
        &canonical_actor_uri,
        &inbox_uri,
        shared_inbox_uri.as_deref(),
        &public_key_id,
    )?;

    Ok(RemoteActorProfile {
        actor_uri: canonical_actor_uri,
        username: remote_actor_username(actor, &actor_url),
        domain: remote_actor_domain(&actor_url),
        locked: flags.locked,
        bot: flags.bot,
        discoverable: flags.discoverable,
        indexable: flags.indexable,
        inbox_uri,
        shared_inbox_uri,
        public_key_id,
        public_key_pem,
        display_name: remote_actor_optional_string(actor, "name"),
        summary_html: sanitize_remote_actor_summary_html(&remote_actor_optional_string(
            actor, "summary",
        )),
        profile_url: media.profile_url,
        avatar_url: media.avatar_url,
        header_url: media.header_url,
        emojis_json: remote_actor_emojis_json(actor),
    })
}

fn ensure_remote_actor_endpoint_authorities(
    actor_uri: &str,
    inbox_uri: &str,
    shared_inbox_uri: Option<&str>,
    public_key_id: &str,
) -> Result<()> {
    remote_actor_related_uri_authority_allowed(
        actor_uri,
        inbox_uri,
        RemoteActorAuthorityIssue::CrossAuthorityInbox,
    )
    .map_err(remote_actor_authority_error)?;
    if let Some(shared_inbox_uri) = shared_inbox_uri {
        remote_actor_related_uri_authority_allowed(
            actor_uri,
            shared_inbox_uri,
            RemoteActorAuthorityIssue::CrossAuthoritySharedInbox,
        )
        .map_err(remote_actor_authority_error)?;
    }
    remote_actor_related_uri_authority_allowed(
        actor_uri,
        public_key_id,
        RemoteActorAuthorityIssue::CrossAuthorityPublicKey,
    )
    .map_err(remote_actor_authority_error)?;
    Ok(())
}

fn remote_actor_authority_error(issue: RemoteActorAuthorityIssue) -> Error {
    Error::RustError(match issue {
        RemoteActorAuthorityIssue::InvalidActorUri => {
            "remote actor URI is missing a valid http(s) authority".to_owned()
        }
        RemoteActorAuthorityIssue::InvalidRelatedUri => {
            "remote actor related URI is missing a valid http(s) authority".to_owned()
        }
        RemoteActorAuthorityIssue::CrossAuthorityId => {
            "remote actor document id authority did not match fetched URI".to_owned()
        }
        RemoteActorAuthorityIssue::CrossAuthorityInbox => {
            "remote actor inbox authority did not match actor URI".to_owned()
        }
        RemoteActorAuthorityIssue::CrossAuthoritySharedInbox => {
            "remote actor sharedInbox authority did not match actor URI".to_owned()
        }
        RemoteActorAuthorityIssue::CrossAuthorityPublicKey => {
            "remote actor publicKey.id authority did not match actor URI".to_owned()
        }
        RemoteActorAuthorityIssue::PublicKeyOwnerMismatch => {
            "remote actor publicKey.owner did not match actor URI".to_owned()
        }
    })
}

/// Prefer webfinger username when present; reject document preferredUsername mismatch.
pub(crate) fn ensure_remote_actor_username_matches_handle(
    profile: &RemoteActorProfile,
    expected_username: &str,
) -> Result<()> {
    let expected = expected_username.trim().to_ascii_lowercase();
    if expected.is_empty() {
        return Ok(());
    }
    if profile.username != expected {
        return Err(Error::RustError(
            "remote actor preferredUsername did not match looked-up handle".to_owned(),
        ));
    }
    Ok(())
}

fn remote_actor_canonical_uri(actor: &serde_json::Value, fallback_actor_uri: &str) -> String {
    actor
        .get("id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or(fallback_actor_uri)
        .to_owned()
}

fn remote_actor_username(actor: &serde_json::Value, actor_url: &Url) -> String {
    actor
        .get("preferredUsername")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| {
            actor_url
                .path_segments()
                .and_then(|mut segments| segments.next_back())
                .unwrap_or("remote")
        })
        .to_ascii_lowercase()
}

fn remote_actor_domain(actor_url: &Url) -> String {
    actor_url
        .host_str()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn remote_actor_shared_inbox_uri(actor: &serde_json::Value) -> Option<String> {
    actor
        .get("endpoints")
        .and_then(|value| value.get("sharedInbox"))
        .and_then(serde_json::Value::as_str)
        .map(ToOwned::to_owned)
}

fn remote_actor_optional_string(actor: &serde_json::Value, field: &str) -> String {
    actor
        .get(field)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// Keep only emojis the profile text uses, so the stored map stays small.
fn remote_actor_emojis_json(actor: &serde_json::Value) -> String {
    let texts = [
        remote_actor_optional_string(actor, "name"),
        remote_actor_optional_string(actor, "summary"),
    ];
    let emojis = extract_federated_emojis_from_activitypub_object(actor)
        .into_iter()
        .filter(|(shortcode, _)| {
            let needle = format!(":{shortcode}:");
            texts.iter().any(|text| text.contains(&needle))
        })
        .collect::<FederatedEmojiMap>();
    serde_json::to_string(&emojis).unwrap_or_else(|_| "{}".to_owned())
}

fn sanitize_remote_actor_summary_html(summary: &str) -> String {
    if summary.trim().is_empty() {
        return String::new();
    }
    sanitize_remote_status_html(summary)
}

fn required_remote_actor_string(
    actor: &serde_json::Value,
    field: &str,
    missing_message: &str,
) -> Result<String> {
    actor
        .get(field)
        .and_then(serde_json::Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| Error::RustError(missing_message.to_owned()))
}

fn required_remote_actor_nested_string(
    actor: &serde_json::Value,
    parent: &str,
    field: &str,
    missing_message: &str,
) -> Result<String> {
    actor
        .get(parent)
        .and_then(|value| value.get(field))
        .and_then(serde_json::Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| Error::RustError(missing_message.to_owned()))
}

fn remote_actor_public_key(actor: &serde_json::Value) -> Result<(String, String)> {
    Ok((
        required_remote_actor_nested_string(
            actor,
            "publicKey",
            "id",
            "remote actor document is missing publicKey.id",
        )?,
        required_remote_actor_nested_string(
            actor,
            "publicKey",
            "publicKeyPem",
            "remote actor document is missing publicKey.publicKeyPem",
        )?,
    ))
}

struct RemoteActorProfileFlags {
    locked: bool,
    bot: bool,
    discoverable: bool,
    indexable: bool,
}

fn remote_actor_profile_flags(actor: &serde_json::Value) -> RemoteActorProfileFlags {
    RemoteActorProfileFlags {
        locked: actor
            .get("manuallyApprovesFollowers")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        bot: actor
            .get("bot")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or_else(|| remote_actor_type_is_bot(actor.get("type"))),
        discoverable: actor
            .get("discoverable")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true),
        indexable: actor
            .get("indexable")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true),
    }
}

struct RemoteActorProfileMedia {
    profile_url: Option<String>,
    avatar_url: Option<String>,
    header_url: Option<String>,
}

fn remote_actor_profile_media(actor: &serde_json::Value) -> RemoteActorProfileMedia {
    RemoteActorProfileMedia {
        profile_url: actor.get("url").and_then(extract_remote_profile_url),
        avatar_url: extract_remote_profile_media_url(actor.get("icon")),
        header_url: extract_remote_profile_media_url(actor.get("image")),
    }
}

pub(crate) async fn validate_remote_actor_profile_urls(profile: &RemoteActorProfile) -> Result<()> {
    let mut validated_ip_hosts = HashSet::<IpAddr>::new();
    validate_remote_actor_profile_url(&profile.actor_uri, &mut validated_ip_hosts).await?;
    validate_remote_actor_profile_url(&profile.inbox_uri, &mut validated_ip_hosts).await?;
    if let Some(shared_inbox_uri) = profile.shared_inbox_uri.as_deref() {
        validate_remote_actor_profile_url(shared_inbox_uri, &mut validated_ip_hosts).await?;
    }
    validate_remote_actor_profile_url(&profile.public_key_id, &mut validated_ip_hosts).await?;
    Ok(())
}

/// Fetches an ActivityPub document signed as the instance actor.
pub(crate) type SecureModeFetcher =
    Rc<dyn Fn(String) -> LocalBoxFuture<'static, Result<serde_json::Value>>>;

thread_local! {
    static SECURE_MODE_FETCHER: RefCell<Option<SecureModeFetcher>> = const { RefCell::new(None) };
}

/// Install how this isolate signs its ActivityPub GETs in secure mode
/// (`AUTHORIZED_FETCH`), or `None` to fetch unsigned. Signing needs the
/// instance actor's key from D1, which this module does not read, so the
/// entry points install it, as they install the domain suspensions.
pub(crate) fn install_secure_mode_fetcher(fetcher: Option<SecureModeFetcher>) {
    SECURE_MODE_FETCHER.with(|slot| *slot.borrow_mut() = fetcher);
}

/// A remote ActivityPub document: signed as the instance actor in secure
/// mode, as Mastodon signs every fetch then, and unsigned otherwise.
pub(crate) async fn fetch_remote_activitypub_document(url: &str) -> Result<serde_json::Value> {
    let fetcher = SECURE_MODE_FETCHER.with(|slot| slot.borrow().clone());
    match fetcher {
        Some(fetcher) => fetcher(url.to_owned()).await,
        None => fetch_unsigned_activitypub_document(url).await,
    }
}

pub(crate) async fn fetch_unsigned_activitypub_document(url: &str) -> Result<serde_json::Value> {
    fetch_remote_http_json(
        url,
        "application/activity+json, application/ld+json; profile=\"https://www.w3.org/ns/activitystreams\"",
    )
    .await
}

fn remote_actor_type_is_bot(value: Option<&serde_json::Value>) -> bool {
    match value {
        Some(serde_json::Value::String(actor_type)) => {
            matches!(actor_type.as_str(), "Application" | "Service")
        }
        Some(serde_json::Value::Array(values)) => values.iter().any(|entry| {
            entry
                .as_str()
                .is_some_and(|actor_type| matches!(actor_type, "Application" | "Service"))
        }),
        _ => false,
    }
}

fn extract_remote_profile_url(value: &serde_json::Value) -> Option<String> {
    extract_remote_profile_media_url(Some(value))
}

pub(crate) fn extract_remote_profile_media_url(
    value: Option<&serde_json::Value>,
) -> Option<String> {
    match value? {
        serde_json::Value::String(url) => normalize_remote_media_url(url),
        serde_json::Value::Array(values) => values
            .iter()
            .find_map(|entry| extract_remote_profile_media_url(Some(entry))),
        serde_json::Value::Object(map) => map
            .get("url")
            .and_then(|entry| extract_remote_profile_media_url(Some(entry)))
            .or_else(|| {
                map.get("href")
                    .and_then(|entry| extract_remote_profile_media_url(Some(entry)))
            }),
        _ => None,
    }
}

fn normalize_remote_media_url(url: &str) -> Option<String> {
    parse_remote_http_url(url).ok().map(Into::into)
}

pub(crate) fn parse_remote_http_url(url: &str) -> Result<Url> {
    let parsed = Url::parse(url.trim())
        .map_err(|error| Error::RustError(format!("invalid remote URL {url}: {error}")))?;
    match parsed.scheme() {
        "http" | "https" => Ok(parsed),
        scheme => Err(Error::RustError(format!(
            "unsupported remote URL scheme {scheme}"
        ))),
    }
}

pub(crate) fn parse_http_url_parts(url: &str) -> Result<(String, String)> {
    let url = parse_remote_http_url(url)?;
    let host = url
        .host_str()
        .ok_or_else(|| Error::RustError("URL host missing".to_owned()))?
        .to_owned();
    let path = match url.query() {
        Some(query) if url.path().is_empty() || url.path() == "/" => format!("/?{query}"),
        Some(query) => format!("{}?{query}", url.path()),
        None if url.path().is_empty() => "/".to_owned(),
        None => url.path().to_owned(),
    };
    Ok((host, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_webfinger_self_link_prefers_activitypub_type() {
        let links = vec![
            serde_json::json!({
                "rel": "self",
                "type": "text/html",
                "href": "https://remote.example/@alice"
            }),
            serde_json::json!({
                "rel": "self",
                "type": "application/activity+json",
                "href": "https://remote.example/users/alice"
            }),
        ];
        assert_eq!(
            select_webfinger_self_link(&links).as_deref(),
            Some("https://remote.example/users/alice")
        );
    }

    #[test]
    fn select_webfinger_self_link_falls_back_to_untyped_self() {
        let links = vec![serde_json::json!({
            "rel": "self",
            "href": "https://remote.example/users/alice"
        })];
        assert_eq!(
            select_webfinger_self_link(&links).as_deref(),
            Some("https://remote.example/users/alice")
        );
    }

    #[test]
    fn ensure_remote_actor_username_matches_handle_is_case_insensitive() {
        let profile = RemoteActorProfile {
            actor_uri: "https://remote.example/users/alice".to_owned(),
            username: "alice".to_owned(),
            domain: "remote.example".to_owned(),
            locked: false,
            bot: false,
            discoverable: true,
            indexable: true,
            inbox_uri: "https://remote.example/users/alice/inbox".to_owned(),
            shared_inbox_uri: None,
            public_key_id: "https://remote.example/users/alice#main-key".to_owned(),
            public_key_pem: "pem".to_owned(),
            display_name: "Alice".to_owned(),
            summary_html: String::new(),
            profile_url: None,
            avatar_url: None,
            header_url: None,
            emojis_json: String::new(),
        };
        assert!(ensure_remote_actor_username_matches_handle(&profile, "Alice").is_ok());
        assert!(ensure_remote_actor_username_matches_handle(&profile, "bob").is_err());
    }

    #[test]
    fn parse_remote_actor_profile_document_sanitizes_summary_html() {
        let actor = serde_json::json!({
            "id": "https://remote.example/users/alice",
            "inbox": "https://remote.example/users/alice/inbox",
            "publicKey": {
                "id": "https://remote.example/users/alice#main-key",
                "owner": "https://remote.example/users/alice",
                "publicKeyPem": "pem"
            },
            "summary": "<p onclick=\"alert(1)\">hi <script>alert(2)</script><img src=x onerror=alert(3)></p>"
        });
        let profile =
            parse_remote_actor_profile_document(&actor, "https://remote.example/users/alice")
                .unwrap();
        let summary = profile.summary_html.to_ascii_lowercase();
        assert!(summary.contains("hi"));
        assert!(!summary.contains("<script"));
        assert!(!summary.contains("onclick"));
        assert!(!summary.contains("onerror"));
    }

    #[test]
    fn parse_remote_actor_profile_document_keeps_emojis_used_in_profile_text() {
        let actor = serde_json::json!({
            "id": "https://remote.example/users/alice",
            "inbox": "https://remote.example/users/alice/inbox",
            "publicKey": {
                "id": "https://remote.example/users/alice#main-key",
                "owner": "https://remote.example/users/alice",
                "publicKeyPem": "pem"
            },
            "name": "Alice :rust:",
            "summary": "<p>hi :blobcat:</p>",
            "tag": [
                {"type": "Emoji", "name": ":rust:", "icon": {"url": "https://remote.example/rust.png"}},
                {"type": "Emoji", "name": ":blobcat:", "icon": {"url": "https://remote.example/blobcat.gif"}},
                {"type": "Emoji", "name": ":unused:", "icon": {"url": "https://remote.example/unused.png"}}
            ]
        });
        let profile =
            parse_remote_actor_profile_document(&actor, "https://remote.example/users/alice")
                .unwrap();
        let emojis: FederatedEmojiMap = serde_json::from_str(&profile.emojis_json).unwrap();
        let mut shortcodes = emojis.keys().cloned().collect::<Vec<_>>();
        shortcodes.sort();
        assert_eq!(shortcodes, ["blobcat", "rust"]);
        assert_eq!(emojis["rust"].url, "https://remote.example/rust.png");
    }
}
