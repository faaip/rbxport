import { describe, expect, it } from "vitest";

import type { MusicEditReport } from "@/ipc/types";
import { appendPlan, appendRefusal, editRequest, musicHex, shadowNote, tracksToAppend } from "./itunesEdit";
import { itunesTreeMenu, entriesOf } from "./contextMenus";

const report = (over: Partial<MusicEditReport>): MusicEditReport => ({
  what: "remove 2 entries from \"HOUSE\"",
  verdict: { kind: "checked", sound: true },
  checks: [{ name: "mode", passed: true, detail: "shadow" }],
  events: [],
  journal: "/j",
  ...over,
});

describe("iTunes edits", () => {
  it("names a node by its persistent ID", () => {
    expect(musicHex("music:00000000000000A1")).toBe("00000000000000A1");
  });

  it("makes every request new, so a retry is never taken for a repeat", () => {
    const edit = { kind: "rename", id: "A1", name: "x" } as const;
    const a = editRequest(edit, []);
    const b = editRequest(edit, [], { count: 3 });
    expect(a.request).not.toBe(b.request);
    expect(b.confirmed).toEqual({ count: 3 });
    expect(a.confirmed).toBeNull();
  });

  it("says shadow mode sent nothing, and names a failed check", () => {
    expect(shadowNote(report({}))).toEqual({
      text: "Shadow mode: checked, not sent. Music would remove 2 entries from \"HOUSE\". All checks matched.",
      failed: false,
    });
    const failed = shadowNote(report({
      verdict: { kind: "checked", sound: false },
      checks: [{ name: "music", passed: false, detail: "Music 1.6 has not been tested" }],
    }));
    expect(failed.failed).toBe(true);
    expect(failed.text).toContain("Music 1.6 has not been tested");
    expect(shadowNote(report({ verdict: { kind: "refused", reason: "It changed in Music" } }))).toEqual({
      text: "Not changed: It changed in Music",
      failed: true,
    });
  });

  it("names the tracks Music says the edit acts on", () => {
    const event = (tracks: string[]) => ({ what: "x", aeprint: "", check: { Ok: null }, outcome: "matched" as const, tracks });
    expect(shadowNote(report({ events: [event(["Gypsy Woman"]), event(["Show Me Love"])] })).text).toBe(
      "Shadow mode: checked, not sent. Music would remove 2 entries from \"HOUSE\": “Gypsy Woman”, “Show Me Love”. All checks matched.",
    );
    const many = shadowNote(report({ events: ["a", "b", "c", "d", "e", "f", "g"].map((t) => event([t])) })).text;
    expect(many).toContain("“e” and 2 more.");
    expect(many).not.toContain("“f”");
  });

  it("refuses a drop with tracks Music lacks, and asks only about tracks already there", () => {
    const plan = appendPlan([
      { kind: "track", id: "B1", held: false },
      { kind: "track", id: "B2", held: true },
    ]);
    expect(appendRefusal(plan)).toBeNull();
    expect(tracksToAppend(plan, true)).toEqual(["B1", "B2"]);
    expect(tracksToAppend(plan, false)).toEqual(["B1"]);
    // One track dropped twice is a duplicate too: asked about, added once on Skip.
    const twice = appendPlan([
      { kind: "track", id: "B1", held: false },
      { kind: "track", id: "B1", held: false },
    ]);
    expect(twice.held).toEqual(["B1"]);
    expect(tracksToAppend(twice, false)).toEqual(["B1"]);
    expect(tracksToAppend(twice, true)).toEqual(["B1", "B1"]);
    expect(appendRefusal(appendPlan([{ kind: "track", id: "B1", held: false }, { kind: "missing" }])))
      .toBe("1 track isn't in Music yet. Adding new files to Music comes later.");
    expect(appendRefusal(appendPlan([{ kind: "ambiguous" }]))).toContain("more than one Music track");
  });

  it("offers edits only while the link checks them, and none on a smart playlist", () => {
    const labels = (rows: ReturnType<typeof itunesTreeMenu>) => entriesOf(rows).map((r) => r.label);
    expect(labels(itunesTreeMenu("itunes"))).toEqual(["Choose Playlists…", "Reload iTunes Library"]);
    expect(itunesTreeMenu("itunesPlaylist")).toEqual([]);
    expect(itunesTreeMenu("itunesSmartPlaylist", { editing: true })).toEqual([
      { label: "Smart playlists are filled by Music and can't be edited here", action: null },
    ]);
    expect(itunesTreeMenu("itunesSmartPlaylist")).toEqual([]);
    expect(labels(itunesTreeMenu("itunesPlaylist", { editing: true, folders: [{ id: "music:D", name: "DJ" }] })))
      .toEqual(["Rename", "Move To Folder", "Delete Playlist"]);
    const folder = entriesOf(itunesTreeMenu("itunesFolder", { editing: true }));
    expect(folder.find((r) => r.label === "Delete Folder")?.action).toBeNull();
    const empty = entriesOf(itunesTreeMenu("itunesFolder", { editing: true, emptyFolder: true }));
    expect(empty.find((r) => r.label === "Delete Folder")?.action).toBe("itunesDelete");
    expect(labels(itunesTreeMenu("itunes", { editing: true, alerts: [{ id: "music:A", name: "HOUSE" }] })))
      .toContain("That Was Me");
  });
});
