#!/usr/bin/env python3
"""Fill an empty D1 SQLite file for search.mjs: migrations, then synthetic rows.

usage: dataset.py <file.sqlite> <shape>

`prod` has the row counts and skew of the fedi.manji.app database (aggregate
counts taken 2026-12-22, no content). `wide` is 10x the accounts and local
statuses, with 600 follows and 2000 jobs waiting. `local` follows 8 of 60
local authors with long histories. `sparse` follows one quiet actor among a busy
federation. Rows derive from a fixed seed; only their timestamps follow the clock.
"""
import random
import sqlite3
import sys
from datetime import datetime, timedelta, timezone
from pathlib import Path

MIGRATIONS = Path(__file__).resolve().parents[2] / "migrations"
# The search starts from the schema before its own result (migration 142).
LAST_MIGRATION = "141"
SHAPES = {
    "prod": dict(accounts=4304, pending=1780, discoverable=2, statuses=321, authors=4,
                 actors=276, remote=14424, follows=11, followed_share=0.96, jobs=27055, tags=337, local_follows=0),
    "wide": dict(accounts=43040, pending=1780, discoverable=400, statuses=20000, authors=600,
                 actors=3000, remote=40000, follows=300, followed_share=0.6, backlog=2000, jobs=27055, tags=5000, local_follows=300),
    "local": dict(accounts=2000, pending=5, discoverable=20, statuses=30000, authors=60,
                  actors=300, remote=3000, follows=5, followed_share=0.5, jobs=500, tags=300, local_follows=8),
    "sparse": dict(accounts=300, pending=5, discoverable=20, statuses=50, authors=3,
                   actors=500, remote=30000, follows=1, followed_share=0.0001, jobs=500, tags=300, local_follows=2),
}
NOW = datetime.now(timezone.utc).replace(microsecond=0)


def iso(seconds_ago: float) -> str:
    return (NOW - timedelta(seconds=seconds_ago)).strftime("%Y-%m-%dT%H:%M:%SZ")


def main() -> None:
    path, shape = sys.argv[1], SHAPES[sys.argv[2]]
    rng = random.Random(7)
    db = sqlite3.connect(path)
    db.execute("PRAGMA foreign_keys = OFF")
    for file in sorted(MIGRATIONS.glob("*.sql")):
        if file.name[:3] <= LAST_MIGRATION:
            db.executescript(file.read_text())
    day = 86400

    accounts = [f"{10**17 + n}" for n in range(shape["accounts"])]
    db.executemany(
        "INSERT INTO accounts (id, username, access_email, display_name, discoverable, created_at)"
        " VALUES (?, ?, ?, '', ?, ?)",
        [(a, f"User{n}" if n % 50 == 0 else f"user{n}", f"u{n}@example.com",
          int(n < shape["discoverable"]), iso(rng.uniform(0, 100 * day)))
         for n, a in enumerate(accounts)])
    db.executemany("INSERT INTO pending_account_approvals (account_id) VALUES (?)",
                   [(a,) for a in accounts[-shape["pending"]:]])

    ages = sorted((rng.uniform(0, 200 * day) for _ in range(shape["statuses"])), reverse=True)
    db.executemany(
        "INSERT INTO statuses (id, account_id, ap_id, content_html, visibility, created_at, updated_at)"
        " VALUES (?, ?, ?, '<p>x</p>', ?, ?, ?)",
        [(f"{2 * 10**17 + n}", accounts[0 if n % 3 else rng.randrange(shape["authors"])],
          f"https://localhost/s/{n}", rng.choice(["public"] * 8 + ["unlisted", "private"]),
          iso(age), iso(age)) for n, age in enumerate(ages)])

    actors = [f"https://r{n % 97}.example/users/a{n}" for n in range(shape["actors"])]
    db.executemany(
        "INSERT INTO remote_actors (actor_uri, username, domain, inbox_uri, public_key_id, public_key_pem)"
        " VALUES (?, ?, ?, ?, ?, 'x')",
        [(a, f"A{n}" if n % 9 == 0 else f"a{n}", f"r{n % 97}.example", f"{a}/inbox", f"{a}#k")
         for n, a in enumerate(actors)])
    followed = actors[: shape["follows"]]
    db.executemany(
        "INSERT INTO follows (id, follower_account_id, target_actor_uri, state) VALUES (?, ?, ?, 'accepted')",
        [(f"f{n}", accounts[0], a) for n, a in enumerate(followed)])
    db.executemany(
        "INSERT INTO follows (id, follower_account_id, target_actor_uri, target_account_id, state)"
        " VALUES (?, ?, ?, ?, 'accepted')",
        [(f"l{n}", accounts[0], f"https://localhost/users/{a}", a)
         for n, a in enumerate(accounts[1 : 1 + shape["local_follows"]])])
    # A few prolific followed actors write most of the followed share (Zipf).
    weights = [1 / (n + 1) for n in range(len(followed))]
    rows, tags = [], []
    remote_ages = sorted((rng.uniform(0, 60 * day) for _ in range(shape["remote"])), reverse=True)
    for n, age in enumerate(remote_ages):
        actor = (rng.choices(followed, weights)[0] if rng.random() < shape["followed_share"]
                 else rng.choice(actors[shape["follows"]:]))
        uri = f"{actor}/statuses/{n}"
        visibility = rng.choices(["public", "unlisted", "private"], [73, 14, 13])[0]
        reply = rows[rng.randrange(len(rows))][2] if rows and rng.random() < 0.1 else None
        # Whole-second timestamps with ties, as remote servers send them.
        rows.append((f"{3 * 10**17 + n * 7919 % shape['remote']:018d}", actor, uri, uri, reply,
                     visibility, iso(age - age % 30)))
        if len(tags) < shape["tags"] and n % 40 == 0:
            tags.append((rows[-1][0], f"tag{rng.randrange(40)}", actor, rows[-1][6]))
    db.executemany(
        "INSERT INTO remote_statuses (id, actor_uri, object_uri, url, in_reply_to_uri, content_html,"
        " visibility, published_at, raw_object_json) VALUES (?, ?, ?, ?, ?, '<p>x</p>', ?, ?, '{}')", rows)
    db.executemany("INSERT INTO remote_status_hashtags (status_id, tag, actor_uri, published_at)"
                   " VALUES (?, ?, ?, ?)", tags)
    db.executemany(
        "INSERT INTO background_jobs (id, job_type, payload_json, status, next_run_at, created_at, updated_at)"
        " VALUES (?, ?, ?, ?, ?, ?, ?)",
        [(f"j{n}", "card_unfurl" if n % 2 else "remote_status_notify", f'{{"id":{n}}}',
          "pending" if n < shape.get("backlog", 5) else "failed" if n < shape.get("backlog", 5) + 35 else "completed", *[iso(n * 60)] * 3)
         for n in range(shape["jobs"])])
    db.commit()
    db.close()


main()
