import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import type { CustomEmoji } from "@/domain/emoji/custom-emoji";
import { EmojiText, emojifyHtml } from "@/ui/lib/custom-emoji";

const emoji = (shortcode: string, url: string): CustomEmoji => ({
  shortcode,
  url,
  staticUrl: url,
  visibleInPicker: false,
  category: null,
});

const blobcat = emoji("blobcat", "https://remote.example/blobcat.png");

describe("emojifyHtml", () => {
  it("renders known shortcodes as images and leaves unknown ones as text", () => {
    expect(emojifyHtml("<p>hi :blobcat: :missing:</p>", [blobcat])).toBe(
      '<p>hi <img class="custom-emoji" src="https://remote.example/blobcat.png" alt=":blobcat:" title=":blobcat:" draggable="false" loading="lazy" /> :missing:</p>',
    );
  });

  it("does not touch tag attributes", () => {
    const html = '<p><a href="https://e.example/:blobcat:">x</a></p>';
    expect(emojifyHtml(html, [blobcat])).toBe(html);
  });

  it("ignores emojis whose url is not http(s)", () => {
    expect(emojifyHtml("<p>:bad:</p>", [emoji("bad", "javascript:alert(1)")])).toBe(
      "<p>:bad:</p>",
    );
  });

  it("escapes the image url", () => {
    expect(emojifyHtml("<p>:q:</p>", [emoji("q", 'https://e.example/a"onerror="x.png')])).toContain(
      'src="https://e.example/a&quot;onerror=&quot;x.png"',
    );
  });
});

describe("EmojiText", () => {
  it("renders a display name with custom emoji images", () => {
    expect(
      renderToStaticMarkup(<EmojiText text="Alice :blobcat: :x:" emojis={[blobcat]} />),
    ).toBe(
      'Alice <img class="custom-emoji" src="https://remote.example/blobcat.png" alt=":blobcat:" title=":blobcat:" draggable="false" loading="lazy"/> :x:',
    );
  });

  it("renders plain text unchanged without emojis", () => {
    expect(renderToStaticMarkup(<EmojiText text="<b>Bob</b>" emojis={[]} />)).toBe(
      "&lt;b&gt;Bob&lt;/b&gt;",
    );
  });
});
