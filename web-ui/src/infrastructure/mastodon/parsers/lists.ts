import * as v from "valibot";
import type { AccountList } from "@/domain/lists/list";
import { ListRepliesPolicy } from "@/domain/lists/replies-policy";
import { NonEmptyString } from "@/infrastructure/mastodon/parsers/definitions";

export const parseAccountList = v.pipe(
  v.object({
    id: NonEmptyString,
    title: v.string(),
    replies_policy: v.string(),
    exclusive: v.boolean(),
  }),
  v.transform(
    (value): AccountList => ({
      id: value.id,
      title: value.title,
      repliesPolicy: ListRepliesPolicy.fromApi(value.replies_policy),
      exclusive: value.exclusive,
    }),
  ),
);

export const parseAccountListCollection = v.array(parseAccountList);
