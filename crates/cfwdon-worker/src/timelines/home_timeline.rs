use super::{
    HomeTimelineQuery, PublicTimelineCandidate, PublicTimelineCandidateEntry, TimelineEntry,
    candidate_render, empty_timeline_response, local_status_actor_uri,
    muted_local_timeline_status_ids, preload_local_timeline_rows_from_status_refs,
    resolve_timeline_cursor, select_public_timeline_candidates, timeline_cursor_is_unresolved,
    timeline_fetch_limit, timeline_invalid_access_token_response, timeline_limit,
    timeline_outside_authorized_scopes_response, timeline_response_from_entries,
};
use crate::app_cache::load_account_capabilities;
use crate::auth::{
    LocalApiAuthentication, authenticate_local_api_request, pending_approval_response,
};
use crate::db_session::{open_bound_request_session, with_d1_bookmark};
use crate::filters::{AccountFilterMatcher, load_account_filter_matcher};
use crate::home_timeline::{
    HOME_TIMELINE_CANDIDATE_SOURCE_LOCAL, HOME_TIMELINE_CANDIDATE_SOURCE_REMOTE,
    HomeTimelineCandidateRow, list_home_timeline_candidate_ids,
};
use crate::oauth_store::oauth_access_token_has_any_scope;
use crate::runtime_config::load_config;
use crate::statuses::{find_remote_statuses_with_actors_by_ids, find_statuses_by_ids};
use crate::store::relationship::list_active_muted_actor_uris_for_account;
use crate::tracked_d1::D1Database;
use cfwdon_core::AppConfig;
use cfwdon_domain::LocalAccount;
use std::collections::{HashMap, HashSet};
use worker::{Request, Response, Result, RouteContext};

pub(crate) async fn home_timeline_response(
    req: Request,
    ctx: RouteContext<()>,
) -> Result<Response> {
    let config = load_config(&ctx);
    let (session, db) = open_bound_request_session(&ctx, &config, &req)?;
    let query: HomeTimelineQuery = req.query().unwrap_or_default();
    let pagination = query.pagination();
    let limit = timeline_limit(&pagination);
    let query_limit = timeline_fetch_limit(limit);
    let (auth, cursor) = futures_util::try_join!(
        authenticate_local_api_request(&req, &db, &config),
        resolve_timeline_cursor(&db, &pagination),
    )?;
    let viewer = match auth {
        LocalApiAuthentication::OAuthToken(auth) => {
            if !oauth_access_token_has_any_scope(&auth.token, &["read:statuses", "read"]) {
                return timeline_outside_authorized_scopes_response();
            }
            auth.account
        }
        LocalApiAuthentication::Auth0(viewer) => viewer,
        LocalApiAuthentication::AppToken
        | LocalApiAuthentication::InvalidBearer
        | LocalApiAuthentication::None => return timeline_invalid_access_token_response(),
        LocalApiAuthentication::PendingApproval(_) => return pending_approval_response(),
    };
    if timeline_cursor_is_unresolved(&pagination, &cursor) {
        return with_d1_bookmark(empty_timeline_response()?, &session);
    }
    // Capabilities gate the candidate SQL (followed tags); the mute set and
    // filters are only applied after candidates load, so all three share a wave.
    let caps = load_account_capabilities(&db, viewer.id()).await?;
    let viewer_has_thread_mutes = caps.has_thread_mutes;
    // One row past the page tells whether another page follows. Most pages hide
    // nothing, so read that many first and widen only when a page comes up short.
    let page_window = limit.saturating_add(1);
    let list_candidates = |window: u32| {
        list_home_timeline_candidate_ids(&db, viewer.id(), &cursor, window, caps.has_followed_tags)
    };
    let (filter_matcher, muted_actor_uris, candidate_rows) = futures_util::try_join!(
        async {
            if caps.has_filters {
                load_account_filter_matcher(&db, viewer.id()).await
            } else {
                Ok(AccountFilterMatcher::default())
            }
        },
        list_active_muted_actor_uris_for_account(&db, viewer.id()),
        list_candidates(page_window),
    )?;
    let load_visible = |rows: Vec<HomeTimelineCandidateRow>| {
        visible_candidates_from_rows(
            &db,
            &config,
            &viewer,
            viewer_has_thread_mutes,
            &muted_actor_uris,
            rows,
            limit,
            cursor.forward,
        )
    };
    let more_rows_exist = candidate_rows.len() >= page_window as usize;
    let mut visible = load_visible(candidate_rows).await?;
    if more_rows_exist && visible.candidates.len() < page_window as usize {
        visible = load_visible(list_candidates(query_limit).await?).await?;
    }
    let entries = render_visible_candidates(
        &db,
        &config,
        &viewer,
        &filter_matcher,
        viewer_has_thread_mutes,
        visible,
    )
    .await?;

    with_d1_bookmark(
        timeline_response_from_entries(&req, limit, cursor.forward, entries)?,
        &session,
    )
}

/// Hydrate merged candidate rows (newest first) and render the page, skipping
/// muted authors and thread-muted local statuses.
#[allow(clippy::too_many_arguments)]
pub(super) async fn timeline_entries_from_candidate_rows(
    db: &D1Database,
    config: &AppConfig,
    viewer: &LocalAccount,
    filter_matcher: &AccountFilterMatcher,
    viewer_has_thread_mutes: bool,
    muted_actor_uris: &HashSet<String>,
    candidate_rows: Vec<HomeTimelineCandidateRow>,
    limit: u32,
    forward: bool,
) -> Result<Vec<TimelineEntry>> {
    let visible = visible_candidates_from_rows(
        db,
        config,
        viewer,
        viewer_has_thread_mutes,
        muted_actor_uris,
        candidate_rows,
        limit,
        forward,
    )
    .await?;
    render_visible_candidates(
        db,
        config,
        viewer,
        filter_matcher,
        viewer_has_thread_mutes,
        visible,
    )
    .await
}

/// The candidates of one page that the viewer may see, plus one more when
/// there is one, and the accounts of their local authors.
struct VisibleCandidates {
    candidates: Vec<PublicTimelineCandidateEntry>,
    local_accounts_by_id: HashMap<String, LocalAccount>,
}

async fn render_visible_candidates(
    db: &D1Database,
    config: &AppConfig,
    viewer: &LocalAccount,
    filter_matcher: &AccountFilterMatcher,
    viewer_has_thread_mutes: bool,
    visible: VisibleCandidates,
) -> Result<Vec<TimelineEntry>> {
    candidate_render::timeline_entries_from_candidates(
        db,
        config,
        Some(viewer),
        Some(filter_matcher),
        &visible.local_accounts_by_id,
        visible.candidates,
        false,
        Some(viewer_has_thread_mutes),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn visible_candidates_from_rows(
    db: &D1Database,
    config: &AppConfig,
    viewer: &LocalAccount,
    viewer_has_thread_mutes: bool,
    muted_actor_uris: &HashSet<String>,
    candidate_rows: Vec<HomeTimelineCandidateRow>,
    limit: u32,
    forward: bool,
) -> Result<VisibleCandidates> {
    let mut local_candidate_ids = Vec::new();
    let mut remote_candidate_ids = Vec::new();
    for row in &candidate_rows {
        match row.source.as_str() {
            HOME_TIMELINE_CANDIDATE_SOURCE_LOCAL => {
                local_candidate_ids.push(row.status_id.clone());
            }
            HOME_TIMELINE_CANDIDATE_SOURCE_REMOTE => {
                remote_candidate_ids.push(row.status_id.clone());
            }
            _ => {}
        }
    }

    let (local_statuses, remote_statuses) = futures_util::try_join!(
        find_statuses_by_ids(db, &local_candidate_ids),
        find_remote_statuses_with_actors_by_ids(db, &remote_candidate_ids),
    )?;
    let mut local_statuses_by_id = local_statuses
        .into_iter()
        .map(|status| (status.id.clone(), status))
        .collect::<HashMap<_, _>>();
    let mut remote_statuses_by_id = remote_statuses
        .into_iter()
        .map(|(status, actor)| (status.id.clone(), (status, actor)))
        .collect::<HashMap<_, _>>();
    // Thread mutes key off the candidate statuses, not their authors, so they no
    // longer have to wait for the account lookup.
    let ((local_accounts_by_id, mut media_by_status_id), muted_local_status_ids) = {
        let local_status_refs = local_statuses_by_id.values().collect::<Vec<_>>();
        futures_util::try_join!(
            preload_local_timeline_rows_from_status_refs(db, &local_status_refs),
            muted_local_timeline_status_ids(
                db,
                viewer.id(),
                viewer_has_thread_mutes,
                &local_status_refs,
            ),
        )?
    };
    let mut candidates = Vec::new();
    let mut seen_status_ids = HashSet::new();

    for row in candidate_rows {
        if !seen_status_ids.insert(row.status_id.clone()) {
            continue;
        }
        match row.source.as_str() {
            HOME_TIMELINE_CANDIDATE_SOURCE_LOCAL => {
                let Some(status) = local_statuses_by_id.remove(&row.status_id) else {
                    continue;
                };
                let Some(actor_uri) =
                    local_status_actor_uri(config, &local_accounts_by_id, &status)
                else {
                    continue;
                };
                if muted_actor_uris.contains(&actor_uri) {
                    continue;
                }
                if muted_local_status_ids.contains(&status.id) {
                    continue;
                }
                let media = media_by_status_id.remove(&status.id).unwrap_or_default();
                candidates.push(PublicTimelineCandidateEntry {
                    timestamp: row.timestamp,
                    id: status.id.clone(),
                    candidate: PublicTimelineCandidate::Local { status, media },
                });
            }
            HOME_TIMELINE_CANDIDATE_SOURCE_REMOTE => {
                let Some((status, actor)) = remote_statuses_by_id.remove(&row.status_id) else {
                    continue;
                };
                if muted_actor_uris.contains(&actor.actor_uri) {
                    continue;
                }
                candidates.push(PublicTimelineCandidateEntry {
                    timestamp: row.timestamp,
                    id: status.id.clone(),
                    candidate: PublicTimelineCandidate::Remote { status, actor },
                });
            }
            _ => {}
        }
    }

    Ok(VisibleCandidates {
        candidates: select_public_timeline_candidates(candidates, limit, forward),
        local_accounts_by_id,
    })
}
