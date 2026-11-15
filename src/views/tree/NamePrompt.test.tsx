/** @vitest-environment jsdom */
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { NamePrompt } from "./NamePrompt";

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

const button = (label: string) => [...host.querySelectorAll("button")].find((b) => b.textContent === label) ?? null;
const TEXT = "Send edits is off for the top level: this will only be checked, not made in Music.";

describe("the name prompt", () => {
  it("says a warning before the name is typed, and drops it once its button took", async () => {
    let took = false;
    const run = vi.fn(() => Promise.resolve(took));
    const settle = vi.fn();
    act(() => root.render(<NamePrompt prompt={{ title: "New Playlist", initial: "Untitled Playlist", settle, warning: { text: TEXT, action: "Turn on for the top level", run } }} />));
    expect(host.textContent).toContain(TEXT);
    // Declined: the warning stays.
    await act(async () => { button("Turn on for the top level")?.click(); await Promise.resolve(); });
    expect(host.textContent).toContain(TEXT);
    took = true;
    await act(async () => { button("Turn on for the top level")?.click(); await Promise.resolve(); });
    expect(run).toHaveBeenCalledTimes(2);
    expect(host.textContent).not.toContain(TEXT);
    act(() => button("OK")?.click());
    expect(settle).toHaveBeenCalledWith("Untitled Playlist");
  });

  it("has no warning unless given one", () => {
    act(() => root.render(<NamePrompt prompt={{ title: "New Folder", initial: "Untitled Folder", settle: () => undefined }} />));
    expect(host.querySelector("[role=alert]")).toBeNull();
  });
});
