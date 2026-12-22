use crate::federation::instance_domain_blocks;
use crate::oauth_store::{app_bearer_token_from_request, find_oauth_app_by_bearer_token};
use crate::store::media::MediaAttachmentRow;
use crate::store::remote::RemoteActorRow;
use crate::store::statuses::{StatusCountsPreload, preload_status_counts_for_remote_rows};
use cfwdon_domain::{LocalStatus, RemoteStatus};
mod candidate_render;
mod cursor_sql;
mod direct_timeline;
mod home_timeline;
mod link_timeline;
mod list_timeline;
mod public_timeline;
pub(crate) mod request_parsing;
mod search;
mod tag_timeline;
use crate::accounts::find_accounts_by_ids;
use crate::activitypub::local_status_identity_from_uri;
use crate::custom_emojis::{
    RemoteStatusFederatedEmojisPreload, preload_remote_status_federated_emojis,
};
use crate::db_utils::{d1_results, json_string_array, sql_in_json_each};
use crate::identity::actor_url;
use crate::local_polls::{MastodonPollResponsePreload, preload_mastodon_poll_responses};
use crate::media::{
    RemoteStatusAttachmentRow, find_media_attachments_by_status_ids,
    find_remote_status_attachments_by_status_ids, find_remote_status_ids_with_media,
};
use crate::remote::{
    RemoteMastodonPollResponsePreload, RemoteStatusEditUpdatedAtPreload,
    find_remote_statuses_by_url_or_object_uris, preload_remote_mastodon_poll_responses,
    preload_remote_status_edit_updated_at,
};
use crate::statuses::{
    BoostTarget, BoostTargetPreload, LocalStatusViewerStatePreload, RemoteStatusViewerStatePreload,
    StatusQuoteCountsPreload, build_status_card_value, find_statuses_by_ap_ids,
    find_statuses_by_ids, list_local_public_timeline_statuses,
    list_remote_public_timeline_statuses, local_status_ids_thread_muted_by,
    preload_local_status_viewer_state, preload_remote_status_viewer_state,
    preload_status_quote_counts,
};
use crate::tracked_d1::D1Database;
pub(crate) use cursor_sql::{
    ResolvedTimelineCursorSlots, StatusIdCursorParts, append_local_status_id_cursor_parts,
    append_min_timestamp_cursor_bindings, append_remote_status_id_cursor_parts,
    append_resolved_timeline_cursor_bindings, append_timeline_cursor_bindings, format_with_clauses,
    seekable_min_timestamp_cursor_predicates, seekable_resolved_timeline_cursor_predicates,
};
pub(crate) use request_parsing::ResolvedTimelineCursor;
pub(crate) use search::*;

pub(crate) use candidate_render::{
    StatusRenderItem, load_viewer_render_context, render_authored_status_items,
    render_loaded_status_items, render_status_item_entries, render_status_items,
};
pub(crate) use direct_timeline::direct_timeline_response;
pub(crate) use home_timeline::home_timeline_response;
pub(crate) use link_timeline::link_timeline_response;
pub(crate) use list_timeline::{list_timeline_page_response, load_list_timeline_context};
pub(crate) use public_timeline::{public_timeline_response, refresh_public_timeline_cache};
pub(crate) use tag_timeline::tag_timeline_response;

pub(crate) use self::request_parsing::{
    HomeTimelineQuery, LinkTimelineQuery, PublicTimelineQuery, TagTimelineQuery,
    TimelinePaginationQuery, build_timeline_link_header, canonicalize_link_timeline_url,
    derive_link_timeline_match_urls, include_local_source, include_remote_source,
    keep_timeline_page, matches_tag_timeline_filters, resolve_timeline_cursor,
    tag_timeline_candidate_tags, timeline_fetch_limit, timeline_limit,
};
use crate::auth::find_authenticated_local_account;
use crate::oauth_apps::oauth_app_has_any_scope;
use cfwdon_core::TimelineAccessLevel;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use worker::d1::D1Type;
use worker::{Request, Response, Result};

pub(crate) enum TimelineRequestAccess {
    Viewer(cfwdon_domain::LocalAccount),
    ScopedApp,
    None,
    Invalid,
}

impl TimelineRequestAccess {
    fn viewer(&self) -> Option<&cfwdon_domain::LocalAccount> {
        match self {
            Self::Viewer(viewer) => Some(viewer),
            Self::ScopedApp | Self::None | Self::Invalid => None,
        }
    }

    fn is_authorized(&self) -> bool {
        matches!(self, Self::Viewer(_) | Self::ScopedApp)
    }
}

pub(crate) fn timeline_source_requires_authorization(level: TimelineAccessLevel) -> bool {
    !matches!(level, TimelineAccessLevel::Public)
}

pub(crate) fn timeline_request_requires_authorization(
    include_local: bool,
    include_remote: bool,
    local_access: TimelineAccessLevel,
    remote_access: TimelineAccessLevel,
) -> bool {
    (include_local && timeline_source_requires_authorization(local_access))
        || (include_remote && timeline_source_requires_authorization(remote_access))
}

pub(crate) async fn resolve_timeline_request_access(
    req: &Request,
    db: &D1Database,
    config: &cfwdon_core::AppConfig,
) -> Result<TimelineRequestAccess> {
    if let Some(viewer) = find_authenticated_local_account(req, db, config).await? {
        return Ok(TimelineRequestAccess::Viewer(viewer));
    }

    let Some(token) = app_bearer_token_from_request(req)? else {
        return Ok(TimelineRequestAccess::None);
    };
    let Some(app) = find_oauth_app_by_bearer_token(db, &token).await? else {
        return Ok(TimelineRequestAccess::Invalid);
    };
    if oauth_app_has_any_scope(&app, &["read", "read:statuses"]) {
        Ok(TimelineRequestAccess::ScopedApp)
    } else {
        Ok(TimelineRequestAccess::Invalid)
    }
}

pub(crate) fn timeline_invalid_access_token_response() -> Result<Response> {
    Ok(Response::from_json(&serde_json::json!({
        "error": "The access token is invalid",
    }))?
    .with_status(401))
}

pub(crate) fn timeline_outside_authorized_scopes_response() -> Result<Response> {
    Ok(Response::from_json(&serde_json::json!({
        "error": "This action is outside the authorized scopes",
    }))?
    .with_status(403))
}

/// Publication time, status id and rendered status.
pub(crate) type TimelineEntry = (String, String, serde_json::Value);

enum PublicTimelineCandidate {
    Local {
        status: LocalStatus,
        media: Vec<MediaAttachmentRow>,
    },
    Remote {
        status: RemoteStatus,
        actor: RemoteActorRow,
    },
}

struct PublicTimelineCandidateEntry {
    timestamp: String,
    id: String,
    candidate: PublicTimelineCandidate,
}

/// A candidate with its per-status preload slices already claimed.
///
/// Splitting this out of [`PublicTimelineCandidate`] lets the render step hold
/// only shared borrows, which is what allows the candidates to be rendered
/// concurrently rather than one await at a time.
enum PreparedTimelineCandidate<'a> {
    Local {
        status: LocalStatus,
        media: Vec<MediaAttachmentRow>,
        account: &'a cfwdon_domain::LocalAccount,
    },
    Remote {
        status: RemoteStatus,
        actor: RemoteActorRow,
        attachments: Vec<RemoteStatusAttachmentRow>,
    },
}

type LocalTimelinePreload = (
    HashMap<String, cfwdon_domain::LocalAccount>,
    HashMap<String, Vec<MediaAttachmentRow>>,
);

#[derive(Debug, Deserialize)]
struct ReplyAccountIdRow {
    id: String,
    account_id: String,
}

async fn preload_public_timeline_candidate_counts(
    db: &D1Database,
    candidates: &[PublicTimelineCandidateEntry],
) -> Result<StatusCountsPreload> {
    let mut local_ids = Vec::new();
    let mut remote_statuses = Vec::new();
    for entry in candidates {
        match &entry.candidate {
            PublicTimelineCandidate::Local { status, .. } => local_ids.push(status.id.clone()),
            PublicTimelineCandidate::Remote { status, .. } => remote_statuses.push(status),
        }
    }

    preload_status_counts_for_remote_rows(db, &local_ids, &remote_statuses).await
}

async fn preload_public_timeline_remote_attachments(
    db: &D1Database,
    candidates: &[PublicTimelineCandidateEntry],
) -> Result<HashMap<String, Vec<RemoteStatusAttachmentRow>>> {
    let remote_ids = candidates
        .iter()
        .filter_map(|entry| match &entry.candidate {
            PublicTimelineCandidate::Local { .. } => None,
            PublicTimelineCandidate::Remote { status, .. } => Some(status.id.clone()),
        })
        .collect::<Vec<_>>();

    find_remote_status_attachments_by_status_ids(db, &remote_ids).await
}

async fn preload_public_timeline_quote_counts(
    db: &D1Database,
    config: &cfwdon_core::AppConfig,
    candidates: &[PublicTimelineCandidateEntry],
    accounts_by_id: &HashMap<String, cfwdon_domain::LocalAccount>,
) -> Result<StatusQuoteCountsPreload> {
    let status_uris = candidates
        .iter()
        .filter_map(|entry| match &entry.candidate {
            PublicTimelineCandidate::Remote { status, .. } => Some(status.object_uri.clone()),
            PublicTimelineCandidate::Local { status, .. } => accounts_by_id
                .get(&status.account_id)
                .map(|account| local_status_quote_count_uri(config, status, account)),
        })
        .collect::<Vec<_>>();

    preload_status_quote_counts(db, &status_uris).await
}

async fn muted_local_timeline_status_ids(
    db: &D1Database,
    viewer_account_id: &str,
    viewer_has_thread_mutes: bool,
    statuses: &[&LocalStatus],
) -> Result<HashSet<String>> {
    if !viewer_has_thread_mutes || statuses.is_empty() {
        return Ok(HashSet::new());
    }
    local_status_ids_thread_muted_by(db, viewer_account_id, statuses).await
}

async fn preload_public_timeline_remote_viewer_state(
    db: &D1Database,
    candidates: &[PublicTimelineCandidateEntry],
    viewer: Option<&cfwdon_domain::LocalAccount>,
) -> Result<RemoteStatusViewerStatePreload> {
    let Some(viewer) = viewer else {
        return Ok(RemoteStatusViewerStatePreload::default());
    };
    let statuses = candidates
        .iter()
        .filter_map(|entry| match &entry.candidate {
            PublicTimelineCandidate::Local { .. } => None,
            PublicTimelineCandidate::Remote { status, actor } => Some((status, actor)),
        })
        .collect::<Vec<_>>();

    preload_remote_status_viewer_state(db, viewer.id(), &statuses).await
}

async fn preload_public_timeline_remote_polls(
    db: &D1Database,
    candidates: &[PublicTimelineCandidateEntry],
    viewer: Option<&cfwdon_domain::LocalAccount>,
) -> Result<RemoteMastodonPollResponsePreload> {
    let status_ids = candidates
        .iter()
        .filter_map(|entry| match &entry.candidate {
            PublicTimelineCandidate::Local { .. } => None,
            PublicTimelineCandidate::Remote { status, .. } => Some(status.id.clone()),
        })
        .collect::<Vec<_>>();

    preload_remote_mastodon_poll_responses(db, &status_ids, viewer).await
}

async fn preload_public_timeline_remote_edits(
    db: &D1Database,
    candidates: &[PublicTimelineCandidateEntry],
) -> Result<RemoteStatusEditUpdatedAtPreload> {
    let status_ids = candidates
        .iter()
        .filter_map(|entry| match &entry.candidate {
            PublicTimelineCandidate::Local { .. } => None,
            PublicTimelineCandidate::Remote { status, .. } => Some(status.id.clone()),
        })
        .collect::<Vec<_>>();

    preload_remote_status_edit_updated_at(db, &status_ids).await
}

async fn preload_public_timeline_remote_federated_emojis(
    db: &D1Database,
    candidates: &[PublicTimelineCandidateEntry],
) -> Result<RemoteStatusFederatedEmojisPreload> {
    let status_ids = candidates
        .iter()
        .filter_map(|entry| match &entry.candidate {
            PublicTimelineCandidate::Local { .. } => None,
            PublicTimelineCandidate::Remote { status, .. } => Some(status.id.clone()),
        })
        .collect::<Vec<_>>();

    preload_remote_status_federated_emojis(db, &status_ids).await
}

async fn preload_public_timeline_local_polls(
    db: &D1Database,
    candidates: &[PublicTimelineCandidateEntry],
    viewer: Option<&cfwdon_domain::LocalAccount>,
) -> Result<MastodonPollResponsePreload> {
    let status_ids = candidates
        .iter()
        .filter_map(|entry| match &entry.candidate {
            PublicTimelineCandidate::Remote { .. } => None,
            PublicTimelineCandidate::Local { status, .. } => Some(status.id.clone()),
        })
        .collect::<Vec<_>>();

    preload_mastodon_poll_responses(db, &status_ids, viewer).await
}

async fn preload_public_timeline_local_viewer_state(
    db: &D1Database,
    candidates: &[PublicTimelineCandidateEntry],
    viewer: Option<&cfwdon_domain::LocalAccount>,
    known_has_thread_mutes: Option<bool>,
) -> Result<LocalStatusViewerStatePreload> {
    let Some(viewer) = viewer else {
        return Ok(LocalStatusViewerStatePreload::default());
    };
    let statuses = candidates
        .iter()
        .filter_map(|entry| match &entry.candidate {
            PublicTimelineCandidate::Remote { .. } => None,
            PublicTimelineCandidate::Local { status, .. } => Some(status),
        })
        .collect::<Vec<_>>();

    preload_local_status_viewer_state(db, viewer.id(), &statuses, known_has_thread_mutes).await
}

async fn preload_timeline_candidate_reply_account_ids(
    db: &D1Database,
    candidates: &[PublicTimelineCandidateEntry],
) -> Result<HashMap<String, String>> {
    let mut seen = HashSet::new();
    let reply_ids = candidates
        .iter()
        .filter_map(|entry| match &entry.candidate {
            PublicTimelineCandidate::Remote { .. } => None,
            PublicTimelineCandidate::Local { status, .. } => status.in_reply_to_id.as_ref(),
        })
        .filter(|id| seen.insert(id.as_str()))
        .collect::<Vec<_>>();
    if reply_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let reply_ids_json = json_string_array(&reply_ids);
    let sql = format!(
        "SELECT id, account_id
         FROM statuses
         WHERE id {}",
        sql_in_json_each(1)
    );
    let binding = D1Type::Text(reply_ids_json.as_str());
    let result = db.prepare(&sql).bind_refs(&binding)?.all().await?;
    let reply_accounts_by_status_id = d1_results::<ReplyAccountIdRow>(&result)?
        .into_iter()
        .map(|row| (row.id, row.account_id))
        .collect::<HashMap<_, _>>();

    Ok(candidates
        .iter()
        .filter_map(|entry| match &entry.candidate {
            PublicTimelineCandidate::Remote { .. } => None,
            PublicTimelineCandidate::Local { status, .. } => status
                .in_reply_to_id
                .as_ref()
                .and_then(|reply_id| reply_accounts_by_status_id.get(reply_id))
                .map(|account_id| (status.id.clone(), account_id.clone())),
        })
        .collect())
}

/// Batch-resolves remote candidates' `in_reply_to_uri` to status IDs.
///
/// Without this, each remote status paid 1–2 round trips in
/// `resolve_remote_in_reply_to_status_id` (statuses remote response builder). Keys are remote status IDs;
/// `None` means the URI was looked up and matched nothing.
async fn preload_remote_in_reply_to_status_ids(
    db: &D1Database,
    config: &cfwdon_core::AppConfig,
    candidates: &[PublicTimelineCandidateEntry],
    extra_statuses: &[&RemoteStatus],
) -> Result<HashMap<String, Option<String>>> {
    let mut uri_by_status_id = HashMap::new();
    let mut uris = Vec::new();
    let mut seen_uris = HashSet::new();

    let mut push_status = |status: &RemoteStatus| {
        uri_by_status_id
            .entry(status.id.clone())
            .or_insert_with(|| status.in_reply_to_uri.clone());
        if let Some(uri) = status
            .in_reply_to_uri
            .as_deref()
            .filter(|value| !value.is_empty())
            && seen_uris.insert(uri.to_owned())
        {
            uris.push(uri.to_owned());
        }
    };

    for entry in candidates {
        if let PublicTimelineCandidate::Remote { status, .. } = &entry.candidate {
            push_status(status);
        }
    }
    for status in extra_statuses {
        push_status(status);
    }

    if uri_by_status_id.is_empty() {
        return Ok(HashMap::new());
    }

    let mut uri_to_id = HashMap::new();
    if !uris.is_empty() {
        for status in find_remote_statuses_by_url_or_object_uris(db, &uris).await? {
            for key in [Some(status.object_uri.as_str()), status.url.as_deref()]
                .into_iter()
                .flatten()
            {
                if seen_uris.contains(key) {
                    uri_to_id
                        .entry(key.to_owned())
                        .or_insert_with(|| status.id.clone());
                }
            }
        }

        let remaining = uris
            .iter()
            .filter(|uri| !uri_to_id.contains_key(*uri))
            .cloned()
            .collect::<Vec<_>>();
        if !remaining.is_empty() {
            for status in find_statuses_by_ap_ids(db, &remaining).await? {
                if let Some(ap_id) = status.ap_id.as_ref()
                    && seen_uris.contains(ap_id)
                {
                    uri_to_id.insert(ap_id.clone(), status.id.clone());
                }
            }

            let pending_identities = remaining
                .iter()
                .filter(|uri| !uri_to_id.contains_key(*uri))
                .filter_map(|uri| {
                    local_status_identity_from_uri(config, uri)
                        .map(|(username, status_id)| (uri.clone(), username, status_id))
                })
                .collect::<Vec<_>>();
            if !pending_identities.is_empty() {
                let identity_ids = pending_identities
                    .iter()
                    .map(|(_, _, status_id)| status_id.clone())
                    .collect::<Vec<_>>();
                let by_id = find_statuses_by_ids(db, &identity_ids)
                    .await?
                    .into_iter()
                    .map(|status| (status.id.clone(), status))
                    .collect::<HashMap<_, _>>();
                let account_ids = by_id
                    .values()
                    .map(|status| status.account_id.clone())
                    .collect::<Vec<_>>();
                let accounts = find_accounts_by_ids(db, &account_ids).await?;
                for (uri, username, status_id) in pending_identities {
                    if let Some(status) = by_id.get(&status_id)
                        && accounts
                            .get(&status.account_id)
                            .is_some_and(|owner| owner.username().eq_ignore_ascii_case(&username))
                    {
                        uri_to_id.insert(uri, status.id.clone());
                    }
                }
            }
        }
    }

    Ok(uri_by_status_id
        .into_iter()
        .map(|(status_id, maybe_uri)| {
            let resolved = maybe_uri
                .as_ref()
                .and_then(|uri| uri_to_id.get(uri).cloned());
            (status_id, resolved)
        })
        .collect())
}

struct BoostTargetPreloadIds {
    local_ids: Vec<String>,
    local_account_ids: Vec<String>,
    local_statuses: Vec<LocalStatus>,
    remote_ids: Vec<String>,
    remote_actor_uris: Vec<String>,
    /// Local targets contribute their `ap_id`; one without falls back to a
    /// per-status count lookup.
    quote_uris: Vec<String>,
    remote_statuses: Vec<RemoteStatus>,
}

fn collect_boost_target_preload_ids(boost_targets: &BoostTargetPreload) -> BoostTargetPreloadIds {
    let mut local_ids = Vec::new();
    let mut local_account_ids = Vec::new();
    let mut local_statuses = Vec::new();
    let mut remote_ids = Vec::new();
    let mut remote_actor_uris = Vec::new();
    let mut quote_uris = Vec::new();
    let mut remote_statuses = Vec::new();
    for target in boost_targets.resolved_targets() {
        match target {
            BoostTarget::Local(status) => {
                local_ids.push(status.id.clone());
                local_account_ids.push(status.account_id.clone());
                quote_uris.extend(status.ap_id.clone());
                local_statuses.push(status.clone());
            }
            BoostTarget::Remote(status) => {
                remote_ids.push(status.id.clone());
                remote_actor_uris.push(status.actor_uri.clone());
                quote_uris.push(status.object_uri.clone());
                remote_statuses.push(status.clone());
            }
        }
    }
    BoostTargetPreloadIds {
        local_ids,
        local_account_ids,
        local_statuses,
        remote_ids,
        remote_actor_uris,
        quote_uris,
        remote_statuses,
    }
}

fn local_status_quote_count_uri(
    config: &cfwdon_core::AppConfig,
    status: &LocalStatus,
    account: &cfwdon_domain::LocalAccount,
) -> String {
    status.ap_id.clone().unwrap_or_else(|| {
        format!(
            "{}/statuses/{}",
            actor_url(config, account.username()),
            status.id
        )
    })
}

async fn preload_local_timeline_rows(
    db: &D1Database,
    statuses: &[LocalStatus],
) -> Result<LocalTimelinePreload> {
    let account_ids = statuses
        .iter()
        .map(|status| status.account_id.clone())
        .collect::<Vec<_>>();
    let status_ids = statuses
        .iter()
        .map(|status| status.id.clone())
        .collect::<Vec<_>>();

    futures_util::try_join!(
        find_accounts_by_ids(db, &account_ids),
        find_media_attachments_by_status_ids(db, &status_ids),
    )
}

async fn preload_local_timeline_rows_from_status_refs(
    db: &D1Database,
    statuses: &[&LocalStatus],
) -> Result<LocalTimelinePreload> {
    let account_ids = statuses
        .iter()
        .map(|status| status.account_id.clone())
        .collect::<Vec<_>>();
    let status_ids = statuses
        .iter()
        .map(|status| status.id.clone())
        .collect::<Vec<_>>();

    futures_util::try_join!(
        find_accounts_by_ids(db, &account_ids),
        find_media_attachments_by_status_ids(db, &status_ids),
    )
}

fn local_status_actor_uri(
    config: &cfwdon_core::AppConfig,
    accounts_by_id: &HashMap<String, cfwdon_domain::LocalAccount>,
    status: &LocalStatus,
) -> Option<String> {
    accounts_by_id
        .get(&status.account_id)
        .map(|account| actor_url(config, account.username()))
}

async fn remote_media_status_ids_for_filter(
    db: &D1Database,
    only_media: bool,
    statuses: &[(RemoteStatus, RemoteActorRow)],
) -> Result<HashSet<String>> {
    if !only_media {
        return Ok(HashSet::new());
    }

    let status_ids = statuses
        .iter()
        .map(|(status, _)| status.id.clone())
        .collect::<Vec<_>>();
    find_remote_status_ids_with_media(db, &status_ids).await
}

fn select_public_timeline_candidates(
    mut candidates: Vec<PublicTimelineCandidateEntry>,
    limit: u32,
    forward: bool,
) -> Vec<PublicTimelineCandidateEntry> {
    candidates.sort_by(|left, right| {
        right
            .timestamp
            .cmp(&left.timestamp)
            .then_with(|| right.id.cmp(&left.id))
    });
    keep_timeline_page(&mut candidates, limit.saturating_add(1) as usize, forward);
    candidates
}

fn timeline_cursor_requested(pagination: &TimelinePaginationQuery) -> bool {
    let has_max_id = pagination
        .max_id
        .as_deref()
        .map(str::trim)
        .is_some_and(|value| !value.is_empty());
    let has_min_id = pagination
        .min_id
        .as_deref()
        .or(pagination.since_id.as_deref())
        .map(str::trim)
        .is_some_and(|value| !value.is_empty());

    has_max_id || has_min_id
}

pub(crate) fn timeline_cursor_is_unresolved(
    pagination: &TimelinePaginationQuery,
    cursor: &ResolvedTimelineCursor,
) -> bool {
    let has_max_id = pagination
        .max_id
        .as_deref()
        .map(str::trim)
        .is_some_and(|value| !value.is_empty());
    let has_min_id = pagination
        .min_id
        .as_deref()
        .or(pagination.since_id.as_deref())
        .map(str::trim)
        .is_some_and(|value| !value.is_empty());

    (has_max_id && cursor.max_timestamp.is_none()) || (has_min_id && cursor.min_timestamp.is_none())
}

fn empty_timeline_response() -> Result<Response> {
    Response::from_json(&Vec::<serde_json::Value>::new())
}

/// One line per served timeline page: how many statuses it held, whether a
/// `next` link followed, and the cursor ids. The request log redacts the query
/// string, so this is the only place a page that stopped early can be traced.
fn log_timeline_page(
    req: &Request,
    limit: u32,
    items: usize,
    first_id: Option<&str>,
    last_id: Option<&str>,
) {
    let Ok(url) = req.url() else {
        return;
    };
    let param = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    crate::observability::log_json_event(serde_json::json!({
        "event": "timeline_page",
        "path": url.path(),
        "limit": limit,
        "items": items,
        "max_id": param("max_id"),
        "min_id": param("min_id"),
        "first_id": first_id,
        "next_id": last_id,
    }));
}

fn timeline_response_from_entries(
    req: &Request,
    limit: u32,
    forward: bool,
    entries: Vec<TimelineEntry>,
) -> Result<Response> {
    let (response, first_id, last_id) = timeline_page_response(entries, limit, forward);
    log_timeline_page(
        req,
        limit,
        response.len(),
        first_id.as_deref(),
        last_id.as_deref(),
    );
    let mut builder = Response::from_json(&response)?;
    if let Some(link) =
        build_timeline_link_header(req, limit, first_id.as_deref(), last_id.as_deref())?
    {
        builder.headers_mut().set("Link", &link)?;
    }
    Ok(builder)
}

fn timeline_page_response(
    mut entries: Vec<TimelineEntry>,
    limit: u32,
    forward: bool,
) -> (Vec<serde_json::Value>, Option<String>, Option<String>) {
    entries.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| right.1.cmp(&left.1)));
    // A forward page sits right after its cursor, so older entries always
    // exist; otherwise the over-fetched entry tells whether one more page does.
    let has_next_page = forward || entries.len() > limit as usize;
    let mut page = entries;
    keep_timeline_page(&mut page, limit as usize, forward);
    let first_id = page
        .first()
        .and_then(|(_, id, _)| (!id.is_empty()).then_some(id.clone()));
    let last_id = has_next_page
        .then(|| {
            page.last()
                .and_then(|(_, id, _)| (!id.is_empty()).then_some(id.clone()))
        })
        .flatten();
    let response = page
        .into_iter()
        .map(|(_, _, value)| value)
        .collect::<Vec<_>>();

    (response, first_id, last_id)
}

fn status_card_url_matches_targets(text: &str, targets: &HashSet<String>) -> bool {
    build_status_card_value(text)
        .and_then(|card| {
            card.get("url")
                .and_then(serde_json::Value::as_str)
                .and_then(canonicalize_link_timeline_url)
        })
        .map(|url| targets.contains(&url))
        .unwrap_or(false)
}

pub(crate) async fn trending_status_documents(
    db: &D1Database,
    config: &cfwdon_core::AppConfig,
    fetch_limit: u32,
    offset: u32,
    limit: u32,
) -> Result<Vec<serde_json::Value>> {
    let cursor = ResolvedTimelineCursor::default();
    let (local_statuses, remote_statuses) = futures_util::try_join!(
        list_local_public_timeline_statuses(db, &cursor, fetch_limit),
        list_remote_public_timeline_statuses(db, &cursor, fetch_limit),
    )?;
    let (accounts_by_id, mut media_by_status_id) =
        preload_local_timeline_rows(db, &local_statuses).await?;
    let mut candidates =
        Vec::with_capacity(local_statuses.len().saturating_add(remote_statuses.len()));

    for status in local_statuses {
        if !accounts_by_id.contains_key(&status.account_id) {
            continue;
        }
        let media = media_by_status_id.remove(&status.id).unwrap_or_default();
        candidates.push(PublicTimelineCandidateEntry {
            timestamp: status.created_at.clone(),
            id: status.id.clone(),
            candidate: PublicTimelineCandidate::Local { status, media },
        });
    }

    // Mastodon's `Trends::Statuses` never ranks a silenced account's post.
    let domain_blocks = instance_domain_blocks().await?;
    for (status, actor) in remote_statuses {
        if domain_blocks
            .restrictions_for_actor(&actor.domain, &actor.actor_uri)
            .silenced
        {
            continue;
        }
        candidates.push(PublicTimelineCandidateEntry {
            timestamp: status.published_at.clone(),
            id: status.id.clone(),
            candidate: PublicTimelineCandidate::Remote { status, actor },
        });
    }

    candidates.sort_by(|left, right| {
        right
            .timestamp
            .cmp(&left.timestamp)
            .then_with(|| right.id.cmp(&left.id))
    });
    let page_candidates = candidates
        .into_iter()
        .skip(offset as usize)
        .take(limit as usize)
        .collect::<Vec<_>>();
    let entries = candidate_render::timeline_entries_from_candidates(
        db,
        config,
        None,
        None,
        &accounts_by_id,
        page_candidates,
        false,
        None,
    )
    .await?;

    Ok(entries
        .into_iter()
        .map(|(_, _, value)| value)
        .collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::{
        PublicTimelineCandidate, PublicTimelineCandidateEntry, PublicTimelineQuery,
        public_timeline::public_timeline_first_page_cacheable,
        request_parsing::build_timeline_link_header_for_url, select_public_timeline_candidates,
        status_card_url_matches_targets, timeline_page_response,
        timeline_request_requires_authorization, timeline_source_requires_authorization,
    };
    use cfwdon_core::TimelineAccessLevel;
    use cfwdon_domain::LocalStatus;
    use std::collections::HashSet;

    fn timeline_test_entry(created_at: &str, id: &str) -> super::TimelineEntry {
        (
            created_at.to_owned(),
            id.to_owned(),
            serde_json::json!({ "id": id }),
        )
    }

    fn public_timeline_test_candidate(
        created_at: &str,
        id: &str,
    ) -> super::PublicTimelineCandidateEntry {
        PublicTimelineCandidateEntry {
            timestamp: created_at.to_owned(),
            id: id.to_owned(),
            candidate: PublicTimelineCandidate::Local {
                status: LocalStatus {
                    id: id.to_owned(),
                    account_id: "account".to_owned(),
                    ap_id: None,
                    in_reply_to_id: None,
                    in_reply_to_account_id: None,
                    boost_of_uri: None,
                    quote_of_uri: None,
                    content_html: String::new(),
                    text: String::new(),
                    spoiler_text: String::new(),
                    visibility: cfwdon_domain::Visibility::Public,
                    sensitive: false,
                    language: None,
                    quote_approval_policy: None,
                    quote_state: cfwdon_domain::QuoteState::Accepted,
                    application_id: None,
                    card_json: None,
                    created_at: created_at.to_owned(),
                    updated_at: Some(created_at.to_owned()),
                },
                media: Vec::new(),
            },
        }
    }

    #[test]
    fn timeline_page_response_uses_returned_page_for_cursor_bounds() {
        let entries = vec![
            timeline_test_entry("2026-05-09T00:00:01Z", "first"),
            timeline_test_entry("2026-05-09T00:00:00Z", "second"),
            timeline_test_entry("2026-05-08T23:59:59Z", "not-returned"),
        ];

        let (page, first_id, last_id) = timeline_page_response(entries, 2, false);

        assert_eq!(
            page.iter()
                .filter_map(|value| value.get("id").and_then(serde_json::Value::as_str))
                .collect::<Vec<_>>(),
            vec!["first", "second"]
        );
        assert_eq!(first_id.as_deref(), Some("first"));
        assert_eq!(last_id.as_deref(), Some("second"));
    }

    #[test]
    fn timeline_page_response_sorts_timestamp_and_id_descending() {
        let entries = vec![
            timeline_test_entry("2026-05-09T00:00:00Z", "b"),
            timeline_test_entry("2026-05-09T00:00:00Z", "c"),
            timeline_test_entry("2026-05-09T00:00:00Z", "a"),
        ];

        let (page, first_id, last_id) = timeline_page_response(entries, 2, false);

        assert_eq!(
            page.iter()
                .filter_map(|value| value.get("id").and_then(serde_json::Value::as_str))
                .collect::<Vec<_>>(),
            vec!["c", "b"]
        );
        assert_eq!(first_id.as_deref(), Some("c"));
        assert_eq!(last_id.as_deref(), Some("b"));
    }

    #[test]
    fn timeline_page_response_omits_next_cursor_when_page_is_exhausted() {
        let entries = vec![
            timeline_test_entry("2026-05-09T00:00:01Z", "first"),
            timeline_test_entry("2026-05-09T00:00:00Z", "second"),
        ];

        let (_page, first_id, last_id) = timeline_page_response(entries, 20, false);

        assert_eq!(first_id.as_deref(), Some("first"));
        assert_eq!(last_id, None);
    }

    #[test]
    fn forward_timeline_page_keeps_entries_next_to_the_cursor() {
        let entries = vec![
            timeline_test_entry("2026-05-09T00:00:04Z", "newest"),
            timeline_test_entry("2026-05-09T00:00:03Z", "newer"),
            timeline_test_entry("2026-05-09T00:00:02Z", "older"),
            timeline_test_entry("2026-05-09T00:00:01Z", "oldest"),
        ];

        let (page, first_id, last_id) = timeline_page_response(entries, 2, true);

        assert_eq!(
            page.iter()
                .filter_map(|value| value.get("id").and_then(serde_json::Value::as_str))
                .collect::<Vec<_>>(),
            vec!["older", "oldest"]
        );
        assert_eq!(first_id.as_deref(), Some("older"));
        assert_eq!(last_id.as_deref(), Some("oldest"));
    }

    #[test]
    fn forward_candidate_selection_keeps_oldest_candidates() {
        let candidates = vec![
            public_timeline_test_candidate("2026-05-09T00:00:01Z", "first"),
            public_timeline_test_candidate("2026-05-09T00:00:03Z", "third"),
            public_timeline_test_candidate("2026-05-09T00:00:02Z", "second"),
            public_timeline_test_candidate("2026-05-09T00:00:04Z", "fourth"),
        ];

        let selected = select_public_timeline_candidates(candidates, 1, true);

        assert_eq!(
            selected
                .iter()
                .map(|entry| entry.id.as_str())
                .collect::<Vec<_>>(),
            vec!["second", "first"]
        );
    }

    #[test]
    fn select_public_timeline_candidates_keeps_only_page_and_next_cursor_candidate() {
        let candidates = vec![
            public_timeline_test_candidate("2026-05-09T00:00:01Z", "first"),
            public_timeline_test_candidate("2026-05-09T00:00:03Z", "third"),
            public_timeline_test_candidate("2026-05-09T00:00:02Z", "second"),
            public_timeline_test_candidate("2026-05-09T00:00:00Z", "not-hydrated"),
        ];

        let selected = select_public_timeline_candidates(candidates, 2, false);

        assert_eq!(
            selected
                .iter()
                .map(|entry| entry.id.as_str())
                .collect::<Vec<_>>(),
            vec!["third", "second", "first"]
        );
    }

    #[test]
    fn timeline_source_requires_authorization_for_non_public_levels() {
        assert!(!timeline_source_requires_authorization(
            TimelineAccessLevel::Public
        ));
        assert!(timeline_source_requires_authorization(
            TimelineAccessLevel::Authenticated
        ));
        assert!(timeline_source_requires_authorization(
            TimelineAccessLevel::Disabled
        ));
    }

    #[test]
    fn timeline_request_requires_authorization_only_for_requested_sources() {
        assert!(!timeline_request_requires_authorization(
            true,
            false,
            TimelineAccessLevel::Public,
            TimelineAccessLevel::Authenticated,
        ));
        assert!(timeline_request_requires_authorization(
            true,
            true,
            TimelineAccessLevel::Public,
            TimelineAccessLevel::Authenticated,
        ));
        assert!(timeline_request_requires_authorization(
            false,
            true,
            TimelineAccessLevel::Public,
            TimelineAccessLevel::Disabled,
        ));
    }

    #[test]
    fn status_card_url_matches_targets_uses_primary_card_url() {
        let targets = ["https://example.com/articles/rust".to_owned()]
            .into_iter()
            .collect::<HashSet<_>>();

        assert!(status_card_url_matches_targets(
            "see https://example.com/articles/rust and https://example.com/other",
            &targets,
        ));
        assert!(!status_card_url_matches_targets(
            "see https://example.com/other and https://example.com/articles/rust",
            &targets,
        ));
    }

    #[test]
    fn public_timeline_first_page_cacheable_only_for_anonymous_federated_home() {
        let default_query = PublicTimelineQuery::default();
        assert!(public_timeline_first_page_cacheable(&default_query, false));
        assert!(!public_timeline_first_page_cacheable(&default_query, true));

        let media_only = PublicTimelineQuery {
            only_media: Some(true),
            ..PublicTimelineQuery::default()
        };
        assert!(!public_timeline_first_page_cacheable(&media_only, false));

        let local_only = PublicTimelineQuery {
            local: Some(true),
            ..PublicTimelineQuery::default()
        };
        assert!(!public_timeline_first_page_cacheable(&local_only, false));

        let paged = PublicTimelineQuery {
            max_id: Some("status-1".to_owned()),
            ..PublicTimelineQuery::default()
        };
        assert!(!public_timeline_first_page_cacheable(&paged, false));
    }

    #[test]
    fn public_timeline_cached_page_link_bounds_match_oversampled_ids() {
        let payload = serde_json::json!([
            {"id": "newer"},
            {"id": "older"},
            {"id": "overflow"}
        ]);
        let statuses = payload.as_array().cloned().unwrap();
        let limit = 2u32;
        let page = statuses
            .into_iter()
            .take(limit as usize)
            .collect::<Vec<_>>();
        let first_id = page[0].get("id").and_then(|v| v.as_str());
        let last_id = page[1].get("id").and_then(|v| v.as_str());
        let url = url::Url::parse("https://social.example/api/v1/timelines/public").unwrap();
        let link = build_timeline_link_header_for_url(&url, limit, first_id, last_id).unwrap();
        assert!(link.contains("max_id=older"), "{link}");
        assert!(link.contains("min_id=newer"), "{link}");
    }
}

#[cfg(test)]
mod unit_tests;
