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

const box = (name: string) =>
  [...host.querySelectorAll("label")].find((l) => l.textContent?.includes(name))?.querySelector("input") ?? null;
const button = (label: string) =>
  [...host.querySelectorAll("button")].find((b) => b.textContent === label) ?? null;

describe("Choose Playlists", () => {
  it("shows a ticked folder's playlists as covered, and saves the folder alone", () => {
    const onSave = vi.fn();
    act(() => root.render(
      <ChoosePlaylists sending={false} library={library} problem="" ticked={["music:2"]} onSave={onSave} onCancel={() => {}} />,
    ));
    act(() => box("DJ")?.click());
    expect(box("HOUSE")?.checked).toBe(true);
    expect(box("HOUSE")?.disabled).toBe(true);
    act(() => button("OK")?.click());
    // HOUSE's own tick is dropped: the folder covers it.
    expect(onSave).toHaveBeenCalledWith(["music:1"]);
  });

  it("says how many entries have no file on this Mac", () => {
    act(() => root.render(
      <ChoosePlaylists sending={false} library={library} problem="" ticked={[]} onSave={() => {}} onCancel={() => {}} />,
    ));
    expect(host.textContent).toContain("900 · 12 not downloaded");
  });

  it("keeps a tick whose playlist Music does not list right now", () => {
    const onSave = vi.fn();
    act(() => root.render(
      <ChoosePlaylists sending={false} library={library} problem="" ticked={["music:404"]} onSave={onSave} onCancel={() => {}} />,
    ));
    act(() => button("OK")?.click());
    expect(onSave).toHaveBeenCalledWith(["music:404"]);
  });

  it("shows why Music could not be read", () => {
    act(() => root.render(
      <ChoosePlaylists sending={false} library={null} problem="Allow it in System Settings." ticked={[]} onSave={() => {}} onCancel={() => {}} />,
    ));
    expect(host.textContent).toContain("Allow it in System Settings.");
  });

  it("has no editing switches: sending to Music is set in Settings", () => {
    act(() => root.render(
      <ChoosePlaylists sending={false} library={library} problem="" ticked={["music:1"]} onSave={() => {}} onCancel={() => {}} />,
    ));
    expect(host.querySelector('input[aria-label^="Send edits"]')).toBeNull();
    expect(host.querySelector('input[type="radio"]')).toBeNull();
    expect(host.textContent).not.toContain("Send edits to Music is on");
    act(() => root.render(
      <ChoosePlaylists sending library={library} problem="" ticked={["music:1"]} onSave={() => {}} onCancel={() => {}} />,
    ));
    expect(host.textContent).toContain("Send edits to Music is on: edits to what you tick here change it in Music.");
  });
});
