import { describe, expect, it } from "vitest";

import type { MusicLibrary, MusicPending } from "@/ipc/types";
import { itunesNodes, withPending } from "./itunes";

const library: MusicLibrary = {
  generation: 1,
  nodes: [
    { id: "music:1", parentId: "", name: "DJ", kind: "folder", depth: 0, count: 0, notDownloaded: 0, expected: { kind: "top", children: [] } },
    { id: "music:2", parentId: "music:1", name: "HOUSE", kind: "playlist", depth: 1, count: 900, notDownloaded: 12, expected: { kind: "top", children: [] } },
    { id: "music:3", parentId: "music:1", name: "Crates", kind: "folder", depth: 1, count: 0, notDownloaded: 0, expected: { kind: "top", children: [] } },
    { id: "music:4", parentId: "music:3", name: "Disco", kind: "smart", depth: 2, count: 500, notDownloaded: 0, expected: { kind: "top", children: [] } },
    { id: "music:5", parentId: "", name: "Listening", kind: "playlist", depth: 0, count: 40, notDownloaded: 3, expected: { kind: "top", children: [] } },
  ],
};

describe("the iTunes section", () => {
  const shown = (lib: MusicLibrary, ticked: string[]) =>
    itunesNodes(lib, new Set(ticked)).slice(1).map((n) => [n.name, n.depth]);

  it("shows a ticked folder with everything under it, lifted to the top", () => {
    expect(shown(library, ["music:3"])).toEqual([["Crates", 1], ["Disco", 2]]);
  });

  it("covers a folder's later children without their being ticked", () => {
    const grown: MusicLibrary = {
      ...library,
      nodes: [
        ...library.nodes.slice(0, 4),
        { id: "music:9", parentId: "music:3", name: "New on phone", kind: "playlist", depth: 2, count: 1, notDownloaded: 0, expected: { kind: "top", children: [] } },
        ...library.nodes.slice(4),
      ],
    };
    expect(shown(grown, ["music:3"]).map(([name]) => name)).toEqual(["Crates", "Disco", "New on phone"]);
  });

  it("shows a ticked playlist alone, and a tick inside a ticked folder once", () => {
    expect(shown(library, ["music:1", "music:2", "music:5"]).map(([name]) => name))
      .toEqual(["DJ", "HOUSE", "Crates", "Disco", "Listening"]);
  });

  it("draws the heading, then the ticked nodes one level under it", () => {
    const nodes = itunesNodes(library, new Set(["music:2", "music:3"]));
    expect(nodes.map((n) => [n.kind, n.name, n.depth])).toEqual([
      ["itunes", "iTunes", 0],
      ["itunesPlaylist", "HOUSE", 1],
      ["itunesFolder", "Crates", 1],
      ["itunesSmartPlaylist", "Disco", 2],
    ]);
    expect(nodes[1]?.childCount).toBe(900);
  });

  it("says how to choose playlists when none are ticked", () => {
    const nodes = itunesNodes(library, new Set());
    expect(nodes.map((n) => n.kind)).toEqual(["itunes", "note"]);
    expect(itunesNodes(null, new Set()).map((n) => n.kind)).toEqual(["itunes"]);
  });

  it("marks what sends to Music, a folder's switch covering what is in it, and what is on hold", () => {
    const marks = { send: new Set(["music:3", "music:5"]), held: new Set(["music:2"]) };
    const nodes = itunesNodes(library, new Set(["music:1", "music:5"]), marks).slice(1);
    const live = nodes.filter((n) => n.live).map((n) => n.name);
    // Disco is smart: Music fills it, and nothing is sent to it.
    expect(live).toEqual(["Crates", "Listening"]);
    expect(nodes.filter((n) => n.held).map((n) => n.name)).toEqual(["HOUSE"]);
    expect(itunesNodes(library, new Set(["music:1"])).some((n) => n.live || n.held)).toBe(false);
  });
});

describe("edits waiting for Music's library", () => {
  const names = (lib: MusicLibrary | null) => lib?.nodes.map((n) => [n.id, n.name, n.depth, n.parentId]);
  const made: MusicPending = { id: "music:9", label: "New Playlist A (iTunes)", listed: { parent: "music:3", name: "A", folder: false }, gone: false };

  it("adds a playlist Music made at the end of its folder, marked new and never editable", () => {
    const { library: drawn, waiting } = withPending(library, [made]);
    expect(names(drawn)?.slice(2, 5)).toEqual([["music:3", "Crates", 1, "music:1"], ["music:4", "Disco", 2, "music:3"], ["music:9", "A", 2, "music:3"]]);
    expect(drawn?.nodes.find((n) => n.id === "music:9")?.expected).toBeNull();
    expect(waiting.get("music:9")?.badge).toBe("new");
    // The tree marks it.
    const node = itunesNodes(drawn, new Set(["music:1"]), { send: new Set(), held: new Set(), waiting }).find((n) => n.id === "music:9");
    expect(node?.waiting?.badge).toBe("new");
  });

  it("lets the library win once it shows the edit, whichever arrives first, and draws nothing twice", () => {
    const listed: MusicLibrary = { ...library, nodes: [...library.nodes, { id: "music:9", parentId: "music:3", name: "A", kind: "playlist", depth: 2, count: 0, notDownloaded: 0, expected: { kind: "top", children: [] } }] };
    const { library: drawn, waiting } = withPending(listed, [made]);
    expect(drawn).toEqual(listed);
    expect(waiting.size).toBe(0);
    // Renamed again elsewhere: the library's name wins.
    const renamed: MusicPending = { id: "music:5", label: "Rename", named: { from: "Old", to: "New" }, gone: false };
    expect(withPending(library, [renamed]).library?.nodes.find((n) => n.id === "music:5")?.name).toBe("Listening");
  });

  it("renames, moves with what is under it, counts and strikes, each only from the state before", () => {
    const pending: MusicPending[] = [
      { id: "music:5", label: "Rename Listening", named: { from: "Listening", to: "Heard" }, gone: false },
      { id: "music:3", label: "Move Crates", parent: { from: "music:1", to: "music:5" }, gone: false },
      { id: "music:2", label: "Add to HOUSE (iTunes)", count: { before: 912, after: 915 }, gone: false },
    ];
    const { library: drawn, waiting } = withPending(library, pending);
    expect(names(drawn)).toEqual([
      ["music:1", "DJ", 0, ""],
      ["music:2", "HOUSE", 1, "music:1"],
      ["music:5", "Heard", 0, ""],
      ["music:3", "Crates", 1, "music:5"],
      ["music:4", "Disco", 2, "music:3"],
    ]);
    expect(drawn?.nodes.find((n) => n.id === "music:2")?.count).toBe(903);
    expect([...waiting.entries()].map(([id, w]) => [id, w.badge])).toEqual([["music:5", "renamed"], ["music:3", "moved"], ["music:2", "changed"]]);
    expect(drawn?.nodes.filter((n) => waiting.has(n.id)).every((n) => n.expected === null)).toBe(true);
    const gone = withPending(library, [{ id: "music:5", label: "x", gone: true }]);
    expect(gone.waiting.get("music:5")?.badge).toBe("deleted");
  });

  it("adds a top-level playlist at the end, and draws nothing from a part whose before doesn't match", () => {
    const top: MusicPending = { id: "music:8", label: "New Playlist B (iTunes)", listed: { parent: "", name: "B", folder: false }, gone: false };
    const lost: MusicPending = { ...made, id: "music:7", listed: { parent: "music:404", name: "C", folder: false } };
    const counted: MusicPending = { id: "music:5", label: "Add to Listening (iTunes)", count: { before: 99, after: 100 }, gone: false };
    const { library: drawn, waiting } = withPending(library, [top, lost, counted]);
    expect(drawn?.nodes.at(-1)).toMatchObject({ id: "music:8", parentId: "", depth: 0, name: "B" });
    expect(drawn?.nodes.some((n) => n.id === "music:7")).toBe(false);
    expect(drawn?.nodes.find((n) => n.id === "music:5")?.count).toBe(40);
    expect([...waiting.keys()]).toEqual(["music:8"]);
    // A move to a folder not listed yet still waits, in place.
    const moved = withPending(library, [{ id: "music:5", label: "Move", parent: { from: "", to: "music:404" }, gone: false }]);
    expect(moved.waiting.get("music:5")?.badge).toBe("moved");
    expect(moved.library?.nodes.find((n) => n.id === "music:5")?.parentId).toBe("");
  });
});
