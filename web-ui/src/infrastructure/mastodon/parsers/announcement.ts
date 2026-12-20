import type { Announcement } from "@/domain/announcements/announcement";
import * as v from "valibot";
import { NonEmptyString, maybeNull } from "@/infrastructure/mastodon/parsers/definitions";

const UnknownList = v.optional(v.array(v.unknown()));

export const parseAnnouncement = v.pipe(
  v.object({
    id: NonEmptyString,
    content: v.string(),
    read: v.optional(v.boolean()),
    published_at: maybeNull(v.string()),
    updated_at: maybeNull(v.string()),
    starts_at: maybeNull(v.string()),
    ends_at: maybeNull(v.string()),
    all_day: v.optional(v.boolean()),
    mentions: UnknownList,
    statuses: UnknownList,
    tags: UnknownList,
    emojis: UnknownList,
    reactions: UnknownList,
  }),
  v.transform(
    (value): Announcement => ({
      id: value.id,
      content: value.content,
      read: value.read ?? false,
      publishedAt: value.published_at ?? null,
    }),
  ),
);

export const parseAnnouncementList = v.array(parseAnnouncement);
