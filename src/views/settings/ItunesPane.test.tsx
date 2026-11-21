/** @vitest-environment jsdom */
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { DEFAULT_PREFERENCES } from "@/lib/preferences";
import { PreferencesProvider } from "@/store/usePreferences";
import { DELETES_QUESTION, ItunesPane, sendEditsQuestion } from "./ItunesPane";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

const held = vi.hoisted(() => ({
  link: null as null | { mode: "readOnly" | "shadow"; ticks: string[]; sendDeletes?: boolean },
  answer: true,
  asked: [] as string[],
  modes: [] as string[],
  fail: "",
  changed: null as (() => void) | null,
}));

vi.mock("@/ipc/client", () => ({
  getBackend: () => Promise.resolve({
    itunesLinkState: () => (held.link ? Promise.resolve({ ...held.link }) : Promise.reject(new Error("Turn the iTunes section on first."))),
    onItunesLinkChanged: (listener: () => void) => {
      held.changed = listener;
      return () => { held.changed = null; };
    },
    confirm: (message: string) => {
      held.asked.push(message);
      return Promise.resolve(held.answer);
    },
    itunesSetDeletes: (on: boolean) => {
      held.modes.push(`deletes:${on}`);
      held.link = { ...(held.link ?? { mode: "shadow", ticks: [] }), sendDeletes: on };
      return Promise.resolve({ ...held.link });
    },
    itunesSetMode: (mode: "readOnly" | "shadow") => {
      held.modes.push(mode);
      if (held.fail !== "") return Promise.reject(new Error(held.fail));
      held.link = { ...(held.link ?? { ticks: [] }), mode };
      return Promise.resolve({ ...held.link });
    },
  }),
}));

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  Object.assign(held, { link: { mode: "readOnly", ticks: ["music:1", "music:2"] }, answer: true, asked: [], modes: [], fail: "", changed: null });
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

async function settle() {
  for (let i = 0; i < 10; i++) await act(() => Promise.resolve());
}

async function render(itunes = true, update = vi.fn(), itunesAddSongs = false) {
  act(() => root.render(
    <PreferencesProvider value={{ preferences: { ...DEFAULT_PREFERENCES, view: { ...DEFAULT_PREFERENCES.view, itunes, itunesAddSongs } }, update, reset: vi.fn() }}>
      <ItunesPane />
    </PreferencesProvider>,
  ));
  await settle();
}

const toggle = () => host.querySelector<HTMLInputElement>('input[aria-labelledby$="-send"]');
const deletes = () => host.querySelector<HTMLInputElement>('input[aria-labelledby$="-delete"]');

it("asks before sending, names how many ticked lists it covers, and turns sending on", async () => {
  await render();
  expect(host.textContent).toContain("Send edits to Music");
  expect(host.textContent).toContain("Default: Off");
  expect(toggle()?.checked).toBe(false);
  held.answer = false;
  act(() => toggle()?.click());
  await settle();
  expect(held.modes).toEqual([]);
  expect(toggle()?.checked).toBe(false);
  held.answer = true;
  act(() => toggle()?.click());
  await settle();
  expect(held.asked).toEqual([sendEditsQuestion(2), sendEditsQuestion(2)]);
  expect(held.modes).toEqual(["shadow"]);
  expect(toggle()?.checked).toBe(true);
});

it("turns sending off without asking", async () => {
  held.link = { mode: "shadow", ticks: [] };
  await render();
  expect(toggle()?.checked).toBe(true);
  act(() => toggle()?.click());
  await settle();
  expect(held.asked).toEqual([]);
  expect(held.modes).toEqual(["readOnly"]);
  expect(toggle()?.checked).toBe(false);
});

it("says why it could not turn on, and stays off", async () => {
  held.fail = "Music isn't open.";
  await render();
  act(() => toggle()?.click());
  await settle();
  expect(host.textContent).toContain("Music isn't open.");
  expect(toggle()?.checked).toBe(false);
});

it("is greyed out while the iTunes section is off, or its link isn't open", async () => {
  await render(false);
  expect(toggle()?.disabled).toBe(true);
  expect(host.textContent).toContain("Turn on iTunes in View");
  held.link = null;
  await render(true);
  expect(toggle()?.disabled).toBe(true);
  expect(host.textContent).toContain("Open the iTunes section");
});

it("follows a change made in another window", async () => {
  await render();
  held.link = { mode: "shadow", ticks: [] };
  act(() => held.changed?.());
  await settle();
  expect(toggle()?.checked).toBe(true);
});

it("words the question for one list, and for none", () => {
  expect(sendEditsQuestion(1)).toBe(
    "Send edits to Music? Edits to the 1 ticked playlist or folder and new playlists under iTunes will change them in Music, your iPhone and other devices. Songs are never deleted from your library.",
  );
  expect(sendEditsQuestion(0)).toContain("Edits to new playlists under iTunes");
});

it("offers deleting only while edits are sent, asks before turning it on, and turns it off without asking", async () => {
  await render();
  expect(deletes()?.disabled).toBe(true);
  held.link = { mode: "shadow", ticks: [] };
  act(() => held.changed?.());
  await settle();
  expect(deletes()?.disabled).toBe(false);
  expect(deletes()?.checked).toBe(false);
  act(() => deletes()?.click());
  await settle();
  expect(held.asked).toEqual([DELETES_QUESTION]);
  expect(held.modes).toEqual(["deletes:true"]);
  expect(deletes()?.checked).toBe(true);
  act(() => deletes()?.click());
  await settle();
  expect(held.asked).toHaveLength(1);
  expect(held.modes).toEqual(["deletes:true", "deletes:false"]);
});

const addSongs = () => host.querySelector<HTMLInputElement>('input[aria-labelledby$="-add"]');

it("turns Add songs to the Collection on and off as a preference, off by default, and greys it while the section is off", async () => {
  expect(DEFAULT_PREFERENCES.view.itunesAddSongs).toBe(false);
  const update = vi.fn();
  await render(true, update);
  expect(addSongs()?.checked).toBe(false);
  act(() => addSongs()?.click());
  expect(update).toHaveBeenLastCalledWith("view", { itunesAddSongs: true });
  await render(true, update, true);
  expect(addSongs()?.checked).toBe(true);
  act(() => addSongs()?.click());
  expect(update).toHaveBeenLastCalledWith("view", { itunesAddSongs: false });
  expect(held.modes).toEqual([]);
  await render(false, update);
  expect(addSongs()?.disabled).toBe(true);
});
