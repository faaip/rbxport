/** @vitest-environment jsdom */
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { MusicCanary, MusicEditReport, MusicLinkState, TreeNode } from "@/ipc/types";
import type { Itunes } from "./useItunes";
import { useItunesEditing, type ItunesEditing } from "./useItunesEditing";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

/** The backend the hook reaches: what it answers, and what was called. */
const held = vi.hoisted(() => {
  const answers: { verdict: unknown; canary: unknown[] } = { verdict: null, canary: [] };
  return { calls: new Array<string>(), logged: new Array<string>(), requests: new Array<unknown>(), ...answers };
});

const LINK: MusicLinkState = {
  mode: "shadow", ticks: [], holds: [], suspended: null, paused: false, journal: "/j", pending: [], late: [],
};

vi.mock("@/ipc/client", () => ({
  getBackend: () => Promise.resolve({
    itunesEdit: (request: unknown) => {
      held.calls.push("edit");
      held.requests.push(request);
      return Promise.resolve<MusicEditReport>({ what: "rename \"HOUSE\" to \"x\"", verdict: held.verdict as MusicEditReport["verdict"], checks: [], events: [], journal: "/j" });
    },
    itunesLinkState: () => Promise.resolve(LINK),
    logStatusMessage: (error: boolean, text: string) => {
      held.logged.push(`${error}:${text}`);
      return Promise.resolve();
    },
    itunesCanary: () => {
      held.calls.push("canary");
      return Promise.resolve(held.canary.shift() as MusicCanary);
    },
    itunesCanarySetup: (folder: string, track: string, second: string) => {
      held.calls.push(`setup:${folder}:${track}:${second}`);
      return Promise.resolve(LINK);
    },
    itunesViewOrder: (viewId: number, keys: string[]) => {
      held.calls.push(`order:${viewId}:${keys.join(",")}`);
      if (keys.includes("stale")) return Promise.reject(new Error("Every song of the playlist must be shown to reorder it."));
      return Promise.resolve({
        expected: { kind: "playlist", id: "A1", name: "HOUSE", parent: null, count: keys.length, order: "h" },
        entries: keys.map((key, k) => ({ position: Number(key.slice(1)), track: `T${k}` })),
      });
    },
  }),
}));

const checkFirst = {
  kind: "checked", sound: true, checkFirst: true,
  notSent: "check first: Music 1.5.7 on macOS 24G517 has not passed the check on the sandbox playlist",
};
const passed: MusicCanary = { kind: "passed", version: { music: "1.5.7", os: "24G517" } };
const node = { id: "music:00000000000000A1", kind: "itunesPlaylist", name: "HOUSE" } as TreeNode;

let host: HTMLDivElement;
let root: Root;
let editing: ItunesEditing;
const said = { reported: [] as string[], refused: [] as string[], asked: [] as string[] };
let answers: boolean[] = [];

const folder = { id: "music:00000000000000F1", kind: "itunesFolder", name: "Sandbox" } as TreeNode;
const libraryWith = (children: string[]) => ({
  generation: children.length,
  top: null,
  nodes: [
    { ...node, expected: { kind: "playlist", id: "A1", name: "HOUSE", parent: null, count: 0, order: "0" } },
    { ...folder, expected: { kind: "folder", id: "F1", name: "Sandbox", parent: null, children } },
  ],
});
let shownLibrary = libraryWith([]);
let nameTyped: Promise<string | null> = Promise.resolve(null);
let shownLink: MusicLinkState = LINK;
let named: string[] = [];

function Probe() {
  const itunes = {
    library: shownLibrary,
    link: shownLink,
    setLink: () => undefined,
    readNow: () => {
      held.calls.push("readNow");
      return Promise.resolve(shownLibrary);
    },
  } as unknown as Itunes;
  editing = useItunesEditing({
    itunes,
    report: (text) => said.reported.push(text),
    refuse: (text) => said.refused.push(text),
    ask: (message) => {
      said.asked.push(message);
      return Promise.resolve(answers.shift() ?? false);
    },
    askDuplicates: () => Promise.resolve(false),
    askName: (title) => {
      named.push(title);
      return nameTyped;
    },
    untitled: { playlist: "Untitled Playlist", folder: "Untitled Folder" },
  });
  return null;
}

async function settle() {
  for (let i = 0; i < 20; i++) await act(() => Promise.resolve());
}

beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  shownLibrary = libraryWith([]);
  nameTyped = Promise.resolve(null);
  shownLink = LINK;
  named = [];
  held.requests = [];
  held.calls = [];
  held.logged = [];
  held.canary = [];
  said.reported = [];
  said.refused = [];
  said.asked = [];
  answers = [];
  host = document.createElement("div");
  root = createRoot(host);
  act(() => root.render(<Probe />));
});

afterEach(() => {
  act(() => root.unmount());
});

describe("the version check (§9.13 (b))", () => {
  it("is offered once after an edit Music's update kept from being sent, and runs when chosen", async () => {
    held.verdict = checkFirst;
    held.canary = [passed];
    answers = [true];
    act(() => editing.rename(node, "x"));
    await settle();
    expect(editing.notSent?.text).toMatch(/^Checked, not sent \(check first:/);
    expect(said.asked).toEqual(["Music was updated. Run a quick check on the sandbox playlist? (about 30 s)"]);
    expect(held.calls).toEqual(["edit", "canary"]);
    expect(said.reported[0]).toBe("Music 1.5.7 on macOS 24G517 passed the check. Edits are sent to Music again.");
    // Not asked again this session.
    act(() => editing.rename(node, "y"));
    await settle();
    expect(said.asked).toHaveLength(1);
    expect(held.calls).toEqual(["edit", "canary", "edit"]);
  });

  it("is not run when declined, nor offered for an edit not sent for another reason", async () => {
    held.verdict = { ...checkFirst, checkFirst: false, notSent: "\"HOUSE\" isn't under iTunes" };
    act(() => editing.rename(node, "x"));
    await settle();
    expect(said.asked).toEqual([]);
    held.verdict = checkFirst;
    answers = [false];
    act(() => editing.rename(node, "x"));
    await settle();
    expect(said.asked).toHaveLength(1);
    expect(held.calls).toEqual(["edit", "edit"]);
  });

  it("asks the person to confirm the sandbox before the first check", async () => {
    const proposal = { folder: "D5", track: "7050", second: "7051", title: "dummy 01", secondTitle: "dummy 02" };
    held.canary = [{ kind: "needsSetup", proposal }, passed];
    answers = [true];
    await act(() => editing.runCheck());
    await settle();
    expect(said.asked[0]).toContain("“dummy 01” and “dummy 02”");
    expect(held.calls).toEqual(["canary", "setup:D5:7050:7051", "canary"]);
    expect(said.reported).toHaveLength(1);
    // Declined: nothing is set up or run.
    held.calls = [];
    held.canary = [{ kind: "needsSetup", proposal }];
    answers = [false];
    await act(() => editing.runCheck());
    expect(held.calls).toEqual(["canary"]);
  });
});

describe("a new playlist", () => {
  it("is sent against the folder as Music's newest read shows it once the name is typed", async () => {
    held.verdict = { kind: "sent", events: 1 };
    let type: (name: string) => void = () => undefined;
    nameTyped = new Promise((resolve) => { type = resolve; });
    act(() => editing.newPlaylist(folder, false));
    // A read arrives while the name is being typed: the folder now holds one more.
    shownLibrary = libraryWith(["C1"]);
    act(() => root.render(<Probe />));
    type("B");
    await settle();
    const sent = held.requests[0] as { expected: { children?: string[] }[] };
    expect(sent.expected[0]?.children).toEqual(["C1"]);
  });
});

describe("an edit checked, not sent", () => {
  it("stays said until dismissed or the next edit, and is not a passing note", async () => {
    held.verdict = { ...checkFirst, checkFirst: false, notSent: "\"HOUSE\" isn't under iTunes" };
    act(() => editing.rename(node, "x"));
    await settle();
    expect(editing.notSent).toEqual({ text: expect.stringMatching(/^Checked, not sent \("HOUSE" isn't under iTunes/) as unknown, failed: false });
    expect(said.reported).toEqual([]);
    expect(held.logged).toEqual([`false:${editing.notSent?.text ?? ""}`]);
    act(() => editing.dismissNotSent());
    expect(editing.notSent).toBeNull();
    act(() => editing.rename(node, "y"));
    await settle();
    expect(editing.notSent).not.toBeNull();
    held.verdict = { kind: "sent", events: 1 };
    act(() => editing.rename(node, "z"));
    await settle();
    expect(editing.notSent).toBeNull();
    expect(said.reported).toEqual(["Sent to Music: renamed \"HOUSE\" to \"x\". Checked."]);
  });
});

describe("a new playlist at the top level", () => {
  const top = { id: "itunes", kind: "itunes", name: "iTunes" } as TreeNode;

  it("asks for the name, in a folder or at the top level", async () => {
    act(() => editing.newPlaylist(folder, true));
    act(() => editing.newPlaylist(top, false));
    await settle();
    expect(named).toEqual(["New Folder", "New Playlist"]);
    expect(said.asked).toEqual([]);
  });
});

describe("an edit of something drawn as waiting", () => {
  it("is not sent, and says it waits for Music's library", async () => {
    shownLibrary = {
      ...libraryWith([]),
      nodes: [{ ...node, expected: null, waiting: { badge: "renamed", label: "Rename “HOUSE” (iTunes)", renamedFrom: "House" } }],
    } as unknown as ReturnType<typeof libraryWith>;
    act(() => root.render(<Probe />));
    act(() => editing.rename(node, "x"));
    await settle();
    expect(held.calls).toEqual([]);
    expect(said.refused).toEqual(["Wait a moment: Music's library hasn't shown “Rename “HOUSE”” yet."]);
  });
});

describe("a reorder by drag (reorder-in-music.md §11)", () => {
  it("sends the whole order the drop made, as entries, against the view it was made in", async () => {
    held.verdict = { kind: "sent", events: 2 };
    let took = false;
    await act(async () => { took = await editing.reorder(7, ["e2", "e0", "e1"]); });
    expect(took).toBe(true);
    expect(held.calls.slice(0, 2)).toEqual(["order:7:e2,e0,e1", "edit"]);
    const request = held.requests[0] as { edit: unknown; expected: unknown[] };
    expect(request.edit).toEqual({ kind: "reorder", playlist: "A1", order: [{ position: 2, track: "T0" }, { position: 0, track: "T1" }, { position: 1, track: "T2" }] });
    expect(request.expected).toHaveLength(1);
  });

  it("sends nothing when the backend refuses the order, and says why", async () => {
    let took = true;
    await act(async () => { took = await editing.reorder(7, ["e1", "stale"]); });
    expect(took).toBe(false);
    expect(held.calls).toEqual(["order:7:e1,stale"]);
    expect(said.refused[0]).toContain("Every song");
  });

  it("asks with Reorder and Cancel above ten moves, and sends nothing on Cancel", async () => {
    held.verdict = { kind: "needsConfirmation", count: 11, text: "Reorder “HOUSE” in Music in 11 steps?" };
    answers = [false];
    await act(async () => { await editing.reorder(7, ["e1", "e0"]); });
    expect(said.asked).toEqual(["Reorder “HOUSE” in Music in 11 steps?"]);
    expect(held.calls.filter((c) => c === "edit")).toHaveLength(1);
  });
});
