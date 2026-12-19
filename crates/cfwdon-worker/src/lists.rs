use crate::accounts::{find_accounts_by_ids, load_account_stats, load_account_stats_map};
use crate::auth::{find_account_by_id, find_account_by_username};
use crate::db_utils::d1_results;
use crate::id_utils::generate_entity_id;
use crate::identity::parse_lookup_handle;
use crate::remote::{AccountReference, resolve_account_reference};
use crate::responses::MastodonAccountResponse;
use crate::store::remote::{
    RemoteActorRow, find_remote_actor_by_actor_uri, find_remote_actor_by_username_domain,
    find_remote_actors_by_actor_uris,
};
use crate::timelines::TimelinePaginationQuery;
use crate::tracked_d1::D1Database;
use serde::Deserialize;
use worker::d1::D1Type;
use worker::{Request, Result, RouteContext};

mod routes;
mod timeline_response;

pub(crate) use routes::*;
pub(crate) use timeline_response::list_timeline_response;

#[derive(Debug, Deserialize)]
pub(crate) struct AccountListRow {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) replies_policy: String,
    pub(crate) exclusive: i32,
}

#[derive(Debug, Deserialize)]
pub(crate) struct AccountListMembershipRow {
    pub(crate) target_account_ref: String,
}

#[derive(Debug, Default, Deserialize)]
struct ListRequest {
    title: Option<String>,
    replies_policy: Option<String>,
    exclusive: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
struct ListAccountsRequest {
    #[serde(default, alias = "accountIds")]
    account_ids: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize)]
struct ListTimelineQuery {
    limit: Option<u32>,
    #[serde(rename = "max_id")]
    max_id: Option<String>,
    #[serde(rename = "since_id")]
    since_id: Option<String>,
    #[serde(rename = "min_id")]
    min_id: Option<String>,
}

impl ListTimelineQuery {
    fn pagination(&self) -> TimelinePaginationQuery {
        TimelinePaginationQuery {
            limit: self.limit,
            max_id: self.max_id.clone(),
            since_id: self.since_id.clone(),
            min_id: self.min_id.clone(),
        }
    }
}

fn normalize_replies_policy(value: &str) -> std::result::Result<String, String> {
    let normalized = value.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "followed" | "list" | "none" => Ok(normalized),
        _ => Err("replies_policy must be one of: followed, list, none".to_owned()),
    }
}

fn parse_form_bool(value: Option<String>) -> Option<bool> {
    match value.as_deref().map(str::trim) {
        Some("true" | "1" | "on") => Some(true),
        Some("false" | "0" | "off") => Some(false),
        _ => None,
    }
}

fn form_string_list(entries: Option<Vec<worker::FormEntry>>) -> Option<Vec<String>> {
    entries.map(|ids| {
        ids.into_iter()
            .filter_map(|entry| match entry {
                worker::FormEntry::Field(value) => {
                    let value = value.trim().to_owned();
                    (!value.is_empty()).then_some(value)
                }
                worker::FormEntry::File(_) => None,
            })
            .collect()
    })
}

fn list_account_ids_from_form_fields(
    snake_case: Option<Vec<String>>,
    camel_case: Option<Vec<String>>,
) -> Option<Vec<String>> {
    [snake_case, camel_case]
        .into_iter()
        .flatten()
        .find(|ids| !ids.is_empty())
}

/// Parse a create (`require_title`) or update body. Updates are partial like
/// Mastodon's: fields left out keep their stored values.
async fn parse_list_request(
    req: &mut Request,
    require_title: bool,
) -> std::result::Result<ListRequest, String> {
    let content_type = req
        .headers()
        .get("Content-Type")
        .map_err(|error| format!("failed to read Content-Type header: {error}"))?
        .unwrap_or_default()
        .to_ascii_lowercase();

    let mut request = if content_type.contains("application/json") {
        req.json::<ListRequest>()
            .await
            .map_err(|error| format!("invalid list JSON payload: {error}"))?
    } else {
        let form = req
            .form_data()
            .await
            .map_err(|error| format!("invalid list form payload: {error}"))?;
        ListRequest {
            title: form.get_field("title"),
            replies_policy: form.get_field("replies_policy"),
            exclusive: parse_form_bool(form.get_field("exclusive")),
        }
    };

    if let Some(title) = request.title.as_mut() {
        *title = title.trim().to_owned();
    }
    let title_missing = request.title.is_none();
    if request.title.as_deref() == Some("") || (require_title && title_missing) {
        return Err("Validation failed: Title can't be blank".to_owned());
    }
    request.replies_policy = request
        .replies_policy
        .as_deref()
        .map(normalize_replies_policy)
        .transpose()?;
    Ok(request)
}

async fn parse_list_accounts_request(
    req: &mut Request,
) -> std::result::Result<ListAccountsRequest, String> {
    let content_type = req
        .headers()
        .get("Content-Type")
        .map_err(|error| format!("failed to read Content-Type header: {error}"))?
        .unwrap_or_default()
        .to_ascii_lowercase();

    if content_type.contains("application/json") {
        req.json::<ListAccountsRequest>()
            .await
            .map_err(|error| format!("invalid list accounts JSON payload: {error}"))
    } else {
        let form = req
            .form_data()
            .await
            .map_err(|error| format!("invalid list accounts form payload: {error}"))?;
        Ok(ListAccountsRequest {
            account_ids: list_account_ids_from_form_fields(
                form_string_list(form.get_all("account_ids[]")),
                form_string_list(form.get_all("accountIds[]")),
            ),
        })
    }
}

async fn list_rows_for_account(db: &D1Database, account_id: &str) -> Result<Vec<AccountListRow>> {
    let account_id = D1Type::Text(account_id);
    let result = db
        .prepare(
            "SELECT id, title, replies_policy, exclusive
             FROM account_lists
             WHERE account_id = ?1
             ORDER BY created_at DESC, id DESC",
        )
        .bind_refs(&account_id)?
        .all()
        .await?;
    d1_results::<AccountListRow>(&result)
}

pub(crate) async fn list_row_by_id(
    db: &D1Database,
    account_id: &str,
    list_id: &str,
) -> Result<Option<AccountListRow>> {
    let bindings = [D1Type::Text(account_id), D1Type::Text(list_id)];
    db.prepare(
        "SELECT id, title, replies_policy, exclusive
         FROM account_lists
         WHERE account_id = ?1
           AND id = ?2
         LIMIT 1",
    )
    .bind_refs(bindings.iter())?
    .first::<AccountListRow>(None)
    .await
}

fn list_document(row: &AccountListRow) -> serde_json::Value {
    serde_json::json!({
        "id": row.id,
        "title": row.title,
        "replies_policy": row.replies_policy,
        "exclusive": row.exclusive != 0,
    })
}

async fn create_list_row(
    db: &D1Database,
    account_id: &str,
    request: &ListRequest,
) -> Result<AccountListRow> {
    let list_id = generate_entity_id(16)?;
    let bindings = [
        D1Type::Text(list_id.as_str()),
        D1Type::Text(account_id),
        D1Type::Text(request.title.as_deref().unwrap_or_default()),
        D1Type::Text(request.replies_policy.as_deref().unwrap_or("list")),
        D1Type::Integer(if request.exclusive.unwrap_or(false) {
            1
        } else {
            0
        }),
    ];
    db.prepare(
        "INSERT INTO account_lists (id, account_id, title, replies_policy, exclusive)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind_refs(bindings.iter())?
    .run()
    .await?;
    list_row_by_id(db, account_id, &list_id)
        .await?
        .ok_or_else(|| worker::Error::RustError("failed to reload created list".to_owned()))
}

async fn update_list_row(
    db: &D1Database,
    account_id: &str,
    list_id: &str,
    request: &ListRequest,
) -> Result<Option<AccountListRow>> {
    let existing = list_row_by_id(db, account_id, list_id).await?;
    let Some(existing) = existing else {
        return Ok(None);
    };
    let bindings = [
        D1Type::Text(request.title.as_deref().unwrap_or(existing.title.as_str())),
        D1Type::Text(
            request
                .replies_policy
                .as_deref()
                .unwrap_or(existing.replies_policy.as_str()),
        ),
        D1Type::Integer(if request.exclusive.unwrap_or(existing.exclusive != 0) {
            1
        } else {
            0
        }),
        D1Type::Text(account_id),
        D1Type::Text(list_id),
    ];
    db.prepare(
        "UPDATE account_lists
         SET title = ?1,
             replies_policy = ?2,
             exclusive = ?3,
             updated_at = CURRENT_TIMESTAMP
         WHERE account_id = ?4
           AND id = ?5",
    )
    .bind_refs(bindings.iter())?
    .run()
    .await?;
    list_row_by_id(db, account_id, list_id).await
}

async fn delete_list_row(db: &D1Database, account_id: &str, list_id: &str) -> Result<bool> {
    if list_row_by_id(db, account_id, list_id).await?.is_none() {
        return Ok(false);
    }
    let bindings = [D1Type::Text(account_id), D1Type::Text(list_id)];
    db.prepare(
        "DELETE FROM account_lists
         WHERE account_id = ?1
           AND id = ?2",
    )
    .bind_refs(bindings.iter())?
    .run()
    .await?;
    Ok(true)
}

/// Lists that include a local account as a member, for list-timeline stream fan-out (capped).
pub(crate) const STREAM_HUB_LIST_FANOUT_LIMIT: u32 = 50;

#[derive(Debug, Deserialize)]
pub(crate) struct ListStreamFanoutRow {
    pub(crate) list_id: String,
    /// List owner, i.e. the only account that can subscribe to this list channel.
    pub(crate) owner_account_id: String,
    pub(crate) replies_policy: String,
}

pub(crate) struct ListStreamFanout {
    pub(crate) lists: Vec<ListStreamFanoutRow>,
    pub(crate) truncated: bool,
}

/// Live list delivery: public and unlisted posts. Followers-only posts also
/// belong on the list timeline when the owner follows the author; the REST
/// query checks that, the stream does not and leaves them to the next fetch.
pub(crate) fn local_status_visible_on_list_timeline(
    visibility: cfwdon_domain::Visibility,
    replies_policy: &str,
    in_reply_to_id: Option<&str>,
) -> bool {
    matches!(
        visibility,
        cfwdon_domain::Visibility::Public | cfwdon_domain::Visibility::Unlisted
    ) && !(replies_policy == "none" && in_reply_to_id.is_some())
}

pub(crate) async fn list_local_account_list_stream_fanout(
    db: &D1Database,
    membership_refs: &[String; 2],
) -> Result<ListStreamFanout> {
    let probe_limit = STREAM_HUB_LIST_FANOUT_LIMIT + 1;
    let bindings = [
        D1Type::Text(membership_refs[0].as_str()),
        D1Type::Text(membership_refs[1].as_str()),
        D1Type::Integer(probe_limit as i32),
    ];
    let result = db
        .prepare(
            "SELECT m.list_id, l.account_id AS owner_account_id, l.replies_policy
             FROM account_list_memberships m
             INNER JOIN account_lists l ON l.id = m.list_id
             WHERE m.target_account_ref IN (?1, ?2)
             ORDER BY m.created_at DESC, m.list_id DESC
             LIMIT ?3",
        )
        .bind_refs(bindings.iter())?
        .all()
        .await?;

    let lists = d1_results::<ListStreamFanoutRow>(&result)?;
    let truncated = lists.len() > STREAM_HUB_LIST_FANOUT_LIMIT as usize;
    let lists = if truncated {
        lists
            .into_iter()
            .take(STREAM_HUB_LIST_FANOUT_LIMIT as usize)
            .collect()
    } else {
        lists
    };

    Ok(ListStreamFanout { lists, truncated })
}

pub(crate) async fn list_membership_refs(
    db: &D1Database,
    list_id: &str,
) -> Result<Vec<AccountListMembershipRow>> {
    let list_id = D1Type::Text(list_id);
    let result = db
        .prepare(
            "SELECT target_account_ref
             FROM account_list_memberships
             WHERE list_id = ?1
             ORDER BY target_account_ref ASC",
        )
        .bind_refs(&list_id)?
        .all()
        .await?;
    d1_results::<AccountListMembershipRow>(&result)
}

async fn add_accounts_to_list(
    db: &D1Database,
    list_id: &str,
    account_refs: &[String],
) -> Result<()> {
    for account_ref in account_refs {
        let trimmed = account_ref.trim();
        if trimmed.is_empty() {
            continue;
        }
        let bindings = [D1Type::Text(list_id), D1Type::Text(trimmed)];
        db.prepare(
            "INSERT INTO account_list_memberships (list_id, target_account_ref)
             VALUES (?1, ?2)
             ON CONFLICT(list_id, target_account_ref) DO NOTHING",
        )
        .bind_refs(bindings.iter())?
        .run()
        .await?;
    }
    Ok(())
}

async fn remove_accounts_from_list(
    db: &D1Database,
    list_id: &str,
    account_refs: &[String],
) -> Result<()> {
    for account_ref in account_refs {
        let trimmed = account_ref.trim();
        if trimmed.is_empty() {
            continue;
        }
        let bindings = [D1Type::Text(list_id), D1Type::Text(trimmed)];
        db.prepare(
            "DELETE FROM account_list_memberships
             WHERE list_id = ?1
               AND target_account_ref = ?2",
        )
        .bind_refs(bindings.iter())?
        .run()
        .await?;
    }
    Ok(())
}

/// Member documents in `account_refs` order. Local ids and stored actor URIs
/// load in batches; other refs (handles) resolve one at a time.
pub(crate) async fn resolve_list_member_documents(
    db: &D1Database,
    config: &cfwdon_core::AppConfig,
    account_refs: &[String],
) -> Result<Vec<serde_json::Value>> {
    let (accounts_by_id, stats_by_id, actors_by_uri) = futures_util::try_join!(
        find_accounts_by_ids(db, account_refs),
        load_account_stats_map(db, account_refs),
        find_remote_actors_by_actor_uris(db, account_refs),
    )?;
    let default_stats = Default::default();
    let mut documents = Vec::with_capacity(account_refs.len());
    for account_ref in account_refs {
        let response = if let Some(account) = accounts_by_id.get(account_ref) {
            Some(MastodonAccountResponse::from_account_with_stats(
                account,
                config,
                stats_by_id.get(account_ref).unwrap_or(&default_stats),
            ))
        } else {
            actors_by_uri
                .get(account_ref)
                .map(MastodonAccountResponse::from_remote_actor)
        };
        if let Some(response) = response {
            documents.push(serde_json::to_value(response)?);
        } else if let Some(document) = resolve_list_member_document(db, config, account_ref).await?
        {
            documents.push(document);
        }
    }
    Ok(documents)
}

async fn resolve_list_member_document(
    db: &D1Database,
    config: &cfwdon_core::AppConfig,
    account_ref: &str,
) -> Result<Option<serde_json::Value>> {
    if let Some(account) = find_account_by_id(db, account_ref).await? {
        let stats = load_account_stats(db, account.id()).await?;
        return Ok(Some(serde_json::to_value(
            MastodonAccountResponse::from_account_with_stats(&account, config, &stats),
        )?));
    }
    if let Some(actor) = find_remote_actor_by_actor_uri(db, account_ref).await? {
        return Ok(Some(serde_json::to_value(
            MastodonAccountResponse::from_remote_actor(&actor),
        )?));
    }
    if account_ref.contains('@') {
        let handle = parse_lookup_handle(account_ref, config).map_err(|error| {
            worker::Error::RustError(format!("invalid list member ref: {error}"))
        })?;
        if let Some(domain) = handle.domain.as_deref()
            && domain != config.instance_domain
            && let Some(actor) =
                find_remote_actor_by_username_domain(db, &handle.username, domain).await?
        {
            return Ok(Some(serde_json::to_value(
                MastodonAccountResponse::from_remote_actor(&actor),
            )?));
        }
    }
    Ok(None)
}

fn list_id_from_context(ctx: &RouteContext<()>) -> Result<String> {
    ctx.param("id")
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| worker::Error::RustError("missing list id route parameter".to_owned()))
}

pub(crate) fn list_membership_variants_for_local_account(
    account: &cfwdon_domain::LocalAccount,
    config: &cfwdon_core::AppConfig,
) -> [String; 2] {
    [
        account.id().to_owned(),
        format!("{}@{}", account.username(), config.instance_domain),
    ]
}

pub(crate) fn list_membership_variants_for_remote_actor(actor: &RemoteActorRow) -> [String; 2] {
    [
        actor.actor_uri.clone(),
        format!("{}@{}", actor.username, actor.domain),
    ]
}

async fn requested_account_membership_variants(
    db: &D1Database,
    config: &cfwdon_core::AppConfig,
    account_ref: &str,
) -> Result<Option<Vec<String>>> {
    match resolve_account_reference(db, account_ref).await? {
        Some(AccountReference::Local(account)) => {
            return Ok(Some(
                list_membership_variants_for_local_account(&account, config).into(),
            ));
        }
        Some(AccountReference::Remote(actor)) => {
            return Ok(Some(
                list_membership_variants_for_remote_actor(&actor).into(),
            ));
        }
        None => {}
    }

    let handle = match parse_lookup_handle(account_ref, config) {
        Ok(handle) => handle,
        Err(_) => return Ok(None),
    };

    if handle.is_local_to(&config.instance_domain) {
        if let Some(account) = find_account_by_username(db, &handle.username).await? {
            return Ok(Some(
                list_membership_variants_for_local_account(&account, config).into(),
            ));
        }
        return Ok(None);
    }

    let Some(domain) = handle.domain.as_deref() else {
        return Ok(None);
    };
    Ok(
        find_remote_actor_by_username_domain(db, &handle.username, domain)
            .await?
            .map(|actor| list_membership_variants_for_remote_actor(&actor).into()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use cfwdon_domain::{LocalAccount, LocalAccountRecord};

    fn fixture_account() -> LocalAccount {
        LocalAccount::from_record(LocalAccountRecord::test_fixture("acct-1", "alice"))
    }

    #[test]
    fn normalize_replies_policy_accepts_supported_values() {
        assert_eq!(normalize_replies_policy("followed").unwrap(), "followed");
        assert_eq!(normalize_replies_policy("LIST").unwrap(), "list");
        assert_eq!(normalize_replies_policy(" none ").unwrap(), "none");
        assert!(normalize_replies_policy("everyone").is_err());
    }

    #[test]
    fn normalize_replies_policy_rejects_unknown_value() {
        assert!(normalize_replies_policy("all").is_err());
    }

    #[test]
    fn parse_form_bool_accepts_expected_variants() {
        assert_eq!(parse_form_bool(Some("true".to_owned())), Some(true));
        assert_eq!(parse_form_bool(Some("1".to_owned())), Some(true));
        assert_eq!(parse_form_bool(Some("on".to_owned())), Some(true));
        assert_eq!(parse_form_bool(Some("false".to_owned())), Some(false));
        assert_eq!(parse_form_bool(Some("0".to_owned())), Some(false));
        assert_eq!(parse_form_bool(Some("off".to_owned())), Some(false));
        assert_eq!(parse_form_bool(Some("maybe".to_owned())), None);
    }

    #[test]
    fn list_document_includes_exclusive_flag() {
        let row = AccountListRow {
            id: "list-1".to_owned(),
            title: "Friends".to_owned(),
            replies_policy: "list".to_owned(),
            exclusive: 1,
        };

        let document = list_document(&row);
        assert_eq!(document["exclusive"], serde_json::json!(true));
    }

    #[test]
    fn list_account_ids_accept_kmastodon_camel_case_form_keys() {
        assert_eq!(
            list_account_ids_from_form_fields(None, Some(vec!["acct-1".to_owned()])),
            Some(vec!["acct-1".to_owned()])
        );
        assert_eq!(
            list_account_ids_from_form_fields(
                Some(vec!["acct-snake".to_owned()]),
                Some(vec!["acct-camel".to_owned()])
            ),
            Some(vec!["acct-snake".to_owned()])
        );
        assert_eq!(
            list_account_ids_from_form_fields(Some(Vec::new()), Some(vec!["acct-1".to_owned()])),
            Some(vec!["acct-1".to_owned()])
        );
        assert_eq!(
            list_account_ids_from_form_fields(None, Some(Vec::new())),
            None
        );
    }

    #[test]
    fn list_accounts_json_accepts_account_ids_alias() {
        let snake: ListAccountsRequest = serde_json::from_value(serde_json::json!({
            "account_ids": ["acct-1"]
        }))
        .expect("snake_case account_ids");
        let camel: ListAccountsRequest = serde_json::from_value(serde_json::json!({
            "accountIds": ["acct-2"]
        }))
        .expect("camelCase accountIds");

        assert_eq!(snake.account_ids, Some(vec!["acct-1".to_owned()]));
        assert_eq!(camel.account_ids, Some(vec!["acct-2".to_owned()]));
    }

    #[test]
    fn list_membership_variants_cover_local_id_and_address() {
        let config = cfwdon_core::AppConfig::new("social.example", "cfwdon", "test");
        let account = fixture_account();
        assert_eq!(
            list_membership_variants_for_local_account(&account, &config),
            ["acct-1".to_owned(), "alice@social.example".to_owned()]
        );
    }

    #[test]
    fn local_status_visible_on_list_timeline_respects_public_and_replies_policy() {
        assert!(local_status_visible_on_list_timeline(
            cfwdon_domain::Visibility::Public,
            "list",
            None
        ));
        assert!(!local_status_visible_on_list_timeline(
            cfwdon_domain::Visibility::Direct,
            "list",
            None
        ));
        assert!(!local_status_visible_on_list_timeline(
            cfwdon_domain::Visibility::Public,
            "none",
            Some("status-1")
        ));
    }

    #[test]
    fn list_membership_variants_cover_remote_actor_uri_and_address() {
        let actor = RemoteActorRow {
            actor_uri: "https://remote.example/users/alice".to_owned(),
            username: "alice".to_owned(),
            domain: "remote.example".to_owned(),
            created_at: "2026-01-02 03:04:05".to_owned(),
            locked: false,
            bot: false,
            discoverable: true,
            indexable: true,
            display_name: String::new(),
            summary_html: String::new(),
            profile_url: None,
            avatar_url: None,
            header_url: None,
            emojis_json: String::new(),
            followers_count: 0,
            following_count: 0,
            statuses_count: 0,
            social_counts_updated_at: None,
        };
        assert_eq!(
            list_membership_variants_for_remote_actor(&actor),
            [
                "https://remote.example/users/alice".to_owned(),
                "alice@remote.example".to_owned()
            ]
        );
    }
}
