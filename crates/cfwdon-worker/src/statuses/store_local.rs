use super::{find_remote_statuses_with_actors_by_ids, status_from_record, statuses_from_records};
use crate::activitypub::local_status_identity_from_uri;
use crate::auth::{AccountLookup, find_account_by_id, status_authors_statement};
use crate::db_utils::{
    IdSet, d1_results, json_string_array, sql_in_json_each, unique_ordered_refs,
};
use crate::identity::remote_account_rest_id;
use crate::media::{media_by_status_id_from_result, media_by_status_ids_statement};
use crate::store::media::MediaAttachmentRow;
use crate::timelines::{append_local_status_id_cursor_parts, format_with_clauses};
use crate::tracked_d1::{D1Database, D1PreparedStatement};
use cfwdon_core::AppConfig;
use cfwdon_domain::{LocalAccount, LocalAccountRecord, LocalStatus, LocalStatusRecord};
use std::collections::HashMap;
use worker::d1::D1Type;
use worker::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AccountStatusVisibilityScope {
    All,
    Public,
    PublicUnlistedPrivate,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct AccountStatusListOptions<'a> {
    pub(crate) max_id: Option<&'a str>,
    pub(crate) min_id: Option<&'a str>,
    /// `min_id` paging: rows come back newest first, taken from just after the cursor.
    pub(crate) forward: bool,
    pub(crate) limit: u32,
    pub(crate) visibility: AccountStatusVisibilityScope,
    pub(crate) only_media: bool,
    pub(crate) exclude_replies: bool,
    pub(crate) exclude_reblogs: bool,
    pub(crate) tagged: Option<&'a str>,
}

pub(crate) async fn require_status_by_id(db: &D1Database, status_id: &str) -> Result<LocalStatus> {
    find_status_by_id(db, status_id)
        .await?
        .ok_or_else(|| Error::RustError("status not found".to_owned()))
}

pub(crate) async fn find_status_by_id(
    db: &D1Database,
    status_id: &str,
) -> Result<Option<LocalStatus>> {
    let status_id = D1Type::Text(status_id);
    db.prepare(
        "SELECT id, account_id, ap_id, in_reply_to_id, in_reply_to_account_id, boost_of_uri, quote_of_uri, content_html, text_content, spoiler_text, visibility, sensitive, language, quote_approval_policy, quote_state, application_id, card_json, created_at, updated_at
         FROM statuses
         WHERE id = ?1
         LIMIT 1",
    )
    .bind_refs(&status_id)?
    .first::<LocalStatusRecord>(None)
    .await
    .and_then(|row| row.map(status_from_record).transpose())
}

pub(crate) async fn find_statuses_by_ids(
    db: &D1Database,
    status_ids: &[String],
) -> Result<Vec<LocalStatus>> {
    let ids = unique_ordered_refs(status_ids);
    if ids.is_empty() {
        return Ok(Vec::new());
    }

    let result = statuses_by_ids_statement(db, &IdSet::new(&ids))?
        .all()
        .await?;
    d1_results::<LocalStatusRecord>(&result).and_then(statuses_from_records)
}

fn statuses_by_ids_statement(db: &D1Database, status_ids: &IdSet) -> Result<D1PreparedStatement> {
    db.prepare(format!(
        "SELECT id, account_id, ap_id, in_reply_to_id, in_reply_to_account_id, boost_of_uri, quote_of_uri, content_html, text_content, spoiler_text, visibility, sensitive, language, quote_approval_policy, quote_state, application_id, card_json, created_at, updated_at
         FROM statuses
         WHERE id {}",
        status_ids.predicate
    ))
    .bind_refs(&D1Type::Text(&status_ids.binding))
}

/// A local status with its author and its media.
pub(crate) struct AuthoredLocalStatus {
    pub(crate) status: LocalStatus,
    pub(crate) account: LocalAccount,
    pub(crate) media: Vec<MediaAttachmentRow>,
}

/// The statuses of `status_ids` with their authors and media, in one D1 round
/// trip. A status whose author `lookup` does not find is left out. Says nothing
/// about who may see a status.
pub(crate) async fn find_authored_local_statuses(
    db: &D1Database,
    status_ids: &[String],
    lookup: AccountLookup,
) -> Result<Vec<AuthoredLocalStatus>> {
    let ids = unique_ordered_refs(status_ids);
    if ids.is_empty() {
        return Ok(Vec::new());
    }

    let id_set = IdSet::new(&ids);
    let results = db
        .batch(vec![
            statuses_by_ids_statement(db, &id_set)?,
            status_authors_statement(db, &id_set, lookup)?,
            media_by_status_ids_statement(db, &id_set)?,
        ])
        .await?;
    let [statuses, authors, media] = results.as_slice() else {
        return Err(Error::RustError(
            "a batch of three statements must return three results".to_owned(),
        ));
    };
    let authors_by_id = d1_results::<LocalAccountRecord>(authors)?
        .into_iter()
        .map(|record| (record.id.clone(), LocalAccount::from_record(record)))
        .collect::<HashMap<_, _>>();
    let mut media_by_status_id = media_by_status_id_from_result(media)?;
    Ok(d1_results::<LocalStatusRecord>(statuses)
        .and_then(statuses_from_records)?
        .into_iter()
        .filter_map(|status| {
            Some(AuthoredLocalStatus {
                account: authors_by_id.get(&status.account_id)?.clone(),
                media: media_by_status_id.remove(&status.id).unwrap_or_default(),
                status,
            })
        })
        .collect())
}

/// The status `status_id` if its author is approved.
pub(crate) async fn find_authored_local_status(
    db: &D1Database,
    status_id: &str,
) -> Result<Option<AuthoredLocalStatus>> {
    Ok(
        find_authored_local_statuses(db, &[status_id.to_owned()], AccountLookup::Approved)
            .await?
            .pop(),
    )
}

pub(crate) async fn find_status_by_ap_id(
    db: &D1Database,
    ap_id: &str,
) -> Result<Option<LocalStatus>> {
    let ap_id = D1Type::Text(ap_id);
    db.prepare(
        "SELECT id, account_id, ap_id, in_reply_to_id, in_reply_to_account_id, boost_of_uri, quote_of_uri, content_html, text_content, spoiler_text, visibility, sensitive, language, quote_approval_policy, quote_state, application_id, card_json, created_at, updated_at
         FROM statuses
         WHERE ap_id = ?1
         LIMIT 1",
    )
    .bind_refs(&ap_id)?
    .first::<LocalStatusRecord>(None)
    .await
    .and_then(|row| row.map(status_from_record).transpose())
}

pub(crate) async fn find_statuses_by_ap_ids(
    db: &D1Database,
    ap_ids: &[String],
) -> Result<Vec<LocalStatus>> {
    let ap_ids = unique_ordered_refs(ap_ids);
    if ap_ids.is_empty() {
        return Ok(Vec::new());
    }

    let ap_ids_json = json_string_array(&ap_ids);
    let sql = format!(
        "SELECT id, account_id, ap_id, in_reply_to_id, in_reply_to_account_id, boost_of_uri, quote_of_uri, content_html, text_content, spoiler_text, visibility, sensitive, language, quote_approval_policy, quote_state, application_id, card_json, created_at, updated_at
         FROM statuses
         WHERE ap_id {}",
        sql_in_json_each(1)
    );
    let binding = D1Type::Text(ap_ids_json.as_str());
    let result = db.prepare(&sql).bind_refs(&binding)?.all().await?;

    d1_results::<LocalStatusRecord>(&result).and_then(statuses_from_records)
}

pub(crate) async fn load_in_reply_to_account_id(
    db: &D1Database,
    status: &LocalStatus,
) -> Result<Option<String>> {
    if let Some(ref stored) = status.in_reply_to_account_id {
        return Ok(Some(stored.clone()));
    }
    match status.in_reply_to_id.as_deref() {
        Some(reply_id) => super::resolve_in_reply_to_account_id(db, reply_id).await,
        None => Ok(None),
    }
}

pub(crate) async fn load_in_reply_to_account_ids(
    db: &D1Database,
    statuses: &[LocalStatus],
) -> Result<HashMap<String, String>> {
    // Seed the result map from statuses that already have the column stored.
    let mut result_map: HashMap<String, String> = statuses
        .iter()
        .filter_map(|status| {
            status
                .in_reply_to_account_id
                .as_ref()
                .map(|acct_id| (status.id.clone(), acct_id.clone()))
        })
        .collect();

    // Only resolve reply IDs that don't already have a stored account_id.
    let reply_ids = statuses
        .iter()
        .filter(|status| status.in_reply_to_id.is_some() && !result_map.contains_key(&status.id))
        .filter_map(|status| status.in_reply_to_id.clone())
        .collect::<Vec<_>>();
    let reply_ids = unique_ordered_refs(&reply_ids);
    if reply_ids.is_empty() {
        return Ok(result_map);
    }

    #[derive(Debug, serde::Deserialize)]
    struct ReplyAccountIdRow {
        id: String,
        account_id: String,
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
    let mut reply_accounts_by_status_id = d1_results::<ReplyAccountIdRow>(&result)?
        .into_iter()
        .map(|row| (row.id, row.account_id))
        .collect::<HashMap<_, _>>();

    let unresolved_reply_ids = reply_ids
        .iter()
        .filter(|reply_id| !reply_accounts_by_status_id.contains_key(**reply_id))
        .map(|reply_id| (*reply_id).to_owned())
        .collect::<Vec<_>>();
    if !unresolved_reply_ids.is_empty() {
        for (remote_status, actor) in
            find_remote_statuses_with_actors_by_ids(db, &unresolved_reply_ids).await?
        {
            reply_accounts_by_status_id
                .insert(remote_status.id, remote_account_rest_id(&actor.actor_uri));
        }
    }

    for status in statuses {
        if result_map.contains_key(&status.id) {
            continue;
        }
        if let Some(reply_id) = status.in_reply_to_id.as_ref()
            && let Some(account_id) = reply_accounts_by_status_id.get(reply_id)
        {
            result_map.insert(status.id.clone(), account_id.clone());
        }
    }

    Ok(result_map)
}

pub(crate) async fn list_public_outbox_statuses(
    db: &D1Database,
    account_id: &str,
    limit: u32,
) -> Result<Vec<LocalStatus>> {
    list_public_outbox_statuses_page(db, account_id, limit, 0).await
}

pub(crate) async fn list_public_outbox_statuses_page(
    db: &D1Database,
    account_id: &str,
    limit: u32,
    offset: u32,
) -> Result<Vec<LocalStatus>> {
    let account_id = D1Type::Text(account_id);
    let limit = D1Type::Integer(limit as i32);
    let offset = D1Type::Integer(offset as i32);
    let result = db
        .prepare(
            "SELECT id, account_id, ap_id, in_reply_to_id, in_reply_to_account_id, boost_of_uri, quote_of_uri, content_html, text_content, spoiler_text, visibility, sensitive, language, quote_approval_policy, quote_state, application_id, card_json, created_at, updated_at
             FROM statuses
             WHERE account_id = ?1
               AND visibility IN ('public', 'unlisted')
             ORDER BY created_at DESC
             LIMIT ?2 OFFSET ?3",
        )
        .bind_refs(&[account_id, limit, offset])?
        .all()
        .await?;

    d1_results::<LocalStatusRecord>(&result).and_then(statuses_from_records)
}

pub(crate) async fn count_public_outbox_statuses(db: &D1Database, account_id: &str) -> Result<u64> {
    #[derive(serde::Deserialize)]
    struct CountRow {
        count: i64,
    }

    let account_id = D1Type::Text(account_id);
    let row = db
        .prepare(
            "SELECT COUNT(*) AS count
             FROM statuses
             WHERE account_id = ?1
               AND visibility IN ('public', 'unlisted')",
        )
        .bind_refs(&[account_id])?
        .first::<CountRow>(None)
        .await?;

    Ok(row.map(|row| row.count.max(0) as u64).unwrap_or(0))
}

pub(crate) async fn list_account_statuses(
    db: &D1Database,
    account_id: &str,
    options: AccountStatusListOptions<'_>,
) -> Result<Vec<LocalStatus>> {
    let tagged_pattern = options
        .tagged
        .map(|tag| tag.trim().trim_start_matches('#').to_ascii_lowercase())
        .filter(|tag| !tag.is_empty())
        .map(|tag| format!("%#{tag}%"));
    let mut bindings = vec![D1Type::Text(account_id)];
    let cursor_parts = append_local_status_id_cursor_parts(
        &mut bindings,
        "statuses",
        options.max_id,
        options.min_id,
    );
    let mut next_binding = bindings.len() + 1;
    let mut predicates = vec!["account_id = ?1".to_owned()];
    predicates.extend(cursor_parts.predicates);

    match options.visibility {
        AccountStatusVisibilityScope::All => {}
        AccountStatusVisibilityScope::Public => {
            predicates.push("visibility IN ('public', 'unlisted')".to_owned());
        }
        AccountStatusVisibilityScope::PublicUnlistedPrivate => {
            predicates.push("visibility IN ('public', 'unlisted', 'private')".to_owned());
        }
    }
    if options.exclude_reblogs {
        predicates.push("boost_of_uri IS NULL".to_owned());
    }
    if options.exclude_replies {
        predicates.push(
            "(in_reply_to_id IS NULL
              OR NOT EXISTS (SELECT 1 FROM statuses reply WHERE reply.id = statuses.in_reply_to_id)
              OR EXISTS (
                  SELECT 1 FROM statuses reply
                  WHERE reply.id = statuses.in_reply_to_id
                    AND reply.account_id = ?1
              ))"
            .to_owned(),
        );
    }
    if options.only_media {
        predicates.push(
            "EXISTS (
                SELECT 1 FROM media_attachments media
                WHERE media.status_id = statuses.id
            )"
            .to_owned(),
        );
    }
    if let Some(pattern) = tagged_pattern.as_deref() {
        predicates.push(format!("lower(text_content) LIKE ?{next_binding}"));
        bindings.push(D1Type::Text(pattern));
        next_binding += 1;
    }

    let limit_binding = next_binding;
    bindings.push(D1Type::Integer(options.limit as i32));
    let with_clause = format_with_clauses(&cursor_parts.with_clauses);
    let dir = if options.forward { "ASC" } else { "DESC" };
    let sql = format!(
        "{with_clause}SELECT id, account_id, ap_id, in_reply_to_id, in_reply_to_account_id, boost_of_uri, quote_of_uri, content_html, text_content, spoiler_text, visibility, sensitive, language, quote_approval_policy, quote_state, application_id, card_json, created_at, updated_at
         FROM statuses
         WHERE {}
         ORDER BY created_at {dir}, id {dir}
         LIMIT ?{limit_binding}",
        predicates.join("\n           AND ")
    );
    let result = db.prepare(&sql).bind_refs(bindings.iter())?.all().await?;

    let mut statuses = d1_results::<LocalStatusRecord>(&result).and_then(statuses_from_records)?;
    if options.forward {
        statuses.reverse();
    }
    Ok(statuses)
}

pub(crate) async fn list_public_account_statuses(
    db: &D1Database,
    account_id: &str,
    max_id: Option<&str>,
    min_id: Option<&str>,
    limit: u32,
) -> Result<Vec<LocalStatus>> {
    let (sql, bindings) = public_account_statuses_sql(account_id, max_id, min_id, limit);
    let result = db.prepare(&sql).bind_refs(bindings.iter())?.all().await?;

    d1_results::<LocalStatusRecord>(&result).and_then(statuses_from_records)
}

fn public_account_statuses_sql<'a>(
    account_id: &'a str,
    max_id: Option<&'a str>,
    min_id: Option<&'a str>,
    limit: u32,
) -> (String, Vec<D1Type<'a>>) {
    let mut bindings = vec![D1Type::Text(account_id)];
    let cursor_parts =
        append_local_status_id_cursor_parts(&mut bindings, "statuses", max_id, min_id);
    bindings.push(D1Type::Integer(limit as i32));
    let limit_binding = bindings.len();
    let with_clause = format_with_clauses(&cursor_parts.with_clauses);
    let mut predicates = vec![
        "account_id = ?1".to_owned(),
        "visibility IN ('public', 'unlisted')".to_owned(),
    ];
    predicates.extend(cursor_parts.predicates);
    let sql = format!(
        "{with_clause}SELECT id, account_id, ap_id, in_reply_to_id, in_reply_to_account_id, boost_of_uri, quote_of_uri, content_html, text_content, spoiler_text, visibility, sensitive, language, quote_approval_policy, quote_state, application_id, card_json, created_at, updated_at
         FROM statuses
         WHERE {}
         ORDER BY created_at DESC, id DESC
         LIMIT ?{limit_binding}",
        predicates.join("\n               AND ")
    );
    (sql, bindings)
}

const LOCAL_REPLY_COLUMNS: &str = "id, account_id, ap_id, in_reply_to_id, in_reply_to_account_id, boost_of_uri, quote_of_uri, content_html, text_content, spoiler_text, visibility, sensitive, language, quote_approval_policy, quote_state, application_id, card_json, created_at, updated_at";

/// `reply_tree(kind, id, uri, depth)`: every local and remote status below
/// one local root, walked in a single recursive query instead of one round
/// trip per thread level. A local status's URI is its `ap_id`, or the URI
/// `local_context_object_uri` derives from `?3` (the actor URL prefix). Local
/// replies hang off local parents by `in_reply_to_id`; remote replies hang off
/// any node by `in_reply_to_uri`. `?4` caps the depth.
///
/// Bindings: `?1` root id, `?2` root object URI, `?3` `{actor_url("")}`, `?4` max depth.
pub(crate) const LOCAL_REPLY_TREE_CTE: &str = "WITH RECURSIVE reply_tree(kind, id, uri, depth) AS (
                 SELECT 'local', ?1, ?2, 0
                 UNION
                 SELECT 'local', s.id, COALESCE(s.ap_id, ?3 || a.username || '/statuses/' || s.id), t.depth + 1
                 FROM reply_tree t
                 JOIN statuses s ON s.in_reply_to_id = t.id
                 JOIN accounts a ON a.id = s.account_id
                 WHERE t.kind = 'local' AND t.depth < ?4
                 UNION
                 SELECT 'remote', rs.id, rs.object_uri, t.depth + 1
                 FROM reply_tree t
                 JOIN remote_statuses rs ON rs.in_reply_to_uri = t.uri
                 WHERE t.depth < ?4
             )";

/// The bindings [`LOCAL_REPLY_TREE_CTE`] reads.
pub(crate) fn local_reply_tree_bindings<'a>(
    root_id: &'a str,
    root_uri: &'a str,
    actor_url_prefix: &'a str,
    max_depth: u32,
) -> [D1Type<'a>; 4] {
    [
        D1Type::Text(root_id),
        D1Type::Text(root_uri),
        D1Type::Text(actor_url_prefix),
        D1Type::Integer(i32::try_from(max_depth).unwrap_or(i32::MAX)),
    ]
}

/// Every local status in the reply tree below `root_id` (not the root), oldest first.
pub(crate) async fn list_local_reply_tree(
    db: &D1Database,
    root_id: &str,
    root_uri: &str,
    actor_url_prefix: &str,
    max_depth: u32,
) -> Result<Vec<LocalStatus>> {
    let bindings = local_reply_tree_bindings(root_id, root_uri, actor_url_prefix, max_depth);
    let result = db
        .prepare(format!(
            "{LOCAL_REPLY_TREE_CTE}
             SELECT {LOCAL_REPLY_COLUMNS}
             FROM statuses
             WHERE id IN (SELECT id FROM reply_tree WHERE kind = 'local' AND depth > 0)
             ORDER BY created_at ASC"
        ))
        .bind_refs(bindings.iter())?
        .all()
        .await?;
    d1_results::<LocalStatusRecord>(&result).and_then(statuses_from_records)
}

/// The local statuses `status_id` replies to, nearest first, following
/// `in_reply_to_id` for at most `max_depth` steps. Starts at `status_id`.
pub(crate) async fn list_local_reply_chain(
    db: &D1Database,
    status_id: &str,
    max_depth: u32,
) -> Result<Vec<LocalStatus>> {
    let bindings = [D1Type::Text(status_id), D1Type::Integer(max_depth as i32)];
    let result = db
        .prepare(format!(
            "WITH RECURSIVE chain(status_id, depth) AS (
                 SELECT ?1, 1
                 UNION ALL
                 SELECT s.in_reply_to_id, chain.depth + 1
                 FROM statuses s
                 JOIN chain ON s.id = chain.status_id
                 WHERE s.in_reply_to_id IS NOT NULL
                   AND chain.depth < ?2
             )
             SELECT {LOCAL_REPLY_COLUMNS}
             FROM chain
             CROSS JOIN statuses ON statuses.id = chain.status_id
             ORDER BY chain.depth ASC"
        ))
        .bind_refs(bindings.iter())?
        .all()
        .await?;
    d1_results::<LocalStatusRecord>(&result).and_then(statuses_from_records)
}

pub(crate) fn local_status_target_uri(status: &LocalStatus) -> String {
    status
        .ap_id
        .clone()
        .unwrap_or_else(|| format!("local:{}", status.id))
}

/// `notified_account_id` of a favourite or boost of `status` by `actor_id`:
/// the author, unless the author interacts with their own status.
pub(crate) fn notified_account_binding<'a>(status: &'a LocalStatus, actor_id: &str) -> D1Type<'a> {
    if status.account_id == actor_id {
        D1Type::Null
    } else {
        D1Type::Text(status.account_id.as_str())
    }
}

pub(crate) async fn find_local_status_by_object_uri(
    db: &D1Database,
    config: &AppConfig,
    object_uri: &str,
) -> Result<Option<LocalStatus>> {
    if let Some(status) = find_status_by_ap_id(db, object_uri).await? {
        return Ok(Some(status));
    }
    let Some((username, status_id)) = local_status_identity_from_uri(config, object_uri) else {
        return Ok(None);
    };
    let Some(status) = find_status_by_id(db, &status_id).await? else {
        return Ok(None);
    };
    let Some(owner) = find_account_by_id(db, &status.account_id).await? else {
        return Ok(None);
    };
    if owner.username().eq_ignore_ascii_case(&username) {
        Ok(Some(status))
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::notified_account_binding;
    use cfwdon_domain::{LocalStatus, QuoteState, Visibility};
    use worker::d1::D1Type;

    fn status_by(account_id: &str) -> LocalStatus {
        LocalStatus {
            id: "s1".to_owned(),
            account_id: account_id.to_owned(),
            ap_id: None,
            in_reply_to_id: None,
            in_reply_to_account_id: None,
            boost_of_uri: None,
            quote_of_uri: None,
            content_html: String::new(),
            text: String::new(),
            spoiler_text: String::new(),
            visibility: Visibility::Public,
            sensitive: false,
            language: None,
            quote_approval_policy: None,
            quote_state: QuoteState::Accepted,
            application_id: None,
            card_json: None,
            created_at: "2026-05-10T01:02:03Z".to_owned(),
            updated_at: None,
        }
    }

    #[test]
    fn interactions_notify_the_author_unless_the_author_interacts() {
        let status = status_by("author");
        assert!(matches!(
            notified_account_binding(&status, "fan"),
            D1Type::Text("author")
        ));
        assert!(matches!(
            notified_account_binding(&status, "author"),
            D1Type::Null
        ));
    }
}
