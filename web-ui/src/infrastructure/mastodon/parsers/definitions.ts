import * as v from "valibot";

/** A non-empty string, such as an id or a username. */
export const NonEmptyString = v.pipe(v.string(), v.minLength(1));

/** A key that may be absent or `null`. */
export const maybeNull = <const S extends v.GenericSchema>(schema: S) =>
  v.optional(v.nullable(schema));

/** Shared Mastodon API shapes. */
export const VisibilityApi = v.picklist(["public", "unlisted", "private", "direct"]);

export const ProfileFieldApi = v.object({
  name: v.string(),
  value: v.string(),
  verified_at: maybeNull(v.string()),
});

export const CustomEmojiApi = v.object({
  shortcode: NonEmptyString,
  url: v.string(),
  static_url: v.optional(v.string()),
});

export const AccountRefApi = v.object({
  id: NonEmptyString,
  username: NonEmptyString,
  acct: NonEmptyString,
  display_name: v.string(),
  avatar: v.string(),
  emojis: v.optional(v.array(CustomEmojiApi)),
});

export const AccountProfileApi = v.object({
  id: NonEmptyString,
  username: NonEmptyString,
  acct: NonEmptyString,
  display_name: v.string(),
  avatar: v.string(),
  header: v.string(),
  note: v.string(),
  followers_count: v.number(),
  following_count: v.number(),
  statuses_count: v.number(),
  locked: v.boolean(),
  bot: v.optional(v.boolean()),
  discoverable: v.optional(v.boolean()),
  fields: v.optional(v.array(ProfileFieldApi)),
  emojis: v.optional(v.array(CustomEmojiApi)),
});

export const AccountCredentialsApi = v.object({
  id: NonEmptyString,
  display_name: v.string(),
  note: v.string(),
  avatar: v.string(),
  header: v.optional(v.string()),
  username: NonEmptyString,
  acct: NonEmptyString,
  locked: v.optional(v.boolean()),
  bot: v.optional(v.boolean()),
  discoverable: v.optional(v.boolean()),
  fields: v.optional(v.array(ProfileFieldApi)),
  source: v.object({
    note: v.optional(v.string()),
    privacy: v.string(),
    sensitive: v.boolean(),
    language: v.nullable(v.string()),
    quote_policy: v.string(),
  }),
});

export const AccountSummaryApi = v.object({
  id: NonEmptyString,
  username: NonEmptyString,
  display_name: v.string(),
  acct: NonEmptyString,
  avatar: v.string(),
  instance_name: NonEmptyString,
});

export const MediaAttachmentApi = v.object({
  id: v.string(),
  type: v.string(),
  url: v.string(),
  preview_url: v.optional(v.string()),
  description: maybeNull(v.string()),
});

export const PreviewCardApi = v.object({
  url: v.string(),
  title: v.string(),
  description: v.string(),
  type: v.string(),
  provider_name: v.string(),
  provider_url: v.string(),
  image: maybeNull(v.string()),
  blurhash: maybeNull(v.string()),
});

export const PollApi = v.object({
  id: NonEmptyString,
  expires_at: maybeNull(v.string()),
  expired: v.boolean(),
  multiple: v.boolean(),
  votes_count: v.number(),
  voters_count: maybeNull(v.number()),
  voted: v.optional(v.boolean()),
  own_votes: v.optional(v.array(v.number())),
  options: v.array(
    v.object({
      title: v.string(),
      votes_count: maybeNull(v.number()),
    }),
  ),
});

export const RelationshipApi = v.object({
  id: NonEmptyString,
  following: v.boolean(),
  followed_by: v.boolean(),
  blocking: v.boolean(),
  muting: v.boolean(),
  requested: v.boolean(),
  requested_by: v.boolean(),
  showing_reblogs: v.optional(v.boolean()),
  notifying: v.optional(v.boolean()),
});

type CustomEmojiPayload = v.InferOutput<typeof CustomEmojiApi>;

export type StatusPayload = {
  id: string;
  created_at: string;
  content: string;
  spoiler_text?: string;
  sensitive?: boolean;
  visibility: v.InferOutput<typeof VisibilityApi>;
  in_reply_to_id?: string | null;
  replies_count?: number;
  reblogs_count?: number;
  favourites_count?: number;
  favourited?: boolean;
  reblogged?: boolean;
  bookmarked?: boolean;
  muted?: boolean;
  account: v.InferOutput<typeof AccountRefApi>;
  media_attachments?: Array<v.InferOutput<typeof MediaAttachmentApi>>;
  card?: v.InferOutput<typeof PreviewCardApi> | null;
  poll?: v.InferOutput<typeof PollApi> | null;
  pinned?: boolean;
  edited_at?: string | null;
  quote?: { state: string; quoted_status?: StatusPayload | null } | null;
  reblog?: StatusPayload | null;
  emojis?: Array<CustomEmojiPayload>;
};

/** A status as the API sends it; `reblog` and `quote.quoted_status` nest a whole status. */
export const StatusPayloadApi: v.GenericSchema<unknown, StatusPayload> = v.object({
  id: NonEmptyString,
  created_at: v.string(),
  content: v.string(),
  spoiler_text: v.optional(v.string()),
  sensitive: v.optional(v.boolean()),
  visibility: VisibilityApi,
  in_reply_to_id: maybeNull(v.string()),
  replies_count: v.optional(v.number()),
  reblogs_count: v.optional(v.number()),
  favourites_count: v.optional(v.number()),
  favourited: v.optional(v.boolean()),
  reblogged: v.optional(v.boolean()),
  bookmarked: v.optional(v.boolean()),
  muted: v.optional(v.boolean()),
  account: AccountRefApi,
  media_attachments: v.optional(v.array(MediaAttachmentApi)),
  card: maybeNull(PreviewCardApi),
  poll: maybeNull(PollApi),
  pinned: v.optional(v.boolean()),
  edited_at: maybeNull(v.string()),
  quote: maybeNull(
    v.object({
      state: v.string(),
      quoted_status: maybeNull(v.lazy(() => StatusPayloadApi)),
    }),
  ),
  reblog: maybeNull(v.lazy(() => StatusPayloadApi)),
  emojis: v.optional(v.array(CustomEmojiApi)),
});
