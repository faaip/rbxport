import { describe, expect, it } from "vitest";

import type { MusicLibrary } from "@/ipc/types";
import { itunesNodes } from "./itunes";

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
