use super::{build_local_status_response, find_visible_local_status_response_subject};
use crate::app_cache::{invalidate_account_capabilities, load_account_capabilities};
use crate::db_session::bind_request_d1;
use crate::db_utils::{d1_results, json_string_array, sql_in_json_each, unique_ordered_refs};
use crate::responses::MastodonStatusResponse;
use crate::runtime_config::load_config;
use crate::statuses::find_authenticated_local_account;
use crate::tracked_d1::D1Database;
use cfwdon_domain::LocalStatus;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use worker::d1::D1Type;
use worker::{Error, Request, Response, Result, RouteContext};

#[derive(Debug, Deserialize)]
struct StatusReplyLinkRow {
    id: String,
    in_reply_to_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ThreadRootStatusIdRow {
    thread_root_status_id: String,
}

async fn resolve_thread_root_status_id(db: &D1Database, status: &LocalStatus) -> Result<String> {
    let roots = resolve_thread_root_status_ids(db, &[status]).await?;
    roots.get(&status.id).cloned().ok_or_else(|| {
        Error::RustError("failed to resolve thread root for local status".to_owned())
    })
}

/// Resolve thread-root status ids for many local statuses with batched parent fetches.
pub(crate) async fn resolve_thread_root_status_ids(
    db: &D1Database,
    statuses: &[&LocalStatus],
) -> Result<HashMap<String, String>> {
    let mut parent_by_id = HashMap::new();
    for status in statuses {
        parent_by_id.insert(status.id.clone(), status.in_reply_to_id.clone());
    }

    let mut requested = HashSet::new();
    loop {
        let missing = take_unrequested_parents(&parent_by_id, &mut requested);
        if missing.is_empty() {
            break;
        }
        // A parent without a local row stays absent, so the walk stops at its child.
        parent_by_id.extend(load_status_reply_links(db, &missing).await?);
    }

    let mut roots = HashMap::with_capacity(statuses.len());
    for status in statuses {
        roots.insert(
            status.id.clone(),
            thread_root_from_parent_map(&status.id, &parent_by_id)?,
        );
    }
    Ok(roots)
}

/// Parents not looked up yet. Each is returned once: a remote or deleted parent
/// has no local row and would otherwise be asked for again without end.
fn take_unrequested_parents(
    parent_by_id: &HashMap<String, Option<String>>,
    requested: &mut HashSet<String>,
) -> Vec<String> {
    parent_by_id
        .values()
        .flatten()
        .filter(|parent| !parent_by_id.contains_key(*parent) && requested.insert((*parent).clone()))
        .cloned()
        .collect()
}

fn thread_root_from_parent_map(
    start_id: &str,
    parent_by_id: &HashMap<String, Option<String>>,
) -> Result<String> {
    let mut current_id = start_id.to_owned();
    let mut seen = HashSet::new();

    loop {
        if !seen.insert(current_id.clone()) {
            return Err(Error::RustError(
                "detected cycle while resolving thread root".to_owned(),
            ));
        }
        let Some(parent_id) = parent_by_id
            .get(&current_id)
            .and_then(|parent| parent.as_ref())
        else {
            return Ok(current_id);
        };
        if !parent_by_id.contains_key(parent_id) {
            return Ok(current_id);
        }
        current_id = parent_id.clone();
    }
}

async fn load_status_reply_links(
    db: &D1Database,
    status_ids: &[String],
) -> Result<HashMap<String, Option<String>>> {
    let ids = unique_ordered_refs(status_ids);
    if ids.is_empty() {
        return Ok(HashMap::new());
    }

    let ids_json = json_string_array(&ids);
    let sql = format!(
        "SELECT id, in_reply_to_id
         FROM statuses
         WHERE id {}",
        sql_in_json_each(1)
    );
    let binding = D1Type::Text(ids_json.as_str());
    let result = db.prepare(&sql).bind_refs(&binding)?.all().await?;

    Ok(d1_results::<StatusReplyLinkRow>(&result)?
        .into_iter()
        .map(|row| (row.id, row.in_reply_to_id))
        .collect())
}

async fn load_muted_thread_root_status_ids(
    db: &D1Database,
    account_id: &str,
    root_status_ids: &[String],
) -> Result<HashSet<String>> {
    let roots = unique_ordered_refs(root_status_ids);
    if roots.is_empty() {
        return Ok(HashSet::new());
    }

    let roots_json = json_string_array(&roots);
    let sql = format!(
        "SELECT thread_root_status_id
         FROM thread_mutes
         WHERE account_id = ?1
           AND thread_root_status_id {}",
        sql_in_json_each(2)
    );
    let bindings = [D1Type::Text(account_id), D1Type::Text(roots_json.as_str())];
    let result = db.prepare(&sql).bind_refs(bindings.iter())?.all().await?;

    Ok(d1_results::<ThreadRootStatusIdRow>(&result)?
        .into_iter()
        .map(|row| row.thread_root_status_id)
        .collect())
}

/// Return the subset of status ids whose thread root is muted by `account_id`.
pub(crate) async fn local_status_ids_thread_muted_by(
    db: &D1Database,
    account_id: &str,
    statuses: &[&LocalStatus],
) -> Result<HashSet<String>> {
    if statuses.is_empty() {
        return Ok(HashSet::new());
    }

    let roots_by_status_id = resolve_thread_root_status_ids(db, statuses).await?;
    let mut seen_roots = HashSet::new();
    let root_ids = roots_by_status_id
        .values()
        .filter(|root| seen_roots.insert(root.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    let muted_roots = load_muted_thread_root_status_ids(db, account_id, &root_ids).await?;

    Ok(roots_by_status_id
        .into_iter()
        .filter(|(_, root)| muted_roots.contains(root))
        .map(|(status_id, _)| status_id)
        .collect())
}

pub(crate) async fn is_local_status_thread_muted_by(
    db: &D1Database,
    account_id: &str,
    status: &LocalStatus,
) -> Result<bool> {
    let muted = local_status_ids_thread_muted_by(db, account_id, &[status]).await?;
    Ok(muted.contains(&status.id))
}

pub(crate) async fn account_has_thread_mutes(db: &D1Database, account_id: &str) -> Result<bool> {
    Ok(load_account_capabilities(db, account_id)
        .await?
        .has_thread_mutes)
}

async fn mute_thread_for_status(
    db: &D1Database,
    account_id: &str,
    status: &LocalStatus,
) -> Result<()> {
    let root_status_id = resolve_thread_root_status_id(db, status).await?;
    let bindings = [
        D1Type::Text(account_id),
        D1Type::Text(root_status_id.as_str()),
    ];
    db.prepare(
        "INSERT INTO thread_mutes (account_id, thread_root_status_id)
         VALUES (?1, ?2)
         ON CONFLICT(account_id, thread_root_status_id) DO NOTHING",
    )
    .bind_refs(bindings.iter())?
    .run()
    .await?;
    invalidate_account_capabilities(account_id).await;
    Ok(())
}

async fn unmute_thread_for_status(
    db: &D1Database,
    account_id: &str,
    status: &LocalStatus,
) -> Result<()> {
    let root_status_id = resolve_thread_root_status_id(db, status).await?;
    let bindings = [
        D1Type::Text(account_id),
        D1Type::Text(root_status_id.as_str()),
    ];
    db.prepare(
        "DELETE FROM thread_mutes
         WHERE account_id = ?1
           AND thread_root_status_id = ?2",
    )
    .bind_refs(bindings.iter())?
    .run()
    .await?;
    invalidate_account_capabilities(account_id).await;
    Ok(())
}

pub(crate) async fn mute_status_response(req: Request, ctx: RouteContext<()>) -> Result<Response> {
    let config = load_config(&ctx);
    let status_id = ctx
        .param("id")
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| worker::Error::RustError("missing status id route parameter".to_owned()))?;
    let db = bind_request_d1(&ctx, &config)?;
    let viewer = match find_authenticated_local_account(&req, &db, &config).await? {
        Some(viewer) => viewer,
        None => return Response::error("Auth0 authentication required", 401),
    };
    let Some(subject) =
        find_visible_local_status_response_subject(&db, Some(&viewer), &status_id).await?
    else {
        return Response::error("status not found", 404);
    };

    mute_thread_for_status(&db, viewer.id(), &subject.status).await?;
    Response::from_json(&thread_mute_status_response(&db, &config, &viewer, subject).await?)
}

pub(crate) async fn unmute_status_response(
    req: Request,
    ctx: RouteContext<()>,
) -> Result<Response> {
    let config = load_config(&ctx);
    let status_id = ctx
        .param("id")
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| worker::Error::RustError("missing status id route parameter".to_owned()))?;
    let db = bind_request_d1(&ctx, &config)?;
    let viewer = match find_authenticated_local_account(&req, &db, &config).await? {
        Some(viewer) => viewer,
        None => return Response::error("Auth0 authentication required", 401),
    };
    let Some(subject) =
        find_visible_local_status_response_subject(&db, Some(&viewer), &status_id).await?
    else {
        return Response::error("status not found", 404);
    };

    unmute_thread_for_status(&db, viewer.id(), &subject.status).await?;
    Response::from_json(&thread_mute_status_response(&db, &config, &viewer, subject).await?)
}

async fn thread_mute_status_response(
    db: &D1Database,
    config: &cfwdon_core::AppConfig,
    viewer: &cfwdon_domain::LocalAccount,
    subject: super::LoadedLocalStatusResponseSubject,
) -> Result<MastodonStatusResponse> {
    let super::LoadedLocalStatusResponseSubject {
        status,
        account,
        preload,
    } = subject;
    build_local_status_response(
        db,
        config,
        Some(viewer),
        &status,
        &account,
        preload.in_reply_to_account_id,
        preload.media,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::{take_unrequested_parents, thread_root_from_parent_map};
    use std::collections::{HashMap, HashSet};

    #[test]
    fn a_parent_without_a_local_row_is_requested_once() {
        let parent_by_id = HashMap::from([
            ("reply-1".to_owned(), Some("remote-parent".to_owned())),
            ("reply-2".to_owned(), Some("remote-parent".to_owned())),
        ]);
        let mut requested = HashSet::new();

        assert_eq!(
            take_unrequested_parents(&parent_by_id, &mut requested),
            ["remote-parent"]
        );
        assert!(take_unrequested_parents(&parent_by_id, &mut requested).is_empty());
    }

    #[test]
    fn thread_root_from_parent_map_walks_to_root() {
        let parent_by_id = HashMap::from([
            ("reply-2".to_owned(), Some("reply-1".to_owned())),
            ("reply-1".to_owned(), Some("root".to_owned())),
            ("root".to_owned(), None),
        ]);

        assert_eq!(
            thread_root_from_parent_map("reply-2", &parent_by_id).unwrap(),
            "root"
        );
        assert_eq!(
            thread_root_from_parent_map("root", &parent_by_id).unwrap(),
            "root"
        );
    }

    #[test]
    fn thread_root_from_parent_map_stops_when_parent_row_is_missing() {
        let parent_by_id = HashMap::from([("reply".to_owned(), Some("missing-parent".to_owned()))]);

        assert_eq!(
            thread_root_from_parent_map("reply", &parent_by_id).unwrap(),
            "reply"
        );
    }

    #[test]
    fn thread_root_from_parent_map_detects_cycles() {
        let parent_by_id = HashMap::from([
            ("a".to_owned(), Some("b".to_owned())),
            ("b".to_owned(), Some("a".to_owned())),
        ]);

        assert!(thread_root_from_parent_map("a", &parent_by_id).is_err());
    }
}
