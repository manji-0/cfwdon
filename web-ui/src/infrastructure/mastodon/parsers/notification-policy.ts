import * as v from "valibot";
import type { NotificationPolicy } from "@/domain/settings/notification-policy";

const PolicyAction = v.picklist(["accept", "filter", "drop"]);

export const parseNotificationPolicy = v.pipe(
  v.object({
    for_not_following: PolicyAction,
    for_not_followers: PolicyAction,
    for_new_accounts: PolicyAction,
    for_private_mentions: PolicyAction,
    for_limited_accounts: PolicyAction,
  }),
  v.transform(
    (value): NotificationPolicy => ({
      forNotFollowing: value.for_not_following,
      forNotFollowers: value.for_not_followers,
      forNewAccounts: value.for_new_accounts,
      forPrivateMentions: value.for_private_mentions,
      forLimitedAccounts: value.for_limited_accounts,
    }),
  ),
);
