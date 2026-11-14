/** @vitest-environment jsdom */
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { MusicLibrary } from "@/ipc/types";
import { ChoosePlaylists } from "./ChoosePlaylists";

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
    expect(confirmSend).toHaveBeenCalledWith("DJ");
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
    expect(confirmSend).toHaveBeenLastCalledWith("the top level");
    expect(top()?.checked).toBe(false);
    confirmSend.mockResolvedValue(true);
    await act(async () => { top()?.click(); await Promise.resolve(); });
    act(() => button("OK")?.click());
    expect(onSave).toHaveBeenCalledWith({ ticks: ["music:3"], mode: "shadow", send: [], sendTop: true });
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
