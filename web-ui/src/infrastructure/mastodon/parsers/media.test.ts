import { describe, expect, it } from "vitest";
import { parseUploadedMedia } from "@/infrastructure/mastodon/parsers/media";
import { parseOrNull } from "@/infrastructure/mastodon/parse";

describe("parseUploadedMedia", () => {
  it("parses worker media upload responses", () => {
    const result = parseOrNull(parseUploadedMedia, {
      id: "media-1",
      type: "image",
      url: "https://example.test/media/media-1",
      preview_url: "https://example.test/media/media-1",
    });

    if (result === null) {
      throw new Error("payload did not parse");
    }

    expect(result.id).toBe("media-1");
    expect(result.kind).toBe("Image");
    expect(result.description).toBeNull();
  });

  it("keeps media descriptions", () => {
    const result = parseOrNull(parseUploadedMedia, {
      id: "media-2",
      type: "image",
      url: "https://example.test/media/media-2",
      preview_url: "https://example.test/media/media-2",
      description: "a cat",
    });
    if (result === null) {
      throw new Error("payload did not parse");
    }
    expect(result.description).toBe("a cat");
  });
});
