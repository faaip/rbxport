import { describe, expect, it } from "vitest";

import type { MusicLibrary, MusicNode } from "@/ipc/types";
import { itunesNodes, musicOrder } from "./itunes";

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
  });

  it("says Music is being read until it has been, or why it could not be", () => {
    const reading = itunesNodes(null, new Set(["music:1"]));
    expect(reading.map((n) => [n.kind, n.loading])).toEqual([["itunes", undefined], ["note", true]]);
    const failed = itunesNodes(null, new Set(), undefined, "rbxport could not read your Music library.");
    expect(failed[1]).toMatchObject({ id: "itunes:problem", kind: "note", name: "rbxport could not read your Music library." });
    expect(failed[1]?.loading).toBeUndefined();
    // Once read, no line about reading, whatever an older read said.
    expect(itunesNodes(library, new Set(["music:1"]), undefined, "old").some((n) => n.kind === "note")).toBe(false);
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
  it("badges a node the backend draws as waiting, with a tip saying what waits", () => {
    const waiting: MusicLibrary = {
      ...library,
      nodes: library.nodes.map((n) =>
        n.id === "music:2" ? { ...n, expected: null, waiting: { badge: "renamed" as const, label: "Rename (iTunes)", renamedFrom: "House" } }
          : n.id === "music:5" ? { ...n, expected: null, waiting: { badge: "changed" as const, label: "Add 2 Tracks (iTunes)" } }
            : n),
    };
    const nodes = itunesNodes(waiting, new Set(["music:1", "music:5"]));
    const of = (name: string) => nodes.find((n) => n.name === name)?.waiting;
    expect(of("HOUSE")).toEqual({ badge: "renamed", tip: "Renamed from “House”. Music has it. Waiting for Music's library…" });
    expect(of("Listening")).toEqual({ badge: "changed", tip: "Add 2 Tracks. Music has it. Waiting for Music's library…" });
    expect(of("DJ")).toBeUndefined();
  });
});

describe("Music's order among siblings", () => {
  const node = (id: string, name: string, kind: MusicNode["kind"], depth: number, parentId: string, resort = false): MusicNode =>
    ({ id, parentId, name, kind, depth, count: 0, notDownloaded: 0, expected: null, ...(resort ? { resort } : {}) });
  const names = (nodes: readonly MusicNode[]) => nodes.map((n) => `${"  ".repeat(n.depth)}${n.name}`);

  it("places what is new, renamed or moved where Music sorts it, and leaves the rest as Music has it", () => {
    const nodes = [
      node("f", "Sets", "folder", 0, ""),
      node("a", "Vol. 9", "playlist", 1, "f"),
      node("b", "vol. 10", "playlist", 1, "f"),
      node("c", "Zed", "playlist", 1, "f"),
      node("d", "Bälle", "playlist", 1, "f", true),
      node("e", "Bae", "playlist", 1, "f", true),
      node("g", "New crate", "folder", 1, "f", true),
      node("h", "inside", "playlist", 2, "g"),
      node("t", "Later", "playlist", 0, ""),
      node("u", "Earlier", "playlist", 0, ""),
    ];
    expect(names(musicOrder(nodes))).toEqual([
      "Sets",
      // Folders first, and its subtree with it.
      "  New crate",
      "    inside",
      // Accents and case ignored ("Bälle" as "balle", after "Bae"), numbers by value.
      "  Bae",
      "  Bälle",
      "  Vol. 9",
      "  vol. 10",
      "  Zed",
      // Not flagged: Music's own order, sorted or not.
      "Later",
      "Earlier",
    ]);
  });

  it("puts smart playlists between folders and plain ones, æ as ae, punctuation before digits, and a same name after", () => {
    const nodes = [
      node("1", "Folder", "folder", 0, ""),
      node("2", "Smart", "smart", 0, ""),
      node("3", "Bækkeskoven", "playlist", 0, ""),
      node("4", "Blathaus", "playlist", 0, ""),
      node("5", "NYE '19", "playlist", 0, ""),
      node("6", "NYE 25/26", "playlist", 0, ""),
      node("7", "Blathaus", "playlist", 0, "", true),
      node("8", "A smart one", "smart", 0, "", true),
      node("9", "NYE '20", "playlist", 0, "", true),
    ];
    expect(names(musicOrder(nodes))).toEqual(["Folder", "A smart one", "Smart", "Bækkeskoven", "Blathaus", "Blathaus", "NYE '19", "NYE '20", "NYE 25/26"]);
    expect(musicOrder(nodes)[5]?.id).toBe("7");
  });
});
