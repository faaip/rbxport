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
  mode: "shadow", ticks: [], send: [], sendTop: false, holds: [], suspended: null, paused: false, journal: "/j", pending: [], late: [], ...over,
});
const button = (label: string) => [...host.querySelectorAll("button")].find((b) => b.textContent === label) ?? null;
const noop = () => {};

describe("the iTunes status bar", () => {
  it("shows nothing while there is nothing to say", () => {
    act(() => root.render(<ItunesStatus link={link({})} busy={false} onStop={noop} onShowLog={noop} onChecked={noop} onThatWasMe={noop} />));
    expect(host.textContent).toBe("");
  });

  it("says what is waiting for Music's library, and what an Undo is doing", () => {
    const one = { id: "music:1", label: "New Playlist stage1 A (iTunes)", gone: false };
    act(() => root.render(<ItunesStatus link={link({ pending: [one] })} busy={false} onStop={noop} onShowLog={noop} onChecked={noop} onThatWasMe={noop} />));
    expect(host.textContent).toBe("Waiting for Music's library to show: New Playlist stage1 A");
    act(() => root.render(<ItunesStatus link={link({ pending: [one, { ...one, id: "music:2" }] })} busy={false} onStop={noop} onShowLog={noop} onChecked={noop} onThatWasMe={noop} />));
    expect(host.textContent).toBe("Waiting for Music's library to show 2 edits…");
    act(() => root.render(<ItunesStatus link={link({ pending: [one] })} busy={false} onStop={noop} onShowLog={noop} onChecked={noop} onThatWasMe={noop} working="Undoing in Music: Rename A…" />));
    expect(host.textContent).toBe("Undoing in Music: Rename A…");
  });

  it("warns of an edit Music's library still doesn't show, with Reload and OK", () => {
    const onReload = vi.fn();
    const onClearLate = vi.fn();
    act(() => root.render(<ItunesStatus link={link({ late: ["Rename “A” (iTunes)"] })} busy={false} onStop={noop} onShowLog={noop} onChecked={noop} onThatWasMe={noop} onReload={onReload} onClearLate={onClearLate} />));
    expect(host.textContent).toContain("Music's library still doesn't show Rename “A”.");
    act(() => button("Reload")?.click());
    act(() => button("OK")?.click());
    expect(onReload).toHaveBeenCalled();
    expect(onClearLate).toHaveBeenCalled();
  });

  it("keeps an edit checked, not sent, in view until OK", () => {
    const onDismiss = vi.fn();
    const onShowLog = vi.fn();
    const notSent = { text: "Checked, not sent (Send edits is off for the top level). Music would make \"A\". All checks matched.", failed: false };
    act(() => root.render(<ItunesStatus link={link({})} busy={false} onStop={noop} onShowLog={onShowLog} onChecked={noop} onThatWasMe={noop} notSent={notSent} onDismissNotSent={onDismiss} />));
    expect(host.textContent).toContain(notSent.text);
    act(() => button("Show Log")?.click());
    act(() => button("OK")?.click());
    expect(onShowLog).toHaveBeenCalled();
    expect(onDismiss).toHaveBeenCalled();
    // A check that failed is said as an alert.
    act(() => root.render(<ItunesStatus link={link({})} busy={false} onStop={noop} onShowLog={noop} onChecked={noop} onThatWasMe={noop} notSent={{ ...notSent, failed: true }} onDismissNotSent={noop} />));
    expect(host.querySelector("[role=alert]")?.className).toMatch(/alert/);
  });

  it("shows a long edit's progress with Stop, and a short one's not", async () => {
    let hear: (p: { done: number; total: number }) => void = noop;
    __setBackend({ onItunesProgress: (listener: typeof hear) => { hear = listener; return noop; } } as unknown as Backend);
    const onStop = vi.fn();
    await act(async () => { root.render(<ItunesStatus link={link({})} busy onStop={onStop} onShowLog={noop} onChecked={noop} onThatWasMe={noop} />); await Promise.resolve(); });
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
        { id: "music:A1", name: "HOUSE", reason: "Music shows 3 entries, not the edit.", at: "", shrink: false },
        { id: "music:A2", name: "Disco", reason: "An edit was cut off before it finished.", at: "", shrink: false },
      ],
      suspended: { reason: "Music shows 3 entries, not the edit.", at: "" },
    });
    act(() => root.render(<ItunesStatus link={held} busy={false} onStop={noop} onShowLog={onShowLog} onChecked={onChecked} onThatWasMe={noop} />));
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
    act(() => root.render(<ItunesStatus link={suspended} busy={false} onStop={noop} onShowLog={noop} onChecked={noop} onThatWasMe={noop} />));
    expect(host.textContent).toContain("rbxport's Music journal can't be read.");
  });

  it("gives a playlist that shrank in Music its own That Was Me, apart from I've Checked It", () => {
    const onChecked = vi.fn();
    const onThatWasMe = vi.fn();
    const shrank = link({ holds: [{ id: "music:A1", name: "HOUSE", reason: "it lost 37 entries in Music (40 before).", at: "", shrink: true }] });
    act(() => root.render(<ItunesStatus link={shrank} busy={false} onStop={noop} onShowLog={noop} onChecked={onChecked} onThatWasMe={onThatWasMe} />));
    expect(host.textContent).toContain("HOUSE is on hold: it lost 37 entries");
    // Nothing was sent that went wrong: no I've Checked It, and no line
    // saying sending stopped.
    expect(button("I've Checked It in Music")).toBeNull();
    expect(host.textContent).not.toContain("Nothing is sent to Music");
    act(() => button("That Was Me")?.click());
    expect(onThatWasMe).toHaveBeenCalledWith("music:A1");
    // With a hold after a sent edit too, each keeps its own button.
    const both = link({
      holds: [...shrank.holds, { id: "music:A2", name: "Disco", reason: "An edit was cut off before it finished.", at: "", shrink: false }],
      suspended: { reason: "An edit was cut off before it finished.", at: "" },
    });
    act(() => root.render(<ItunesStatus link={both} busy={false} onStop={noop} onShowLog={noop} onChecked={onChecked} onThatWasMe={onThatWasMe} />));
    expect(button("I've Checked It in Music")).not.toBeNull();
    expect([...host.querySelectorAll("button")].filter((b) => b.textContent === "That Was Me")).toHaveLength(1);
  });
});
