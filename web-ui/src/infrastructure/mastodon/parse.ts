import { errAsync, okAsync, type ResultAsync } from "neverthrow";
import * as v from "valibot";
import type { MastodonFetchError } from "@/domain/errors/http-error";

/** A schema that validates a Mastodon payload and maps it to a domain value. */
export type Parser<T> = v.GenericSchema<unknown, T>;

/** Issues are discarded, so stop at the first one. */
const PARSE_CONFIG = { abortEarly: true } as const;

/** The parsed value, or null when the payload does not match. */
export const parseOrNull = <T>(parser: Parser<T>, raw: unknown): T | null => {
  const result = v.safeParse(parser, raw, PARSE_CONFIG);
  return result.success ? result.output : null;
};

export const parseMastodon = <T>(
  parser: Parser<T>,
  raw: unknown,
): ResultAsync<T, MastodonFetchError> => {
  const result = v.safeParse(parser, raw, PARSE_CONFIG);
  return result.success
    ? okAsync(result.output)
    : errAsync({ kind: "ValidationError" } as const);
};
