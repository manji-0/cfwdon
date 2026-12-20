import { describe, expect, it } from "vitest";
import { parseOrNull } from "@/infrastructure/mastodon/parse";
import { parseAccountList } from "@/infrastructure/mastodon/parsers/lists";

describe("parseAccountList", () => {
  it("maps list documents to domain lists", () => {
    const result = parseOrNull(parseAccountList, {
      id: "list-1",
      title: "Friends",
      replies_policy: "followed",
      exclusive: true,
    });
    expect(result).not.toBeNull();
    if (result === null) {
      return;
    }
    expect(result).toEqual({
      id: "list-1",
      title: "Friends",
      repliesPolicy: "followed",
      exclusive: true,
    });
  });
});
