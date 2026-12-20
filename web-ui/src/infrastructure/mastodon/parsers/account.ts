import type { AccountProfile, AccountRef } from "@/domain/account/account";
import type { AccountCredentials } from "@/domain/account/credentials";
import type { ProfileField } from "@/domain/account/profile-field";
import type { AccountSummary } from "@/domain/session/account";
import * as v from "valibot";
import {
  AccountCredentialsApi,
  AccountProfileApi,
  AccountRefApi,
  AccountSummaryApi,
} from "@/infrastructure/mastodon/parsers/definitions";
import { toCustomEmojis } from "@/infrastructure/mastodon/parsers/emoji";

const toProfileFields = (
  fields: ReadonlyArray<{ name: string; value: string; verified_at?: string | null }> | undefined,
): ReadonlyArray<ProfileField> =>
  (fields ?? []).map((field) => ({
    name: field.name,
    value: field.value,
    verifiedAt: field.verified_at ?? null,
  }));

export const parseAccountRef = v.pipe(
  AccountRefApi,
  v.transform((value): AccountRef => ({
    id: value.id,
    username: value.username,
    acct: value.acct,
    displayName: value.display_name,
    avatar: value.avatar,
    emojis: toCustomEmojis(value.emojis),
  })),
);

export const parseAccountRefList = v.array(parseAccountRef);

export const parseAccountProfile = v.pipe(
  AccountProfileApi,
  v.transform((value): AccountProfile => ({
    id: value.id,
    username: value.username,
    acct: value.acct,
    displayName: value.display_name,
    avatar: value.avatar,
    header: value.header,
    note: value.note,
    followersCount: value.followers_count,
    followingCount: value.following_count,
    statusesCount: value.statuses_count,
    locked: value.locked,
    bot: value.bot ?? false,
    discoverable: value.discoverable ?? true,
    fields: toProfileFields(value.fields),
    emojis: toCustomEmojis(value.emojis),
  })),
);

export const parseAccountProfileList = v.array(parseAccountProfile);

export const parseAccountCredentials = v.pipe(
  AccountCredentialsApi,
  v.transform((value): AccountCredentials => ({
    id: value.id,
    displayName: value.display_name,
    note: value.note,
    avatar: value.avatar,
    header: value.header ?? "",
    username: value.username,
    acct: value.acct,
    locked: value.locked ?? false,
    bot: value.bot ?? false,
    discoverable: value.discoverable ?? true,
    fields: toProfileFields(value.fields),
    source: {
      note: value.source.note ?? "",
      privacy: value.source.privacy,
      sensitive: value.source.sensitive,
      language: value.source.language,
      quotePolicy: value.source.quote_policy,
    },
  })),
);

export const parseAccountSummary = v.pipe(
  AccountSummaryApi,
  v.transform((value): AccountSummary => ({
    id: value.id,
    username: value.username,
    displayName: value.display_name,
    acct: value.acct,
    avatar: value.avatar,
    instanceName: value.instance_name,
  })),
);
