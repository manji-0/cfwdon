/**
 * Requests that index.html starts before the app bundle has downloaded (the
 * session, and the home timeline when the app opens on home), keyed by path.
 * Each is handed out once, to the first plain GET of that path.
 */
type EarlyFetches = Record<string, Promise<Response>>;

declare global {
  var __cfwdonEarlyFetches: EarlyFetches | undefined;
}

export const takeEarlyFetch = (path: string): Promise<Response> | null => {
  const early = globalThis.__cfwdonEarlyFetches;
  const response = early?.[path];
  if (!early || !response) {
    return null;
  }
  delete early[path];
  return response;
};
