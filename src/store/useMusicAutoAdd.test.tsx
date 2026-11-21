/** @vitest-environment jsdom */
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { ImportReport } from "@/ipc/types";
import { ASK_ABOVE, importMusicSongs, useMusicAutoAdd, type MusicAutoAdd } from "./useMusicAutoAdd";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

const held = vi.hoisted(() => ({ toAdd: [] as string[], reads: 0 }));

vi.mock("@/ipc/client", () => ({
  getBackend: () => Promise.resolve({
    itunesSongsToAdd: () => {
      held.reads += 1;
      return Promise.resolve([...held.toAdd]);
    },
  }),
}));

let host: HTMLDivElement;
let root: Root;
let added: string[][];
let asked: number[];
let answer: boolean;
/** What `add` says was tried: all it was handed, unless set. */
let reached: ((paths: string[]) => string[]) | null;

function Probe(props: MusicAutoAdd) {
  useMusicAutoAdd(props);
  return null;
}

const add = (paths: string[]) => {
  added.push(paths);
  return Promise.resolve(reached ? reached(paths) : paths);
};
const ask = (count: number) => {
  asked.push(count);
  return Promise.resolve(answer);
};

async function settle() {
  for (let i = 0; i < 10; i++) await act(() => Promise.resolve());
}

async function render(props: Partial<MusicAutoAdd> = {}) {
  act(() => root.render(<Probe enabled writable trigger="1" ask={ask} add={add} {...props} />));
  await settle();
}

beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  host = document.createElement("div");
  root = createRoot(host);
  added = [];
  asked = [];
  answer = true;
  reached = null;
  Object.assign(held, { toAdd: ["/m/a.mp3", "/m/b.mp3"], reads: 0 });
});

afterEach(() => act(() => root.unmount()));

describe("useMusicAutoAdd", () => {
  it("adds what the ticked playlists hold that the Collection lacks, once a session, as Music changes", async () => {
    await render();
    expect(added).toEqual([["/m/a.mp3", "/m/b.mp3"]]);
    // A refused file is still listed next time: it isn't tried again.
    held.toAdd = ["/m/a.mp3", "/m/c.mp3"];
    await render({ trigger: "2" });
    expect(added).toEqual([["/m/a.mp3", "/m/b.mp3"], ["/m/c.mp3"]]);
    expect(asked).toEqual([]);
  });

  it("tries again what a refused write never reached", async () => {
    reached = (paths) => paths.slice(0, 1);
    await render();
    reached = null;
    await render({ trigger: "2" });
    expect(added).toEqual([["/m/a.mp3", "/m/b.mp3"], ["/m/b.mp3"]]);
  });

  it("reads nothing while off, or while the library can't be written, and starts when it can", async () => {
    await render({ enabled: false });
    await render({ enabled: true, writable: false });
    expect(held.reads).toBe(0);
    expect(added).toEqual([]);
    await render({ writable: true });
    expect(added).toEqual([["/m/a.mp3", "/m/b.mp3"]]);
  });

  it("asks before a large batch, and Not Now leaves it until the switch is turned on again", async () => {
    held.toAdd = Array.from({ length: ASK_ABOVE + 1 }, (_, i) => `/m/${i}.mp3`);
    answer = false;
    await render();
    expect(asked).toEqual([ASK_ABOVE + 1]);
    expect(added).toEqual([]);
    await render({ trigger: "2" });
    expect(asked).toHaveLength(1);
    await render({ enabled: false });
    answer = true;
    await render({ enabled: true, trigger: "3" });
    expect(asked).toHaveLength(2);
    expect(added).toEqual([held.toAdd]);
  });

  it("doesn't ask for a batch at the limit", async () => {
    held.toAdd = Array.from({ length: ASK_ABOVE }, (_, i) => `/m/${i}.mp3`);
    await render();
    expect(asked).toEqual([]);
    expect(added).toHaveLength(1);
  });

  it("asks again after the switch went off and on while it asked, whatever the answer", async () => {
    held.toAdd = Array.from({ length: ASK_ABOVE + 1 }, (_, i) => `/m/${i}.mp3`);
    let answerNow: (yes: boolean) => void = () => undefined;
    const slow = (count: number) => {
      asked.push(count);
      return new Promise<boolean>((resolve) => { answerNow = resolve; });
    };
    await render({ ask: slow });
    await render({ ask: slow, enabled: false });
    answerNow(false);
    await settle();
    await render({ ask: slow, enabled: true, trigger: "2" });
    expect(asked).toHaveLength(2);
    expect(added).toEqual([]);
  });
});

describe("importMusicSongs", () => {
  const files = (n: number) => Array.from({ length: n }, (_, i) => `/m/${i}.mp3`);
  const context = (signal = new AbortController().signal) => ({ signal, update: () => undefined });
  const fine = (paths: string[]): Promise<ImportReport> =>
    Promise.resolve({ imported: paths.length, skipped: [], existing: [], tracks: paths.map((p) => ({ id: p, title: p })) });

  it("analyses what landed and counts only what was reached as tried, even when a later slice fails", async () => {
    let call = 0;
    const slice = (paths: string[]) => (call++ === 0 ? fine(paths) : Promise.reject(new Error("rekordbox is running")));
    const analysed: string[] = [];
    let tried: readonly string[] = [];
    let reloads = 0;
    await expect(importMusicSongs(files(150), { importPathsSlice: slice, reloadLibrary: () => Promise.resolve(void (reloads += 1)) },
      context(), (tracks) => analysed.push(...tracks.map((t) => t.id)), (paths) => { tried = paths; })).rejects.toThrow("rekordbox");
    expect(analysed).toEqual(files(100));
    expect(tried).toEqual(files(100));
    expect(reloads).toBe(1);
  });

  it("counts every path as tried when stopped, as a Stop is Not Now", async () => {
    const stop = new AbortController();
    const slice = (paths: string[]) => {
      stop.abort();
      return fine(paths);
    };
    let tried: readonly string[] = [];
    const done = await importMusicSongs(files(150), { importPathsSlice: slice, reloadLibrary: () => Promise.resolve() },
      context(stop.signal), () => undefined, (paths) => { tried = paths; });
    expect(done.reached).toBe(100);
    expect(tried).toEqual(files(150));
  });

  it("counts nothing as tried when the first slice fails", async () => {
    let tried: readonly string[] | null = null;
    await expect(importMusicSongs(files(3), { importPathsSlice: () => Promise.reject(new Error("refused")), reloadLibrary: () => Promise.resolve() },
      context(), () => undefined, (paths) => { tried = paths; })).rejects.toThrow("refused");
    expect(tried).toEqual([]);
  });
});
