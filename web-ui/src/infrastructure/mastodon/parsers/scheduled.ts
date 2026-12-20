import type { ScheduledStatus } from "@/domain/status/scheduled";
import * as v from "valibot";
import { NonEmptyString, maybeNull } from "@/infrastructure/mastodon/parsers/definitions";

export const parseScheduledStatus = v.pipe(
  v.object({
    id: NonEmptyString,
    scheduled_at: v.string(),
    params: v.object({
      text: maybeNull(v.string()),
      spoiler_text: maybeNull(v.string()),
      visibility: maybeNull(v.string()),
      sensitive: maybeNull(v.boolean()),
    }),
  }),
  v.transform(
    (value): ScheduledStatus => ({
      id: value.id,
      scheduledAt: value.scheduled_at,
      text: value.params.text ?? "",
      spoilerText: value.params.spoiler_text ?? "",
      visibility: value.params.visibility ?? "public",
      sensitive: value.params.sensitive ?? false,
    }),
  ),
);

export const parseScheduledStatusList = v.array(parseScheduledStatus);
