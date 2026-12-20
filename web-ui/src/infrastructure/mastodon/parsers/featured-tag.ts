import type { FeaturedTag } from "@/domain/tags/featured-tag";
import * as v from "valibot";
import { NonEmptyString, maybeNull } from "@/infrastructure/mastodon/parsers/definitions";

export const parseFeaturedTag = v.pipe(
  v.object({
    id: NonEmptyString,
    name: NonEmptyString,
    url: v.optional(v.string()),
    statuses_count: v.optional(v.union([v.number(), v.string()])),
    last_status_at: maybeNull(v.string()),
  }),
  v.transform((value): FeaturedTag => {
    const count =
      typeof value.statuses_count === "string"
        ? Number.parseInt(value.statuses_count, 10)
        : (value.statuses_count ?? 0);
    return {
      id: value.id,
      name: value.name,
      statusesCount: Number.isFinite(count) ? count : 0,
      lastStatusAt: value.last_status_at ?? null,
    };
  }),
);

export const parseFeaturedTagList = v.array(parseFeaturedTag);

export const parseFeaturedTagSuggestion = v.pipe(
  v.object({
    name: NonEmptyString,
    id: v.optional(v.string()),
    url: v.optional(v.string()),
    history: v.optional(v.array(v.unknown())),
    following: maybeNull(v.boolean()),
  }),
  v.transform(
    (value): FeaturedTag => ({
      id: value.id ?? value.name,
      name: value.name,
      statusesCount: 0,
      lastStatusAt: null,
    }),
  ),
);

export const parseFeaturedTagSuggestionList = v.array(parseFeaturedTagSuggestion);
