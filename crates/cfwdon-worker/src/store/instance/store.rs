use crate::app_cache::app_cache_kv;
use crate::db_utils::d1_results;
use crate::identity::{instance_host, normalize_instance_domain, peer_authority_from_uri};
use crate::runtime_config::build_metadata;
use crate::tracked_d1::D1Database;
use cfwdon_core::AppConfig;
use cfwdon_domain::{InstanceCapabilities, InstanceSummary, SoftwareInfo};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use worker::Result;
use worker::d1::D1Type;

const INSTANCE_SETTINGS_KV_KEY: &str = "instance_settings:v1";
/// Settings change only via migration/ops; keep KV past a missed hourly window.
const INSTANCE_SETTINGS_TTL_SECS: u64 = 21_600;

thread_local! {
    static INSTANCE_SETTINGS_L1: RefCell<Option<InstanceSettingsRow>> = const { RefCell::new(None) };
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct InstanceSettingsRow {
    pub(crate) domain: String,
    pub(crate) title: String,
    pub(crate) description: String,
}

#[derive(Debug, Deserialize)]
struct CountRow {
    count: u64,
}

#[derive(Debug, Deserialize)]
struct WeekCountsRow {
    counts_json: String,
}

fn instance_settings_from_l1() -> Option<InstanceSettingsRow> {
    INSTANCE_SETTINGS_L1.with(|slot| slot.borrow().clone())
}

fn store_instance_settings_l1(settings: InstanceSettingsRow) {
    INSTANCE_SETTINGS_L1.with(|slot| {
        *slot.borrow_mut() = Some(settings);
    });
}

async fn kv_get_instance_settings() -> Option<InstanceSettingsRow> {
    let kv = app_cache_kv()?;
    let text = kv.get(INSTANCE_SETTINGS_KV_KEY).text().await.ok()??;
    serde_json::from_str(&text).ok()
}

async fn kv_put_instance_settings(settings: &InstanceSettingsRow) {
    let Some(kv) = app_cache_kv() else {
        return;
    };
    let Ok(body) = serde_json::to_string(settings) else {
        return;
    };
    let Ok(putter) = kv.put(INSTANCE_SETTINGS_KV_KEY, body) else {
        return;
    };
    let _ = putter
        .expiration_ttl(INSTANCE_SETTINGS_TTL_SECS)
        .execute()
        .await;
}

async fn load_instance_settings_row(db: &D1Database) -> Result<Option<InstanceSettingsRow>> {
    if let Some(settings) = instance_settings_from_l1() {
        return Ok(Some(settings));
    }
    if let Some(settings) = kv_get_instance_settings().await {
        store_instance_settings_l1(settings.clone());
        return Ok(Some(settings));
    }

    let settings = db
        .prepare(
            "SELECT domain, title, description
             FROM instance_settings
             WHERE id = 1
             LIMIT 1",
        )
        .first::<InstanceSettingsRow>(None)
        .await?;
    if let Some(settings) = settings.as_ref() {
        store_instance_settings_l1(settings.clone());
        kv_put_instance_settings(settings).await;
    }
    Ok(settings)
}

pub(crate) async fn load_instance_summary(
    db: &D1Database,
    config: AppConfig,
) -> Result<InstanceSummary> {
    let build = build_metadata();
    let settings = load_instance_settings_row(db).await?;

    let (domain, title, description) = match settings {
        Some(settings) => (settings.domain, settings.title, settings.description),
        None => (
            config.instance_domain,
            config.instance_name,
            config.instance_description,
        ),
    };

    Ok(InstanceSummary {
        domain: normalize_instance_domain(&domain),
        title,
        description,
        software: SoftwareInfo {
            name: build.service_name.to_owned(),
            version: build.version.to_owned(),
        },
        capabilities: InstanceCapabilities {
            federation: true,
            local_timeline: true,
            media_uploads: true,
        },
    })
}

/// Local authors with a status in the last `days` days. One seek per author;
/// `COUNT(DISTINCT account_id)` reads every status in the window.
async fn load_active_users(db: &D1Database, days: u32) -> Result<u64> {
    load_count(
        db,
        &format!(
            "SELECT COUNT(*) AS count
             FROM account_stats author
             WHERE author.statuses_count > 0
               AND EXISTS (
                 SELECT 1
                 FROM statuses s
                 WHERE s.account_id = author.account_id
                   AND s.created_at >= datetime('now', '-{days} days')
               )"
        ),
    )
    .await
}

pub(crate) async fn load_active_month_users(db: &D1Database) -> Result<u64> {
    load_active_users(db, 28).await
}

pub(crate) async fn load_active_halfyear_users(db: &D1Database) -> Result<u64> {
    load_active_users(db, 180).await
}

/// Kept by the triggers of migration 142: `COUNT(*)` reads every account.
pub(crate) async fn load_total_local_accounts(db: &D1Database) -> Result<u64> {
    load_count(
        db,
        "SELECT count FROM row_counts WHERE table_name = 'accounts'",
    )
    .await
}

pub(crate) async fn load_total_local_statuses(db: &D1Database) -> Result<u64> {
    load_count(
        db,
        "SELECT COALESCE(SUM(statuses_count), 0) AS count FROM account_stats",
    )
    .await
}

async fn load_count(db: &D1Database, sql: &str) -> Result<u64> {
    let row = db.prepare(sql).first::<CountRow>(None).await?;
    Ok(row.map(|value| value.count).unwrap_or(0))
}

const ACTIVITY_WEEKS: u32 = 12;

/// Local statuses, each with how many weeks before the week starting at ?1 it
/// was posted. Rounds up: only a time at or after ?1 is in week 0.
const STATUSES_BY_WEEK_SQL: &str = "SELECT CAST((strftime('%s', datetime(?1)) - strftime('%s', datetime(created_at)) + 604799) / 604800 AS INTEGER) AS week_offset,
                1 AS count
         FROM statuses
         WHERE datetime(created_at) >= datetime(?2)
           AND datetime(created_at) < datetime(?3)";

/// Kept by the triggers of migration 143, one row per week.
const SIGNUPS_BY_WEEK_SQL: &str =
    "SELECT CAST((julianday(date(?1)) - julianday(week)) / 7 AS INTEGER) AS week_offset, count
         FROM account_signup_weeks
         WHERE week >= date(?2)
           AND week < date(?3)";

/// One row, one column per week. `GROUP BY` would read every row a second time
/// from its sorter.
fn totals_by_week_sql(rows_sql: &str) -> String {
    let weeks = (0..ACTIVITY_WEEKS)
        .map(|week| format!("COALESCE(SUM((week_offset = {week}) * count), 0)"))
        .collect::<Vec<_>>()
        .join(", ");
    format!("SELECT json_array({weeks}) AS counts_json FROM ({rows_sql})")
}

async fn count_by_week_offset(
    db: &D1Database,
    rows_sql: &str,
    week_floor_rfc3339: &str,
    range_start: &str,
    range_end: &str,
) -> Result<HashMap<u32, u64>> {
    let bindings = [
        D1Type::Text(week_floor_rfc3339),
        D1Type::Text(range_start),
        D1Type::Text(range_end),
    ];
    let row = db
        .prepare(totals_by_week_sql(rows_sql))
        .bind_refs(bindings.iter())?
        .first::<WeekCountsRow>(None)
        .await?;
    let counts: Vec<u64> = match row {
        Some(row) => serde_json::from_str(&row.counts_json)?,
        None => Vec::new(),
    };
    Ok((0..).zip(counts).collect())
}

pub(crate) async fn count_local_statuses_by_week_offset(
    db: &D1Database,
    week_floor_rfc3339: &str,
    range_start: &str,
    range_end: &str,
) -> Result<HashMap<u32, u64>> {
    count_by_week_offset(
        db,
        STATUSES_BY_WEEK_SQL,
        week_floor_rfc3339,
        range_start,
        range_end,
    )
    .await
}

pub(crate) async fn count_accounts_created_by_week_offset(
    db: &D1Database,
    week_floor_rfc3339: &str,
    range_start: &str,
    range_end: &str,
) -> Result<HashMap<u32, u64>> {
    count_by_week_offset(
        db,
        SIGNUPS_BY_WEEK_SQL,
        week_floor_rfc3339,
        range_start,
        range_end,
    )
    .await
}

pub(crate) async fn load_known_peer_domains(
    db: &D1Database,
    config: &AppConfig,
) -> Result<Vec<String>> {
    let mut peers = BTreeSet::new();

    for value in db
        .prepare(
            "SELECT DISTINCT domain
             FROM remote_actors
             WHERE domain IS NOT NULL
               AND trim(domain) != ''",
        )
        .all()
        .await
        .and_then(|__d1| d1_results::<serde_json::Value>(&__d1))?
    {
        if let Some(domain) = value.get("domain").and_then(serde_json::Value::as_str) {
            let domain = domain.trim().trim_end_matches('.').to_ascii_lowercase();
            if !domain.is_empty() && domain != instance_host(config) {
                peers.insert(domain);
            }
        }
    }

    for (sql, field) in [
        (
            "SELECT DISTINCT target_actor_uri AS actor_uri
             FROM follows
             WHERE target_actor_uri IS NOT NULL
               AND trim(target_actor_uri) != ''",
            "actor_uri",
        ),
        (
            "SELECT DISTINCT actor_uri
             FROM followers
             WHERE actor_uri IS NOT NULL
               AND trim(actor_uri) != ''",
            "actor_uri",
        ),
    ] {
        for value in db
            .prepare(sql)
            .all()
            .await
            .and_then(|__d1| d1_results::<serde_json::Value>(&__d1))?
        {
            if let Some(uri) = value.get(field).and_then(serde_json::Value::as_str)
                && let Some(peer) = peer_authority_from_uri(config, uri)
            {
                peers.insert(peer);
            }
        }
    }

    Ok(peers.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_settings_kv_key_is_versioned() {
        assert_eq!(INSTANCE_SETTINGS_KV_KEY, "instance_settings:v1");
    }

    #[test]
    fn instance_settings_ttl_covers_several_hours() {
        assert_eq!(INSTANCE_SETTINGS_TTL_SECS, 21_600);
    }

    #[test]
    fn instance_settings_row_round_trips_json() {
        let settings = InstanceSettingsRow {
            domain: "fedi.example".to_owned(),
            title: "Example".to_owned(),
            description: "hello".to_owned(),
        };
        let encoded = serde_json::to_string(&settings).expect("encode");
        let decoded: InstanceSettingsRow = serde_json::from_str(&encoded).expect("decode");
        assert_eq!(decoded, settings);
    }

    #[test]
    fn instance_settings_l1_round_trips() {
        INSTANCE_SETTINGS_L1.with(|slot| *slot.borrow_mut() = None);
        assert!(instance_settings_from_l1().is_none());
        let settings = InstanceSettingsRow {
            domain: "fedi.example".to_owned(),
            title: "Example".to_owned(),
            description: "hello".to_owned(),
        };
        store_instance_settings_l1(settings.clone());
        assert_eq!(instance_settings_from_l1(), Some(settings));
        INSTANCE_SETTINGS_L1.with(|slot| *slot.borrow_mut() = None);
    }
}
