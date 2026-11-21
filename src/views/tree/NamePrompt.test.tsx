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

describe("the name prompt", () => {
  it("settles with the typed name, trimmed, and keeps OK greyed while it is blank", () => {
    const settle = vi.fn();
    act(() => root.render(<NamePrompt prompt={{ title: "New Folder", initial: "  Sets  ", settle }} />));
    act(() => button("OK")?.click());
    expect(settle).toHaveBeenCalledWith("Sets");
    act(() => root.render(<NamePrompt key="blank" prompt={{ title: "New Folder", initial: " ", settle }} />));
    expect(button("OK")?.disabled).toBe(true);
  });
});
