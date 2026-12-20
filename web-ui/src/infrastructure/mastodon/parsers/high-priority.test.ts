import { describe, expect, it } from "vitest";
import { parseOrNull } from "@/infrastructure/mastodon/parse";
import { parseCustomEmojiList } from "@/infrastructure/mastodon/parsers/emoji";
import { parseKeywordFilter } from "@/infrastructure/mastodon/parsers/filter";
import {
  parseStatusSource,
  parseStatusTranslation,
} from "@/infrastructure/mastodon/parsers/status-extra";
import { parseFollowedTag } from "@/infrastructure/mastodon/parsers/tag";
import { parseAccountProfile } from "@/infrastructure/mastodon/parsers/account";
import { parseScheduledStatus } from "@/infrastructure/mastodon/parsers/scheduled";
import { parseAnnouncement } from "@/infrastructure/mastodon/parsers/announcement";
import { parseFeaturedTag, parseFeaturedTagSuggestionList } from "@/infrastructure/mastodon/parsers/featured-tag";

describe("high-priority Mastodon parsers", () => {
  it("parses status source and translation", () => {
    const source = parseOrNull(parseStatusSource, {
      id: "1",
      text: "hello",
      spoiler_text: "cw",
    });
    expect(source).not.toBeNull();
    if (source !== null) {
      expect(source).toEqual({ id: "1", text: "hello", spoilerText: "cw" });
    }

    const translation = parseOrNull(parseStatusTranslation, {
      content: "<p>こんにちは</p>",
      spoiler_text: "",
      detected_source_language: "en",
      language: "ja",
      provider: "cfwdon",
    });
    expect(translation).not.toBeNull();
    if (translation !== null) {
      expect(translation.content).toBe("<p>こんにちは</p>");
      expect(translation.provider).toBe("cfwdon");
    }
  });

  it("parses v2 keyword filters", () => {
    const result = parseOrNull(parseKeywordFilter, {
      id: "filter-1",
      title: "spam",
      context: ["home", "notifications"],
      expires_at: null,
      filter_action: "warn",
      keywords: [{ id: "kw-1", keyword: "ads", whole_word: false }],
      statuses: [],
    });
    expect(result).not.toBeNull();
    if (result === null) {
      return;
    }
    expect(result.title).toBe("spam");
    expect(result.keywords).toEqual([{ id: "kw-1", keyword: "ads", wholeWord: false }]);
  });

  it("parses custom emojis and followed tags", () => {
    const emojis = parseOrNull(parseCustomEmojiList, [
      {
        shortcode: "blobcat",
        url: "https://example.test/blobcat.png",
        static_url: "https://example.test/blobcat.png",
        visible_in_picker: true,
        category: "cats",
      },
    ]);
    expect(emojis).not.toBeNull();
    if (emojis !== null) {
      expect(emojis[0]?.shortcode).toBe("blobcat");
    }

    const tag = parseOrNull(parseFollowedTag, {
      id: "fediverse",
      name: "fediverse",
      url: "https://example.test/tags/fediverse",
      following: true,
      history: [{ day: "2026-08-22", uses: "3", accounts: "2" }],
    });
    expect(tag).not.toBeNull();
    if (tag !== null) {
      expect(tag.following).toBe(true);
    }
  });
});

describe("profile and scheduled parsers", () => {
  it("maps profile fields, bot, and discoverable", () => {
    const result = parseOrNull(parseAccountProfile, {
      id: "1",
      username: "alice",
      acct: "alice",
      display_name: "Alice",
      avatar: "https://example.test/a.png",
      header: "",
      note: "<p>hi</p>",
      followers_count: 1,
      following_count: 2,
      statuses_count: 3,
      locked: true,
      bot: true,
      discoverable: false,
      fields: [{ name: "site", value: "<a href=\"https://example.test\">ex</a>", verified_at: null }],
    });
    expect(result).not.toBeNull();
    if (result === null) {
      return;
    }
    expect(result.locked).toBe(true);
    expect(result.bot).toBe(true);
    expect(result.discoverable).toBe(false);
    expect(result.fields[0]?.name).toBe("site");
  });

  it("parses scheduled status params", () => {
    const result = parseOrNull(parseScheduledStatus, {
      id: "sched-1",
      scheduled_at: "2026-09-07T12:00:00.000Z",
      params: {
        text: "later",
        spoiler_text: null,
        visibility: "unlisted",
        sensitive: false,
      },
    });
    expect(result).not.toBeNull();
    if (result === null) {
      return;
    }
    expect(result.text).toBe("later");
    expect(result.visibility).toBe("unlisted");
  });
});

describe("announcement and featured tag parsers", () => {
  it("parses announcements with read state", () => {
    const result = parseOrNull(parseAnnouncement, {
      id: "ann-1",
      content: "<p>Hello</p>",
      read: false,
      mentions: [],
      statuses: [],
      tags: [],
      emojis: [],
      reactions: [],
    });
    expect(result).not.toBeNull();
    if (result === null) {
      return;
    }
    expect(result.id).toBe("ann-1");
    expect(result.content).toBe("<p>Hello</p>");
    expect(result.read).toBe(false);
  });

  it("parses featured tags", () => {
    const result = parseOrNull(parseFeaturedTag, {
      id: "cfwdon",
      name: "cfwdon",
      url: "https://example.test/@alice/tagged/cfwdon",
      statuses_count: 4,
      last_status_at: "2026-09-01T00:00:00.000Z",
    });
    expect(result).not.toBeNull();
    if (result === null) {
      return;
    }
    expect(result.name).toBe("cfwdon");
    expect(result.statusesCount).toBe(4);
  });

  it("parses featured tag suggestions without an id", () => {
    const result = parseOrNull(parseFeaturedTagSuggestionList, [{ name: "rust" }]);
    expect(result).not.toBeNull();
    if (result === null) {
      return;
    }
    expect(result[0]).toEqual({
      id: "rust",
      name: "rust",
      statusesCount: 0,
      lastStatusAt: null,
    });
  });
});
