/** @vitest-environment jsdom */
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { __setBackend } from "@/ipc/client";
import type { Backend, MusicLinkState } from "@/ipc/types";
import { ItunesStatus } from "./ItunesStatus";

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
  __setBackend(null);
  host.remove();
});

const link = (over: Partial<MusicLinkState>): MusicLinkState => ({
  mode: "shadow", ticks: [], send: [], sendTop: false, holds: [], suspended: null, paused: false, alerts: [], journal: "/j", ...over,
});
const button = (label: string) => [...host.querySelectorAll("button")].find((b) => b.textContent === label) ?? null;
const noop = () => {};

describe("the iTunes status bar", () => {
  it("shows nothing while there is nothing to say", () => {
    act(() => root.render(<ItunesStatus link={link({})} busy={false} onStop={noop} onShowLog={noop} onChecked={noop} />));
    expect(host.textContent).toBe("");
  });

  it("shows a long edit's progress with Stop, and a short one's not", async () => {
    let hear: (p: { done: number; total: number }) => void = noop;
    __setBackend({ onItunesProgress: (listener: typeof hear) => { hear = listener; return noop; } } as unknown as Backend);
    const onStop = vi.fn();
    await act(async () => { root.render(<ItunesStatus link={link({})} busy onStop={onStop} onShowLog={noop} onChecked={noop} />); await Promise.resolve(); });
    act(() => hear({ done: 1, total: 3 }));
    expect(host.textContent).toBe("");
    act(() => hear({ done: 7, total: 25 }));
    expect(host.textContent).toContain("Sending to Music: 7 of 25");
    act(() => button("Stop")?.click());
    expect(onStop).toHaveBeenCalled();
  });

  it("lists every hold and the suspension, with Show Log and I've Checked It", () => {
    const onChecked = vi.fn();
    const onShowLog = vi.fn();
    const held = link({
      holds: [
        { id: "music:A1", name: "HOUSE", reason: "Music shows 3 entries, not the edit.", at: "" },
        { id: "music:A2", name: "Disco", reason: "An edit was cut off before it finished.", at: "" },
      ],
      suspended: { reason: "Music shows 3 entries, not the edit.", at: "" },
    });
    act(() => root.render(<ItunesStatus link={held} busy={false} onStop={noop} onShowLog={onShowLog} onChecked={onChecked} />));
    expect(host.textContent).toContain("Nothing is sent to Music until you check it there.");
    expect(host.textContent).toContain("HOUSE is on hold: Music shows 3 entries, not the edit.");
    expect(host.textContent).toContain("Disco is on hold: An edit was cut off");
    // The suspension's reason is the hold's: said once.
    expect(host.textContent?.match(/Music shows 3 entries/g)).toHaveLength(1);
    act(() => button("Show Log")?.click());
    act(() => button("I've Checked It in Music")?.click());
    expect(onShowLog).toHaveBeenCalled();
    expect(onChecked).toHaveBeenCalled();
  });

  it("shows a suspension with no hold, as after an unreadable journal", () => {
    const suspended = link({ suspended: { reason: "rbxport's Music journal can't be read.", at: "" } });
    act(() => root.render(<ItunesStatus link={suspended} busy={false} onStop={noop} onShowLog={noop} onChecked={noop} />));
    expect(host.textContent).toContain("rbxport's Music journal can't be read.");
  });
});
