//! Candidate-id queries backing the home timeline.
//!
//! The queries are assembled per request rather than kept as constants so the
//! pagination cursor can appear as a plain range constraint. Expressing it as
//! `?n IS NULL OR ts < ?n` reads well but costs a full scan: SQLite cannot use a
//! disjunction as an index range constraint, so every page started at the newest
//! row and discarded everything above the cursor, making deep pages progressively
//! slower. Emitting the bound only when it exists lets the index seek straight to
//! it.
//!
//! Followed remote actors are the exception to a single ordered range. A join of
//! every actor ordered by time reads each one's whole history before `LIMIT`.
//! That branch walks instead: one seek for each actor's first row, then one seek
//! per row taken. `scripts/query_search` compares the options; for local authors
//! the join reads fewer rows.
use crate::timelines::{
    ResolvedTimelineCursor, ResolvedTimelineCursorSlots, append_resolved_timeline_cursor_bindings,
    seekable_resolved_timeline_cursor_predicates,
};
use worker::d1::D1Type;

/// One `UNION` arm of a candidate query.
enum CandidateBranch {
    /// A single ordered range.
    Range {
        source: &'static str,
        /// `FROM` and the branch's own `WHERE` conditions, cursor bounds excluded.
        from_and_where: &'static str,
        timestamp_column: &'static str,
        id_column: &'static str,
    },
    /// The statuses of every followed author, merged newest first.
    FollowedWalk {
        source: &'static str,
        table: &'static str,
        author_column: &'static str,
        /// The `follows` column that names the author.
        target_column: &'static str,
        timestamp_column: &'static str,
    },
}

const LOCAL_OWN_STATUSES: CandidateBranch = CandidateBranch::Range {
    source: "local",
    from_and_where: "FROM statuses s
                    WHERE s.account_id = ?1",
    timestamp_column: "s.created_at",
    id_column: "s.id",
};

const LOCAL_FOLLOWED_ACCOUNTS: CandidateBranch = CandidateBranch::Range {
    source: "local",
    from_and_where: "FROM follows f
                    JOIN statuses s
                      ON s.account_id = f.target_account_id
                    WHERE f.follower_account_id = ?1
                      AND f.state = 'accepted'
                      AND s.visibility IN ('public', 'unlisted', 'private')",
    timestamp_column: "s.created_at",
    id_column: "s.id",
};

const LOCAL_FOLLOWED_TAGS: CandidateBranch = CandidateBranch::Range {
    source: "local",
    from_and_where: "FROM followed_tags ft
                    JOIN status_hashtags h
                      ON h.tag = ft.tag_name
                    JOIN statuses s
                      ON s.id = h.status_id
                    WHERE ft.account_id = ?1
                      AND s.visibility = 'public'",
    timestamp_column: "s.created_at",
    id_column: "s.id",
};

const REMOTE_FOLLOWED_ACCOUNTS: CandidateBranch = CandidateBranch::FollowedWalk {
    source: "remote",
    table: "remote_statuses",
    author_column: "actor_uri",
    target_column: "target_actor_uri",
    timestamp_column: "published_at",
};

const REMOTE_FOLLOWED_TAGS: CandidateBranch = CandidateBranch::Range {
    source: "remote",
    from_and_where: "FROM followed_tags ft
                    JOIN remote_status_hashtags h
                      ON h.tag = ft.tag_name
                    JOIN remote_statuses rs
                      ON rs.id = h.status_id
                    WHERE ft.account_id = ?1
                      AND rs.visibility = 'public'",
    timestamp_column: "rs.published_at",
    id_column: "rs.id",
};

/// Which statuses a candidate query draws from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HomeTimelineCandidateSource {
    Local,
    Remote,
}

impl HomeTimelineCandidateSource {
    fn branches(self, include_followed_tags: bool) -> &'static [CandidateBranch] {
        match (self, include_followed_tags) {
            (Self::Local, false) => &[LOCAL_OWN_STATUSES, LOCAL_FOLLOWED_ACCOUNTS],
            (Self::Local, true) => &[
                LOCAL_OWN_STATUSES,
                LOCAL_FOLLOWED_ACCOUNTS,
                LOCAL_FOLLOWED_TAGS,
            ],
            (Self::Remote, false) => &[REMOTE_FOLLOWED_ACCOUNTS],
            (Self::Remote, true) => &[REMOTE_FOLLOWED_ACCOUNTS, REMOTE_FOLLOWED_TAGS],
        }
    }
}

/// A candidate query with its bindings, which vary with the cursor.
pub(crate) struct HomeTimelineCandidateQuery<'a> {
    pub(crate) sql: String,
    pub(crate) bindings: Vec<D1Type<'a>>,
}

/// Bind slots assigned to whichever cursor bounds are present.
type CursorSlots = ResolvedTimelineCursorSlots;

/// Builds the candidate query for one source.
///
/// `limit` caps each branch and the merged result; see
/// [`super::merge_home_timeline_candidate_rows`] for why one cap covers both.
pub(crate) fn home_timeline_candidate_query<'a>(
    viewer_account_id: &'a str,
    cursor: &'a ResolvedTimelineCursor,
    limit: u32,
    source: HomeTimelineCandidateSource,
    include_followed_tags: bool,
) -> HomeTimelineCandidateQuery<'a> {
    let dir = cursor.order_direction();
    // `?1` is always the viewer; cursor bounds and then the limit follow.
    let mut bindings = vec![D1Type::Text(viewer_account_id)];
    let slots = append_resolved_timeline_cursor_bindings(&mut bindings, cursor);
    bindings.push(D1Type::Integer(limit as i32));
    let limit_slot = bindings.len();

    // Only a followed tag can repeat a status of another branch. Without tags
    // the branches are disjoint, and `UNION ALL` skips the deduplicating sort.
    let union = if include_followed_tags {
        "UNION"
    } else {
        "UNION ALL"
    };
    let branches = source
        .branches(include_followed_tags)
        .iter()
        .map(|branch| branch_sql(branch, &slots, limit_slot, dir))
        .collect::<Vec<_>>()
        .join(&format!("\n\n                {union}\n\n                "));

    let sql = format!(
        "SELECT source, status_id, timestamp
             FROM (
                {branches}
             )
             ORDER BY timestamp {dir}, status_id {dir}
             LIMIT ?{limit_slot}"
    );

    HomeTimelineCandidateQuery { sql, bindings }
}

fn branch_sql(
    branch: &CandidateBranch,
    slots: &CursorSlots,
    limit_slot: usize,
    dir: &str,
) -> String {
    let (source, from_and_where, timestamp_column, id_column) = match branch {
        CandidateBranch::Range {
            source,
            from_and_where,
            timestamp_column,
            id_column,
        } => (source, from_and_where, timestamp_column, id_column),
        CandidateBranch::FollowedWalk { .. } => {
            return followed_walk_sql(branch, slots, limit_slot, dir);
        }
    };
    let cursor_predicates =
        seekable_resolved_timeline_cursor_predicates(timestamp_column, id_column, slots);

    format!(
        "SELECT source, status_id, timestamp
                FROM (
                    SELECT '{source}' AS source, {id_column} AS status_id, {timestamp_column} AS timestamp
                    {from_and_where}{cursor_predicates}
                    ORDER BY {timestamp_column} {dir}, {id_column} {dir}
                    LIMIT ?{limit_slot}
                )"
    )
}

/// Merges the followed authors' statuses with a recursive query whose queue
/// SQLite keeps in page order: it starts with each author's first row, and
/// taking a row queues that author's next one. It stops at `LIMIT`, after one
/// seek per author and one per row, whatever the length of their histories.
///
/// Every seek needs `(author, timestamp, id)` as an index. A step repeats only
/// the cursor bound it walks towards. The row it leaves is already past the
/// other one, and naming both would let SQLite seek by the wrong one.
fn followed_walk_sql(
    branch: &CandidateBranch,
    slots: &CursorSlots,
    limit_slot: usize,
    dir: &str,
) -> String {
    let CandidateBranch::FollowedWalk {
        source,
        table,
        author_column,
        target_column,
        timestamp_column,
    } = branch
    else {
        unreachable!("only followed branches walk");
    };
    let bounds = |slots: &CursorSlots| {
        seekable_resolved_timeline_cursor_predicates(
            &format!("next.{timestamp_column}"),
            "next.id",
            slots,
        )
    };
    let next_row = |author: &str, bounds: &str| {
        format!(
            "(
                            SELECT next.rowid
                            FROM {table} next
                            WHERE next.{author_column} = {author}
                              AND next.visibility IN ('public', 'unlisted', 'private'){bounds}
                            ORDER BY next.{timestamp_column} {dir}, next.id {dir}
                            LIMIT 1
                        )"
        )
    };
    let (past, ahead) = if dir == "ASC" {
        (
            ">",
            CursorSlots {
                min_timestamp: None,
                min_id: None,
                ..*slots
            },
        )
    } else {
        (
            "<",
            CursorSlots {
                max_timestamp: None,
                max_id: None,
                ..*slots
            },
        )
    };
    let first = next_row(&format!("f.{target_column}"), &bounds(slots));
    let following = next_row(
        "walk.author",
        &format!(
            "
               AND (next.{timestamp_column}, next.id) {past} (walk.timestamp, walk.status_id){}",
            bounds(&ahead)
        ),
    );

    format!(
        "SELECT source, status_id, timestamp
                FROM (
                    WITH RECURSIVE walk(timestamp, status_id, author) AS (
                        SELECT entry.{timestamp_column}, entry.id, entry.{author_column}
                        FROM follows f
                        CROSS JOIN {table} entry ON entry.rowid = {first}
                        WHERE f.follower_account_id = ?1
                          AND f.state = 'accepted'
                        UNION ALL
                        SELECT entry.{timestamp_column}, entry.id, entry.{author_column}
                        FROM walk
                        CROSS JOIN {table} entry ON entry.rowid = {following}
                        ORDER BY 1 {dir}, 2 {dir}
                        LIMIT ?{limit_slot}
                    )
                    SELECT '{source}' AS source, status_id, timestamp
                    FROM walk
                )"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timelines::ResolvedTimelineCursor;

    fn empty_cursor() -> ResolvedTimelineCursor {
        ResolvedTimelineCursor {
            forward: false,
            max_timestamp: None,
            max_id: None,
            min_timestamp: None,
            min_id: None,
        }
    }

    fn max_cursor() -> ResolvedTimelineCursor {
        ResolvedTimelineCursor {
            forward: false,
            max_timestamp: Some("2026-01-02T00:00:00Z".to_owned()),
            max_id: Some("status-max".to_owned()),
            min_timestamp: None,
            min_id: None,
        }
    }

    fn both_cursor() -> ResolvedTimelineCursor {
        ResolvedTimelineCursor {
            forward: false,
            max_timestamp: Some("2026-01-02T00:00:00Z".to_owned()),
            max_id: Some("status-max".to_owned()),
            min_timestamp: Some("2026-01-01T00:00:00Z".to_owned()),
            min_id: Some("status-min".to_owned()),
        }
    }

    #[test]
    fn open_cursor_query_binds_only_viewer_and_limit() {
        let cursor = empty_cursor();
        let query = home_timeline_candidate_query(
            "viewer",
            &cursor,
            20,
            HomeTimelineCandidateSource::Local,
            false,
        );

        assert_eq!(query.bindings.len(), 2);
        assert!(matches!(query.bindings[0], D1Type::Text("viewer")));
        assert!(matches!(query.bindings[1], D1Type::Integer(20)));
        // No bound to seek to, so no cursor predicate should be emitted.
        assert!(!query.sql.contains("<= ?"));
        assert!(!query.sql.contains(">= ?"));
        assert!(query.sql.contains("LIMIT ?2"));
    }

    #[test]
    fn max_cursor_query_emits_a_seekable_upper_bound() {
        let cursor = max_cursor();
        let query = home_timeline_candidate_query(
            "viewer",
            &cursor,
            20,
            HomeTimelineCandidateSource::Local,
            false,
        );

        assert_eq!(query.bindings.len(), 4);
        assert!(matches!(query.bindings[0], D1Type::Text("viewer")));
        assert!(matches!(
            query.bindings[1],
            D1Type::Text("2026-01-02T00:00:00Z")
        ));
        assert!(matches!(query.bindings[2], D1Type::Text("status-max")));
        assert!(matches!(query.bindings[3], D1Type::Integer(20)));
        // The bare comparison is what the index can seek on.
        assert!(query.sql.contains("s.created_at <= ?2"));
        assert!(query.sql.contains("(s.created_at < ?2 OR s.id < ?3)"));
        // The old form defeated the seek and must not come back.
        assert!(!query.sql.contains("IS NULL"));
        assert!(query.sql.contains("LIMIT ?4"));
    }

    #[test]
    fn both_cursor_bounds_get_distinct_slots() {
        let cursor = ResolvedTimelineCursor {
            forward: false,
            max_timestamp: Some("2026-01-02T00:00:00Z".to_owned()),
            max_id: Some("status-max".to_owned()),
            min_timestamp: Some("2026-01-01T00:00:00Z".to_owned()),
            min_id: Some("status-min".to_owned()),
        };
        let query = home_timeline_candidate_query(
            "viewer",
            &cursor,
            20,
            HomeTimelineCandidateSource::Remote,
            false,
        );

        assert_eq!(query.bindings.len(), 6);
        // Bounds constrain each actor's slice. The merge orders `rs`, but it
        // does not apply the cursor a second time.
        assert!(query.sql.contains("next.published_at <= ?2"));
        assert!(query.sql.contains("next.published_at >= ?4"));
        assert!(
            query
                .sql
                .contains("(next.published_at > ?4 OR next.id > ?5)")
        );
        assert!(!query.sql.contains("rs.published_at <= ?2"));
        assert!(query.sql.contains("LIMIT ?6"));
    }

    #[test]
    fn every_bind_slot_is_referenced_by_the_sql() {
        for include_followed_tags in [false, true] {
            for source in [
                HomeTimelineCandidateSource::Local,
                HomeTimelineCandidateSource::Remote,
            ] {
                for cursor in [empty_cursor(), max_cursor()] {
                    let query = home_timeline_candidate_query(
                        "viewer",
                        &cursor,
                        20,
                        source,
                        include_followed_tags,
                    );
                    for slot in 1..=query.bindings.len() {
                        assert!(
                            query.sql.contains(&format!("?{slot}")),
                            "slot ?{slot} is bound but never referenced: {}",
                            query.sql
                        );
                    }
                    // A slot past the end would mean a binding is missing.
                    let past_end = query.bindings.len() + 1;
                    assert!(!query.sql.contains(&format!("?{past_end}")));
                }
            }
        }
    }

    #[test]
    fn followed_tag_branches_are_only_added_when_requested() {
        let cursor = empty_cursor();
        let without = home_timeline_candidate_query(
            "viewer",
            &cursor,
            20,
            HomeTimelineCandidateSource::Local,
            false,
        );
        let with = home_timeline_candidate_query(
            "viewer",
            &cursor,
            20,
            HomeTimelineCandidateSource::Local,
            true,
        );

        assert!(!without.sql.contains("followed_tags"));
        assert!(with.sql.contains("followed_tags"));
        // A tag can repeat a followed author's status, so its query deduplicates.
        assert_eq!(without.sql.matches("UNION ALL").count(), 1);
        assert_eq!(with.sql.matches("UNION\n").count(), 2);
        assert!(!with.sql.contains("UNION ALL"));
    }

    #[test]
    fn each_branch_and_the_merge_share_the_limit_slot() {
        let cursor = empty_cursor();
        let query = home_timeline_candidate_query(
            "viewer",
            &cursor,
            20,
            HomeTimelineCandidateSource::Local,
            true,
        );

        // Three branches plus the outer merge.
        assert_eq!(query.sql.matches("LIMIT ?2").count(), 4);
    }

    #[test]
    fn followed_actors_are_walked_one_row_at_a_time() {
        let sql = home_timeline_candidate_query(
            "viewer",
            &empty_cursor(),
            20,
            HomeTimelineCandidateSource::Remote,
            false,
        )
        .sql;
        assert!(sql.contains("WHERE next.actor_uri = f.target_actor_uri"));
        assert!(sql.contains("WHERE next.actor_uri = walk.author"));
        assert!(sql.contains("next.id) < (walk.timestamp, walk.status_id)"));
        assert!(sql.contains("next.visibility IN ('public', 'unlisted', 'private')"));
        assert!(sql.contains("f.state = 'accepted'"));
        // The first row of each actor and each following one.
        assert_eq!(sql.matches("LIMIT 1\n").count(), 2);
    }

    #[test]
    fn a_walk_step_repeats_only_the_bound_ahead() {
        let forward = ResolvedTimelineCursor {
            forward: true,
            ..both_cursor()
        };
        for (cursor, past, ahead, behind) in [
            (both_cursor(), "<", ">= ?4", "<= ?2"),
            (forward, ">", "<= ?2", ">= ?4"),
        ] {
            let sql = home_timeline_candidate_query(
                "viewer",
                &cursor,
                20,
                HomeTimelineCandidateSource::Remote,
                false,
            )
            .sql;
            let step = &sql[sql.find("walk.author").expect("a step")..];
            assert!(step.contains(&format!("next.id) {past} (walk.timestamp, walk.status_id)")));
            assert!(step.contains(&format!("next.published_at {ahead}")));
            assert!(!step.contains(&format!("next.published_at {behind}")));
        }
    }

    #[test]
    fn remote_tag_union_and_local_branches_stay_single_ranges() {
        let cursor = empty_cursor();
        let remote = home_timeline_candidate_query(
            "viewer",
            &cursor,
            20,
            HomeTimelineCandidateSource::Remote,
            true,
        );
        let local = home_timeline_candidate_query(
            "viewer",
            &cursor,
            20,
            HomeTimelineCandidateSource::Local,
            true,
        );

        assert_eq!(remote.sql.matches("UNION\n").count(), 1);
        assert!(remote.sql.contains("remote_status_hashtags"));
        assert!(remote.sql.contains("ON rs.id = h.status_id"));
        assert!(remote.sql.contains("next.actor_uri = f.target_actor_uri"));
        // The walk, the tag branch, and the outer merge.
        assert_eq!(remote.sql.matches("LIMIT ?2").count(), 3);

        assert!(local.sql.contains("s.account_id = ?1"));
        assert!(local.sql.contains("s.account_id = f.target_account_id"));
    }

    /// `scripts/check_query_plans.py` runs this fixture. After a deliberate
    /// change to the SQL, copy the new text there.
    #[test]
    fn remote_page_matches_the_query_plan_fixture() {
        let cursor = max_cursor();
        let query = home_timeline_candidate_query(
            "viewer",
            &cursor,
            20,
            HomeTimelineCandidateSource::Remote,
            false,
        );
        let words = |sql: &str| sql.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(
            words(&query.sql),
            words(include_str!(
                "../../../../scripts/fixtures/home_remote_max_id.sql"
            ))
        );
    }
}
