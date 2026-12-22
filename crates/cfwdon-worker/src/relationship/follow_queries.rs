use crate::db_utils::{
    d1_results, json_string_array, sql_in_json_each, sql_placeholders, unique_ordered_refs,
};
use crate::store::relationship::{FollowerTargetRow, UsernameRow};
use crate::store::remote::RemoteActorRow;
use crate::tracked_d1::D1Database;
use cfwdon_domain::{LocalAccount, LocalAccountRecord};
use serde::Deserialize;
use std::collections::HashSet;
use worker::Result;
use worker::d1::D1Type;
#[derive(Debug, serde::Deserialize)]
pub(crate) struct LocalFollowAccountEntryRow {
    pub(crate) cursor_id: i64,
    pub(crate) account_id: String,
    pub(crate) created_at: String,
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct RemoteFollowAccountEntryRow {
    pub(crate) cursor_id: i64,
    pub(crate) actor_uri: String,
    pub(crate) created_at: String,
}

pub(crate) async fn count_followers_by_actor(
    db: &D1Database,
    account_id: &str,
    actor_uri: &str,
) -> Result<u64> {
    let bindings = [D1Type::Text(account_id), D1Type::Text(actor_uri)];
    let row = db
        .prepare(
            "SELECT COUNT(*) AS count
             FROM followers
             WHERE account_id = ?1
               AND actor_uri = ?2",
        )
        .bind_refs(bindings.iter())?
        .first::<serde_json::Value>(None)
        .await?;

    Ok(row
        .as_ref()
        .and_then(|value| value.get("count"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0))
}

pub(crate) async fn list_local_follower_usernames(
    db: &D1Database,
    account_id: &str,
) -> Result<Vec<String>> {
    let account_id = D1Type::Text(account_id);
    let result = db
        .prepare(
            "SELECT a.username
             FROM follows f
             JOIN accounts a ON a.id = f.follower_account_id
             WHERE f.target_account_id = ?1
               AND f.state = 'accepted'
             ORDER BY f.created_at ASC",
        )
        .bind_refs(&account_id)?
        .all()
        .await?;

    Ok(d1_results::<UsernameRow>(&result)?
        .into_iter()
        .map(|row| row.username)
        .collect())
}

pub(crate) async fn list_following_actor_uris(
    db: &D1Database,
    account_id: &str,
) -> Result<Vec<String>> {
    let account_id = D1Type::Text(account_id);
    let result = db
        .prepare(
            "SELECT target_actor_uri AS target_inbox
             FROM follows
             WHERE follower_account_id = ?1
               AND state = 'accepted'
             ORDER BY created_at ASC",
        )
        .bind_refs(&account_id)?
        .all()
        .await?;

    Ok(d1_results::<FollowerTargetRow>(&result)?
        .into_iter()
        .map(|row| row.target_inbox)
        .filter(|value| !value.trim().is_empty())
        .collect())
}

pub(crate) async fn list_accepted_follow_target_uris(
    db: &D1Database,
    follower_account_id: &str,
    target_actor_uris: &[String],
) -> Result<HashSet<String>> {
    let uris = unique_ordered_refs(target_actor_uris);
    if uris.is_empty() {
        return Ok(HashSet::new());
    }

    let placeholders = sql_placeholders(2, uris.len());
    let sql = format!(
        "SELECT target_actor_uri AS target_inbox
         FROM follows
         WHERE follower_account_id = ?1
           AND state = 'accepted'
           AND target_actor_uri IN ({placeholders})"
    );
    let mut bindings = Vec::with_capacity(uris.len() + 1);
    bindings.push(D1Type::Text(follower_account_id));
    bindings.extend(uris.iter().map(|uri| D1Type::Text(uri.as_str())));
    let result = db.prepare(&sql).bind_refs(bindings.iter())?.all().await?;

    Ok(d1_results::<FollowerTargetRow>(&result)?
        .into_iter()
        .map(|row| row.target_inbox)
        .collect())
}

pub(crate) async fn has_any_local_followers_for_remote_actor(
    db: &D1Database,
    actor_uri: &str,
) -> Result<bool> {
    let actor_uri = D1Type::Text(actor_uri);
    let row = db
        .prepare(
            "SELECT 1 AS found
             FROM follows
             WHERE target_actor_uri = ?1
               AND state = 'accepted'
             LIMIT 1",
        )
        .bind_refs(&actor_uri)?
        .first::<serde_json::Value>(None)
        .await?;

    Ok(row.is_some())
}

pub(crate) async fn is_local_account_following_remote_actor(
    db: &D1Database,
    account_id: &str,
    actor_uri: &str,
) -> Result<bool> {
    let bindings = [D1Type::Text(account_id), D1Type::Text(actor_uri)];
    let row = db
        .prepare(
            "SELECT 1 AS found
             FROM follows
             WHERE follower_account_id = ?1
               AND target_actor_uri = ?2
               AND state = 'accepted'
             LIMIT 1",
        )
        .bind_refs(bindings.iter())?
        .first::<serde_json::Value>(None)
        .await?;

    Ok(row.is_some())
}

pub(crate) async fn is_remote_actor_following_local_account(
    db: &D1Database,
    account_id: &str,
    actor_uri: &str,
) -> Result<bool> {
    Ok(count_followers_by_actor(db, account_id, actor_uri).await? > 0)
}

pub(crate) async fn list_local_follower_accounts_for_remote_actor(
    db: &D1Database,
    actor_uri: &str,
) -> Result<Vec<LocalAccount>> {
    let bindings = [D1Type::Text(actor_uri)];
    let result = db
        .prepare(
            "SELECT a.id, a.username, a.access_email, a.display_name, a.bio_html, a.bio_text, a.fields_json, a.locked, a.bot, a.discoverable, a.default_post_visibility, a.default_quote_policy, a.default_sensitive, a.default_language, a.avatar_object_key, a.avatar_content_type, a.header_object_key, a.header_content_type, '' AS private_key_jwk, a.public_key_pem, a.created_at
             FROM follows f
             JOIN accounts a
               ON a.id = f.follower_account_id
             WHERE f.target_actor_uri = ?1
               AND f.state = 'accepted'
             ORDER BY f.created_at ASC",
        )
        .bind_refs(bindings.iter())?
        .all()
        .await?;
    let rows = d1_results::<LocalAccountRecord>(&result)?;
    Ok(rows.into_iter().map(LocalAccount::from_record).collect())
}

pub(crate) async fn first_local_follower_for_remote_actor(
    db: &D1Database,
    actor_uri: &str,
) -> Result<Option<LocalAccount>> {
    Ok(list_local_follower_accounts_for_remote_actor(db, actor_uri)
        .await?
        .into_iter()
        .next())
}

/// Which of `owner_account_ids` the viewer follows.
pub(crate) async fn list_followed_local_account_ids(
    db: &D1Database,
    viewer_account_id: &str,
    owner_account_ids: &[String],
) -> Result<HashSet<String>> {
    #[derive(Deserialize)]
    struct FollowedRow {
        target_account_id: String,
    }

    let owner_ids_json = json_string_array(owner_account_ids);
    let result = db
        .prepare(format!(
            "SELECT target_account_id
             FROM follows
             WHERE follower_account_id = ?1
               AND target_account_id {}
               AND state = 'accepted'",
            sql_in_json_each(2)
        ))
        .bind_refs(&[
            D1Type::Text(viewer_account_id),
            D1Type::Text(&owner_ids_json),
        ])?
        .all()
        .await?;
    Ok(d1_results::<FollowedRow>(&result)?
        .into_iter()
        .map(|row| row.target_account_id)
        .collect())
}

pub(crate) async fn is_local_follower_authorized(
    db: &D1Database,
    viewer_account_id: &str,
    owner_account_id: &str,
) -> Result<bool> {
    let owner = D1Type::Text(owner_account_id);
    let viewer = D1Type::Text(viewer_account_id);
    let row = db
        .prepare(
            "SELECT 1 AS found
             FROM follows
             WHERE follower_account_id = ?2
               AND target_account_id = ?1
               AND state = 'accepted'
             LIMIT 1",
        )
        .bind_refs(&[owner, viewer])?
        .first::<serde_json::Value>(None)
        .await?;

    Ok(row.is_some())
}

pub(crate) async fn list_familiar_local_accounts_for_local_target(
    db: &D1Database,
    viewer_account_id: &str,
    target_account_id: &str,
    limit: u32,
) -> Result<Vec<LocalAccount>> {
    let bindings = [
        D1Type::Text(viewer_account_id),
        D1Type::Text(target_account_id),
        D1Type::Integer(limit as i32),
    ];
    let result = db
        .prepare(
            "SELECT DISTINCT a.id, a.username, a.access_email, a.display_name, a.bio_html, a.bio_text, a.fields_json, a.locked, a.bot, a.discoverable, a.default_post_visibility, a.default_quote_policy, a.default_sensitive, a.default_language, a.avatar_object_key, a.avatar_content_type, a.header_object_key, a.header_content_type, '' AS private_key_jwk, a.public_key_pem, a.created_at
             FROM follows viewer_follows
             JOIN follows familiar_follows
               ON familiar_follows.follower_account_id = viewer_follows.target_account_id
             JOIN accounts a
               ON a.id = familiar_follows.follower_account_id
             WHERE viewer_follows.follower_account_id = ?1
               AND viewer_follows.state = 'accepted'
               AND familiar_follows.target_account_id = ?2
               AND familiar_follows.state = 'accepted'
             ORDER BY a.username ASC
             LIMIT ?3",
        )
        .bind_refs(bindings.iter())?
        .all()
        .await?;

    Ok(d1_results::<LocalAccountRecord>(&result)?
        .into_iter()
        .map(LocalAccount::from_record)
        .collect())
}

pub(crate) async fn list_familiar_remote_actors_for_local_target(
    db: &D1Database,
    viewer_account_id: &str,
    target_account_id: &str,
    limit: u32,
) -> Result<Vec<RemoteActorRow>> {
    let bindings = [
        D1Type::Text(viewer_account_id),
        D1Type::Text(target_account_id),
        D1Type::Integer(limit as i32),
    ];
    let result = db
        .prepare(
            "SELECT DISTINCT ra.actor_uri, ra.username, ra.domain, ra.created_at, ra.locked, ra.bot, ra.discoverable, ra.indexable, ra.display_name, ra.summary_html, ra.profile_url, ra.avatar_url, ra.header_url, ra.emojis_json
             FROM follows viewer_follows
             JOIN followers remote_followers
               ON remote_followers.actor_uri = viewer_follows.target_actor_uri
             JOIN remote_actors ra
               ON ra.actor_uri = remote_followers.actor_uri
             WHERE viewer_follows.follower_account_id = ?1
               AND viewer_follows.state = 'accepted'
               AND remote_followers.account_id = ?2
             ORDER BY ra.username ASC, ra.domain ASC
             LIMIT ?3",
        )
        .bind_refs(bindings.iter())?
        .all()
        .await?;

    d1_results::<RemoteActorRow>(&result)
}

pub(crate) async fn list_familiar_local_accounts_for_remote_target(
    db: &D1Database,
    viewer_account_id: &str,
    target_actor_uri: &str,
    limit: u32,
) -> Result<Vec<LocalAccount>> {
    let bindings = [
        D1Type::Text(viewer_account_id),
        D1Type::Text(target_actor_uri),
        D1Type::Integer(limit as i32),
    ];
    let result = db
        .prepare(
            "SELECT DISTINCT a.id, a.username, a.access_email, a.display_name, a.bio_html, a.bio_text, a.fields_json, a.locked, a.bot, a.discoverable, a.default_post_visibility, a.default_quote_policy, a.default_sensitive, a.default_language, a.avatar_object_key, a.avatar_content_type, a.header_object_key, a.header_content_type, '' AS private_key_jwk, a.public_key_pem, a.created_at
             FROM follows viewer_follows
             JOIN follows familiar_follows
               ON familiar_follows.follower_account_id = viewer_follows.target_account_id
             JOIN accounts a
               ON a.id = familiar_follows.follower_account_id
             WHERE viewer_follows.follower_account_id = ?1
               AND viewer_follows.state = 'accepted'
               AND familiar_follows.target_actor_uri = ?2
               AND familiar_follows.state = 'accepted'
             ORDER BY a.username ASC
             LIMIT ?3",
        )
        .bind_refs(bindings.iter())?
        .all()
        .await?;

    Ok(d1_results::<LocalAccountRecord>(&result)?
        .into_iter()
        .map(LocalAccount::from_record)
        .collect())
}

/// Local accepted followers for home-timeline stream fan-out (capped).
pub(crate) const STREAM_HUB_FOLLOWER_FANOUT_LIMIT: u32 = 200;

pub(crate) struct LocalFollowerFanoutIds {
    pub(crate) account_ids: Vec<String>,
    pub(crate) truncated: bool,
}

#[derive(Debug, Deserialize)]
struct FollowerAccountIdRow {
    follower_account_id: String,
}

/// Followers who muted or blocked the author must not receive stream events:
/// the D1 timeline queries hide those statuses, so fan-out has to match.
const FOLLOWER_FANOUT_QUERY_BY_ACCOUNT: &str = "SELECT f.follower_account_id
     FROM follows f
     WHERE f.target_account_id = ?1
       AND f.state = 'accepted'
       AND NOT EXISTS (
           SELECT 1
           FROM blocks b
           WHERE b.blocker_account_id = f.follower_account_id
             AND b.target_actor_uri = ?3
       )
       AND NOT EXISTS (
           SELECT 1
           FROM mutes m
           WHERE m.account_id = f.follower_account_id
             AND m.target_actor_uri = ?3
             AND (m.expires_at IS NULL OR m.expires_at > CURRENT_TIMESTAMP)
       )
     ORDER BY f.created_at DESC, f.rowid DESC
     LIMIT ?2";

const FOLLOWER_FANOUT_QUERY_BY_ACTOR_URI: &str = "SELECT f.follower_account_id
     FROM follows f
     WHERE f.target_actor_uri = ?1
       AND f.state = 'accepted'
       AND NOT EXISTS (
           SELECT 1
           FROM blocks b
           WHERE b.blocker_account_id = f.follower_account_id
             AND b.target_actor_uri = ?3
       )
       AND NOT EXISTS (
           SELECT 1
           FROM mutes m
           WHERE m.account_id = f.follower_account_id
             AND m.target_actor_uri = ?3
             AND (m.expires_at IS NULL OR m.expires_at > CURRENT_TIMESTAMP)
       )
     ORDER BY f.created_at DESC, f.rowid DESC
     LIMIT ?2";

async fn list_local_follower_account_ids_for_fanout(
    db: &D1Database,
    sql: &str,
    follow_key: &str,
    author_actor_uri: &str,
) -> Result<LocalFollowerFanoutIds> {
    let probe_limit = STREAM_HUB_FOLLOWER_FANOUT_LIMIT + 1;
    let bindings = [
        D1Type::Text(follow_key),
        D1Type::Integer(probe_limit as i32),
        D1Type::Text(author_actor_uri),
    ];
    let result = db.prepare(sql).bind_refs(bindings.iter())?.all().await?;

    let ids = d1_results::<FollowerAccountIdRow>(&result)?
        .into_iter()
        .map(|row| row.follower_account_id)
        .collect::<Vec<_>>();

    let truncated = ids.len() > STREAM_HUB_FOLLOWER_FANOUT_LIMIT as usize;
    let account_ids = if truncated {
        ids.into_iter()
            .take(STREAM_HUB_FOLLOWER_FANOUT_LIMIT as usize)
            .collect()
    } else {
        ids
    };

    Ok(LocalFollowerFanoutIds {
        account_ids,
        truncated,
    })
}

pub(crate) async fn list_local_follower_account_ids_for_stream_fanout(
    db: &D1Database,
    target_account_id: &str,
    author_actor_uri: &str,
) -> Result<LocalFollowerFanoutIds> {
    list_local_follower_account_ids_for_fanout(
        db,
        FOLLOWER_FANOUT_QUERY_BY_ACCOUNT,
        target_account_id,
        author_actor_uri,
    )
    .await
}

pub(crate) async fn list_local_follower_account_ids_for_remote_actor_stream_fanout(
    db: &D1Database,
    actor_uri: &str,
) -> Result<LocalFollowerFanoutIds> {
    list_local_follower_account_ids_for_fanout(
        db,
        FOLLOWER_FANOUT_QUERY_BY_ACTOR_URI,
        actor_uri,
        actor_uri,
    )
    .await
}

/// The follower list merges `follows` (local followers) and `followers`
/// (remote ones), two tables whose rowids are unrelated, yet it is paged by one
/// cursor. Each row's `cursor_id` is therefore a key that orders like the list:
/// creation time in seconds, then a bit naming the table (0 here, 1 for
/// `followers`), then the low 29 bits of the rowid.
pub(crate) async fn list_local_followers_for_account(
    db: &D1Database,
    account_id: &str,
) -> Result<Vec<LocalFollowAccountEntryRow>> {
    let account_id = D1Type::Text(account_id);
    let result = db
        .prepare(
            "SELECT (COALESCE(CAST(strftime('%s', created_at) AS INTEGER), 0) << 30)
                        | (rowid & 536870911) AS cursor_id,
                    follower_account_id AS account_id, created_at
             FROM follows
             WHERE target_account_id = ?1
               AND state = 'accepted'
             ORDER BY created_at DESC, rowid DESC",
        )
        .bind_refs(&account_id)?
        .all()
        .await?;
    d1_results::<LocalFollowAccountEntryRow>(&result)
}

pub(crate) async fn list_remote_followers_for_account(
    db: &D1Database,
    account_id: &str,
) -> Result<Vec<RemoteFollowAccountEntryRow>> {
    let account_id = D1Type::Text(account_id);
    let result = db
        .prepare(
            "SELECT (COALESCE(CAST(strftime('%s', created_at) AS INTEGER), 0) << 30)
                        | 536870912 | (rowid & 536870911) AS cursor_id,
                    actor_uri, created_at
             FROM followers
             WHERE account_id = ?1
             ORDER BY created_at DESC, rowid DESC",
        )
        .bind_refs(&account_id)?
        .all()
        .await?;
    d1_results::<RemoteFollowAccountEntryRow>(&result)
}

pub(crate) async fn list_local_following_for_account(
    db: &D1Database,
    account_id: &str,
) -> Result<Vec<LocalFollowAccountEntryRow>> {
    let account_id = D1Type::Text(account_id);
    let result = db
        .prepare(
            "SELECT rowid AS cursor_id, target_account_id AS account_id, created_at
             FROM follows
             WHERE follower_account_id = ?1
               AND target_account_id IS NOT NULL
               AND state = 'accepted'
             ORDER BY created_at DESC, rowid DESC",
        )
        .bind_refs(&account_id)?
        .all()
        .await?;
    d1_results::<LocalFollowAccountEntryRow>(&result)
}

pub(crate) async fn list_remote_following_for_account(
    db: &D1Database,
    account_id: &str,
) -> Result<Vec<RemoteFollowAccountEntryRow>> {
    let account_id = D1Type::Text(account_id);
    let result = db
        .prepare(
            "SELECT rowid AS cursor_id, target_actor_uri AS actor_uri, created_at
             FROM follows
             WHERE follower_account_id = ?1
               AND target_account_id IS NULL
               AND state = 'accepted'
             ORDER BY created_at DESC, rowid DESC",
        )
        .bind_refs(&account_id)?
        .all()
        .await?;
    d1_results::<RemoteFollowAccountEntryRow>(&result)
}

pub(crate) async fn list_local_followers_for_remote_actor(
    db: &D1Database,
    actor_uri: &str,
) -> Result<Vec<LocalFollowAccountEntryRow>> {
    let actor_uri = D1Type::Text(actor_uri);
    let result = db
        .prepare(
            "SELECT rowid AS cursor_id, follower_account_id AS account_id, created_at
             FROM follows
             WHERE target_actor_uri = ?1
               AND state = 'accepted'
             ORDER BY created_at DESC, rowid DESC",
        )
        .bind_refs(&actor_uri)?
        .all()
        .await?;
    d1_results::<LocalFollowAccountEntryRow>(&result)
}

pub(crate) async fn list_local_following_for_remote_actor(
    db: &D1Database,
    actor_uri: &str,
) -> Result<Vec<LocalFollowAccountEntryRow>> {
    let actor_uri = D1Type::Text(actor_uri);
    let result = db
        .prepare(
            "SELECT rowid AS cursor_id, account_id, created_at
             FROM followers
             WHERE actor_uri = ?1
             ORDER BY created_at DESC, rowid DESC",
        )
        .bind_refs(&actor_uri)?
        .all()
        .await?;
    d1_results::<LocalFollowAccountEntryRow>(&result)
}
