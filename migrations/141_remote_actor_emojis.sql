-- Custom emojis used in a remote actor's display name and summary, as a
-- `{shortcode: CustomEmoji}` JSON map, so embedded accounts can render them.
ALTER TABLE remote_actors
    ADD COLUMN emojis_json TEXT NOT NULL DEFAULT '{}';
