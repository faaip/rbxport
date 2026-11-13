/** @vitest-environment jsdom */
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useItunes } from "./useItunes";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

// The backend the hook reaches, as spies, and whether this is a Mac.
const held = vi.hoisted(() => ({
  mac: true,
  heard: true,
  calls: [] as string[],
}));

vi.mock("@/lib/itunes", async (importOriginal) => {
  const original = await importOriginal<typeof import("@/lib/itunes")>();
  return {
    ...original,
    get ITUNES_AVAILABLE() {
      return held.mac;
    },
  };
});

vi.mock("@/ipc/client", () => ({
  getBackend: () => Promise.resolve({
    itunesLibrary: (reload: boolean) => {
      held.calls.push(`library:${reload}`);
      return Promise.resolve({ generation: 1, nodes: [] });
    },
    itunesLinkOpen: (ticks: string[]) => Promise.resolve({ mode: "readOnly", ticks, paused: false, alerts: [], journal: "" }),
    itunesWatch: (on: boolean) => {
      held.calls.push(`watch:${on}`);
      return Promise.resolve(on && held.heard);
    },
    onItunesChanged: () => {
      held.calls.push("subscribe");
      return () => held.calls.push("unsubscribe");
    },
  }),
}));

let host: HTMLDivElement;
let root: Root;

function Probe({ on }: { on: boolean }) {
  useItunes(on, []);
  return null;
}

async function settle() {
  for (let i = 0; i < 10; i++) await act(() => Promise.resolve());
}

beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  held.mac = true;
  held.heard = true;
  held.calls = [];
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

describe("useItunes", () => {
  it("reads nothing from Music, and listens for nothing, while the section is off", async () => {
    act(() => root.render(<Probe on={false} />));
    await settle();
    expect(held.calls).toEqual([]);
  });

  it("does nothing off macOS, even with the preference carried over on", async () => {
    held.mac = false;
    act(() => root.render(<Probe on />));
    await settle();
    expect(held.calls).toEqual([]);
  });

  it("reads once and listens while on, and stops listening when turned off", async () => {
    act(() => root.render(<Probe on />));
    await settle();
    expect(held.calls).toEqual(["library:false", "subscribe", "watch:true"]);
    act(() => root.render(<Probe on={false} />));
    await settle();
    expect(held.calls.slice(3)).toEqual(["unsubscribe", "watch:false"]);
  });

  it("reads again on focus only where Music's change notification is not heard", async () => {
    act(() => root.render(<Probe on />));
    await settle();
    window.dispatchEvent(new Event("focus"));
    await settle();
    expect(held.calls.filter((c) => c === "library:true")).toEqual([]);

    act(() => root.unmount());
    root = createRoot(host);
    held.heard = false;
    held.calls = [];
    act(() => root.render(<Probe on />));
    await settle();
    window.dispatchEvent(new Event("focus"));
    await settle();
    expect(held.calls).toContain("library:true");
  });
});
