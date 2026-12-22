use super::{
    LocalAccount, LocalStatusResponsePreload, StoredMentionsPreload, StoredMentionsTable,
    build_local_status_response_with_quote_count_preloads,
    build_local_status_response_with_timeline_preloads, find_local_status_by_object_uri,
    insert_status, load_in_reply_to_account_id, load_local_status_response_preload,
    preload_local_status_viewer_state, preload_mention_accounts_from_texts,
    preload_status_applications, preload_status_quote_counts, preload_stored_status_mentions,
};
use crate::activitypub::local_status_ap_id;
use crate::auth::find_account_by_username;
use crate::content_helpers::extract_mentions_from_text;
use crate::conversation_store::ensure_direct_conversation_for_status;
use crate::deferred::defer;
use crate::filters::load_account_filter_matcher;
use crate::local_polls::preload_mastodon_poll_responses;
use crate::media::attach_media_and_enqueue_outbox;
use crate::notifications::{
    build_local_status_response_for_recipient_soft, local_status_interaction_notification_id,
    publish_local_actor_notification_soft,
};
use crate::push::{send_push_notification, send_status_quote_notification};
use crate::responses::MastodonStatusResponse;
use crate::statuses::StatusQuoteCountsPreload;
use crate::store::media::MediaAttachmentRow;
use crate::store::statuses::{StatusCountsPreload, preload_status_counts};
use crate::stream_hub::{
    notification_stream_open, publish_user_stream_hub_event_soft, stream_audience,
};
use crate::stream_hub_publish::{
    local_status_fanout_has_audience, publish_local_status_create_stream_fanout_soft,
};
use crate::tracked_d1::D1Database;
use cfwdon_core::AppConfig;
use cfwdon_domain::{LocalStatus, QuoteState, StatusDraft};
use worker::{Env, Result, console_error};

pub(crate) struct CreatePublishedStatusInput<'a> {
    pub(crate) account: &'a LocalAccount,
    pub(crate) application_id: Option<i64>,
    pub(crate) draft: &'a StatusDraft,
    pub(crate) pending_media: &'a [MediaAttachmentRow],
    pub(crate) in_reply_to_account_id: Option<String>,
    pub(crate) quote_of_uri: Option<&'a str>,
}

struct PublishedStatusArtifacts {
    response: MastodonStatusResponse,
    status: LocalStatus,
    response_preload: LocalStatusResponsePreload,
    counts_preload: StatusCountsPreload,
    quote_counts_preload: StatusQuoteCountsPreload,
    has_media: bool,
}

/// Builds the stream payload used for fan-out to accounts other than the
/// author. Viewer-dependent fields are left unset so no per-account state
/// (filters, favourites, bookmarks) leaks to other subscribers.
pub(crate) async fn viewer_agnostic_local_status_stream_payload(
    db: &D1Database,
    config: &AppConfig,
    status: &LocalStatus,
    author: &LocalAccount,
    response_preload: &LocalStatusResponsePreload,
    counts_preload: &StatusCountsPreload,
    quote_counts_preload: &StatusQuoteCountsPreload,
) -> Option<String> {
    let response = match build_local_status_response_with_quote_count_preloads(
        db,
        config,
        None,
        status,
        author,
        response_preload.in_reply_to_account_id.clone(),
        response_preload.media.clone(),
        None,
        Some(counts_preload),
        Some(quote_counts_preload),
        None,
        None,
        None,
    )
    .await
    {
        Ok(response) => response,
        Err(error) => {
            console_error!(
                "failed to build viewer-agnostic stream payload for status {}: {error}",
                status.id
            );
            return None;
        }
    };
    match serde_json::to_string(&response) {
        Ok(payload) => Some(payload),
        Err(error) => {
            console_error!(
                "failed to serialize viewer-agnostic stream payload for status {}: {error}",
                status.id
            );
            None
        }
    }
}

async fn send_create_status_push_notifications(
    db: &D1Database,
    config: &AppConfig,
    account: &LocalAccount,
    status: &LocalStatus,
    in_reply_to_account_id: Option<&str>,
) {
    let _ = send_status_quote_notification(db, config, status).await;
    if let Some(recipient_account_id) = in_reply_to_account_id
        && recipient_account_id != account.id()
    {
        let _ = send_push_notification(
            db,
            config,
            recipient_account_id,
            "status",
            serde_json::json!({
                "account_id": account.id(),
                "status_id": status.id,
                "in_reply_to_account_id": recipient_account_id,
            }),
        )
        .await;
    }
    for handle in extract_mentions_from_text(&status.text, config) {
        if let Ok(Some(mentioned)) = find_account_by_username(db, &handle.username).await
            && mentioned.id() != account.id()
        {
            let _ = send_push_notification(
                db,
                config,
                mentioned.id(),
                "mention",
                serde_json::json!({
                    "account_id": account.id(),
                    "status_id": status.id,
                }),
            )
            .await;
        }
    }
}

async fn build_published_status_artifacts(
    db: &D1Database,
    config: &AppConfig,
    account: &LocalAccount,
    status: &LocalStatus,
    has_media: bool,
) -> Result<PublishedStatusArtifacts> {
    let status_ids = vec![status.id.clone()];
    let quote_count_uris = vec![local_status_ap_id(config, account, status)];
    let status_refs = vec![status];
    let mention_texts = [status.text.as_str()];
    let (
        response_preload,
        counts_preload,
        quote_counts_preload,
        poll_preload,
        viewer_state_preload,
        filter_matcher,
        application_preload,
        mut mention_preload,
        stored_mentions,
    ) = futures_util::try_join!(
        async {
            if has_media {
                return load_local_status_response_preload(db, status).await;
            }
            Ok(LocalStatusResponsePreload {
                media: Vec::new(),
                in_reply_to_account_id: load_in_reply_to_account_id(db, status).await?,
            })
        },
        preload_status_counts(db, &status_ids, &[]),
        preload_status_quote_counts(db, &quote_count_uris),
        preload_mastodon_poll_responses(db, &status_ids, Some(account)),
        preload_local_status_viewer_state(db, account.id(), &status_refs, None),
        load_account_filter_matcher(db, account.id()),
        preload_status_applications(db, config, &status_refs),
        preload_mention_accounts_from_texts(db, config, &mention_texts),
        preload_stored_status_mentions(db, StoredMentionsTable::Local, &status_ids),
    )?;
    mention_preload.add_stored_mentions(stored_mentions, StoredMentionsPreload::default());
    let response = build_local_status_response_with_timeline_preloads(
        db,
        config,
        None,
        Some(account),
        status,
        account,
        response_preload.in_reply_to_account_id.clone(),
        response_preload.media.clone(),
        Some(&filter_matcher),
        Some(&counts_preload),
        Some(&quote_counts_preload),
        Some(&poll_preload),
        Some(&viewer_state_preload),
        Some(&application_preload),
        Some(&mention_preload),
        None,
    )
    .await?;

    Ok(PublishedStatusArtifacts {
        response,
        status: status.clone(),
        response_preload,
        counts_preload,
        quote_counts_preload,
        has_media,
    })
}

async fn publish_created_status_stream_events(
    env: &Env,
    db: &D1Database,
    config: &AppConfig,
    author: &LocalAccount,
    in_reply_to_account_id: Option<&str>,
    artifacts: &PublishedStatusArtifacts,
) {
    let status = &artifacts.status;
    let payload = match serde_json::to_string(&artifacts.response) {
        Ok(payload) => payload,
        Err(error) => {
            console_error!(
                "failed to serialize status create stream payload for status {}: {error}",
                status.id
            );
            return;
        }
    };
    publish_user_stream_hub_event_soft(
        env,
        &config.stream_hub_binding,
        author.id(),
        "update",
        &payload,
        Some(&status.id),
    )
    .await;

    let audience = stream_audience(env).await;
    if local_status_fanout_has_audience(&audience)
        && let Some(fanout_payload) = viewer_agnostic_local_status_stream_payload(
            db,
            config,
            status,
            author,
            &artifacts.response_preload,
            &artifacts.counts_preload,
            &artifacts.quote_counts_preload,
        )
        .await
    {
        publish_local_status_create_stream_fanout_soft(
            env,
            db,
            config,
            author,
            status,
            &fanout_payload,
            artifacts.has_media,
        )
        .await;
    }

    if !audience.has_stream("user:notification") {
        return;
    }
    if let Some(recipient_account_id) = in_reply_to_account_id
        && recipient_account_id != author.id()
        && notification_stream_open(env, recipient_account_id).await
    {
        let id = local_status_interaction_notification_id("status", author.id(), &status.id);
        let status_response = build_local_status_response_for_recipient_soft(
            db,
            config,
            recipient_account_id,
            status,
            author,
        )
        .await;
        publish_local_actor_notification_soft(
            Some(env),
            db,
            config,
            recipient_account_id,
            author,
            "status",
            id.clone(),
            id,
            status.created_at.clone(),
            status_response,
        )
        .await;
    }

    for handle in extract_mentions_from_text(&status.text, config) {
        if let Ok(Some(account)) = find_account_by_username(db, &handle.username).await
            && account.id() != author.id()
            && notification_stream_open(env, account.id()).await
        {
            let id = local_status_interaction_notification_id("mention", author.id(), &status.id);
            let status_response = build_local_status_response_for_recipient_soft(
                db,
                config,
                account.id(),
                status,
                author,
            )
            .await;
            publish_local_actor_notification_soft(
                Some(env),
                db,
                config,
                account.id(),
                author,
                "mention",
                id.clone(),
                id,
                status.created_at.clone(),
                status_response,
            )
            .await;
        }
    }

    if let Some(quote_of_uri) = status.quote_of_uri.as_deref()
        && status.quote_state == QuoteState::Accepted
        && let Ok(Some(target)) = find_local_status_by_object_uri(db, config, quote_of_uri).await
        && target.account_id != author.id()
        && notification_stream_open(env, &target.account_id).await
    {
        let id = local_status_interaction_notification_id("quote", author.id(), &status.id);
        let status_response = build_local_status_response_for_recipient_soft(
            db,
            config,
            &target.account_id,
            status,
            author,
        )
        .await;
        publish_local_actor_notification_soft(
            Some(env),
            db,
            config,
            &target.account_id,
            author,
            "quote",
            id.clone(),
            id,
            status.created_at.clone(),
            status_response,
        )
        .await;
    }
}

pub(crate) async fn create_published_status_and_response(
    db: &D1Database,
    config: &AppConfig,
    env: Option<&Env>,
    input: CreatePublishedStatusInput<'_>,
) -> Result<MastodonStatusResponse> {
    let defer_outbox = !input.pending_media.is_empty();
    let status = insert_status(
        db,
        config,
        input.account,
        input.draft,
        input.application_id,
        input.quote_of_uri,
        defer_outbox,
        input.in_reply_to_account_id.clone(),
    )
    .await?;
    ensure_direct_conversation_for_status(db, config, input.account, input.draft, &status).await?;
    if !input.pending_media.is_empty() {
        attach_media_and_enqueue_outbox(db, config, input.account, &status, input.pending_media)
            .await?;
    }
    let artifacts = build_published_status_artifacts(
        db,
        config,
        input.account,
        &status,
        !input.pending_media.is_empty(),
    )
    .await?;
    let response = artifacts.response.clone();

    // Push and stream fan-out run after the response; D1 already holds the status.
    let db = db.detached();
    let config = config.clone();
    let author = input.account.clone();
    let in_reply_to_account_id = input.in_reply_to_account_id.clone();
    let env = env.cloned();
    defer(async move {
        send_create_status_push_notifications(
            &db,
            &config,
            &author,
            &artifacts.status,
            in_reply_to_account_id.as_deref(),
        )
        .await;
        if let Some(env) = env {
            publish_created_status_stream_events(
                &env,
                &db,
                &config,
                &author,
                in_reply_to_account_id.as_deref(),
                &artifacts,
            )
            .await;
        }
    });

    Ok(response)
}
