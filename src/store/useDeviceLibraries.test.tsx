/** @vitest-environment jsdom */
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { Device, DeviceLibrary } from "@/ipc/types";
import { useDeviceLibraries, type DeviceLibraries } from "./useDeviceLibraries";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

const held = vi.hoisted(() => ({
  /** Each read waits here until the test lets it answer. */
  answers: [] as Array<() => void>,
  edits: [] as unknown[][],
}));

vi.mock("@/ipc/client", () => ({
  getBackend: () => Promise.resolve({
    deviceLibraries: () => new Promise<DeviceLibrary[]>((resolve) => { held.answers.push(() => resolve([])); }),
    devicePlaylistEdit: (...args: unknown[]) => {
      held.edits.push(args);
      return Promise.resolve({ changed: 1 });
    },
  }),
}));

const stick = (stickId: string): Device => ({
  name: "USB", path: "/Volumes/USB", totalBytes: 1, freeBytes: 1, removable: true, volumeId: "dev:1", stickId, export: null,
});

let host: HTMLDivElement;
let root: Root;
let hook: DeviceLibraries;

function Probe({ devices }: { devices: readonly Device[] }) {
  hook = useDeviceLibraries(devices);
  return null;
}

async function settle() {
  for (let i = 0; i < 10; i++) await act(() => Promise.resolve());
}

function answerReads() {
  const waiting = held.answers.splice(0);
  for (const answer of waiting) answer();
}

beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  host = document.createElement("div");
  root = createRoot(host);
  held.answers = [];
  held.edits = [];
});

afterEach(() => act(() => root.unmount()));

/**
 * A tree edit carries the stick the tree was read from, taken when the user
 * acted: another stick swapped in at the path while a question was open is
 * refused by the backend (docs/plans/sync-safety.md §1).
 */
it("keeps the id of the stick the tree shows until a read of another stick lands, and edits with the id it is given", async () => {
  act(() => root.render(<Probe devices={[stick("UUID-A")]} />));
  act(() => hook.expand({ id: "device:/Volumes/USB", name: "USB", kind: "device", depth: 0 }));
  await settle();
  expect(hook.stickIdOf("/Volumes/USB")).toBeUndefined();
  answerReads();
  await settle();
  expect(hook.stickIdOf("/Volumes/USB")).toBe("UUID-A");

  // The user chooses Delete; the id is taken before the confirm opens.
  const expected = hook.stickIdOf("/Volumes/USB");
  // Another stick appears at the path while the confirm is open: it is read
  // again, and until that read lands the tree still shows stick A.
  act(() => root.render(<Probe devices={[stick("UUID-B")]} />));
  await settle();
  expect(hook.stickIdOf("/Volumes/USB")).toBe("UUID-A");
  answerReads();
  await settle();
  expect(hook.stickIdOf("/Volumes/USB")).toBe("UUID-B");

  // The edit reads the stick again once it is made.
  let done = false;
  void hook.edit("/Volumes/USB", "deviceLibrary", { kind: "delete", id: "7" }, expected).then(() => { done = true; });
  await settle();
  answerReads();
  await settle();
  expect(done).toBe(true);
  expect(held.edits[0]?.[3]).toBe("UUID-A");
});
