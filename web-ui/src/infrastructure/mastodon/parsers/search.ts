import * as v from "valibot";
import type { HashtagRef, SearchResults } from "@/domain/search/search";
import { parseAccountProfile } from "@/infrastructure/mastodon/parsers/account";
import { NonEmptyString } from "@/infrastructure/mastodon/parsers/definitions";
import { parseStatusList } from "@/infrastructure/mastodon/parsers/status";

const parseHashtagRef = v.pipe(
  v.object({
    id: v.optional(v.string()),
    name: NonEmptyString,
    url: v.string(),
  }),
  v.transform(
    (value): HashtagRef => ({
      id: value.id || value.name,
      name: value.name,
      url: value.url,
    }),
  ),
);

export const parseSearchResults = v.pipe(
  v.object({
    accounts: v.optional(v.array(parseAccountProfile)),
    statuses: v.optional(parseStatusList),
    hashtags: v.optional(v.array(parseHashtagRef)),
  }),
  v.transform(
    (value): SearchResults => ({
      accounts: value.accounts ?? [],
      statuses: value.statuses ?? [],
      hashtags: value.hashtags ?? [],
    }),
  ),
);
