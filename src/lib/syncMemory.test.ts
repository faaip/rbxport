import { describe, expect, it } from "vitest";

import { LAST_SYNC_KEY, readLastSync, saveLastSync } from "./syncMemory";

const memory = () => {
  const items = new Map<string, string>();
  return { getItem: (key: string) => items.get(key) ?? null, setItem: (key: string, value: string) => void items.set(key, value), items };
};

describe("the last sync's playlists", () => {
  it("keeps what a sync was given and reads it back", () => {
    const storage = memory();
    expect(readLastSync(storage)).toEqual({ playlists: [], music: [] });
    saveLastSync({ playlists: ["p1", "p2"], music: ["music:0000000000000011"] }, storage);
    expect(readLastSync(storage)).toEqual({ playlists: ["p1", "p2"], music: ["music:0000000000000011"] });
  });

  it("reads nothing from a damaged or missing record, and never throws", () => {
    const storage = memory();
    storage.items.set(LAST_SYNC_KEY, "{not json");
    expect(readLastSync(storage)).toEqual({ playlists: [], music: [] });
    storage.items.set(LAST_SYNC_KEY, JSON.stringify({ playlists: ["p1", 7, null], music: "x" }));
    expect(readLastSync(storage)).toEqual({ playlists: ["p1"], music: [] });
    const broken = { getItem: () => { throw new Error("blocked"); }, setItem: () => { throw new Error("blocked"); } };
    expect(readLastSync(broken)).toEqual({ playlists: [], music: [] });
    expect(() => saveLastSync({ playlists: ["p1"], music: [] }, broken)).not.toThrow();
  });
});
