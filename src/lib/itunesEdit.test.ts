import { describe, expect, it } from "vitest";

import type { MusicEditReport } from "@/ipc/types";
import { appendPlan, appendRefusal, changedMusic, editNote, editRequest, musicHex, reorderRefusal, stillSending, tracksToAppend } from "./itunesEdit";
import { itunesTreeMenu, entriesOf } from "./contextMenus";

const report = (over: Partial<MusicEditReport>): MusicEditReport => ({
  what: "remove 2 entries from \"HOUSE\"",
  verdict: { kind: "checked", sound: true, notSent: "Send edits is off for \"HOUSE\"", checkFirst: false },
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

  it("says an edit not sent was only checked, and why, and names a failed check", () => {
    expect(editNote(report({}))).toEqual({
      text: "Checked, not sent (Send edits is off for \"HOUSE\"). Music would remove 2 entries from \"HOUSE\". All checks matched.",
      failed: false,
    });
    const failed = editNote(report({
      verdict: { kind: "checked", sound: false, notSent: "the library check failed", checkFirst: false },
      checks: [{ name: "music", passed: false, detail: "Music 1.6 has not been tested" }],
    }));
    expect(failed.failed).toBe(true);
    expect(failed.text).toContain("Music 1.6 has not been tested");
    // Music changed since the last check: the note says the check comes first.
    const unchecked = editNote(report({
      verdict: { kind: "checked", sound: true, notSent: "check first: Music 1.5.7 on macOS 24G517 has not passed the check on the sandbox playlist", checkFirst: true },
    }));
    expect(unchecked.text).toMatch(/^Checked, not sent \(check first: Music 1\.5\.7/);
    expect(editNote(report({ verdict: { kind: "refused", reason: "It changed in Music" } }))).toEqual({
      text: "Not changed: It changed in Music",
      failed: true,
    });
  });

  it("names the tracks Music says the edit acts on", () => {
    const event = (tracks: string[]) => ({ what: "x", aeprint: "", check: { Ok: null }, outcome: "matched" as const, tracks });
    expect(editNote(report({ events: [event(["Gypsy Woman"]), event(["Show Me Love"])] })).text).toBe(
      "Checked, not sent (Send edits is off for \"HOUSE\"). Music would remove 2 entries from \"HOUSE\": “Gypsy Woman”, “Show Me Love”. All checks matched.",
    );
    const many = editNote(report({ events: ["a", "b", "c", "d", "e", "f", "g"].map((t) => event([t])) })).text;
    expect(many).toContain("“e” and 2 more.");
    expect(many).not.toContain("“f”");
  });

  it("says what a sent edit did, how far a stopped one got, and that an unknown outcome holds", () => {
    expect(editNote(report({ verdict: { kind: "sent", events: 2 } }))).toEqual({
      text: "Sent to Music: removed 2 entries from \"HOUSE\". Checked.",
      failed: false,
    });
    expect(editNote(report({ what: "add 25 songs to \"HOUSE\"", verdict: { kind: "sent", events: 25 } })).text).toBe(
      "Sent to Music: added 25 songs to \"HOUSE\". Checked.",
    );
    const stopped = editNote(report({ verdict: { kind: "stopped", done: 7, total: 25, reason: "\"HOUSE\" changed in Music during the edit, perhaps in Music, on your iPhone or on another Mac.", byYou: false } }));
    expect(stopped.text).toBe("Stopped after 7 of 25: \"HOUSE\" changed in Music during the edit, perhaps in Music, on your iPhone or on another Mac. The 7 sent are in Music, each checked.");
    expect(stopped.failed).toBe(true);
    expect(editNote(report({ verdict: { kind: "stopped", done: 3, total: 9, reason: "You pressed Stop.", byYou: true } })).failed).toBe(false);
    const unknown = editNote(report({ verdict: { kind: "indeterminate", done: 1, total: 2, reason: "Music shows \"Deep\" in the top level, not the edit." } }));
    expect(unknown.failed).toBe(true);
    expect(unknown.text).toContain("on hold");
    expect(unknown.text).toContain("nothing more is sent to Music");
  });

  it("knows which edits changed Music", () => {
    expect(changedMusic(report({}))).toBe(false);
    expect(changedMusic(report({ verdict: { kind: "sent", events: 1 } }))).toBe(true);
    expect(changedMusic(report({ verdict: { kind: "stopped", done: 2, total: 5, reason: "", byYou: false } }))).toBe(true);
    expect(changedMusic(report({ verdict: { kind: "indeterminate", done: 1, total: 1, reason: "" } }))).toBe(true);
    expect(changedMusic(report({ verdict: { kind: "refused", reason: "" } }))).toBe(false);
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
    // Sync to USB… reads Music only, so it is there with editing off too.
    const sync = { label: "Sync to USB…", action: "itunesSyncToUsb" };
    // The heading is not drawn, so every list also chooses and reloads.
    const choose = ["Choose Playlists…", "Reload iTunes Library"];
    expect(labels(itunesTreeMenu("itunesPlaylist"))).toEqual(["Sync to USB…", ...choose]);
    expect(entriesOf(itunesTreeMenu("itunesSmartPlaylist", { editing: true }))).toEqual([
      sync, { label: "Smart playlists are filled by Music and can't be edited here", action: null },
      { label: "Choose Playlists…", action: "itunesChoose" }, { label: "Reload iTunes Library", action: "itunesReload" },
    ]);
    expect(labels(itunesTreeMenu("itunesSmartPlaylist"))).toEqual(["Sync to USB…", ...choose]);
    expect(labels(itunesTreeMenu("itunesFolder"))).toEqual(["Sync to USB…", ...choose]);
    expect(labels(itunesTreeMenu("itunesPlaylist", { editing: true, folders: [{ id: "music:D", name: "DJ" }] })))
      .toEqual(["Sync to USB…", "Rename", "Move To Folder", "Delete Playlist", ...choose]);
    const folder = entriesOf(itunesTreeMenu("itunesFolder", { editing: true }));
    expect(folder.find((r) => r.label === "Delete Folder")?.action).toBeNull();
    const empty = entriesOf(itunesTreeMenu("itunesFolder", { editing: true, emptyFolder: true }));
    expect(empty.find((r) => r.label === "Delete Folder")?.action).toBe("itunesDelete");
    // A shrink alert is a hold, shown in the banner: no That Was Me.
    expect(labels(itunesTreeMenu("itunes", { editing: true })))
      .toEqual(["Choose Playlists…", "Reload iTunes Library", "Create New Playlist", "Create New Folder",
        "Show iTunes Edit Log", "Check Sending to Music…", "Pause iTunes Edits"]);
  });

  it("asks again when editing is turned back on with Send edits still on", () => {
    const name = (id: string) => ({ "music:A1": "HOUSE", "music:D1": "DJ" })[id] ?? id;
    const off = { mode: "readOnly", send: ["music:A1", "music:D1"], sendTop: true };
    // Turned back on, the switches as they were: named, the top level too.
    expect(stillSending(off, { mode: "shadow", send: ["music:A1", "music:D1"], sendTop: true }, name)).toEqual(["HOUSE", "DJ", "the top level"]);
    // A switch turned on just now was asked about already; one turned off is not named.
    expect(stillSending({ ...off, send: ["music:A1"], sendTop: false }, { mode: "shadow", send: ["music:D1"], sendTop: true }, name)).toEqual([]);
    // Editing on already, or staying off: nothing to ask.
    expect(stillSending({ ...off, mode: "shadow" }, { mode: "shadow", send: ["music:A1"], sendTop: false }, name)).toEqual([]);
    expect(stillSending(off, { mode: "readOnly", send: ["music:A1"], sendTop: false }, name)).toEqual([]);
    // No link state yet: nothing was on before, so nothing to ask again.
    expect(stillSending(null, { mode: "shadow", send: ["music:A1"], sendTop: true }, name)).toEqual([]);
  });
});

describe("the reorder gate (reorder-in-music.md §11)", () => {
  const ok = { node: { name: "HOUSE", live: true as const }, inMusicOrder: true, hidden: 0, busy: false };
  it("allows a drag in Music's order of a live playlist rbxport shows whole", () => {
    expect(reorderRefusal(ok)).toBeNull();
  });
  it("says why each thing in the way blocks it", () => {
    expect(reorderRefusal({ ...ok, node: { ...ok.node, held: true } })).toBe("HOUSE is on hold.");
    expect(reorderRefusal({ ...ok, inMusicOrder: false })).toBe("Sort by Music's order and clear the search to reorder.");
    expect(reorderRefusal({ ...ok, node: { name: "HOUSE" } })).toBe("Send edits is off for HOUSE.");
    expect(reorderRefusal({ ...ok, hidden: 1 })).toContain("HOUSE has 1 song rbxport doesn't show");
    expect(reorderRefusal({ ...ok, hidden: 3 })).toContain("3 songs");
    expect(reorderRefusal({ ...ok, busy: true })).toBe("Another iTunes edit is still running.");
  });
});
