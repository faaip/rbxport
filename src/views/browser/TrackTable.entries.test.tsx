/**
 * @vitest-environment jsdom
 *
 * One row, one entry (docs/plans/music-app-live-link.md §9.9): in a Music
 * playlist that holds a track twice, each copy is a row of its own. A click
 * selects one copy, Delete removes that copy's entry, and anything that acts
 * on tracks gets the track once.
 */
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import type { Backend, RowDto, ViewSpec } from "@/ipc/types";
import { __setBackend } from "@/ipc/client";
import { createMockBackend } from "@/ipc/backend-mock";
import { PreferencesProvider } from "@/store/usePreferences";
import { DEFAULT_PREFERENCES } from "@/lib/preferences";
import { defaultLayout, resolve } from "@/lib/columns";
import { TrackTable } from "./TrackTable";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

const HOUSE: ViewSpec = { source: { kind: "itunes", playlist: "music:00000000000000A1" }, sort: "title", descending: false, query: "" };
const columns = resolve(defaultLayout());
const noop = () => {};
/** The playlist's order hash: what a change in Music changes. */
let hash = "00000000000000AA";
/** Show Me Love's id: a loose file until it is added to the Collection. */
let showMeLove = "5";
const entry = (position: number, id: string) => `entry:00000000000000A1:3:${hash}:${position}:${id}`;

let host: HTMLDivElement;
let root: Root;
let removed: string[][];
let selected: string[][];

const settle = async () => {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 20));
  });
};

/** HOUSE holds track 7 twice and track 5 once; each row names its own entry. */
function houseBackend(): Backend {
  const mock = createMockBackend({ trackCount: 10, latencyMs: 0, writable: true });
  const row = (id: string, title: string, position: number): RowDto => ({
    id, trackNo: position + 1, title, artist: "", album: "", genre: "", label: "", comment: "", bpmX100: 12000, key: "8A",
    durationSec: 300, rating: 0, analysed: 0, dateAdded: "", releaseDate: "", hotCues: [], memoryCues: [], artworkHue: 0,
    hasArtwork: false, fileName: `${title}.mp3`, entry: entry(position, id),
  });
  const current = () => [row("7", "Gypsy Woman", 0), row("7", "Gypsy Woman", 2), row(showMeLove, "Show Me Love", 1)];
  let rows = current();
  let gen = 1;
  return {
    ...mock,
    // A view built from a new read of Music: its rows name the new state.
    openView: () => {
      rows = current();
      return Promise.resolve({ viewId: 99 + gen, len: rows.length, gen: gen++ });
    },
    fetchRows: (_viewId, offset, len) => Promise.resolve(rows.slice(offset, offset + len)),
    viewIdsInRange: (_viewId, from, to) => Promise.resolve(rows.slice(Math.min(from, to), Math.max(from, to) + 1).map((r) => r.id)),
    viewEntriesInRange: (_viewId, from, to) => Promise.resolve(rows.slice(Math.min(from, to), Math.max(from, to) + 1).map((r) => r.entry ?? r.id)),
  };
}

const SET: ViewSpec = { source: { kind: "playlist", id: "9" }, sort: "title", descending: false, query: "" };

function render(libraryGeneration = 0, spec: ViewSpec = HOUSE, readOnly = false) {
  act(() => {
    root.render(
      <PreferencesProvider value={{ preferences: DEFAULT_PREFERENCES, update: noop, reset: noop }}>
        <TrackTable
          spec={spec}
          onSortChange={noop}
          title="HOUSE"
          query=""
          onQueryChange={noop}
          columns={columns}
          onColumnMove={noop}
          onColumnResize={noop}
          onColumnToggle={noop}
          onColumnAutoSize={noop}
          onColumnAutoSizeAll={noop}
          libraryGeneration={libraryGeneration}
          readOnly={readOnly}
          onEditBlocked={noop}
          onRate={noop}
          onRemoveFromItunes={(_viewId, keys) => {
            removed.push([...keys]);
            return Promise.resolve(false);
          }}
          onRemoveFromPlaylist={(keys) => {
            removed.push([...keys]);
            return Promise.resolve(false);
          }}
          onSelectedTracks={(tracks) => selected.push(tracks.map((t) => t.id))}
        />
      </PreferencesProvider>,
    );
  });
}

const rows = () => [...host.querySelectorAll('[role="row"][aria-selected]')] as HTMLElement[];
const isSelected = () => rows().map((r) => r.getAttribute("aria-selected") === "true");
const press = (index: number, init: MouseEventInit = {}) => {
  act(() => {
    rows()[index]?.firstElementChild?.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true, button: 0, ...init }));
  });
};
const key = (init: KeyboardEventInit) => {
  act(() => {
    window.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init }));
  });
};

beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  Object.defineProperty(HTMLElement.prototype, "offsetHeight", { configurable: true, get: () => 600 });
  Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, get: () => 1200 });
  Object.defineProperty(HTMLElement.prototype, "clientHeight", { configurable: true, get: () => 600 });
  HTMLCanvasElement.prototype.getContext = (() => null) as typeof HTMLCanvasElement.prototype.getContext;
  removed = [];
  selected = [];
  hash = "00000000000000AA";
  showMeLove = "5";
  __setBackend(houseBackend());
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  __setBackend(null);
});

describe("a track a Music playlist holds twice", () => {
  it("selects only the copy clicked, and Delete removes only its entry", async () => {
    render();
    await settle();
    await settle();
    expect(rows()).toHaveLength(3);
    press(1);
    await settle();
    expect(isSelected()).toEqual([false, true, false]);
    key({ key: "Delete", code: "Delete" });
    await settle();
    expect(removed).toEqual([[entry(2, "7")]]);
  });

  it("removes from a Music playlist under Library Protection or a running rekordbox, which guard master.db (R17)", async () => {
    render(0, HOUSE, true);
    await settle();
    await settle();
    press(1);
    await settle();
    key({ key: "Delete", code: "Delete" });
    await settle();
    expect(removed).toEqual([[entry(2, "7")]]);
  });

  it("still refuses Delete in a rekordbox playlist while the library is read-only", async () => {
    render(0, SET, true);
    await settle();
    await settle();
    press(0);
    await settle();
    key({ key: "Delete", code: "Delete" });
    await settle();
    expect(removed).toEqual([]);
  });

  it("drops a selected copy once the playlist has changed in Music, so Delete names nothing stale", async () => {
    render();
    await settle();
    await settle();
    press(1);
    await settle();
    expect(isSelected()).toEqual([false, true, false]);
    // iCloud changes HOUSE: the rebuilt view's entries have a new hash.
    hash = "00000000000000BB";
    render(1);
    await settle();
    await settle();
    expect(isSelected()).toEqual([false, false, false]);
    key({ key: "Delete", code: "Delete" });
    await settle();
    expect(removed).toEqual([]);
  });

  it("keeps a selected song selected under its Collection id once it is added, so an edit reaches the track", async () => {
    showMeLove = "file:/Music/Show Me Love.mp3";
    render();
    await settle();
    await settle();
    const at = rows().findIndex((r) => r.textContent?.includes("Show Me Love"));
    press(at);
    await settle();
    expect(selected.at(-1)).toEqual(["file:/Music/Show Me Love.mp3"]);
    // Added to the Collection: the library changes, Music doesn't.
    showMeLove = "0000000000000042";
    render(1);
    await settle();
    await settle();
    expect(isSelected()[at]).toBe(true);
    expect(selected.at(-1)).toEqual(["0000000000000042"]);
    // A Remove names the entry under its new key, which the backend lists.
    key({ key: "Delete", code: "Delete" });
    await settle();
    expect(removed).toEqual([[entry(1, "0000000000000042")]]);
  });

  it("selects both copies with a range, and reports the track once", async () => {
    render();
    await settle();
    await settle();
    press(0);
    await settle();
    press(1, { shiftKey: true });
    await settle();
    expect(isSelected()).toEqual([true, true, false]);
    expect(selected.at(-1)).toEqual(["7"]);
    key({ key: "Delete", code: "Delete" });
    await settle();
    expect(removed).toEqual([[entry(0, "7"), entry(2, "7")]]);
  });

  it("does the same in a rekordbox playlist: one copy, one entry", async () => {
    render(0, SET);
    await settle();
    await settle();
    press(1);
    await settle();
    expect(isSelected()).toEqual([false, true, false]);
    key({ key: "Delete", code: "Delete" });
    await settle();
    expect(removed).toEqual([[entry(2, "7")]]);
  });
});
