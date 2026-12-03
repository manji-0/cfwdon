use crate::auth::{find_account_by_id, find_account_by_username};
use crate::content_helpers::extract_account_handles_from_text;
use crate::db_utils::{d1_results, json_string_array, sql_in_json_each};
use crate::id_utils::generate_entity_id;
use crate::store::remote::find_remote_actor_by_username_domain;
use crate::time_html::now_iso_string;
use crate::tracked_d1::D1Database;
use cfwdon_domain::{LocalStatus, RemoteStatus, Visibility};
use std::collections::{HashMap, HashSet};

use cfwdon_core::AppConfig;

use cfwdon_domain::{LocalAccount, StatusDraft};
use worker::Result;
use worker::d1::D1Type;

#[derive(Debug, serde::Deserialize)]
pub(crate) struct ConversationRow {
    pub(crate) id: String,
    pub(crate) last_status_id: Option<String>,
    pub(crate) unread: i32,
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct ConversationParticipantRow {
    pub(crate) participant_ref: String,
}

pub(crate) async fn ensure_direct_conversation_for_status(
    db: &D1Database,
    config: &AppConfig,
    author: &LocalAccount,
    draft: &StatusDraft,
    status: &LocalStatus,
) -> Result<Option<String>> {
    if draft.visibility().as_str() != "direct" {
        return Ok(None);
    }

    let conversation_id = match draft.in_reply_to_id() {
        Some(in_reply_to_id) => {
            match find_conversation_id_by_status_id(db, in_reply_to_id).await? {
                Some(conversation_id) => conversation_id,
                None => create_conversation(db, author.id()).await?,
            }
        }
        None => create_conversation(db, author.id()).await?,
    };

    let mut participants = HashSet::new();
    participants.insert(author.id().to_owned());
    for participant in list_conversation_participants(db, &conversation_id).await? {
        participants.insert(participant);
    }
    for handle in extract_account_handles_from_text(draft.text(), config) {
        if handle.is_local_to(&config.instance_domain) {
            if let Some(account) = find_account_by_username(db, &handle.username).await? {
                participants.insert(account.id().to_owned());
            }
            continue;
        }

        let participant_ref = match handle.domain.as_deref() {
            Some(domain) => {
                match find_remote_actor_by_username_domain(db, &handle.username, domain).await? {
                    Some(actor) => actor.actor_uri,
                    None => format!("{}@{}", handle.username, domain),
                }
            }
            None => continue,
        };
        participants.insert(participant_ref);
    }

    let participant_refs = participants.into_iter().collect::<Vec<_>>();
    add_conversation_participants(db, &conversation_id, &participant_refs).await?;
    attach_status_to_conversation(db, &conversation_id, &status.id).await?;

    for participant_ref in &participant_refs {
        if let Some(account) = find_account_by_id(db, participant_ref).await? {
            upsert_conversation_state(
                db,
                &conversation_id,
                account.id(),
                ConversationStatus::Local(&status.id),
                account.id() != author.id(),
            )
            .await?;
        }
    }

    Ok(Some(conversation_id))
}

/// Files an incoming direct status into a conversation for the local accounts
/// it mentions, so `/api/v1/conversations` lists it. A reply joins the
/// conversation of the status it answers; any other status starts one. A
/// status already filed is left alone, so a re-delivery or an edit neither
/// starts a second conversation nor marks the first unread again. Reads the
/// mention rows, so it runs after they are written.
pub(crate) async fn file_remote_direct_status(
    db: &D1Database,
    status: &RemoteStatus,
    unread: bool,
) -> Result<()> {
    if status.visibility != Visibility::Direct
        || find_conversation_id_by_status_id(db, &status.id)
            .await?
            .is_some()
    {
        return Ok(());
    }
    #[derive(serde::Deserialize)]
    struct MentionRef {
        account_id: Option<String>,
        actor_uri: Option<String>,
    }
    let status_id = D1Type::Text(&status.id);
    let result = db
        .prepare(
            "SELECT account_id, actor_uri
             FROM remote_status_mentions
             WHERE status_id = ?1",
        )
        .bind_refs(&status_id)?
        .all()
        .await?;
    let mentions = d1_results::<MentionRef>(&result)?;
    let recipients = mentions
        .iter()
        .filter_map(|mention| mention.account_id.clone())
        .collect::<Vec<_>>();
    let Some(owner) = recipients.first() else {
        return Ok(());
    };

    let replied_conversation = match status.in_reply_to_id.as_deref() {
        Some(in_reply_to_id) => find_conversation_id_by_status_id(db, in_reply_to_id).await?,
        None => None,
    };
    let conversation_id = match replied_conversation {
        Some(conversation_id) => conversation_id,
        None => create_conversation(db, owner).await?,
    };

    let mut participant_refs = vec![status.actor_uri.clone()];
    participant_refs.extend(recipients.iter().cloned());
    participant_refs.extend(
        mentions
            .iter()
            .filter_map(|mention| mention.actor_uri.clone()),
    );
    add_conversation_participants(db, &conversation_id, &participant_refs).await?;
    attach_remote_status_to_conversation(db, &conversation_id, &status.id).await?;
    for account_id in &recipients {
        upsert_conversation_state(
            db,
            &conversation_id,
            account_id,
            ConversationStatus::Remote(&status.id),
            unread,
        )
        .await?;
    }
    Ok(())
}

async fn create_conversation(db: &D1Database, owner_account_id: &str) -> Result<String> {
    let conversation_id = generate_entity_id(16)?;
    let bindings = [
        D1Type::Text(conversation_id.as_str()),
        D1Type::Text(owner_account_id),
    ];
    db.prepare(
        "INSERT INTO conversations (id, owner_account_id)
         VALUES (?1, ?2)",
    )
    .bind_refs(bindings.iter())?
    .run()
    .await?;
    Ok(conversation_id)
}

pub(crate) async fn find_conversation_id_by_status_id(
    db: &D1Database,
    status_id: &str,
) -> Result<Option<String>> {
    let status_id = D1Type::Text(status_id);
    Ok(db
        .prepare(
            "SELECT conversation_id
             FROM conversation_statuses
             WHERE status_id = ?1
             UNION ALL
             SELECT conversation_id
             FROM conversation_remote_statuses
             WHERE remote_status_id = ?1
             LIMIT 1",
        )
        .bind_refs(&status_id)?
        .first::<serde_json::Value>(None)
        .await?
        .and_then(|value| {
            value
                .get("conversation_id")
                .and_then(serde_json::Value::as_str)
                .map(ToOwned::to_owned)
        }))
}

/// True when a local account is a participant in the direct conversation that
/// owns `status_id` (conversation state or participant_ref = account id).
pub(crate) async fn local_account_participates_in_direct_status(
    db: &D1Database,
    status_id: &str,
    account_id: &str,
) -> Result<bool> {
    let bindings = [D1Type::Text(status_id), D1Type::Text(account_id)];
    let row = db
        .prepare(
            "SELECT 1 AS matched
             FROM conversation_statuses cs
             WHERE cs.status_id = ?1
               AND (
                    EXISTS (
                        SELECT 1
                        FROM conversation_states cst
                        WHERE cst.conversation_id = cs.conversation_id
                          AND cst.account_id = ?2
                          AND cst.deleted_at IS NULL
                    )
                    OR EXISTS (
                        SELECT 1
                        FROM conversation_participants cp
                        WHERE cp.conversation_id = cs.conversation_id
                          AND cp.participant_ref = ?2
                    )
               )
             LIMIT 1",
        )
        .bind_refs(bindings.iter())?
        .first::<serde_json::Value>(None)
        .await?;
    Ok(row.is_some())
}

pub(crate) async fn list_conversation_participants(
    db: &D1Database,
    conversation_id: &str,
) -> Result<Vec<String>> {
    let conversation_id = D1Type::Text(conversation_id);
    let result = db
        .prepare(
            "SELECT participant_ref
             FROM conversation_participants
             WHERE conversation_id = ?1
             ORDER BY participant_ref ASC",
        )
        .bind_refs(&conversation_id)?
        .all()
        .await?;
    Ok(d1_results::<ConversationParticipantRow>(&result)?
        .into_iter()
        .map(|row| row.participant_ref)
        .collect())
}

/// Participants of each conversation in `conversation_ids`, in ref order.
pub(crate) async fn list_conversation_participants_by_ids(
    db: &D1Database,
    conversation_ids: &[String],
) -> Result<HashMap<String, Vec<String>>> {
    if conversation_ids.is_empty() {
        return Ok(HashMap::new());
    }
    #[derive(Debug, serde::Deserialize)]
    struct Row {
        conversation_id: String,
        participant_ref: String,
    }
    let ids = json_string_array(conversation_ids);
    let result = db
        .prepare(format!(
            "SELECT conversation_id, participant_ref
             FROM conversation_participants
             WHERE conversation_id {}
             ORDER BY conversation_id ASC, participant_ref ASC",
            sql_in_json_each(1)
        ))
        .bind_refs(&D1Type::Text(&ids))?
        .all()
        .await?;
    let mut by_conversation = HashMap::<String, Vec<String>>::new();
    for row in d1_results::<Row>(&result)? {
        by_conversation
            .entry(row.conversation_id)
            .or_default()
            .push(row.participant_ref);
    }
    Ok(by_conversation)
}

pub(crate) async fn add_conversation_participants(
    db: &D1Database,
    conversation_id: &str,
    participant_refs: &[String],
) -> Result<()> {
    for participant_ref in participant_refs {
        let trimmed = participant_ref.trim();
        if trimmed.is_empty() {
            continue;
        }
        let bindings = [D1Type::Text(conversation_id), D1Type::Text(trimmed)];
        db.prepare(
            "INSERT INTO conversation_participants (conversation_id, participant_ref)
             VALUES (?1, ?2)
             ON CONFLICT(conversation_id, participant_ref) DO NOTHING",
        )
        .bind_refs(bindings.iter())?
        .run()
        .await?;
    }
    Ok(())
}

pub(crate) async fn attach_status_to_conversation(
    db: &D1Database,
    conversation_id: &str,
    status_id: &str,
) -> Result<()> {
    let bindings = [D1Type::Text(conversation_id), D1Type::Text(status_id)];
    db.prepare(
        "INSERT INTO conversation_statuses (conversation_id, status_id)
         VALUES (?1, ?2)
         ON CONFLICT(status_id) DO UPDATE SET
             conversation_id = excluded.conversation_id",
    )
    .bind_refs(bindings.iter())?
    .run()
    .await?;
    Ok(())
}

/// A status filed into a conversation: a local one, or one received from
/// another server. They live in different tables.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ConversationStatus<'a> {
    Local(&'a str),
    Remote(&'a str),
}

async fn attach_remote_status_to_conversation(
    db: &D1Database,
    conversation_id: &str,
    remote_status_id: &str,
) -> Result<()> {
    let bindings = [
        D1Type::Text(conversation_id),
        D1Type::Text(remote_status_id),
    ];
    db.prepare(
        "INSERT INTO conversation_remote_statuses (conversation_id, remote_status_id)
         VALUES (?1, ?2)
         ON CONFLICT(remote_status_id) DO UPDATE SET
             conversation_id = excluded.conversation_id",
    )
    .bind_refs(bindings.iter())?
    .run()
    .await?;
    Ok(())
}

pub(crate) async fn upsert_conversation_state(
    db: &D1Database,
    conversation_id: &str,
    account_id: &str,
    last_status: ConversationStatus<'_>,
    unread: bool,
) -> Result<()> {
    let updated_at = now_iso_string()?;
    let (local, remote) = match last_status {
        ConversationStatus::Local(id) => (D1Type::Text(id), D1Type::Null),
        ConversationStatus::Remote(id) => (D1Type::Null, D1Type::Text(id)),
    };
    let bindings = [
        D1Type::Text(conversation_id),
        D1Type::Text(account_id),
        local,
        D1Type::Integer(if unread { 1 } else { 0 }),
        D1Type::Text(updated_at.as_str()),
        remote,
    ];
    db.prepare(
        "INSERT INTO conversation_states (
            conversation_id,
            account_id,
            last_status_id,
            last_remote_status_id,
            unread,
            deleted_at,
            created_at,
            updated_at
        ) VALUES (
            ?1,
            ?2,
            ?3,
            ?6,
            ?4,
            NULL,
            CURRENT_TIMESTAMP,
            ?5
        )
        ON CONFLICT(conversation_id, account_id) DO UPDATE SET
            last_status_id = excluded.last_status_id,
            last_remote_status_id = excluded.last_remote_status_id,
            unread = excluded.unread,
            deleted_at = NULL,
            updated_at = excluded.updated_at",
    )
    .bind_refs(bindings.iter())?
    .run()
    .await?;
    Ok(())
}

/// One page of an account's conversations, newest activity first.
///
/// Conversation ids are random, so the paging cursor is the
/// `(updated_at, conversation_id)` of the cursor conversation, the order the
/// list is sorted by. `min_id` (and `since_id`) page toward newer rows;
/// `min_id` takes the rows next to the cursor and `since_id` the newest ones.
/// A cursor naming no conversation of the account matches nothing.
pub(crate) async fn list_conversations_for_account(
    db: &D1Database,
    account_id: &str,
    limit: u32,
    max_id: Option<&str>,
    since_id: Option<&str>,
    min_id: Option<&str>,
) -> Result<Vec<ConversationRow>> {
    const CURSOR_ROW: &str = "(SELECT updated_at, conversation_id
                 FROM conversation_states
                 WHERE account_id = ?1 AND conversation_id = ";
    let forward = min_id.is_some();
    let lower = min_id.or(since_id);
    let order = if forward {
        "ORDER BY updated_at ASC, conversation_id ASC"
    } else {
        "ORDER BY updated_at DESC, conversation_id DESC"
    };
    let sql = format!(
        "SELECT conversation_id AS id,
                COALESCE(last_status_id, last_remote_status_id) AS last_status_id,
                unread
         FROM conversation_states
         WHERE account_id = ?1
           AND deleted_at IS NULL
           AND (?2 IS NULL OR (updated_at, conversation_id) < {CURSOR_ROW}?2))
           AND (?3 IS NULL OR (updated_at, conversation_id) > {CURSOR_ROW}?3))
         {order}
         LIMIT ?4"
    );
    let result = db
        .prepare(&sql)
        .bind_refs(&[
            D1Type::Text(account_id),
            max_id.map_or(D1Type::Null, D1Type::Text),
            lower.map_or(D1Type::Null, D1Type::Text),
            D1Type::Integer(limit as i32),
        ])?
        .all()
        .await?;
    let mut rows = d1_results::<ConversationRow>(&result)?;
    if forward {
        rows.reverse();
    }
    Ok(rows)
}

pub(crate) async fn find_conversation_for_account(
    db: &D1Database,
    account_id: &str,
    conversation_id: &str,
) -> Result<Option<ConversationRow>> {
    let bindings = [D1Type::Text(account_id), D1Type::Text(conversation_id)];
    db.prepare(
        "SELECT conversation_id AS id,
                COALESCE(last_status_id, last_remote_status_id) AS last_status_id,
                unread
         FROM conversation_states
         WHERE account_id = ?1
           AND conversation_id = ?2
           AND deleted_at IS NULL
         LIMIT 1",
    )
    .bind_refs(bindings.iter())?
    .first::<ConversationRow>(None)
    .await
}

pub(crate) async fn mark_conversation_read(
    db: &D1Database,
    account_id: &str,
    conversation_id: &str,
) -> Result<bool> {
    if find_conversation_for_account(db, account_id, conversation_id)
        .await?
        .is_none()
    {
        return Ok(false);
    }
    let updated_at = now_iso_string()?;
    let bindings = [
        D1Type::Text(account_id),
        D1Type::Text(conversation_id),
        D1Type::Text(updated_at.as_str()),
    ];
    db.prepare(
        "UPDATE conversation_states
         SET unread = 0,
             updated_at = ?3
         WHERE account_id = ?1
           AND conversation_id = ?2",
    )
    .bind_refs(bindings.iter())?
    .run()
    .await?;
    Ok(true)
}

pub(crate) async fn mark_conversation_unread(
    db: &D1Database,
    account_id: &str,
    conversation_id: &str,
) -> Result<bool> {
    if find_conversation_for_account(db, account_id, conversation_id)
        .await?
        .is_none()
    {
        return Ok(false);
    }
    let updated_at = now_iso_string()?;
    let bindings = [
        D1Type::Text(account_id),
        D1Type::Text(conversation_id),
        D1Type::Text(updated_at.as_str()),
    ];
    db.prepare(
        "UPDATE conversation_states
         SET unread = 1,
             updated_at = ?3
         WHERE account_id = ?1
           AND conversation_id = ?2",
    )
    .bind_refs(bindings.iter())?
    .run()
    .await?;
    Ok(true)
}

pub(crate) async fn delete_conversation_for_account(
    db: &D1Database,
    account_id: &str,
    conversation_id: &str,
) -> Result<bool> {
    if find_conversation_for_account(db, account_id, conversation_id)
        .await?
        .is_none()
    {
        return Ok(false);
    }
    let deleted_at = now_iso_string()?;
    let bindings = [
        D1Type::Text(account_id),
        D1Type::Text(conversation_id),
        D1Type::Text(deleted_at.as_str()),
    ];
    db.prepare(
        "UPDATE conversation_states
         SET deleted_at = ?3,
             updated_at = ?3
         WHERE account_id = ?1
           AND conversation_id = ?2",
    )
    .bind_refs(bindings.iter())?
    .run()
    .await?;
    Ok(true)
}
