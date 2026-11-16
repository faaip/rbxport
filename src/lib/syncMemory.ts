/**
 * The playlists the last sync was given, kept on this Mac so the Sync
 * manager opens with them ticked: it assumes the same as last time, with no
 * stick plugged in, a new one, or any other. A ticked stick still adds its
 * own recorded playlists to these; nothing here ever unticks one.
 */

/** Where the last sync's playlists are kept. */
export const LAST_SYNC_KEY = "rbxport.lastSync";

export interface LastSync {
  /** rekordbox playlist ids. */
  playlists: string[];
  /** Music playlist node ids (`music:…`), shown or not when it ran. */
  music: string[];
}

const NONE: LastSync = { playlists: [], music: [] };

const strings = (value: unknown): string[] =>
  Array.isArray(value) ? value.filter((v): v is string => typeof v === "string") : [];

/** What the last sync was given, or nothing when none is kept or it can't be read. */
export function readLastSync(storage: Pick<Storage, "getItem"> | undefined = globalThis.localStorage): LastSync {
  try {
    const raw = storage?.getItem(LAST_SYNC_KEY);
    if (!raw) return NONE;
    const parsed = JSON.parse(raw) as Partial<Record<keyof LastSync, unknown>>;
    return { playlists: strings(parsed.playlists), music: strings(parsed.music) };
  } catch {
    return NONE;
  }
}

/** Keeps what a sync that is starting was given. */
export function saveLastSync(last: LastSync, storage: Pick<Storage, "setItem"> | undefined = globalThis.localStorage): void {
  try {
    storage?.setItem(LAST_SYNC_KEY, JSON.stringify(last));
  } catch {
    // Private storage or none: the next window opens with nothing ticked.
  }
}
