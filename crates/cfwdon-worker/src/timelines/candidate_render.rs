use super::{
    PreparedTimelineCandidate, PublicTimelineCandidate, PublicTimelineCandidateEntry,
    TimelineEntry, collect_boost_target_preload_ids, preload_local_timeline_rows_from_status_refs,
    preload_public_timeline_candidate_counts, preload_public_timeline_local_polls,
    preload_public_timeline_local_viewer_state, preload_public_timeline_quote_counts,
    preload_public_timeline_remote_attachments, preload_public_timeline_remote_edits,
    preload_public_timeline_remote_federated_emojis, preload_public_timeline_remote_polls,
    preload_public_timeline_remote_viewer_state, preload_remote_in_reply_to_status_ids,
    preload_timeline_candidate_reply_account_ids,
};
use crate::accounts::find_accounts_by_ids;
use crate::app_cache::load_account_capabilities;
use crate::custom_emojis::{
    RemoteStatusFederatedEmojisPreload, config_with_resolved_custom_emojis,
    preload_remote_status_federated_emojis,
};
use crate::db_utils::{d1_results, json_string_array, sql_in_json_each};
use crate::filters::{AccountFilterMatcher, load_account_filter_matcher};
use crate::identity::remote_account_rest_id;
use crate::local_polls::{MastodonPollResponsePreload, preload_mastodon_poll_responses};
use crate::media::{
    RemoteStatusAttachmentRow, find_media_attachments_by_status_ids,
    find_remote_status_attachments_by_status_ids,
};
use crate::remote::{
    RemoteMastodonPollResponsePreload, RemoteStatusEditUpdatedAtPreload,
    preload_remote_mastodon_poll_responses, preload_remote_status_edit_updated_at,
};
use crate::statuses::{
    BoostTargetPreload, LocalStatusViewerStatePreload, MentionAccountsPreload, QuoteEmbedPreloads,
    RemoteStatusViewerStatePreload, StatusApplicationPreload, StatusQuoteCountsPreload,
    StoredMentionsPreload, StoredMentionsTable, build_local_status_response_with_timeline_preloads,
    build_remote_status_response_with_timeline_preloads, enrich_card_with_remote_preview,
    load_in_reply_to_account_ids, preload_boost_targets, preload_local_status_viewer_state,
    preload_mention_accounts_from_texts, preload_remote_status_ids_viewer_state,
    preload_status_applications, preload_status_quote_counts, preload_stored_status_mentions,
};
use crate::store::media::MediaAttachmentRow;
use crate::store::remote::{RemoteActorRow, find_remote_actors_by_actor_uris};
use crate::store::statuses::{StatusCountsPreload, preload_status_counts_for_remote_rows};
use crate::tracked_d1::D1Database;
use cfwdon_core::AppConfig;
use cfwdon_domain::{LocalAccount, LocalStatus, RemoteStatus};
use std::collections::{HashMap, HashSet};
use worker::{Error, Result};

/// Boost and quote target URIs referenced by a page, for [`crate::statuses::preload_boost_targets`].
fn embedded_status_uris(candidates: &[PublicTimelineCandidateEntry]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut uris = Vec::new();
    for entry in candidates {
        let (boost_of_uri, quote_of_uri) = match &entry.candidate {
            PublicTimelineCandidate::Local { status, .. } => {
                (status.boost_of_uri.as_ref(), status.quote_of_uri.as_ref())
            }
            PublicTimelineCandidate::Remote { status, .. } => {
                (status.boost_of_uri.as_ref(), status.quote_of_uri.as_ref())
            }
        };
        for uri in [boost_of_uri, quote_of_uri].into_iter().flatten() {
            if seen.insert(uri.as_str()) {
                uris.push(uri.clone());
            }
        }
    }
    uris
}

struct TimelineCandidateRenderContext {
    counts_preload: StatusCountsPreload,
    quote_counts_preload: StatusQuoteCountsPreload,
    local_poll_preload: MastodonPollResponsePreload,
    local_viewer_state_preload: LocalStatusViewerStatePreload,
    remote_viewer_state_preload: RemoteStatusViewerStatePreload,
    remote_poll_preload: RemoteMastodonPollResponsePreload,
    remote_edit_updated_at_preload: RemoteStatusEditUpdatedAtPreload,
    remote_federated_emojis_preload: RemoteStatusFederatedEmojisPreload,
    in_reply_to_account_ids: HashMap<String, String>,
    application_preload: StatusApplicationPreload,
    remote_attachments_by_status_id: HashMap<String, Vec<RemoteStatusAttachmentRow>>,
    mention_preload: MentionAccountsPreload,
    emoji_resolved_config: AppConfig,
    boost_target_preload: BoostTargetPreload,
    remote_in_reply_to_preload: HashMap<String, Option<String>>,
    remote_actors_preload: HashMap<String, RemoteActorRow>,
}

fn collect_timeline_candidate_mention_texts(
    candidates: &[PublicTimelineCandidateEntry],
) -> Vec<String> {
    let mut mention_texts = Vec::with_capacity(candidates.len());
    let mut remote_text_owned = Vec::new();
    for candidate in candidates {
        match &candidate.candidate {
            PublicTimelineCandidate::Local { status, .. } => {
                mention_texts.push(status.text.clone());
            }
            PublicTimelineCandidate::Remote { status, .. } => {
                remote_text_owned.push(status.plain_text());
            }
        }
    }
    mention_texts.extend(remote_text_owned);
    mention_texts
}

/// Stored mention rows for every candidate, one query per table.
async fn preload_candidate_stored_mentions(
    db: &D1Database,
    candidates: &[PublicTimelineCandidateEntry],
) -> Result<(StoredMentionsPreload, StoredMentionsPreload)> {
    let mut local_ids = Vec::new();
    let mut remote_ids = Vec::new();
    for entry in candidates {
        match &entry.candidate {
            PublicTimelineCandidate::Local { status, .. } => local_ids.push(status.id.clone()),
            PublicTimelineCandidate::Remote { status, .. } => remote_ids.push(status.id.clone()),
        }
    }
    futures_util::try_join!(
        preload_stored_status_mentions(db, StoredMentionsTable::Local, &local_ids),
        preload_stored_status_mentions(db, StoredMentionsTable::Remote, &remote_ids),
    )
}

async fn preload_public_timeline_status_applications(
    db: &D1Database,
    config: &AppConfig,
    candidates: &[PublicTimelineCandidateEntry],
) -> Result<StatusApplicationPreload> {
    let statuses = candidates
        .iter()
        .filter_map(|entry| match &entry.candidate {
            PublicTimelineCandidate::Local { status, .. } => Some(status),
            PublicTimelineCandidate::Remote { .. } => None,
        })
        .collect::<Vec<_>>();

    preload_status_applications(db, config, &statuses).await
}

async fn preload_timeline_candidate_render_context(
    db: &D1Database,
    config: &AppConfig,
    viewer: Option<&LocalAccount>,
    local_accounts_by_id: &HashMap<String, LocalAccount>,
    candidates: &[PublicTimelineCandidateEntry],
    known_viewer_has_thread_mutes: Option<bool>,
) -> Result<TimelineCandidateRenderContext> {
    let mention_texts = collect_timeline_candidate_mention_texts(candidates);
    let mention_text_refs = mention_texts.iter().map(String::as_str).collect::<Vec<_>>();
    let boost_of_uris = embedded_status_uris(candidates);

    let (
        mut counts_preload,
        mut quote_counts_preload,
        mut local_poll_preload,
        mut local_viewer_state_preload,
        mut remote_viewer_state_preload,
        mut remote_poll_preload,
        mut remote_edit_updated_at_preload,
        mut remote_federated_emojis_preload,
        in_reply_to_account_ids,
        application_preload,
        mut remote_attachments_by_status_id,
        mut mention_preload,
        emoji_resolved_config,
        mut boost_target_preload,
        (candidate_local_mentions, candidate_remote_mentions),
    ) = futures_util::try_join!(
        preload_public_timeline_candidate_counts(db, candidates),
        preload_public_timeline_quote_counts(db, config, candidates, local_accounts_by_id),
        preload_public_timeline_local_polls(db, candidates, viewer),
        preload_public_timeline_local_viewer_state(
            db,
            candidates,
            viewer,
            known_viewer_has_thread_mutes,
        ),
        preload_public_timeline_remote_viewer_state(db, candidates, viewer),
        preload_public_timeline_remote_polls(db, candidates, viewer),
        preload_public_timeline_remote_edits(db, candidates),
        preload_public_timeline_remote_federated_emojis(db, candidates),
        preload_timeline_candidate_reply_account_ids(db, candidates),
        preload_public_timeline_status_applications(db, config, candidates),
        preload_public_timeline_remote_attachments(db, candidates),
        preload_mention_accounts_from_texts(db, config, &mention_text_refs),
        config_with_resolved_custom_emojis(db, config),
        preload_boost_targets(db, config, &boost_of_uris),
        preload_candidate_stored_mentions(db, candidates),
    )?;
    mention_preload.add_stored_mentions(candidate_local_mentions, candidate_remote_mentions);

    let boost_ids = collect_boost_target_preload_ids(&boost_target_preload);
    let boost_remote_status_refs = boost_ids.remote_statuses.iter().collect::<Vec<_>>();
    let boost_local_status_refs = boost_ids.local_statuses.iter().collect::<Vec<_>>();
    let (
        boost_local_viewer_state,
        boost_remote_viewer_state,
        boost_local_mentions,
        boost_remote_mentions,
        boost_counts,
        boost_quote_counts,
        boost_remote_polls,
        boost_remote_edits,
        boost_remote_emojis,
        boost_remote_attachments,
        boost_remote_actors,
        remote_in_reply_to_preload,
        boost_local_polls,
        boost_local_owners,
        boost_local_media,
        boost_local_in_reply_to_account_ids,
    ) = futures_util::try_join!(
        // Boost targets that are not page candidates need their own viewer
        // state, or `favourited` / `reblogged` read false on the embedded status.
        async {
            match viewer {
                Some(viewer) if !boost_local_status_refs.is_empty() => {
                    preload_local_status_viewer_state(
                        db,
                        viewer.id(),
                        &boost_local_status_refs,
                        known_viewer_has_thread_mutes,
                    )
                    .await
                    .map(Some)
                }
                _ => Ok(None),
            }
        },
        async {
            match viewer {
                Some(viewer) if !boost_ids.remote_ids.is_empty() => {
                    preload_remote_status_ids_viewer_state(
                        db,
                        viewer.id(),
                        &boost_ids.remote_ids,
                        &boost_ids.remote_actor_uris,
                    )
                    .await
                    .map(Some)
                }
                _ => Ok(None),
            }
        },
        preload_stored_status_mentions(db, StoredMentionsTable::Local, &boost_ids.local_ids),
        preload_stored_status_mentions(db, StoredMentionsTable::Remote, &boost_ids.remote_ids),
        preload_status_counts_for_remote_rows(db, &boost_ids.local_ids, &boost_remote_status_refs),
        preload_status_quote_counts(db, &boost_ids.quote_uris),
        preload_remote_mastodon_poll_responses(db, &boost_ids.remote_ids, viewer),
        preload_remote_status_edit_updated_at(db, &boost_ids.remote_ids),
        preload_remote_status_federated_emojis(db, &boost_ids.remote_ids),
        find_remote_status_attachments_by_status_ids(db, &boost_ids.remote_ids),
        find_remote_actors_by_actor_uris(db, &boost_ids.remote_actor_uris),
        preload_remote_in_reply_to_status_ids(db, config, candidates, &boost_remote_status_refs),
        preload_mastodon_poll_responses(db, &boost_ids.local_ids, viewer),
        find_accounts_by_ids(db, &boost_ids.local_account_ids),
        find_media_attachments_by_status_ids(db, &boost_ids.local_ids),
        load_in_reply_to_account_ids(db, &boost_ids.local_statuses),
    )?;
    // Boost and quote embeds resolve through the boost-target preload; hand them the
    // target-only data so they skip per-target lookups.
    boost_target_preload.set_embed_preloads(QuoteEmbedPreloads {
        remote_actors: boost_remote_actors.clone(),
        remote_attachments: boost_remote_attachments.clone(),
        federated_emojis: boost_remote_emojis.clone(),
        remote_polls: boost_remote_polls.clone(),
        local_viewer_state: boost_local_viewer_state.clone(),
        remote_viewer_state: boost_remote_viewer_state.clone(),
        local_mentions: boost_local_mentions.clone(),
        remote_mentions: boost_remote_mentions.clone(),
        remote_in_reply_to: remote_in_reply_to_preload.clone(),
        local_status_ids: boost_ids
            .local_statuses
            .iter()
            .map(|status| status.id.clone())
            .collect(),
        local_owners: boost_local_owners,
        local_media: boost_local_media,
        local_in_reply_to_account_ids: boost_local_in_reply_to_account_ids,
    });
    mention_preload.add_stored_mentions(boost_local_mentions, boost_remote_mentions);
    if let Some(state) = boost_local_viewer_state {
        local_viewer_state_preload.extend(state);
    }
    if let Some(state) = boost_remote_viewer_state {
        remote_viewer_state_preload.extend(state);
    }
    local_poll_preload.extend(boost_local_polls);
    counts_preload.extend(boost_counts);
    quote_counts_preload.extend(boost_quote_counts);
    remote_poll_preload.extend(boost_remote_polls);
    remote_edit_updated_at_preload.extend(boost_remote_edits);
    remote_federated_emojis_preload.extend(boost_remote_emojis);
    for (status_id, attachments) in boost_remote_attachments {
        remote_attachments_by_status_id
            .entry(status_id)
            .or_insert(attachments);
    }

    Ok(TimelineCandidateRenderContext {
        counts_preload,
        quote_counts_preload,
        local_poll_preload,
        local_viewer_state_preload,
        remote_viewer_state_preload,
        remote_poll_preload,
        remote_edit_updated_at_preload,
        remote_federated_emojis_preload,
        in_reply_to_account_ids,
        application_preload,
        remote_attachments_by_status_id,
        mention_preload,
        emoji_resolved_config,
        boost_target_preload,
        remote_in_reply_to_preload,
        remote_actors_preload: boost_remote_actors,
    })
}

fn prepare_owned_timeline_candidates<'a>(
    local_accounts_by_id: &'a HashMap<String, LocalAccount>,
    candidates: Vec<PublicTimelineCandidateEntry>,
    remote_attachments_by_status_id: &HashMap<String, Vec<RemoteStatusAttachmentRow>>,
) -> Vec<(String, String, PreparedTimelineCandidate<'a>)> {
    let mut prepared = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        match candidate.candidate {
            PublicTimelineCandidate::Local { status, media } => {
                let Some(account) = local_accounts_by_id.get(&status.account_id) else {
                    continue;
                };
                prepared.push((
                    candidate.timestamp,
                    candidate.id,
                    PreparedTimelineCandidate::Local {
                        status,
                        media,
                        account,
                    },
                ));
            }
            PublicTimelineCandidate::Remote { status, actor } => {
                // Cloned, not removed: the same status can also be a boost or
                // quote target that reads this map while rendering.
                let attachments = remote_attachments_by_status_id
                    .get(&status.id)
                    .cloned()
                    .unwrap_or_default();
                prepared.push((
                    candidate.timestamp,
                    candidate.id,
                    PreparedTimelineCandidate::Remote {
                        status,
                        actor,
                        attachments,
                    },
                ));
            }
        }
    }
    prepared
}

async fn render_prepared_timeline_candidates(
    db: &D1Database,
    config: &AppConfig,
    viewer: Option<&LocalAccount>,
    filter_matcher: Option<&AccountFilterMatcher>,
    context: &TimelineCandidateRenderContext,
    prepared: Vec<(String, String, PreparedTimelineCandidate<'_>)>,
    enrich_cards: bool,
) -> Result<Vec<TimelineEntry>> {
    futures_util::future::try_join_all(prepared.into_iter().map(
        |(timestamp, id, prepared)| async move {
            let mut value = match prepared {
                PreparedTimelineCandidate::Local {
                    status,
                    media,
                    account,
                } => serde_json::to_value(
                    build_local_status_response_with_timeline_preloads(
                        db,
                        config,
                        Some(&context.emoji_resolved_config),
                        viewer,
                        &status,
                        account,
                        context.in_reply_to_account_ids.get(&status.id).cloned(),
                        media,
                        filter_matcher,
                        Some(&context.counts_preload),
                        Some(&context.quote_counts_preload),
                        Some(&context.local_poll_preload),
                        Some(&context.local_viewer_state_preload),
                        Some(&context.application_preload),
                        Some(&context.mention_preload),
                        Some(&context.boost_target_preload),
                    )
                    .await?,
                )
                .unwrap_or(serde_json::Value::Null),
                PreparedTimelineCandidate::Remote {
                    status,
                    actor,
                    attachments,
                } => serde_json::to_value(
                    build_remote_status_response_with_timeline_preloads(
                        db,
                        config,
                        viewer,
                        &status,
                        &actor,
                        filter_matcher,
                        Some(&context.counts_preload),
                        Some(&context.quote_counts_preload),
                        Some(&context.remote_viewer_state_preload),
                        Some(&context.remote_poll_preload),
                        Some(&context.remote_edit_updated_at_preload),
                        Some(&context.remote_federated_emojis_preload),
                        attachments,
                        Some(&context.mention_preload),
                        Some(&context.boost_target_preload),
                        Some(&context.remote_in_reply_to_preload),
                        Some(&context.remote_actors_preload),
                        Some(&context.remote_attachments_by_status_id),
                    )
                    .await?,
                )
                .unwrap_or(serde_json::Value::Null),
            };
            if enrich_cards && let Some(card) = value.get_mut("card") {
                let _ = enrich_card_with_remote_preview(card).await;
            }
            Ok::<TimelineEntry, Error>((timestamp, id, value))
        },
    ))
    .await
}

pub(super) async fn timeline_entries_from_candidates(
    db: &D1Database,
    config: &AppConfig,
    viewer: Option<&LocalAccount>,
    filter_matcher: Option<&AccountFilterMatcher>,
    local_accounts_by_id: &HashMap<String, LocalAccount>,
    candidates: Vec<PublicTimelineCandidateEntry>,
    enrich_cards: bool,
    known_viewer_has_thread_mutes: Option<bool>,
) -> Result<Vec<TimelineEntry>> {
    let context = preload_timeline_candidate_render_context(
        db,
        config,
        viewer,
        local_accounts_by_id,
        &candidates,
        known_viewer_has_thread_mutes,
    )
    .await?;
    let prepared = prepare_owned_timeline_candidates(
        local_accounts_by_id,
        candidates,
        &context.remote_attachments_by_status_id,
    );
    let mut entries = render_prepared_timeline_candidates(
        db,
        config,
        viewer,
        filter_matcher,
        &context,
        prepared,
        enrich_cards,
    )
    .await?;
    fill_in_reply_to_account_ids(db, &mut entries).await?;
    Ok(entries)
}

fn status_values_mut(value: &mut serde_json::Value) -> Vec<&mut serde_json::Value> {
    let mut values = Vec::new();
    let has_reblog = value
        .get("reblog")
        .is_some_and(serde_json::Value::is_object);
    if has_reblog {
        if let Some(reblog) = value.get_mut("reblog") {
            values.push(reblog);
        }
    } else {
        values.push(value);
    }
    values
}

fn missing_in_reply_to_account(value: &serde_json::Value) -> Option<&str> {
    let in_reply_to_id = value.get("in_reply_to_id")?.as_str()?;
    value
        .get("in_reply_to_account_id")
        .is_none_or(serde_json::Value::is_null)
        .then_some(in_reply_to_id)
}

/// Remote replies only carry the parent's id; look up who wrote each parent
/// in one batch so `in_reply_to_account_id` is set as in Mastodon.
async fn fill_in_reply_to_account_ids(
    db: &D1Database,
    entries: &mut [TimelineEntry],
) -> Result<()> {
    let parent_ids = entries
        .iter_mut()
        .flat_map(|(_, _, value)| status_values_mut(value))
        .filter_map(|value| missing_in_reply_to_account(value).map(str::to_owned))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    if parent_ids.is_empty() {
        return Ok(());
    }

    #[derive(serde::Deserialize)]
    struct ParentAuthorRow {
        id: String,
        account_id: Option<String>,
        actor_uri: Option<String>,
    }
    let ids_json = json_string_array(&parent_ids);
    let binding = worker::d1::D1Type::Text(ids_json.as_str());
    let result = db
        .prepare(format!(
            "SELECT id, account_id, NULL AS actor_uri FROM statuses WHERE id {in_ids}
             UNION ALL
             SELECT id, NULL AS account_id, actor_uri FROM remote_statuses WHERE id {in_ids}",
            in_ids = sql_in_json_each(1)
        ))
        .bind_refs(&binding)?
        .all()
        .await?;
    let authors = d1_results::<ParentAuthorRow>(&result)?
        .into_iter()
        .filter_map(|row| {
            let author = row
                .account_id
                .or_else(|| row.actor_uri.as_deref().map(remote_account_rest_id))?;
            Some((row.id, author))
        })
        .collect::<HashMap<_, _>>();

    for (_, _, value) in entries.iter_mut() {
        for status in status_values_mut(value) {
            if let Some(author) =
                missing_in_reply_to_account(status).and_then(|parent_id| authors.get(parent_id))
            {
                status["in_reply_to_account_id"] = serde_json::json!(author);
            }
        }
    }
    Ok(())
}

/// A status rendered outside a timeline page, such as a thread context node.
pub(crate) enum StatusRenderItem {
    Local(LocalStatus),
    Remote {
        status: RemoteStatus,
        actor: RemoteActorRow,
    },
}

impl StatusRenderItem {
    pub(crate) fn id(&self) -> &str {
        match self {
            Self::Local(status) => &status.id,
            Self::Remote { status, .. } => &status.id,
        }
    }

    pub(crate) fn published_at(&self) -> &str {
        match self {
            Self::Local(status) => &status.created_at,
            Self::Remote { status, .. } => &status.published_at,
        }
    }
}

/// Render `items` in order with the timeline's batched preloads, so a thread
/// costs a fixed number of D1 rounds instead of a full status build per node.
pub(crate) async fn render_status_items(
    db: &D1Database,
    config: &AppConfig,
    viewer: Option<&LocalAccount>,
    items: Vec<StatusRenderItem>,
) -> Result<Vec<serde_json::Value>> {
    let entries = render_status_item_entries(db, config, viewer, items).await?;
    Ok(entries.into_iter().map(|(_, _, value)| value).collect())
}

/// [`render_status_items`] with each status's publication time and id. A local
/// status whose author is gone is left out.
pub(crate) async fn render_status_item_entries(
    db: &D1Database,
    config: &AppConfig,
    viewer: Option<&LocalAccount>,
    items: Vec<StatusRenderItem>,
) -> Result<Vec<TimelineEntry>> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let local_status_refs = items
        .iter()
        .filter_map(|item| match item {
            StatusRenderItem::Local(status) => Some(status),
            StatusRenderItem::Remote { .. } => None,
        })
        .collect::<Vec<_>>();
    let ((local_accounts_by_id, media_by_status_id), viewer_context) = futures_util::try_join!(
        preload_local_timeline_rows_from_status_refs(db, &local_status_refs),
        load_viewer_render_context(db, viewer),
    )?;
    render_loaded_status_items(
        db,
        config,
        viewer,
        items,
        &local_accounts_by_id,
        media_by_status_id,
        viewer_context,
    )
    .await
}

/// [`render_status_items`] for a caller that already holds the authors and
/// media of its local statuses.
pub(crate) async fn render_authored_status_items(
    db: &D1Database,
    config: &AppConfig,
    viewer: Option<&LocalAccount>,
    items: Vec<StatusRenderItem>,
    local_accounts_by_id: &HashMap<String, LocalAccount>,
    media_by_status_id: HashMap<String, Vec<MediaAttachmentRow>>,
) -> Result<Vec<serde_json::Value>> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let viewer_context = load_viewer_render_context(db, viewer).await?;
    let entries = render_loaded_status_items(
        db,
        config,
        viewer,
        items,
        local_accounts_by_id,
        media_by_status_id,
        viewer_context,
    )
    .await?;
    Ok(entries.into_iter().map(|(_, _, value)| value).collect())
}

/// The viewer's filters and thread-mute flag; both `None` when signed out.
#[derive(Default)]
pub(crate) struct ViewerRenderContext {
    filter_matcher: Option<AccountFilterMatcher>,
    has_thread_mutes: Option<bool>,
}

pub(crate) async fn load_viewer_render_context(
    db: &D1Database,
    viewer: Option<&LocalAccount>,
) -> Result<ViewerRenderContext> {
    let Some(viewer) = viewer else {
        return Ok(ViewerRenderContext::default());
    };
    let caps = load_account_capabilities(db, viewer.id()).await?;
    let filter_matcher = if caps.has_filters {
        load_account_filter_matcher(db, viewer.id()).await?
    } else {
        AccountFilterMatcher::default()
    };
    Ok(ViewerRenderContext {
        filter_matcher: Some(filter_matcher),
        has_thread_mutes: Some(caps.has_thread_mutes),
    })
}

/// [`render_status_item_entries`] for a caller that loaded the authors, media
/// and viewer context along with the items, which saves their round.
pub(crate) async fn render_loaded_status_items(
    db: &D1Database,
    config: &AppConfig,
    viewer: Option<&LocalAccount>,
    items: Vec<StatusRenderItem>,
    local_accounts_by_id: &HashMap<String, LocalAccount>,
    mut media_by_status_id: HashMap<String, Vec<MediaAttachmentRow>>,
    viewer_context: ViewerRenderContext,
) -> Result<Vec<TimelineEntry>> {
    let candidates = items
        .into_iter()
        .map(|item| PublicTimelineCandidateEntry {
            timestamp: item.published_at().to_owned(),
            id: item.id().to_owned(),
            candidate: match item {
                StatusRenderItem::Local(status) => PublicTimelineCandidate::Local {
                    media: media_by_status_id.remove(&status.id).unwrap_or_default(),
                    status,
                },
                StatusRenderItem::Remote { status, actor } => {
                    PublicTimelineCandidate::Remote { status, actor }
                }
            },
        })
        .collect::<Vec<_>>();
    timeline_entries_from_candidates(
        db,
        config,
        viewer,
        viewer_context.filter_matcher.as_ref(),
        local_accounts_by_id,
        candidates,
        false,
        viewer_context.has_thread_mutes,
    )
    .await
}
