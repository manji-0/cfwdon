use super::{
    AuthoredLocalStatus, LocalAccount, can_view_local_status, can_view_remote_status,
    find_authored_local_status, find_authored_local_statuses, find_local_status_by_object_uri,
    find_remote_statuses_with_actors_by_ids,
};
use crate::auth::{AccountLookup, find_authenticated_local_account};
use crate::db_session::bind_request_d1;
use crate::remote::{
    find_remote_status_by_id, find_remote_status_by_url_or_object_uri, resolve_remote_status_by_url,
};
use crate::request_utils::status_id_from_context;
use crate::runtime_config::load_config;
use crate::store::remote::{RemoteActorRow, find_remote_actor_by_actor_uri};
use crate::timelines::{StatusRenderItem, render_authored_status_items};
use crate::tracked_d1::D1Database;
use cfwdon_core::AppConfig;
use cfwdon_domain::RemoteStatus;
use serde::Deserialize;
use std::collections::HashMap;
use worker::{Error, Request, Response, Result, RouteContext};
#[derive(Debug, Default, Deserialize)]
pub(crate) struct StatusActionQuery {
    pub(crate) uri: Option<String>,
}

pub(crate) enum ResolvedActionStatus {
    Local(AuthoredLocalStatus),
    Remote(RemoteStatus, RemoteActorRow),
}

pub(crate) struct AuthenticatedStatusViewerContext {
    pub(crate) db: D1Database,
    pub(crate) config: AppConfig,
    pub(crate) viewer: LocalAccount,
}

pub(crate) struct AuthenticatedStatusActionContext {
    pub(crate) auth: AuthenticatedStatusViewerContext,
    pub(crate) status_id: String,
    pub(crate) action_uri: Option<String>,
}

pub(crate) enum AuthenticatedStatusActionContextResolution {
    MissingStatusId,
    Unauthenticated,
    Ready(AuthenticatedStatusActionContext),
}

pub(crate) fn normalized_action_uri(raw: Option<&str>) -> Option<String> {
    let value = raw?.trim();
    if value.is_empty() {
        return None;
    }

    Some(
        urlencoding::decode(value)
            .map(|decoded| decoded.into_owned())
            .unwrap_or_else(|_| value.to_owned()),
    )
}

pub(crate) async fn resolve_authenticated_status_viewer_context(
    req: &Request,
    ctx: &RouteContext<()>,
) -> Result<Option<AuthenticatedStatusViewerContext>> {
    let config = load_config(ctx);
    let db = bind_request_d1(ctx, &config)?;
    let viewer = match find_authenticated_local_account(req, &db, &config).await? {
        Some(account) => account,
        None => return Ok(None),
    };
    Ok(Some(AuthenticatedStatusViewerContext {
        db,
        config,
        viewer,
    }))
}

pub(crate) async fn resolve_authenticated_status_action_context(
    req: &Request,
    ctx: &RouteContext<()>,
) -> Result<AuthenticatedStatusActionContextResolution> {
    let status_id = match status_id_from_context(ctx) {
        Ok(status_id) => status_id,
        Err(_) => return Ok(AuthenticatedStatusActionContextResolution::MissingStatusId),
    };
    let action_query: StatusActionQuery = req.query().unwrap_or_default();
    let action_uri = match normalized_action_uri(action_query.uri.as_deref()) {
        Some(uri) => Some(uri),
        None if action_query.uri.is_some() => {
            return Err(Error::RustError(
                "uri query parameter must not be empty".to_owned(),
            ));
        }
        None => None,
    };
    let Some(auth) = resolve_authenticated_status_viewer_context(req, ctx).await? else {
        return Ok(AuthenticatedStatusActionContextResolution::Unauthenticated);
    };
    Ok(AuthenticatedStatusActionContextResolution::Ready(
        AuthenticatedStatusActionContext {
            auth,
            status_id,
            action_uri,
        },
    ))
}

async fn resolve_action_status(
    db: &D1Database,
    config: &AppConfig,
    status_id: &str,
    action_uri: Option<&str>,
) -> Result<Option<ResolvedActionStatus>> {
    let (stored, uri) = match action_uri {
        Some(action_uri) => {
            let uri = normalized_action_uri(Some(action_uri)).ok_or_else(|| {
                Error::RustError("uri query parameter must not be empty".to_owned())
            })?;
            (resolve_stored_status_by_uri(db, config, &uri).await?, uri)
        }
        None => (
            resolve_stored_status(db, config, status_id).await?,
            decoded_status_id(status_id),
        ),
    };
    if stored.is_some() {
        return Ok(stored);
    }
    Ok(resolve_remote_status_by_url(db, config, &uri)
        .await
        .ok()
        .flatten()
        .map(|(status, actor)| ResolvedActionStatus::Remote(status, actor)))
}

/// The status `status_id` that `viewer` may act on. Fetches an unknown remote
/// status by its URI.
pub(crate) async fn resolve_visible_action_status(
    db: &D1Database,
    config: &AppConfig,
    viewer: &LocalAccount,
    status_id: &str,
    action_uri: Option<&str>,
) -> Result<Option<ResolvedActionStatus>> {
    match resolve_action_status(db, config, status_id, action_uri).await? {
        Some(status) => visible_to(db, Some(viewer), status).await,
        None => Ok(None),
    }
}

/// The stored status `status_id`, an id or a URI, that `viewer` may see.
pub(crate) async fn resolve_visible_stored_status(
    db: &D1Database,
    config: &AppConfig,
    viewer: Option<&LocalAccount>,
    status_id: &str,
) -> Result<Option<ResolvedActionStatus>> {
    match resolve_stored_status(db, config, status_id).await? {
        Some(status) => visible_to(db, viewer, status).await,
        None => Ok(None),
    }
}

async fn visible_to(
    db: &D1Database,
    viewer: Option<&LocalAccount>,
    resolved: ResolvedActionStatus,
) -> Result<Option<ResolvedActionStatus>> {
    let visible = match &resolved {
        ResolvedActionStatus::Local(subject) => {
            can_view_local_status(db, &subject.status, viewer, &subject.account).await?
        }
        ResolvedActionStatus::Remote(status, _) => {
            can_view_remote_status(db, status, viewer).await?
        }
    };
    Ok(visible.then_some(resolved))
}

fn decoded_status_id(status_id: &str) -> String {
    urlencoding::decode(status_id)
        .map(|decoded| decoded.into_owned())
        .unwrap_or_else(|_| status_id.to_owned())
}

async fn resolve_stored_status(
    db: &D1Database,
    config: &AppConfig,
    status_id: &str,
) -> Result<Option<ResolvedActionStatus>> {
    if let Some(subject) = find_authored_local_status(db, status_id).await? {
        return Ok(Some(ResolvedActionStatus::Local(subject)));
    }

    if let Some(status) = find_remote_status_by_id(db, status_id).await?
        && let Some(actor) = find_remote_actor_by_actor_uri(db, &status.actor_uri).await?
    {
        return Ok(Some(ResolvedActionStatus::Remote(status, actor)));
    }

    resolve_stored_status_by_uri(db, config, &decoded_status_id(status_id)).await
}

async fn resolve_stored_status_by_uri(
    db: &D1Database,
    config: &AppConfig,
    uri: &str,
) -> Result<Option<ResolvedActionStatus>> {
    if let Some(status) = find_local_status_by_object_uri(db, config, uri).await?
        && let Some(subject) = find_authored_local_status(db, &status.id).await?
    {
        return Ok(Some(ResolvedActionStatus::Local(subject)));
    }

    if let Some(status) = find_remote_status_by_url_or_object_uri(db, uri).await?
        && let Some(actor) = find_remote_actor_by_actor_uri(db, &status.actor_uri).await?
    {
        return Ok(Some(ResolvedActionStatus::Remote(status, actor)));
    }

    Ok(None)
}

/// Render one status whose author and media are at hand, through the batched
/// preloads.
pub(crate) async fn render_resolved_status(
    db: &D1Database,
    config: &AppConfig,
    viewer: Option<&LocalAccount>,
    resolved: ResolvedActionStatus,
) -> Result<serde_json::Value> {
    let (item, accounts_by_id, media_by_status_id) = match resolved {
        ResolvedActionStatus::Local(AuthoredLocalStatus {
            status,
            account,
            media,
        }) => (
            StatusRenderItem::Local(status.clone()),
            HashMap::from([(account.id().to_owned(), account)]),
            HashMap::from([(status.id, media)]),
        ),
        ResolvedActionStatus::Remote(status, actor) => (
            StatusRenderItem::Remote { status, actor },
            HashMap::new(),
            HashMap::new(),
        ),
    };
    Ok(render_authored_status_items(
        db,
        config,
        viewer,
        vec![item],
        &accounts_by_id,
        media_by_status_id,
    )
    .await?
    .pop()
    .unwrap_or(serde_json::Value::Null))
}

/// The acting viewer's response for a local status.
pub(crate) async fn build_local_action_status_response(
    db: &D1Database,
    config: &AppConfig,
    viewer: &LocalAccount,
    subject: AuthoredLocalStatus,
) -> Result<serde_json::Value> {
    render_resolved_status(
        db,
        config,
        Some(viewer),
        ResolvedActionStatus::Local(subject),
    )
    .await
}

pub(crate) async fn build_saved_status_collection_response<
    T,
    FCursorId,
    FStatusId,
    FRemoteStatusId,
>(
    db: &D1Database,
    config: &AppConfig,
    viewer: &LocalAccount,
    req: &Request,
    page: super::SavedStatusesPage,
    entries: &[T],
    cursor_id: FCursorId,
    status_id: FStatusId,
    remote_status_id: FRemoteStatusId,
) -> Result<Response>
where
    FCursorId: Fn(&T) -> i64,
    FStatusId: Fn(&T) -> Option<&str>,
    FRemoteStatusId: Fn(&T) -> Option<&str>,
{
    let local_status_ids = entries
        .iter()
        .filter_map(|entry| status_id(entry).map(str::to_owned))
        .collect::<Vec<_>>();
    let remote_status_ids = entries
        .iter()
        .filter_map(|entry| remote_status_id(entry).map(str::to_owned))
        .collect::<Vec<_>>();
    let (local_statuses, remote_statuses) = futures_util::try_join!(
        find_authored_local_statuses(db, &local_status_ids, AccountLookup::Approved),
        find_remote_statuses_with_actors_by_ids(db, &remote_status_ids),
    )?;
    // Visibility checks run concurrently; rendering is one batched pass below.
    let visible =
        futures_util::future::try_join_all(local_statuses.iter().map(|subject| {
            can_view_local_status(db, &subject.status, Some(viewer), &subject.account)
        }))
        .await?;
    let mut visible_local = HashMap::new();
    let mut accounts_by_id = HashMap::new();
    let mut media_by_status_id = HashMap::new();
    for (subject, visible) in local_statuses.into_iter().zip(visible) {
        if !visible {
            continue;
        }
        let AuthoredLocalStatus {
            status,
            account,
            media,
        } = subject;
        accounts_by_id.insert(account.id().to_owned(), account);
        media_by_status_id.insert(status.id.clone(), media);
        visible_local.insert(status.id.clone(), status);
    }
    let mut remote_by_id = remote_statuses
        .into_iter()
        .map(|(status, actor)| (status.id.clone(), (status, actor)))
        .collect::<HashMap<_, _>>();

    let mut ordered = Vec::new();
    for entry in entries {
        let item = if let Some(status) = status_id(entry).and_then(|id| visible_local.remove(id)) {
            StatusRenderItem::Local(status)
        } else if let Some((status, actor)) =
            remote_status_id(entry).and_then(|id| remote_by_id.remove(id))
        {
            StatusRenderItem::Remote { status, actor }
        } else {
            continue;
        };
        ordered.push((cursor_id(entry), item));
    }
    // Entries arrive newest first. A forward (`min_id`) page keeps the entries
    // closest to the cursor, i.e. the oldest ones.
    let limit = page.limit as usize;
    if page.walks_forward() && ordered.len() > limit {
        ordered.drain(..ordered.len() - limit);
    }
    ordered.truncate(limit);
    let link = super::saved_statuses_link_header(
        &req.url()?,
        page.limit,
        ordered.first().map(|(cursor, _)| *cursor),
        ordered.last().map(|(cursor, _)| *cursor),
    )?;
    let items = ordered.into_iter().map(|(_, item)| item).collect();

    let mut response = Response::from_json(
        &render_authored_status_items(
            db,
            config,
            Some(viewer),
            items,
            &accounts_by_id,
            media_by_status_id,
        )
        .await?,
    )?;
    if let Some(link) = link {
        response.headers_mut().set("Link", &link)?;
    }
    Ok(response)
}
