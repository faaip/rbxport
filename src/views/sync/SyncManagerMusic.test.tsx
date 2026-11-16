/**
 * @vitest-environment jsdom
 *
 * The Sync manager's Music side on the Mac (docs/plans/music-to-usb.md §6,
 * §4, §7): only a stick whose own Music playlists were read back is told
 * the picks, a big drop asks first, the songs to add ask next, Library
 * Protection offers only Sync Without Them, and Stop syncs nothing.
 */
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { __setBackend } from "@/ipc/client";
import type { Backend, Device, DeviceSyncState, ImportReport, MusicLibrary, MusicStickReport, MusicSyncRequest, SyncEstimate, TreeNode } from "@/ipc/types";
import { DEFAULT_PREFERENCES } from "@/lib/preferences";
import { PreferencesProvider } from "@/store/usePreferences";

vi.mock("@/lib/itunes", async (original) => ({ ...await original<typeof import("@/lib/itunes")>(), ITUNES_AVAILABLE: true }));
const { SyncManager } = await import("./SyncManager");

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

const HOUSE = "music:0000000000000011";
const DISCO = "music:0000000000000020";
const LIBRARY: MusicLibrary = {
  generation: 1,
  nodes: [
    { id: "music:0000000000000010", parentId: "", name: "DJ", kind: "folder", depth: 0, count: 0, notDownloaded: 0, expected: null },
    { id: HOUSE, parentId: "music:0000000000000010", name: "HOUSE", kind: "playlist", depth: 1, count: 3, notDownloaded: 0, expected: null },
    { id: DISCO, parentId: "music:0000000000000010", name: "Disco", kind: "playlist", depth: 1, count: 2, notDownloaded: 0, expected: null },
  ],
};
const LINK = { mode: "readOnly", ticks: ["music:0000000000000010"], send: [], sendTop: false, holds: [], suspended: null, paused: false, journal: "", pending: [], late: [] };
const TREE: TreeNode[] = [
  { id: "playlists", name: "Playlists", kind: "collection", depth: 0, expanded: true },
  { id: "p1", name: "Warm Up", kind: "playlist", depth: 1 },
];
const stick = (name: string): Device => ({
  name, path: `/Volumes/${name}`, totalBytes: 32 * 1024 ** 3, freeBytes: 24 * 1024 ** 3, fileSystem: "FAT32", removable: true, volumeId: name, export: null,
});

const empty = (): MusicStickReport => ({ unreadable: false, questions: [], toAdd: [], playlists: [], kept: [], removed: [], stickAdditions: [] });

let host: HTMLDivElement;
let root: Root;
let shown: MusicLibrary | null;
let states: Record<string, DeviceSyncState>;
let music: (request: MusicSyncRequest | undefined, path: string) => MusicStickReport;
let estimateSync: ReturnType<typeof vi.fn>;
let syncDevices: ReturnType<typeof vi.fn>;
let importPathsSlice: ReturnType<typeof vi.fn>;
let analyseTrack: ReturnType<typeof vi.fn>;
let musicChanged: () => void;
let testMode: boolean;

const settle = () => act(async () => { for (let i = 0; i < 6; i++) await Promise.resolve(); });
const box = (label: string) => host.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`);
const button = (text: string) => [...host.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === text);
const click = async (el: HTMLElement | null | undefined) => {
  if (!el) throw new Error("nothing to click");
  act(() => el.click());
  await settle();
};

async function render(protectLibrary = false) {
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  const preferences = { ...DEFAULT_PREFERENCES, advanced: { ...DEFAULT_PREFERENCES.advanced, protectLibrary } };
  act(() => root.render(<PreferencesProvider value={{ preferences, update: vi.fn(), reset: vi.fn() }}><SyncManager onClose={vi.fn()} /></PreferencesProvider>));
  await settle();
  // The estimate waits for the ticks to settle.
  await act(async () => { await new Promise((resolve) => setTimeout(resolve, 250)); });
  await settle();
}

beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  HTMLDialogElement.prototype.showModal = vi.fn();
  HTMLDialogElement.prototype.close = vi.fn();
  try { localStorage.setItem("rbxport.syncMusicNoteSeen", "1"); localStorage.removeItem("rbxport.lastSync"); } catch { /* the note shows */ }
  shown = LIBRARY;
  musicChanged = () => {};
  testMode = false;
  states = {
    "/Volumes/A": { selected: [], onDevice: [], automatic: false, music: [{ pid: "0000000000000011", name: "HOUSE" }] },
  };
  music = () => empty();
  estimateSync = vi.fn((_p: string[], destinations: string[], _d: boolean, _c: unknown, request?: MusicSyncRequest) => Promise.resolve(destinations.map((path): SyncEstimate => ({
    path, copyBytes: 0, reuseBytes: 0, freeBytes: 0, tracksNew: 0, tracksChanged: 0, tracksKept: 0, tracksRemoved: 0, tracksMissing: 0, approximate: false, enoughSpace: true,
    music: music(request, path),
  }))));
  syncDevices = vi.fn((_p: string[], destinations: string[]) => Promise.resolve(destinations.map((path) => ({ path }))));
  importPathsSlice = vi.fn((paths: string[]): Promise<ImportReport> => Promise.resolve({ imported: paths.length, skipped: [], tracks: paths.map((p, i) => ({ id: `t${i}`, title: p })), existing: [] }));
  analyseTrack = vi.fn(() => Promise.resolve({}));
  __setBackend({
    librarySummary: () => Promise.resolve({ trackCount: 1, playlistCount: 1, readOnly: false, testMode, dbVersion: 6000 }),
    playlistTree: () => Promise.resolve(TREE.map((n) => ({ ...n }))),
    onLibraryChanged: () => () => {},
    listDevices: () => Promise.resolve([stick("A"), stick("B")]),
    onDevicesChanged: () => () => {},
    deviceSyncState: (path: string) => (states[path] ? Promise.resolve(states[path]) : Promise.reject(new Error("could not read"))),
    itunesLibraryShown: () => Promise.resolve(shown),
    itunesLinkState: () => Promise.resolve(LINK),
    onItunesChanged: (listener: () => void) => { musicChanged = listener; return () => {}; },
    estimateSync,
    syncDevices,
    validateExportFiles: () => Promise.resolve([]),
    importPathsSlice,
    reloadLibrary: () => Promise.resolve(1),
    analyseTrack,
    onSyncProgress: () => () => {},
    onExportProgress: () => () => {},
    exportProgress: () => Promise.resolve([]),
    tell: () => Promise.resolve(),
    openPreferences: () => Promise.resolve(true),
  } as unknown as Backend);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  __setBackend(null);
});

describe("SyncManager with Music", () => {
  it("shows Choose Playlists' Music playlists in place of the XML column, and ticks a stick's own back", async () => {
    await render();
    expect(host.querySelector('section[aria-label="iTunes"]')).toBeNull();
    expect(host.textContent).toContain("iTunes (Music)");
    // A stick holding Music playlists is ticked on open, and they come back.
    expect(box("A")?.checked).toBe(true);
    expect(box("HOUSE")?.checked).toBe(true);
  });

  it("tells only a stick whose own Music playlists were read the picks; the others keep theirs", async () => {
    await render();
    await click(box("B"));
    await click(button("Sync to USB"));
    const request = syncDevices.mock.calls[0]?.[8] as MusicSyncRequest;
    expect(request.picks).toEqual([HOUSE]);
    expect(Object.keys(request.sticks)).toEqual(["/Volumes/A"]);
    expect(request.sticks["/Volumes/A"]).toEqual({ kind: "picks", answers: [] });
    expect(request.offered).toEqual([HOUSE, DISCO]);
  });

  it("a stick's Music playlist iCloud hides when the window opens is not offered for unticking, and comes back ticked", async () => {
    shown = { ...LIBRARY, nodes: LIBRARY.nodes.filter((n) => n.id !== HOUSE) };
    await render();
    expect(box("HOUSE")).toBeNull();
    await click(box("Warm Up"));
    await click(button("Sync to USB"));
    const hidden = syncDevices.mock.calls[0]?.[8] as MusicSyncRequest;
    expect(hidden.picks).toEqual([]);
    expect(hidden.offered).toEqual([DISCO]);
    // Music shows it again: ticked, as the stick has it.
    shown = LIBRARY;
    act(() => musicChanged());
    await settle();
    expect(box("HOUSE")?.checked).toBe(true);
    await click(button("Sync to USB"));
    expect((syncDevices.mock.calls[1]?.[8] as MusicSyncRequest).picks).toEqual([HOUSE]);
  });

  it("offers every playlist Music holds, so one Choose Playlists leaves out can still come off", async () => {
    // Other is in Music, but Choose Playlists ticks only the DJ folder.
    shown = { ...LIBRARY, nodes: [...LIBRARY.nodes, { id: "music:0000000000000030", parentId: "", name: "Other", kind: "playlist", depth: 0, count: 1, notDownloaded: 0, expected: null }] };
    await render();
    expect(box("Other")).toBeNull();
    await click(button("Sync to USB"));
    expect((syncDevices.mock.calls[0]?.[8] as MusicSyncRequest).offered).toEqual([HOUSE, DISCO, "music:0000000000000030"]);
  });

  it("a stick swapped while the questions are open is not told the picks", async () => {
    music = (request, path) => ({
      ...empty(),
      questions: request?.sticks[path]?.kind === "picks" && request.sticks[path].answers.length > 0 ? []
        : [{ pid: "0000000000000011", name: "HOUSE", kind: "drop", before: 64, after: 3, held: false }],
    });
    await render();
    await click(button("Sync to USB"));
    states["/Volumes/A"] = { selected: [], onDevice: [], automatic: false, music: [{ pid: "0000000000000020", name: "Disco" }] };
    await click(button("Continue"));
    const request = syncDevices.mock.calls[0]?.[8] as MusicSyncRequest;
    expect(request.sticks["/Volumes/A"]).toBeUndefined();
  });

  it("a different stick at the same path gets its own Music playlists ticked back before it is told the picks", async () => {
    await render();
    expect(box("Disco")?.checked).toBe(false);
    // Another stick named the same now answers at /Volumes/A, holding Disco.
    states["/Volumes/A"] = { selected: [], onDevice: [], automatic: false, music: [{ pid: "0000000000000020", name: "Disco" }] };
    await click(host.querySelector<HTMLButtonElement>('button[aria-label="Expand A"]'));
    expect(box("Disco")?.checked).toBe(true);
    await click(button("Sync to USB"));
    const request = syncDevices.mock.calls[0]?.[8] as MusicSyncRequest;
    expect(request.picks).toContain(DISCO);
    expect(request.sticks["/Volumes/A"]).toEqual({ kind: "picks", answers: [] });
  });

  it("sends no Music request while the iTunes section isn't shown", async () => {
    shown = null;
    await render();
    await click(box("Warm Up"));
    await click(button("Sync to USB"));
    expect(syncDevices.mock.calls[0]?.[8]).toBeUndefined();
  });

  it("asks about a big drop first, and sends the answer with the count it was asked at", async () => {
    music = (request, path) => ({
      ...empty(),
      questions: request?.sticks[path]?.kind === "picks" && request.sticks[path].answers.length > 0 ? []
        : [{ pid: "0000000000000011", name: "HOUSE", kind: "drop", before: 64, after: 3, held: false }],
    });
    await render();
    await click(button("Sync to USB"));
    expect(host.textContent).toContain("HOUSE: Music shows 3 of 64 songs.");
    expect(syncDevices).not.toHaveBeenCalled();
    act(() => host.querySelector<HTMLInputElement>('input[type="radio"][name="music-q-0"]:not(:checked)')?.click());
    await click(button("Continue"));
    const request = syncDevices.mock.calls[0]?.[8] as MusicSyncRequest;
    expect(request.sticks["/Volumes/A"]).toEqual({ kind: "picks", answers: [{ pid: "0000000000000011", choice: "syncAnyway", after: 3 }] });
  });

  it("adds and analyses the songs not in the Collection before syncing", async () => {
    let added = false;
    music = () => ({ ...empty(), toAdd: added ? [] : ["/m/new.mp3"] });
    importPathsSlice.mockImplementation((paths: string[]) => { added = true; return Promise.resolve({ imported: 1, skipped: [], tracks: [{ id: "t1", title: "New" }], existing: [] }); void paths; });
    await render();
    await click(button("Sync to USB"));
    expect(host.textContent).toContain("1 song from Music will be added to your Collection and analysed before syncing.");
    await click(button("Add and Sync"));
    expect(importPathsSlice).toHaveBeenCalledWith(["/m/new.mp3"]);
    expect(analyseTrack).toHaveBeenCalledWith("t1", expect.anything(), expect.anything());
    expect(syncDevices).toHaveBeenCalledTimes(1);
  });

  it("under Library Protection offers only Sync Without Them, which syncs", async () => {
    music = () => ({ ...empty(), toAdd: ["/m/new.mp3"] });
    await render(true);
    await click(button("Sync to USB"));
    expect(button("Add and Sync")).toBeUndefined();
    await click(button("Sync Without Them"));
    expect(importPathsSlice).not.toHaveBeenCalled();
    expect(syncDevices).toHaveBeenCalledTimes(1);
  });

  it("in test mode says adding can't happen, offers only Sync Without Them, and syncs", async () => {
    music = () => ({ ...empty(), toAdd: ["/m/new.mp3"] });
    testMode = true;
    await render();
    await click(button("Sync to USB"));
    expect(host.textContent).toContain("rbxport was started in test mode (RBXPORT_TEST)");
    expect(button("Add and Sync")).toBeUndefined();
    await click(button("Sync Without Them"));
    expect(importPathsSlice).not.toHaveBeenCalled();
    expect(syncDevices).toHaveBeenCalledTimes(1);
  });

  it("opens on the Music playlists the last sync was given, shown or not, and sends them", async () => {
    localStorage.setItem("rbxport.lastSync", JSON.stringify({ playlists: [], music: [DISCO, "music:00000000000000FF"] }));
    states = {};
    await render();
    expect(box("Disco")?.checked).toBe(true);
    await click(box("A"));
    await click(button("Sync to USB"));
    const request = syncDevices.mock.calls[0]?.[8] as MusicSyncRequest;
    expect(request.picks).toEqual([DISCO]);
    // The one Music doesn't show stays remembered, neither picked nor offered.
    expect(JSON.parse(localStorage.getItem("rbxport.lastSync") ?? "{}").music).toContain("music:00000000000000FF");
  });

  it("Stop while adding syncs nothing", async () => {
    music = () => ({ ...empty(), toAdd: ["/m/new.mp3"] });
    let finish: (report: ImportReport) => void = () => {};
    importPathsSlice.mockImplementation(() => new Promise<ImportReport>((resolve) => { finish = resolve; }));
    await render();
    await click(button("Sync to USB"));
    await click(button("Add and Sync"));
    await click(button("Stop"));
    act(() => finish({ imported: 1, skipped: [], tracks: [{ id: "t1", title: "New" }], existing: [] }));
    await settle();
    expect(syncDevices).not.toHaveBeenCalled();
    expect(analyseTrack).not.toHaveBeenCalled();
    expect(host.textContent).toContain("Stopped: nothing was synced.");
  });
});
