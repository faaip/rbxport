/** @vitest-environment jsdom */
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { TreeNode } from "@/ipc/types";
import { TreeView } from "./TreeView";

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

const playlist: TreeNode = {
  id: "devlib:pdb:node:7:/Volumes/TEST", name: "Set", kind: "devicePlaylist", depth: 0, childCount: 1,
};

function render(canDropToDevicePlaylists: boolean, onDropDeviceTracks: (node: TreeNode) => void) {
  act(() => root.render(<TreeView
    nodes={[playlist]}
    selectedId={playlist.id}
    onSelect={() => {}}
    dragging
    canDropToDevicePlaylists={canDropToDevicePlaylists}
    onDropDeviceTracks={onDropDeviceTracks}
  />));
}

describe("TreeView device playlist drops", () => {
  it("accepts a collection track drag and routes the exact device playlist", () => {
    const dropped = vi.fn();
    render(true, dropped);
    const row = host.querySelector("[data-device-track-drop]");
    expect(row).not.toBeNull();

    const over = new Event("dragover", { bubbles: true, cancelable: true });
    Object.defineProperty(over, "dataTransfer", { value: { dropEffect: "none", types: [] } });
    act(() => { row?.dispatchEvent(over); });
    expect(over.defaultPrevented).toBe(true);
    expect((over as DragEvent).dataTransfer?.dropEffect).toBe("copy");

    act(() => { row?.dispatchEvent(new Event("drop", { bubbles: true, cancelable: true })); });
    expect(dropped).toHaveBeenCalledWith(playlist);
  });

  it("does not expose a device playlist as a target for device row ids", () => {
    const dropped = vi.fn();
    act(() => root.render(<TreeView
      nodes={[playlist]}
      selectedId={playlist.id}
      onSelect={() => {}}
      dragging
      canDropToDevicePlaylists={false}
      onDropDeviceTracks={dropped}
    />));
    const row = host.querySelector("[data-kind='devicePlaylist']");
    expect(row?.hasAttribute("data-device-track-drop")).toBe(false);
    const over = new Event("dragover", { bubbles: true, cancelable: true });
    Object.defineProperty(over, "dataTransfer", { value: { dropEffect: "none", types: [] } });
    act(() => { row?.dispatchEvent(over); });
    expect(over.defaultPrevented).toBe(false);
    act(() => { row?.dispatchEvent(new Event("drop", { bubbles: true, cancelable: true })); });
    expect(dropped).not.toHaveBeenCalled();
  });
});

describe("TreeView playlist context export", () => {
  const selected: TreeNode = { id: "playlist-selected", name: "Selected", kind: "playlist", depth: 0, childCount: 1 };
  const clicked: TreeNode = { id: "playlist-clicked", name: "Clicked", kind: "playlist", depth: 0, childCount: 1 };

  it("passes the right-clicked playlist and chosen USB path to export", () => {
    const onExport = vi.fn();
    act(() => root.render(<TreeView
      nodes={[selected, clicked]}
      selectedId={selected.id}
      onSelect={() => {}}
      onExport={onExport}
      exportDevices={[{ id: "/Volumes/DJ STICK", name: "DJ STICK" }]}
    />));

    const row = host.querySelector('[role="treeitem"][data-kind="playlist"]:nth-child(2)');
    expect(row).not.toBeNull();
    act(() => { row?.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true })); });
    const exportItem = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')]
      .find((item) => item.textContent === "Export Playlist");
    expect(exportItem).toBeDefined();
    act(() => { exportItem?.dispatchEvent(new MouseEvent("mouseover", { bubbles: true })); });
    const stick = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')]
      .find((item) => item.textContent === "DJ STICK");
    expect(stick).toBeDefined();
    act(() => { stick?.click(); });
    expect(onExport).toHaveBeenCalledExactlyOnceWith(clicked, "/Volumes/DJ STICK");
  });
});

describe("the iTunes rail button", () => {
  const rail = () => [...host.querySelectorAll<HTMLButtonElement>('[role="tab"]')].map((b) => b.getAttribute("aria-label"));

  it("is not drawn while the iTunes section is off, so the rail is as it was", () => {
    act(() => root.render(<TreeView nodes={[{ id: "all", name: "All Tracks", kind: "allTracks", depth: 0 }]} selectedId={null} onSelect={() => {}} />));
    expect(rail()).not.toContain("iTunes");
    expect(rail()).toContain("Explorer");
  });

  it("is drawn, before the Explorer, once the section is on", () => {
    const nodes: TreeNode[] = [
      { id: "all", name: "All Tracks", kind: "allTracks", depth: 0 },
      { id: "itunes", name: "iTunes", kind: "itunes", depth: 0, expanded: true },
    ];
    act(() => root.render(<TreeView nodes={nodes} selectedId={null} onSelect={() => {}} />));
    const labels = rail();
    expect(labels.indexOf("iTunes")).toBeGreaterThan(-1);
    expect(labels.indexOf("iTunes")).toBeLessThan(labels.indexOf("Explorer"));
  });

  it("draws Music's lists at the top level and opens the heading's menu on the empty space", () => {
    const choose = vi.fn();
    const reload = vi.fn();
    const nodes: TreeNode[] = [
      { id: "itunes", name: "iTunes", kind: "itunes", depth: 0, expanded: true },
      { id: "music:1", name: "DJ", kind: "itunesFolder", depth: 1, expanded: true },
      { id: "music:2", name: "HOUSE", kind: "itunesPlaylist", depth: 2 },
    ];
    act(() => root.render(
      <TreeView nodes={nodes} selectedId="music:2" onSelect={() => {}} onChooseItunesPlaylists={choose} onReloadItunes={reload} />,
    ));
    const rows = [...host.querySelectorAll<HTMLElement>('[role="treeitem"]')];
    expect(rows.map((row) => row.textContent?.trim())).toEqual(["DJ", "HOUSE"]);
    expect(rows[0]?.style.paddingLeft).toBe("14px");
    const item = (label: string) => [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) => el.textContent?.includes(label));
    // Below the last list, so a pane full of lists still has room for it.
    const space = host.querySelector('[data-itunes-space]');
    expect(space).not.toBeNull();
    act(() => {
      space?.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 5, clientY: 5 }));
    });
    expect(document.querySelector('[role="menu"]')?.getAttribute("aria-label")).toBe("iTunes");
    expect(item("Choose Playlists")).toBeDefined();
    act(() => {
      item("Reload iTunes Library")?.click();
    });
    expect(reload).toHaveBeenCalledTimes(1);
    expect(choose).not.toHaveBeenCalled();
  });

  it("opens no Music menu on the empty space of another section", () => {
    const nodes: TreeNode[] = [
      { id: "all", name: "All Tracks", kind: "allTracks", depth: 0 },
      { id: "itunes", name: "iTunes", kind: "itunes", depth: 0, expanded: true },
    ];
    act(() => root.render(<TreeView nodes={nodes} selectedId="all" onSelect={() => {}} onChooseItunesPlaylists={() => {}} />));
    expect(host.querySelector('[data-itunes-space]')).toBeNull();
    act(() => {
      host.querySelector('[role="tree"]')?.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 5, clientY: 5 }));
    });
    expect(document.querySelector('[role="menu"]')).toBeNull();
  });

  it("draws a spinner beside the line saying Music is being read, and only there", () => {
    const nodes: TreeNode[] = [
      { id: "itunes", name: "iTunes", kind: "itunes", depth: 0, expanded: true },
      { id: "itunes:loading", name: "Reading your Music library…", kind: "note", depth: 1, loading: true },
    ];
    act(() => root.render(<TreeView nodes={nodes} selectedId="itunes" onSelect={() => {}} />));
    const rows = [...host.querySelectorAll<HTMLElement>('[role="treeitem"]')];
    expect(rows.map((r) => r.textContent?.trim())).toEqual(["Reading your Music library…"]);
    expect(rows[0]?.querySelector("svg.lucide-loader-circle")).not.toBeNull();
    act(() => root.render(<TreeView nodes={[nodes[0]!, { id: "itunes:choose", name: "Right-click here to choose playlists", kind: "note", depth: 1 }]} selectedId="itunes" onSelect={() => {}} />));
    expect(host.querySelector("svg.lucide-loader-circle")).toBeNull();
  });

  it("selects the first list from the rail, or the heading while nothing is ticked", () => {
    const onSelect = vi.fn();
    const click = () => act(() => {
      [...host.querySelectorAll<HTMLButtonElement>('[role="tab"]')].find((b) => b.getAttribute("aria-label") === "iTunes")?.click();
    });
    const heading: TreeNode = { id: "itunes", name: "iTunes", kind: "itunes", depth: 0, expanded: true };
    const all: TreeNode = { id: "all", name: "All Tracks", kind: "allTracks", depth: 0 };
    act(() => root.render(<TreeView nodes={[all, heading, { id: "itunes:choose", name: "Right-click here to choose playlists", kind: "note", depth: 1 }]} selectedId="all" onSelect={onSelect} />));
    click();
    expect(onSelect).toHaveBeenLastCalledWith(heading);
    act(() => root.render(<TreeView nodes={[all, heading, { id: "music:2", name: "HOUSE", kind: "itunesPlaylist", depth: 1 }]} selectedId="all" onSelect={onSelect} />));
    click();
    expect(onSelect.mock.lastCall?.[0]?.id).toBe("music:2");
  });

  it("opens a list's own menu on its row, with Choose Playlists too", () => {
    const choose = vi.fn();
    const nodes: TreeNode[] = [
      { id: "itunes", name: "iTunes", kind: "itunes", depth: 0, expanded: true },
      { id: "music:2", name: "HOUSE", kind: "itunesPlaylist", depth: 1 },
    ];
    act(() => root.render(<TreeView nodes={nodes} selectedId="music:2" onSelect={() => {}} onChooseItunesPlaylists={choose} />));
    const row = [...host.querySelectorAll<HTMLElement>('[role="treeitem"]')].find((r) => r.textContent?.trim() === "HOUSE");
    expect(row).toBeDefined();
    act(() => {
      row?.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 5, clientY: 5 }));
    });
    expect(document.querySelector('[role="menu"]')?.getAttribute("aria-label")).toBe("Playlist");
    act(() => {
      [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) => el.textContent?.includes("Choose Playlists"))?.click();
    });
    expect(choose).toHaveBeenCalledTimes(1);
  });
});

describe("TreeView iTunes marks", () => {
  const house: TreeNode = { id: "music:A1", name: "HOUSE", kind: "itunesPlaylist", depth: 1, childCount: 4, live: true };
  const held: TreeNode = { id: "music:A2", name: "Disco", kind: "itunesPlaylist", depth: 1, childCount: 1, live: true, held: true };
  const row = (id: string) => host.querySelector(`[data-node-id="${id}"]`) ?? [...host.querySelectorAll("[data-kind='itunesPlaylist']")].find((r) => r.textContent?.includes(id === house.id ? "HOUSE" : "Disco")) ?? null;

  it("marks a playlist whose edits are sent as live, and one on hold, which takes no drop", () => {
    act(() => root.render(<TreeView nodes={[house, held]} selectedId={house.id} onSelect={() => {}} dragging itunesDroppable onDropTracks={() => {}} />));
    expect(row(house.id)?.textContent).toContain("live");
    expect(row(held.id)?.textContent).toContain("on hold");
    expect(row(held.id)?.textContent).not.toContain("live");
    expect(row(house.id)?.getAttribute("data-droppable")).toBe("true");
    expect(row(held.id)?.getAttribute("data-droppable")).toBeNull();
  });

  it("marks a playlist waiting for Music's library, which takes drops unless it waits to be deleted, and hold beats waiting", () => {
    const waiting: TreeNode = { ...house, waiting: { badge: "renamed", tip: "Renamed from “A”." } };
    act(() => root.render(<TreeView nodes={[waiting, { ...held, waiting: { badge: "new", tip: "x" } }]} selectedId={house.id} onSelect={() => {}} dragging itunesDroppable onDropTracks={() => {}} />));
    expect(row(house.id)?.textContent).toContain("renamed");
    expect(row(house.id)?.textContent).not.toContain("live");
    // What Music confirmed is edited at once (docs/plans/confirmed-view.md).
    expect(row(house.id)?.getAttribute("data-droppable")).toBe("true");
    act(() => root.render(<TreeView nodes={[{ ...house, waiting: { badge: "deleted", tip: "x" } }]} selectedId={house.id} onSelect={() => {}} dragging itunesDroppable onDropTracks={() => {}} />));
    expect(row(house.id)?.getAttribute("data-droppable")).toBeNull();
    act(() => root.render(<TreeView nodes={[waiting, { ...held, waiting: { badge: "new", tip: "x" } }]} selectedId={house.id} onSelect={() => {}} dragging itunesDroppable onDropTracks={() => {}} />));
    expect(row(held.id)?.textContent).toContain("on hold");
    expect(row(held.id)?.textContent).not.toContain("new");
  });
});

describe("TreeView device playlist rename", () => {
  // The stick a rename is for is taken when it begins, before the name is
  // typed: one swapped in meanwhile is refused (sync-safety.md).
  it("takes the stick when a rename begins and hands it back with the name", () => {
    const started = vi.fn(() => "UUID-A");
    const renamed = vi.fn();
    act(() => root.render(<TreeView
      nodes={[playlist]}
      selectedId={playlist.id}
      onSelect={() => {}}
      onDeviceRename={renamed}
      onDeviceRenameStart={started}
    />));
    const row = host.querySelector("[data-kind='devicePlaylist']");
    act(() => { row?.dispatchEvent(new KeyboardEvent("keydown", { key: "F2", bubbles: true })); });
    expect(started).toHaveBeenCalledWith(playlist);
    expect(renamed).not.toHaveBeenCalled();
    const input = host.querySelector<HTMLInputElement>('input[aria-label="Rename Set"]');
    if (!input) throw new Error("no rename field");
    // Typed after the start: whatever stick is listed now, the one taken then goes with it.
    started.mockReturnValue("UUID-OTHER");
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, "Renamed");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    // Leaving the field commits the name, as Enter does.
    act(() => { input.dispatchEvent(new FocusEvent("focusout", { bubbles: true })); });
    expect(renamed).toHaveBeenCalledWith(playlist, "Renamed", "UUID-A");
  });
});
