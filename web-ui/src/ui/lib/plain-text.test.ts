import { describe, expect, it } from "vitest";
import { htmlToPlainText } from "@/ui/lib/plain-text";

describe("htmlToPlainText", () => {
  it("keeps a space between paragraphs and at line breaks", () => {
    expect(htmlToPlainText("<p>cfwdon is out.</p><p>It closes gaps.<br />Thanks</p>")).toBe(
      "cfwdon is out. It closes gaps. Thanks",
    );
  });

  it("drops tags and decodes character references", () => {
    expect(
      htmlToPlainText('<p><a href="https://example.com/?a=1&amp;b=2">A &amp; B</a> &lt;3 &#x1F600; &#39;q&#39;</p>'),
    ).toBe("A & B <3 😀 'q'");
  });
});
