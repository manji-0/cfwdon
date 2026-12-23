//! Invites: single-use codes an admin hands out so that one person can sign up
//! whatever `REGISTRATIONS_MODE` is.

use crate::db_utils::d1_results;
use crate::id_utils::generate_entity_id;
use crate::time_html::{add_seconds_to_iso_string, normalize_rfc3339_millis_utc, now_iso_string};
use crate::tracked_d1::{D1Database, D1PreparedStatement};
use serde::Deserialize;
use worker::Result;
use worker::d1::D1Type;

/// 128 random bits. The code is the only thing between a stranger and an
/// account: rate limits are per address, and sign-up bots change addresses.
const CODE_BYTES: usize = 16;

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct InviteRow {
    pub(crate) id: i64,
    pub(crate) code: String,
    pub(crate) comment: String,
    pub(crate) expires_at: String,
    pub(crate) created_at: String,
    /// Set once someone signed up, also after that account is deleted.
    pub(crate) redeemed_at: Option<String>,
    pub(crate) redeemed_by: Option<String>,
}

const INVITE_SELECT: &str = "SELECT i.id, i.code, i.comment, i.expires_at, i.created_at,
            r.created_at AS redeemed_at, a.username AS redeemed_by
     FROM invites i
     LEFT JOIN invite_redemptions r ON r.invite_id = i.id
     LEFT JOIN accounts a ON a.id = r.account_id";

pub(crate) const INVITE_PATH_PREFIX: &str = "/invite/";

/// The code in an invite page's URL.
pub(crate) fn invite_code_from_url(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    let code = url.path().strip_prefix(INVITE_PATH_PREFIX)?;
    (!code.is_empty() && !code.contains('/')).then(|| code.to_owned())
}

fn now_millis() -> Result<String> {
    let now = now_iso_string()?;
    Ok(normalize_rfc3339_millis_utc(&now).unwrap_or(now))
}

pub(crate) async fn list_invites(db: &D1Database, limit: u32) -> Result<Vec<InviteRow>> {
    let result = db
        .prepare(format!("{INVITE_SELECT} ORDER BY i.id DESC LIMIT ?1"))
        .bind_refs(&D1Type::Integer(i32::try_from(limit).unwrap_or(i32::MAX)))?
        .all()
        .await?;
    d1_results(&result)
}

pub(crate) async fn insert_invite(
    db: &D1Database,
    comment: &str,
    expires_in_seconds: u64,
) -> Result<Option<InviteRow>> {
    let code = generate_entity_id(CODE_BYTES)?;
    let expires_at = add_seconds_to_iso_string(&now_millis()?, expires_in_seconds)?;
    let expires_at = normalize_rfc3339_millis_utc(&expires_at).unwrap_or(expires_at);
    db.prepare("INSERT INTO invites (code, comment, expires_at) VALUES (?1, ?2, ?3)")
        .bind_refs(&[
            D1Type::Text(&code),
            D1Type::Text(comment),
            D1Type::Text(&expires_at),
        ])?
        .run()
        .await?;
    db.prepare(format!("{INVITE_SELECT} WHERE i.code = ?1"))
        .bind_refs(&D1Type::Text(&code))?
        .first::<InviteRow>(None)
        .await
}

/// `false` when there was no such invite.
pub(crate) async fn delete_invite(db: &D1Database, id: i64) -> Result<bool> {
    let Ok(id) = i32::try_from(id) else {
        return Ok(false);
    };
    let result = db
        .prepare("DELETE FROM invites WHERE id = ?1")
        .bind_refs(&D1Type::Integer(id))?
        .run()
        .await?;
    Ok(result.meta()?.and_then(|meta| meta.changes).unwrap_or(0) > 0)
}

/// Whether `code` can still sign someone up. An unknown, used, and expired
/// code all answer `false`, so a caller cannot tell them apart.
pub(crate) async fn invite_is_usable(db: &D1Database, code: &str) -> Result<bool> {
    let now = now_millis()?;
    Ok(db
        .prepare(
            "SELECT i.id
             FROM invites i
             WHERE i.code = ?1
               AND i.expires_at > ?2
               AND NOT EXISTS (SELECT 1 FROM invite_redemptions r WHERE r.invite_id = i.id)",
        )
        .bind_refs(&[D1Type::Text(code), D1Type::Text(&now)])?
        .first::<serde_json::Value>(None)
        .await?
        .is_some())
}

/// Uses `code` up for `account_id`. Runs in the batch that inserts the account
/// and fails that batch when the code is no longer usable.
pub(crate) fn redeem_invite_statement(
    db: &D1Database,
    code: &str,
    account_id: &str,
) -> Result<D1PreparedStatement> {
    let now = now_millis()?;
    db.prepare(
        "INSERT INTO invite_redemptions (invite_id, account_id)
         VALUES ((SELECT id FROM invites WHERE code = ?1 AND expires_at > ?2), ?3)",
    )
    .bind_refs(&[
        D1Type::Text(code),
        D1Type::Text(&now),
        D1Type::Text(account_id),
    ])
}

#[cfg(test)]
mod tests {
    use super::invite_code_from_url;

    #[test]
    fn only_an_invite_page_url_carries_a_code() {
        assert_eq!(
            invite_code_from_url("https://social.example/invite/abc123").as_deref(),
            Some("abc123")
        );
        for url in [
            "https://social.example/invite/",
            "https://social.example/invite/abc/def",
            "https://social.example/app?next=/invite/abc",
            "https://social.example/invites/abc",
            "/invite/abc",
        ] {
            assert_eq!(invite_code_from_url(url), None, "{url}");
        }
    }
}
