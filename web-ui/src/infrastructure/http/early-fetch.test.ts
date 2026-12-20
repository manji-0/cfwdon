import { afterEach, describe, expect, it, vi } from "vitest";
import { takeEarlyFetch } from "@/infrastructure/http/early-fetch";
import { mastodonFetchJson } from "@/infrastructure/http/mastodon-fetch";

const json = (body: unknown) =>
  new Response(JSON.stringify(body), { status: 200, headers: { "Content-Type": "application/json" } });

afterEach(() => {
  globalThis.__cfwdonEarlyFetches = undefined;
  vi.unstubAllGlobals();
});

describe("early fetches", () => {
  it("hands each early response out once", () => {
    const response = Promise.resolve(json({}));
    globalThis.__cfwdonEarlyFetches = { "/api/x": response };
    expect(takeEarlyFetch("/api/x")).toBe(response);
    expect(takeEarlyFetch("/api/x")).toBeNull();
  });

  it("serves a plain GET from the early response instead of fetching again", async () => {
    const fetchMock = vi.fn(() => Promise.resolve(json({ from: "network" })));
    vi.stubGlobal("fetch", fetchMock);
    globalThis.__cfwdonEarlyFetches = { "/api/x": Promise.resolve(json({ from: "early" })) };

    const result = await mastodonFetchJson("/api/x");

    expect(result._unsafeUnwrap()).toEqual({ from: "early" });
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("fetches normally when the early request failed", async () => {
    const fetchMock = vi.fn(() => Promise.resolve(json({ from: "network" })));
    vi.stubGlobal("fetch", fetchMock);
    globalThis.__cfwdonEarlyFetches = { "/api/x": Promise.reject(new TypeError("offline")) };

    const result = await mastodonFetchJson("/api/x");

    expect(result._unsafeUnwrap()).toEqual({ from: "network" });
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it("leaves early responses alone for requests with a method or body", async () => {
    const fetchMock = vi.fn(() => Promise.resolve(json({ from: "network" })));
    vi.stubGlobal("fetch", fetchMock);
    const early = Promise.resolve(json({ from: "early" }));
    globalThis.__cfwdonEarlyFetches = { "/api/x": early };

    await mastodonFetchJson("/api/x", { method: "POST" });

    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(takeEarlyFetch("/api/x")).toBe(early);
  });
});
