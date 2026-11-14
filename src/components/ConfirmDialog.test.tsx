/** @vitest-environment jsdom */
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { confirmHandler } from "@/ipc/confirmHost";
import { ConfirmHost } from "./ConfirmDialog";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  act(() => root.render(<ConfirmHost />));
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

const buttons = () => [...host.querySelectorAll("button")];

it("asks in its own window, with No focused, and answers with the button pressed", async () => {
  let answer: Promise<boolean> | undefined;
  act(() => { answer = confirmHandler()?.("Remove 495 tracks?"); });
  expect(host.textContent).toContain("Remove 495 tracks?");
  expect(document.activeElement?.textContent).toBe("No");
  act(() => buttons().find((b) => b.textContent === "Yes")?.click());
  await expect(answer).resolves.toBe(true);
  expect(host.textContent).toBe("");
});

it("answers no on Escape and asks a second question after the first", async () => {
  let first: Promise<boolean> | undefined;
  let second: Promise<boolean> | undefined;
  act(() => {
    first = confirmHandler()?.("One?", { yes: "OK", no: "Cancel" });
    second = confirmHandler()?.("Two?");
  });
  expect(host.textContent).toContain("One?");
  expect(buttons().map((b) => b.textContent)).toEqual(["Cancel", "OK"]);
  act(() => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })); });
  await expect(first).resolves.toBe(false);
  expect(host.textContent).toContain("Two?");
  act(() => buttons().find((b) => b.textContent === "Yes")?.click());
  await expect(second).resolves.toBe(true);
});

it("asks above other dialogs that share its backdrop, such as Choose Playlists", () => {
  const css = readFileSync(join(__dirname, "ConfirmDialog.module.css"), "utf8");
  const level = (rule: string) => Number(new RegExp(`\\.${rule} \\{[^}]*z-index: (\\d+)`).exec(css)?.[1]);
  expect(level("asking")).toBeGreaterThan(level("backdrop"));
  act(() => { void confirmHandler()?.("Send edits?"); });
  expect(host.querySelector("[role=presentation]")?.className).toContain("asking");
  act(() => buttons().find((b) => b.textContent === "No")?.click());
});

it("answers No on Escape without the dialog behind it seeing the key", async () => {
  const behind = vi.fn();
  window.addEventListener("keydown", behind);
  let answer: Promise<boolean> | undefined;
  act(() => { answer = confirmHandler()?.("Send edits?"); });
  act(() => { document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
  await expect(answer).resolves.toBe(false);
  expect(behind).not.toHaveBeenCalled();
  window.removeEventListener("keydown", behind);
});
