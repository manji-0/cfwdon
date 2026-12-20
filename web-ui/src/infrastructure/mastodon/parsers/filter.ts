import type { KeywordFilter } from "@/domain/filters/filter";
import * as v from "valibot";
import { NonEmptyString, maybeNull } from "@/infrastructure/mastodon/parsers/definitions";

const KeywordApi = v.object({
  id: NonEmptyString,
  keyword: v.string(),
  whole_word: v.boolean(),
});

export const parseKeywordFilter = v.pipe(
  v.object({
    id: NonEmptyString,
    title: v.string(),
    context: v.array(v.string()),
    expires_at: maybeNull(v.string()),
    filter_action: v.string(),
    keywords: v.optional(v.array(KeywordApi)),
    statuses: v.optional(v.array(v.unknown())),
  }),
  v.transform(
    (value): KeywordFilter => ({
      id: value.id,
      title: value.title,
      context: value.context,
      expiresAt: value.expires_at ?? null,
      filterAction: value.filter_action,
      keywords: (value.keywords ?? []).map((keyword) => ({
        id: keyword.id,
        keyword: keyword.keyword,
        wholeWord: keyword.whole_word,
      })),
    }),
  ),
);

export const parseKeywordFilterList = v.array(parseKeywordFilter);
