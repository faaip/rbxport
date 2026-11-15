/** @vitest-environment jsdom */
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { MusicLibrary } from "@/ipc/types";
import { sendQuestion } from "@/lib/itunesEdit";
import { ChoosePlaylists, sendAllQuestion } from "./ChoosePlaylists";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

const library: MusicLibrary = {
  generation: 1,
  nodes: [
    { id: "music:1", parentId: "", name: "DJ", kind: "folder", depth: 0, count: 0, notDownloaded: 0, expected: { kind: "top", children: [] } },
    { id: "music:2", parentId: "music:1", name: "HOUSE", kind: "playlist", depth: 1, count: 900, notDownloaded: 12, expected: { kind: "top", children: [] } },
    { id: "music:3", parentId: "", name: "Listening", kind: "playlist", depth: 0, count: 40, notDownloaded: 0, expected: { kind: "top", children: [] } },
  ],
};

/** No switch on, and a switch turned on is agreed to. */
const base = { send: [] as string[], sendTop: false, confirmSend: () => Promise.resolve(true) };

const box = (name: string) =>
  [...host.querySelectorAll("label")].find((l) => l.textContent?.includes(name))?.querySelector("input") ?? null;
const all = () => host.querySelector<HTMLInputElement>('input[aria-label="Send edits to every ticked playlist"]');
const button = (label: string) =>
  [...host.querySelectorAll("button")].find((b) => b.textContent === label) ?? null;

describe("Choose Playlists", () => {
  it("shows a ticked folder's playlists as covered, and saves the folder alone", () => {
    const onSave = vi.fn();
    act(() => root.render(
      <ChoosePlaylists {...base} mode="readOnly" library={library} problem="" ticked={["music:2"]} onSave={onSave} onCancel={() => {}} />,
    ));
    act(() => box("DJ")?.click());
    expect(box("HOUSE")?.checked).toBe(true);
    expect(box("HOUSE")?.disabled).toBe(true);
    act(() => button("OK")?.click());
    // HOUSE's own tick is dropped: the folder covers it.
    expect(onSave).toHaveBeenCalledWith({ ticks: ["music:1"], mode: "readOnly", send: [], sendTop: false });
  });

  it("says how many entries have no file on this Mac", () => {
    act(() => root.render(
      <ChoosePlaylists {...base} mode="readOnly" library={library} problem="" ticked={[]} onSave={() => {}} onCancel={() => {}} />,
    ));
    expect(host.textContent).toContain("900 · 12 not downloaded");
  });

  it("keeps a tick whose playlist Music does not list right now", () => {
    const onSave = vi.fn();
    act(() => root.render(
      <ChoosePlaylists {...base} mode="readOnly" library={library} problem="" ticked={["music:404"]} onSave={onSave} onCancel={() => {}} />,
    ));
    act(() => button("OK")?.click());
    expect(onSave).toHaveBeenCalledWith({ ticks: ["music:404"], mode: "readOnly", send: [], sendTop: false });
  });

  it("shows why Music could not be read", () => {
    act(() => root.render(
      <ChoosePlaylists {...base} mode="readOnly" library={null} problem="Allow it in System Settings." ticked={[]} onSave={() => {}} onCancel={() => {}} />,
    ));
    expect(host.textContent).toContain("Allow it in System Settings.");
  });

  const sendBox = (name: string) => host.querySelector<HTMLInputElement>(`input[aria-label="Send edits to ${name}"]`);

  it("offers Send edits only with editing on, and only on what the section shows", () => {
    act(() => root.render(
      <ChoosePlaylists {...base} mode="readOnly" library={library} problem="" ticked={["music:1"]} onSave={() => {}} onCancel={() => {}} />,
    ));
    expect(sendBox("HOUSE")).toBeNull();
    // Mounted afresh, as the dialog is each time it opens.
    act(() => root.render(
      <ChoosePlaylists key="again" {...base} mode="shadow" library={library} problem="" ticked={["music:1"]} onSave={() => {}} onCancel={() => {}} />,
    ));
    expect(sendBox("HOUSE")?.disabled).toBe(false);
    expect(sendBox("Listening")?.disabled).toBe(true);
  });

  it("asks once before a switch goes on, passes a folder's switch down, and saves the folder's alone", async () => {
    const confirmSend = vi.fn(() => Promise.resolve(true));
    const onSave = vi.fn();
    act(() => root.render(
      <ChoosePlaylists {...base} confirmSend={confirmSend} mode="shadow" library={library} problem="" ticked={["music:1", "music:3"]}
        send={["music:2"]} onSave={onSave} onCancel={() => {}} />,
    ));
    await act(async () => { sendBox("DJ")?.click(); await Promise.resolve(); });
    expect(confirmSend).toHaveBeenCalledWith(sendQuestion("DJ"));
    expect(sendBox("DJ")?.checked).toBe(true);
    // HOUSE is in DJ: drawn on, and fixed.
    expect(sendBox("HOUSE")?.checked).toBe(true);
    expect(sendBox("HOUSE")?.disabled).toBe(true);
    // Turning one off asks nothing.
    await act(async () => { sendBox("DJ")?.click(); await Promise.resolve(); });
    expect(confirmSend).toHaveBeenCalledTimes(1);
    await act(async () => { sendBox("DJ")?.click(); await Promise.resolve(); });
    act(() => button("OK")?.click());
    expect(onSave).toHaveBeenCalledWith({ ticks: ["music:1", "music:3"], mode: "shadow", send: ["music:1"], sendTop: false });
  });

  it("leaves a switch off when the question is declined, and asks for the top level too", async () => {
    const confirmSend = vi.fn(() => Promise.resolve(false));
    const onSave = vi.fn();
    act(() => root.render(
      <ChoosePlaylists {...base} confirmSend={confirmSend} mode="shadow" library={library} problem="" ticked={["music:3"]} onSave={onSave} onCancel={() => {}} />,
    ));
    await act(async () => { sendBox("Listening")?.click(); await Promise.resolve(); });
    expect(sendBox("Listening")?.checked).toBe(false);
    const top = () => host.querySelector<HTMLInputElement>('input[aria-label="Send edits to the top level"]');
    await act(async () => { top()?.click(); await Promise.resolve(); });
    expect(confirmSend).toHaveBeenLastCalledWith(sendQuestion("the top level"));
    expect(top()?.checked).toBe(false);
    confirmSend.mockResolvedValue(true);
    await act(async () => { top()?.click(); await Promise.resolve(); });
    act(() => button("OK")?.click());
    expect(onSave).toHaveBeenCalledWith({ ticks: ["music:3"], mode: "shadow", send: [], sendTop: true });
  });

  it("turns Send on for every ticked playlist at once, asking once, and off again", async () => {
    const confirmSend = vi.fn(() => Promise.resolve(true));
    const onSave = vi.fn();
    act(() => root.render(
      <ChoosePlaylists {...base} confirmSend={confirmSend} mode="shadow" library={library} problem="" ticked={["music:1", "music:3"]}
        onSave={onSave} onCancel={() => {}} />,
    ));
    expect(all()?.checked).toBe(false);
    await act(async () => { all()?.click(); await Promise.resolve(); });
    expect(confirmSend).toHaveBeenCalledExactlyOnceWith(sendAllQuestion([{ name: "DJ", folder: true }, { name: "Listening", folder: false }]));
    expect(all()?.checked).toBe(true);
    expect([sendBox("DJ")?.checked, sendBox("HOUSE")?.checked, sendBox("Listening")?.checked]).toEqual([true, true, true]);
    // One box off: no longer all.
    await act(async () => { sendBox("Listening")?.click(); await Promise.resolve(); });
    expect(all()?.checked).toBe(false);
    await act(async () => { all()?.click(); await Promise.resolve(); });
    act(() => button("OK")?.click());
    expect(onSave).toHaveBeenLastCalledWith({ ticks: ["music:1", "music:3"], mode: "shadow", send: ["music:1", "music:3"], sendTop: false });
    // Off again: every box off, without asking.
    await act(async () => { all()?.click(); await Promise.resolve(); });
    expect(confirmSend).toHaveBeenCalledTimes(2);
    act(() => button("OK")?.click());
    expect(onSave).toHaveBeenLastCalledWith({ ticks: ["music:1", "music:3"], mode: "shadow", send: [], sendTop: false });
  });

  it("leaves every box off when the all question is declined", async () => {
    const confirmSend = vi.fn(() => Promise.resolve(false));
    act(() => root.render(
      <ChoosePlaylists {...base} confirmSend={confirmSend} mode="shadow" library={library} problem="" ticked={["music:3"]}
        onSave={() => {}} onCancel={() => {}} />,
    ));
    await act(async () => { all()?.click(); await Promise.resolve(); });
    expect(all()?.checked).toBe(false);
    expect(sendBox("Listening")?.checked).toBe(false);
  });

  it("turns Send on only for what is ticked, never an unticked or smart playlist or the top level", async () => {
    const wider: MusicLibrary = {
      generation: 1,
      nodes: [
        ...library.nodes,
        { id: "music:4", parentId: "", name: "Unticked", kind: "playlist", depth: 0, count: 5, notDownloaded: 0, expected: { kind: "top", children: [] } },
        { id: "music:5", parentId: "", name: "Recent", kind: "smart", depth: 0, count: 5, notDownloaded: 0, expected: { kind: "top", children: [] } },
      ],
    };
    const confirmSend = vi.fn(() => Promise.resolve(true));
    const onSave = vi.fn();
    act(() => root.render(
      <ChoosePlaylists {...base} confirmSend={confirmSend} mode="shadow" library={wider} problem=""
        ticked={["music:1", "music:3", "music:5", "music:404"]} send={["music:404"]} onSave={onSave} onCancel={() => {}} />,
    ));
    await act(async () => { all()?.click(); await Promise.resolve(); });
    expect(confirmSend).toHaveBeenCalledExactlyOnceWith(sendAllQuestion([{ name: "DJ", folder: true }, { name: "Listening", folder: false }]));
    expect(sendBox("Unticked")?.checked).toBe(false);
    expect(sendBox("Recent")).toBeNull();
    act(() => button("OK")?.click());
    // The tick Music doesn't list keeps its switch; nothing else is added.
    expect(onSave).toHaveBeenLastCalledWith({ ticks: ["music:1", "music:3", "music:5", "music:404"], mode: "shadow", send: ["music:404", "music:1", "music:3"], sendTop: false });
    // Off clears every switch, the unlisted one too.
    await act(async () => { all()?.click(); await Promise.resolve(); });
    act(() => button("OK")?.click());
    expect(onSave).toHaveBeenLastCalledWith({ ticks: ["music:1", "music:3", "music:5", "music:404"], mode: "shadow", send: [], sendTop: false });
  });

  it("can't turn on all when only a smart playlist, or nothing, is ticked", () => {
    const smart: MusicLibrary = {
      generation: 1,
      nodes: [{ id: "music:5", parentId: "", name: "Recent", kind: "smart", depth: 0, count: 5, notDownloaded: 0, expected: { kind: "top", children: [] } }],
    };
    act(() => root.render(
      <ChoosePlaylists {...base} mode="shadow" library={smart} problem="" ticked={["music:5"]} onSave={() => {}} onCancel={() => {}} />,
    ));
    expect(all()?.disabled).toBe(true);
    act(() => root.render(
      <ChoosePlaylists {...base} mode="shadow" library={library} problem="" ticked={[]} onSave={() => {}} onCancel={() => {}} />,
    ));
    expect(all()?.disabled).toBe(true);
  });

  it("names what the all switch turns on, and what a folder covers", () => {
    const tail = "Deleting stays off for now.";
    expect(sendAllQuestion([{ name: "Listening", folder: false }])).toBe(
      `Send edits to 1 ticked playlist ("Listening")? Edits to it will change it in Music, your iPhone and other devices. ${tail}`,
    );
    expect(sendAllQuestion([{ name: "DJ", folder: true }])).toBe(
      'Send edits to 1 ticked folder ("DJ"), and to everything in that folder, including playlists added to it later? ' +
        `Edits to it will change it in Music, your iPhone and other devices. ${tail}`,
    );
    const five = ["DJ", "Sets", "A", "B", "C"].map((name, i) => ({ name, folder: i < 2 }));
    expect(sendAllQuestion(five)).toBe(
      'Send edits to 3 ticked playlists and 2 ticked folders ("DJ", "Sets", "A" and 2 more), and to everything in those folders, including playlists added to them later? ' +
        `Edits to them will change them in Music, your iPhone and other devices. ${tail}`,
    );
  });

  it("drops a switch on a playlist the section no longer shows", () => {
    const onSave = vi.fn();
    act(() => root.render(
      <ChoosePlaylists {...base} mode="shadow" library={library} problem="" ticked={["music:3"]} send={["music:3", "music:2", "music:404"]}
        onSave={onSave} onCancel={() => {}} />,
    ));
    act(() => box("Listening")?.click());
    act(() => button("OK")?.click());
    // HOUSE is not shown, Listening was unticked; one Music doesn't list now is kept.
    expect(onSave).toHaveBeenCalledWith({ ticks: [], mode: "shadow", send: ["music:404"], sendTop: false });
  });
});
