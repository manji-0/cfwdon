import type { FollowedTag } from "@/domain/tags/followed-tag";
import * as v from "valibot";
import { NonEmptyString, maybeNull } from "@/infrastructure/mastodon/parsers/definitions";

const TagHistoryApi = v.object({
  day: v.string(),
  uses: v.string(),
  accounts: v.string(),
});

export const parseFollowedTag = v.pipe(
  v.object({
    id: NonEmptyString,
    name: NonEmptyString,
    url: v.string(),
    following: maybeNull(v.boolean()),
    history: v.optional(v.array(TagHistoryApi)),
  }),
  v.transform(
    (value): FollowedTag => ({
      id: value.id,
      name: value.name,
      url: value.url,
      following: value.following ?? true,
      history: value.history ?? [],
    }),
  ),
);

export const parseFollowedTagList = v.array(parseFollowedTag);
