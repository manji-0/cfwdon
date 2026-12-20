import * as v from "valibot";
import { Conversation } from "@/domain/conversations/conversation";
import { parseAccountRef } from "@/infrastructure/mastodon/parsers/account";
import { NonEmptyString, maybeNull } from "@/infrastructure/mastodon/parsers/definitions";
import { parseStatus } from "@/infrastructure/mastodon/parsers/status";

export const parseConversation = v.pipe(
  v.object({
    id: NonEmptyString,
    unread: v.boolean(),
    accounts: v.array(parseAccountRef),
    last_status: maybeNull(parseStatus),
  }),
  v.transform((value): Conversation => {
    const fields = {
      id: value.id,
      accounts: value.accounts,
      lastStatus: value.last_status ?? null,
    };
    return value.unread ? Conversation.unread(fields) : Conversation.read(fields);
  }),
);

export const parseConversationList = v.array(parseConversation);
