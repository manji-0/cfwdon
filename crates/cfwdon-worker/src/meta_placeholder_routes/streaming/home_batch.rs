use super::batches::{StreamingPageContext, streaming_page_cursor, streaming_status_batch};
use crate::home_timeline::{
    HomeTimelineCandidateSource, list_home_timeline_candidate_ids_for_source,
};
use crate::identity::actor_url;
use crate::statuses::{
    find_remote_statuses_with_actors_by_ids, list_local_home_timeline_statuses,
    list_local_public_statuses_by_tag, list_remote_public_statuses_by_tag,
};
use crate::streaming_types::StreamingBatch;
use crate::tag_actions::list_followed_tag_names;
use crate::timelines::{ResolvedTimelineCursor, StatusRenderItem};
use crate::tracked_d1::D1Database;
use cfwdon_core::AppConfig;
use cfwdon_domain::LocalAccount;
use std::collections::HashSet;
use worker::Result;

/// Statuses from followed accounts, then from followed tags, each once.
async fn load_streaming_home_items(
    db: &D1Database,
    viewer_id: &str,
    cursor: &ResolvedTimelineCursor,
    query_limit: u32,
) -> Result<Vec<StatusRenderItem>> {
    let (local_statuses, remote_statuses, followed_tags) = futures_util::try_join!(
        list_local_home_timeline_statuses(db, viewer_id, cursor, query_limit),
        async {
            let rows = list_home_timeline_candidate_ids_for_source(
                db,
                viewer_id,
                cursor,
                query_limit,
                HomeTimelineCandidateSource::Remote,
                false,
            )
            .await?;
            let ids = rows
                .into_iter()
                .map(|row| row.status_id)
                .collect::<Vec<_>>();
            find_remote_statuses_with_actors_by_ids(db, &ids).await
        },
        list_followed_tag_names(db, viewer_id),
    )?;
    let by_followed_tag =
        futures_util::future::try_join_all(followed_tags.iter().map(|tag| async move {
            futures_util::try_join!(
                list_local_public_statuses_by_tag(db, tag, cursor, query_limit),
                list_remote_public_statuses_by_tag(db, tag, cursor, query_limit),
            )
        }))
        .await?;

    let mut seen_status_ids = HashSet::new();
    Ok(std::iter::once((local_statuses, remote_statuses))
        .chain(by_followed_tag)
        .flat_map(|(local_statuses, remote_statuses)| {
            local_statuses
                .into_iter()
                .map(StatusRenderItem::Local)
                .chain(
                    remote_statuses
                        .into_iter()
                        .map(|(status, actor)| StatusRenderItem::Remote { status, actor }),
                )
        })
        .filter(|item| seen_status_ids.insert(item.id().to_owned()))
        .collect())
}

pub(super) async fn streaming_home_batch(
    db: &D1Database,
    config: &AppConfig,
    viewer: &LocalAccount,
    since_id: Option<&str>,
    is_initial_poll: bool,
) -> Result<StreamingBatch> {
    let (cursor, query_limit) = streaming_page_cursor(db, since_id).await?;
    let mut items = load_streaming_home_items(db, viewer.id(), &cursor, query_limit).await?;
    let page = StreamingPageContext::load(db, Some(viewer), &items).await?;
    items.retain(|item| {
        page.allows(item)
            && page.local_author(item).is_none_or(|author| {
                !page
                    .muted_actor_uris
                    .contains(&actor_url(config, author.username()))
            })
    });
    streaming_status_batch(db, config, Some(viewer), items, is_initial_poll).await
}
