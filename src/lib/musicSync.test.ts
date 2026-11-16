import { describe, expect, it } from "vitest";

import type { MusicLibrary, MusicLinkState, MusicQuestion, MusicStickReport } from "@/ipc/types";
import {
  filesToAdd, goChoice, isMusicPlaylist, musicGroup, musicRequest, musicResultLines, questionText, questionsOf, recordedPicks, withAnswers,
} from "./musicSync";

const t = (text: string, values: Record<string, string | number> = {}) => text.replace(/\{(\w+)\}/g, (_, key: string) => String(values[key] ?? ""));

const library: MusicLibrary = {
  generation: 1,
  nodes: [
    { id: "music:0000000000000010", parentId: "", name: "DJ", kind: "folder", depth: 0, count: 0, notDownloaded: 0, expected: null },
    { id: "music:0000000000000011", parentId: "music:0000000000000010", name: "HOUSE", kind: "playlist", depth: 1, count: 64, notDownloaded: 2, expected: null },
    { id: "music:0000000000000020", parentId: "", name: "Disco", kind: "playlist", depth: 0, count: 10, notDownloaded: 0, expected: null },
  ],
};
const link = { mode: "readOnly", ticks: ["music:0000000000000010"], send: [], sendTop: false, holds: [], suspended: null, paused: false, journal: "", pending: [], late: [] } as MusicLinkState;

const drop: MusicQuestion = { pid: "0000000000000011", name: "HOUSE", kind: "drop", before: 64, after: 3, held: false };
const gone: MusicQuestion = { pid: "0000000000000020", name: "Disco", kind: "gone", before: 10, after: 0, held: false };

describe("Music in the Sync manager", () => {
  it("offers only what Choose Playlists ticks", () => {
    const group = musicGroup({ library, link });
    expect(group.map((n) => n.name)).toEqual(["DJ", "HOUSE"]);
    expect(group.filter(isMusicPlaylist).map((n) => n.id)).toEqual(["music:0000000000000011"]);
    expect(musicGroup(null)).toEqual([]);
  });

  it("tells each stick the picks and its own answers", () => {
    expect(musicRequest(["music:11"], ["music:11", "music:20"], ["/A", "/B"], new Map([["/A", [{ pid: "11", choice: "keep", after: 3 }]]]))).toEqual({
      picks: ["music:11"],
      offered: ["music:11", "music:20"],
      sticks: { "/A": { kind: "picks", answers: [{ pid: "11", choice: "keep", after: 3 }] }, "/B": { kind: "picks", answers: [] } },
    });
  });

  it("asks each question once, per stick, and records the count it was asked at", () => {
    const report = (questions: MusicQuestion[]): MusicStickReport => ({ unreadable: false, questions, toAdd: [], playlists: [], kept: [], removed: [], stickAdditions: [] });
    const reports = new Map([["/A", report([drop])], ["/B", report([drop, gone])]]);
    const asked = questionsOf(reports);
    expect(asked.map((q) => `${q.path}:${q.question.name}`)).toEqual(["/A:HOUSE", "/B:HOUSE", "/B:Disco"]);
    const answers = withAnswers(new Map(), [{ ...asked[0]!, choice: "syncAnyway" }, { ...asked[2]!, choice: "remove" }]);
    expect(answers.get("/A")).toEqual([{ pid: drop.pid, choice: "syncAnyway", after: 3 }]);
    expect(questionsOf(reports, answers).map((q) => `${q.path}:${q.question.name}`)).toEqual(["/B:HOUSE"]);
    expect([goChoice(drop), goChoice(gone)]).toEqual(["syncAnyway", "remove"]);
    expect(questionText(drop, t)).toBe("HOUSE: Music shows 3 of 64 songs. This can happen while iCloud is syncing.");
  });

  it("adds each file once across sticks", () => {
    const report = (toAdd: string[]): MusicStickReport => ({ unreadable: false, questions: [], toAdd, playlists: [], kept: [], removed: [], stickAdditions: [] });
    expect(filesToAdd([report(["/m/a.mp3", "/m/b.mp3"]), undefined, report(["/m/b.mp3"])])).toEqual(["/m/a.mp3", "/m/b.mp3"]);
  });

  it("says what each stick got", () => {
    const report: MusicStickReport = {
      unreadable: false,
      questions: [drop],
      toAdd: [],
      playlists: [{ pid: "20", name: "Disco", songs: 61, notDownloaded: ["A", "B", "C"], notAdded: [] }],
      kept: [{ pid: drop.pid, name: "HOUSE" }, { pid: "30", name: "Warm" }],
      removed: [{ pid: "40", name: "Old" }],
      stickAdditions: [{ name: "Disco", songs: 2 }],
    };
    expect(musicResultLines("USB A", report, t)).toEqual([
      "USB A: Disco: 61 songs on the stick, 3 left out (not downloaded)",
      "USB A: Music changed while syncing: HOUSE was kept as it was.",
      "USB A: Warm: kept as the stick had it",
      "USB A: Old: taken off the stick",
      "USB A: 2 songs added on the stick to Disco were left out: add them in Music.",
    ]);
    expect(musicResultLines("USB A", { ...report, unreadable: true }, t)).toEqual([
      "USB A: Music's playlists couldn't be read, so the stick keeps them as they were.",
    ]);
  });

  it("ticks a stick's recorded Music playlists again, by persistent ID, shown or not", () => {
    expect(recordedPicks([{ pid: "11" }, { pid: "0000000000000020" }, { pid: "ab" }])).toEqual(["music:0000000000000011", "music:0000000000000020", "music:00000000000000AB"]);
    expect(recordedPicks([{ pid: "zz" }, { pid: "0" }, { pid: "1" + "0".repeat(16) }])).toEqual([]);
    expect(recordedPicks(undefined)).toEqual([]);
  });
});
