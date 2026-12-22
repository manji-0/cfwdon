SELECT source, status_id, timestamp
FROM ( SELECT source, status_id, timestamp
FROM ( WITH RECURSIVE walk(timestamp, status_id, author) AS ( SELECT entry.published_at, entry.id, entry.actor_uri
FROM follows f
CROSS JOIN remote_statuses entry ON entry.rowid = ( SELECT next.rowid
FROM remote_statuses next
WHERE next.actor_uri = f.target_actor_uri
AND next.visibility IN ('public', 'unlisted', 'private')
AND next.published_at <= ?2
AND (next.published_at < ?2 OR next.id < ?3)
ORDER BY next.published_at DESC, next.id DESC
LIMIT 1 )
WHERE f.follower_account_id = ?1
AND f.state = 'accepted'
UNION ALL SELECT entry.published_at, entry.id, entry.actor_uri
FROM walk
CROSS JOIN remote_statuses entry ON entry.rowid = ( SELECT next.rowid
FROM remote_statuses next
WHERE next.actor_uri = walk.author
AND next.visibility IN ('public', 'unlisted', 'private')
AND (next.published_at, next.id) < (walk.timestamp, walk.status_id)
ORDER BY next.published_at DESC, next.id DESC
LIMIT 1 )
ORDER BY 1 DESC, 2 DESC
LIMIT ?4 ) SELECT 'remote' AS source, status_id, timestamp
FROM walk ) )
ORDER BY timestamp DESC, status_id DESC
LIMIT ?4
