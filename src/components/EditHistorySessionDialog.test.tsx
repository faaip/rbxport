/** @vitest-environment jsdom */
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { HistorySession } from "@/ipc/types";
import { EditHistorySessionDialog } from "./EditHistorySessionDialog";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  HTMLDialogElement.prototype.showModal = vi.fn();
  HTMLDialogElement.prototype.close = vi.fn();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

function open(session: HistorySession) {
  const onSave = vi.fn();
  act(() => root.render(<EditHistorySessionDialog session={session} venues={["Tresor"]} onSave={onSave} onCancel={() => {}} />));
  return onSave;
}

function type(input: HTMLInputElement | null | undefined, value: string) {
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
    input!.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

const fields = () => [...host.querySelectorAll<HTMLInputElement>('input[type="text"]')];
const date = () => host.querySelector<HTMLInputElement>('input[type="date"]');
const save = () => [...host.querySelectorAll("button")].find(button => button.textContent === "Save")!;

describe("Edit Session", () => {
  it("reads a session's name into its parts and saves the name they make with the day", () => {
    const onSave = open({ name: "2026-12-06 Klubnacht @ Tresor (1)", date: "2026-12-06", refusal: null });
    const [party, venue, note] = fields();
    expect([party?.value, venue?.value, note?.value]).toEqual(["Klubnacht", "Tresor", ""]);
    expect(save().disabled).toBe(true);
    type(note, " ");
    expect(save().disabled).toBe(true);
    type(note, "b2b with Selma");
    type(date(), "2026-12-05");
    expect(host.textContent).toContain("→ 2026-12-05 Klubnacht @ Tresor · b2b with Selma");
    act(() => save().click());
    expect(onSave).toHaveBeenCalledWith("2026-12-05 Klubnacht @ Tresor · b2b with Selma", "2026-12-05");
  });

  it("gives a default name a new day, and a name typed in rekordbox keeps it until a field changes", () => {
    const onSave = open({ name: "USB HISTORY 2026-11-28", date: "2026-11-28", refusal: null });
    type(date(), "2026-11-21");
    act(() => save().click());
    expect(onSave).toHaveBeenCalledWith("USB HISTORY 2026-11-21", "2026-11-21");
    act(() => root.unmount());
    root = createRoot(host);
    const again = open({ name: "Warm-up set", date: "2026-11-28", refusal: null });
    type(date(), "2026-11-21");
    act(() => save().click());
    expect(again).toHaveBeenCalledWith("Warm-up set", "2026-11-21");
  });

  it("waits for a day for a session that has none", () => {
    const onSave = open({ name: "Warm-up", date: "", refusal: null });
    expect(save().disabled).toBe(true);
    type(date(), "2026-11-21");
    act(() => save().click());
    expect(onSave).toHaveBeenCalledWith("Warm-up", "2026-11-21");
  });

  it("says why a session can't be edited, and can't be saved", () => {
    open({ name: "HISTORY 001 (USB a310e9)", date: "2026-12-08", refusal: "Import its USB stick again to date it, then edit it." });
    expect(host.textContent).toContain("Import its USB stick again");
    expect(fields().every(input => input.disabled)).toBe(true);
    expect(save().disabled).toBe(true);
  });
});
