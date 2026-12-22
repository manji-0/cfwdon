use crate::accounts::find_accounts_by_ids;
use crate::content_helpers::{extract_hashtags_from_html, extract_hashtags_from_text};
use crate::conversation_store::{find_conversation_for_account, find_conversation_id_by_status_id};
use crate::conversations::conversation_document;
use crate::lists::{
    list_membership_refs, list_membership_variants_for_local_account,
    list_membership_variants_for_remote_actor, list_row_by_id,
};
use crate::media::{find_media_attachments_by_status_ids, find_remote_status_ids_with_media};
use crate::notifications::{
    NotificationsQuery, collect_notification_candidates, filter_notification_entries_by_query,
    hydrate_notification_page, notification_api_numeric_id_string, notification_v1_value,
};
use crate::statuses::{
    account_has_thread_mutes, list_local_direct_timeline_statuses,
    list_local_public_statuses_by_tag, list_local_public_timeline_statuses,
    list_remote_public_statuses_by_tag, list_remote_public_timeline_statuses,
    local_status_ids_thread_muted_by,
};
use crate::store::relationship::list_active_muted_actor_uris_for_account;
use crate::store::remote::RemoteActorRow;
use crate::streaming_types::{
    StreamingBatch, StreamingEntry, StreamingEvent, StreamingPublicPlan,
    streaming_batch_from_entries,
};
use crate::timelines::{
    ResolvedTimelineCursor, StatusRenderItem, TagTimelineQuery, TimelinePaginationQuery,
    matches_tag_timeline_filters, render_status_item_entries, resolve_timeline_cursor,
    timeline_fetch_limit,
};
use crate::tracked_d1::D1Database;
use cfwdon_domain::{LocalAccount, LocalStatus, RemoteStatus};
use std::collections::{HashMap, HashSet};
use worker::Result;

pub(super) async fn streaming_notification_batch(
    db: &D1Database,
    config: &cfwdon_core::AppConfig,
    viewer: &LocalAccount,
    since_id: Option<&str>,
    min_created_at: Option<&str>,
    is_initial_poll: bool,
) -> Result<StreamingBatch> {
    let query = NotificationsQuery {
        since_id: since_id.map(str::to_owned),
        min_created_at: min_created_at.map(str::to_owned),
        limit: Some(40),
        ..NotificationsQuery::default()
    };
    let candidates = collect_notification_candidates(db, config, viewer, &query, 160).await?;
    let candidates = filter_notification_entries_by_query(candidates, &query);
    // API ids are time ordered, so the next poll's `since_id` bounds the
    // query even after this notification leaves the loaded window. The
    // cursor follows the newest candidate even if it no longer renders.
    let last_id = candidates.first().map(notification_api_numeric_id_string);
    let last_created_at = candidates
        .first()
        .map(|candidate| candidate.created_at.clone());
    // The initial poll emits nothing, so it renders nothing;
    // later polls render every candidate the collectors' window holds.
    let filtered = if is_initial_poll {
        Vec::new()
    } else {
        hydrate_notification_page(db, config, viewer, candidates, 160, false).await?
    };
    let mut events = Vec::with_capacity(filtered.len());

    for entry in filtered.into_iter().rev() {
        events.push(StreamingEvent {
            id: notification_api_numeric_id_string(&entry),
            event: "notification",
            data: serde_json::to_string(&notification_v1_value(&entry)).map_err(|error| {
                worker::Error::RustError(format!(
                    "failed to serialize notification stream payload: {error}"
                ))
            })?,
            created_at: entry.created_at,
        });
    }

    Ok(StreamingBatch {
        events,
        tracked_status_ids: Vec::new(),
        last_id,
        last_created_at,
    })
}

/// The timeline cursor and row limit of one stream poll.
pub(super) async fn streaming_page_cursor(
    db: &D1Database,
    since_id: Option<&str>,
) -> Result<(ResolvedTimelineCursor, u32)> {
    let cursor = resolve_timeline_cursor(
        db,
        &TimelinePaginationQuery {
            since_id: since_id.map(str::to_owned),
            limit: Some(40),
            ..TimelinePaginationQuery::default()
        },
    )
    .await?;
    Ok((cursor, timeline_fetch_limit(40)))
}

/// What deciding visibility needs, loaded once for a whole page.
pub(super) struct StreamingPageContext {
    local_authors: HashMap<String, LocalAccount>,
    pub(super) muted_actor_uris: HashSet<String>,
    thread_muted_status_ids: HashSet<String>,
}

impl StreamingPageContext {
    pub(super) async fn load(
        db: &D1Database,
        viewer: Option<&LocalAccount>,
        items: &[StatusRenderItem],
    ) -> Result<Self> {
        let local_statuses = items
            .iter()
            .filter_map(|item| match item {
                StatusRenderItem::Local(status) => Some(status),
                StatusRenderItem::Remote { .. } => None,
            })
            .collect::<Vec<_>>();
        let local_author_ids = local_statuses
            .iter()
            .map(|status| status.account_id.clone())
            .collect::<Vec<_>>();
        let (local_authors, muted_actor_uris, thread_muted_status_ids) = futures_util::try_join!(
            find_accounts_by_ids(db, &local_author_ids),
            async {
                match viewer {
                    Some(viewer) if !items.is_empty() => {
                        list_active_muted_actor_uris_for_account(db, viewer.id()).await
                    }
                    _ => Ok(HashSet::new()),
                }
            },
            async {
                match viewer {
                    Some(viewer)
                        if !local_statuses.is_empty()
                            && account_has_thread_mutes(db, viewer.id()).await? =>
                    {
                        local_status_ids_thread_muted_by(db, viewer.id(), &local_statuses).await
                    }
                    _ => Ok(HashSet::new()),
                }
            },
        )?;
        Ok(Self {
            local_authors,
            muted_actor_uris,
            thread_muted_status_ids,
        })
    }

    pub(super) fn local_author(&self, item: &StatusRenderItem) -> Option<&LocalAccount> {
        match item {
            StatusRenderItem::Local(status) => self.local_authors.get(&status.account_id),
            StatusRenderItem::Remote { .. } => None,
        }
    }

    /// Checks every stream applies: a local author still exists and the thread
    /// is not muted, or a remote author is not muted.
    pub(super) fn allows(&self, item: &StatusRenderItem) -> bool {
        match item {
            StatusRenderItem::Local(status) => {
                self.local_author(item).is_some()
                    && !self.thread_muted_status_ids.contains(&status.id)
            }
            StatusRenderItem::Remote { actor, .. } => {
                !self.muted_actor_uris.contains(&actor.actor_uri)
            }
        }
    }
}

/// Build a page's `update` events. The first poll only marks where the stream
/// starts and its events are dropped, so it renders nothing.
pub(super) async fn streaming_status_batch(
    db: &D1Database,
    config: &cfwdon_core::AppConfig,
    viewer: Option<&LocalAccount>,
    items: Vec<StatusRenderItem>,
    is_initial_poll: bool,
) -> Result<StreamingBatch> {
    let tracked_status_ids = items.iter().map(|item| item.id().to_owned()).collect();
    let entries = if is_initial_poll {
        items
            .iter()
            .map(|item| {
                StreamingEntry::new(
                    item.published_at().to_owned(),
                    item.id().to_owned(),
                    String::new(),
                )
            })
            .collect()
    } else {
        render_status_item_entries(db, config, viewer, items)
            .await?
            .into_iter()
            .map(|(created_at, id, value)| StreamingEntry::new(created_at, id, value.to_string()))
            .collect()
    };
    Ok(streaming_batch_from_entries(
        entries,
        tracked_status_ids,
        "update",
    ))
}

pub(super) async fn streaming_public_batch(
    db: &D1Database,
    config: &cfwdon_core::AppConfig,
    viewer: Option<&LocalAccount>,
    stream: &str,
    tag: Option<&str>,
    since_id: Option<&str>,
    is_initial_poll: bool,
) -> Result<StreamingBatch> {
    let plan = StreamingPublicPlan::from_stream(stream);
    if plan.hashtag_stream && tag.is_none() {
        return Ok(StreamingBatch::empty());
    }
    let tag = tag.filter(|_| plan.hashtag_stream);
    let (cursor, query_limit) = streaming_page_cursor(db, since_id).await?;
    let (local_statuses, remote_statuses) = futures_util::try_join!(
        async {
            match tag {
                _ if !plan.include_local => Ok(Vec::new()),
                Some(tag) => list_local_public_statuses_by_tag(db, tag, &cursor, query_limit).await,
                None => list_local_public_timeline_statuses(db, &cursor, query_limit).await,
            }
        },
        async {
            match tag {
                _ if !plan.include_remote => Ok(Vec::new()),
                Some(tag) => {
                    list_remote_public_statuses_by_tag(db, tag, &cursor, query_limit).await
                }
                None => list_remote_public_timeline_statuses(db, &cursor, query_limit).await,
            }
        },
    )?;
    let mut items = streaming_items(local_statuses, remote_statuses);
    if let Some(tag) = tag {
        items.retain(|item| {
            let status_tags = match item {
                StatusRenderItem::Local(status) => extract_hashtags_from_text(&status.text),
                StatusRenderItem::Remote { status, .. } => {
                    extract_hashtags_from_html(&status.content_html)
                }
            };
            matches_tag_timeline_filters(&status_tags, tag, &TagTimelineQuery::default())
        });
    }
    let page = StreamingPageContext::load(db, viewer, &items).await?;
    items.retain(|item| page.allows(item));
    if plan.only_media {
        let status_ids = items
            .iter()
            .map(|item| item.id().to_owned())
            .collect::<Vec<_>>();
        let (local_media, remote_ids_with_media) = futures_util::try_join!(
            find_media_attachments_by_status_ids(db, &status_ids),
            find_remote_status_ids_with_media(db, &status_ids),
        )?;
        items.retain(|item| match item {
            StatusRenderItem::Local(status) => local_media.contains_key(&status.id),
            StatusRenderItem::Remote { status, .. } => remote_ids_with_media.contains(&status.id),
        });
    }
    streaming_status_batch(db, config, viewer, items, is_initial_poll).await
}

fn streaming_items(
    local_statuses: Vec<LocalStatus>,
    remote_statuses: Vec<(RemoteStatus, RemoteActorRow)>,
) -> Vec<StatusRenderItem> {
    local_statuses
        .into_iter()
        .map(StatusRenderItem::Local)
        .chain(
            remote_statuses
                .into_iter()
                .map(|(status, actor)| StatusRenderItem::Remote { status, actor }),
        )
        .collect()
}

pub(super) async fn streaming_direct_batch(
    db: &D1Database,
    config: &cfwdon_core::AppConfig,
    viewer: &LocalAccount,
    since_id: Option<&str>,
    is_initial_poll: bool,
) -> Result<StreamingBatch> {
    let (cursor, query_limit) = streaming_page_cursor(db, since_id).await?;
    let mut entries = Vec::new();
    let mut tracked_conversation_ids = Vec::new();
    let mut seen_conversation_ids = HashSet::new();

    for status in list_local_direct_timeline_statuses(db, viewer.id(), &cursor, query_limit).await?
    {
        let Some(conversation_id) = find_conversation_id_by_status_id(db, &status.id).await? else {
            continue;
        };
        if !seen_conversation_ids.insert(conversation_id.clone()) {
            continue;
        }
        let Some(conversation) =
            find_conversation_for_account(db, viewer.id(), &conversation_id).await?
        else {
            continue;
        };
        // The first poll's events are dropped, so it renders nothing.
        let data = if is_initial_poll {
            String::new()
        } else {
            serde_json::to_string(&conversation_document(db, config, viewer, &conversation).await?)
                .map_err(|error| {
                    worker::Error::RustError(format!(
                        "failed to serialize direct stream payload: {error}"
                    ))
                })?
        };
        entries.push(StreamingEntry::new(
            status.created_at.clone(),
            conversation.id.clone(),
            data,
        ));
        tracked_conversation_ids.push(conversation.id.clone());
    }

    Ok(streaming_batch_from_entries(
        entries,
        tracked_conversation_ids,
        "update",
    ))
}

pub(super) async fn streaming_list_batch(
    db: &D1Database,
    config: &cfwdon_core::AppConfig,
    viewer: &LocalAccount,
    list_id: &str,
    since_id: Option<&str>,
    is_initial_poll: bool,
) -> Result<StreamingBatch> {
    let ((cursor, query_limit), list) = futures_util::try_join!(
        streaming_page_cursor(db, since_id),
        list_row_by_id(db, viewer.id(), list_id),
    )?;
    let Some(list) = list else {
        return Ok(StreamingBatch::empty());
    };
    let (membership_refs, local_statuses, remote_statuses) = futures_util::try_join!(
        list_membership_refs(db, list_id),
        list_local_public_timeline_statuses(db, &cursor, query_limit),
        list_remote_public_timeline_statuses(db, &cursor, query_limit),
    )?;
    let membership_refs = membership_refs
        .into_iter()
        .map(|row| row.target_account_ref)
        .collect::<HashSet<_>>();
    let policy = ListStreamStatusPolicy::new(&membership_refs, &list.replies_policy);

    let mut items = streaming_items(local_statuses, remote_statuses);
    let page = StreamingPageContext::load(db, Some(viewer), &items).await?;
    items.retain(|item| {
        page.allows(item)
            && match item {
                StatusRenderItem::Local(status) => page.local_author(item).is_some_and(|author| {
                    policy.matches(
                        list_membership_variants_for_local_account(author, config),
                        status.in_reply_to_id.as_deref(),
                    )
                }),
                StatusRenderItem::Remote { status, actor } => policy.matches(
                    list_membership_variants_for_remote_actor(actor),
                    status.in_reply_to_uri.as_deref(),
                ),
            }
    });
    streaming_status_batch(db, config, Some(viewer), items, is_initial_poll).await
}

pub(super) struct ListStreamStatusPolicy<'a> {
    membership_refs: &'a HashSet<String>,
    replies_policy: &'a str,
}

impl<'a> ListStreamStatusPolicy<'a> {
    fn new(membership_refs: &'a HashSet<String>, replies_policy: &'a str) -> Self {
        Self {
            membership_refs,
            replies_policy,
        }
    }

    fn matches(
        &self,
        candidates: impl IntoIterator<Item = String>,
        reply_reference: Option<&str>,
    ) -> bool {
        list_stream_membership_refs_include_any(self.membership_refs, candidates)
            && !list_stream_excludes_reply(self.replies_policy, reply_reference)
    }
}

pub(super) fn list_stream_membership_refs_include_any(
    membership_refs: &HashSet<String>,
    candidates: impl IntoIterator<Item = String>,
) -> bool {
    candidates
        .into_iter()
        .any(|candidate| membership_refs.contains(&candidate))
}

pub(super) fn list_stream_excludes_reply(
    replies_policy: &str,
    reply_reference: Option<&str>,
) -> bool {
    replies_policy == "none" && reply_reference.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_stream_membership_refs_include_any_accepts_any_candidate_variant() {
        let membership_refs = HashSet::from(["alice@example.com".to_owned()]);

        assert!(list_stream_membership_refs_include_any(
            &membership_refs,
            vec![
                "acct:alice@example.com".to_owned(),
                "alice@example.com".to_owned()
            ]
        ));
        assert!(!list_stream_membership_refs_include_any(
            &membership_refs,
            vec!["bob@example.com".to_owned()]
        ));
    }

    #[test]
    fn list_stream_status_policy_requires_membership_and_allowed_reply() {
        let membership_refs = HashSet::from(["alice@example.com".to_owned()]);
        let allow_replies = ListStreamStatusPolicy::new(&membership_refs, "list");
        let exclude_replies = ListStreamStatusPolicy::new(&membership_refs, "none");

        assert!(allow_replies.matches(
            vec![
                "acct:alice@example.com".to_owned(),
                "alice@example.com".to_owned()
            ],
            Some("status-1"),
        ));
        assert!(!allow_replies.matches(vec!["bob@example.com".to_owned()], None,));
        assert!(!exclude_replies.matches(vec!["alice@example.com".to_owned()], Some("status-1"),));
    }

    #[test]
    fn list_stream_excludes_reply_only_when_policy_blocks_replies() {
        assert!(list_stream_excludes_reply("none", Some("status-1")));
        assert!(!list_stream_excludes_reply("list", Some("status-1")));
        assert!(!list_stream_excludes_reply("none", None));
    }
}
