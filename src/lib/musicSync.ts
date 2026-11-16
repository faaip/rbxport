/**
 * The Music side of the Sync manager (docs/plans/music-to-usb.md §6, §7):
 * which Music playlists it offers, what it asks each stick, the questions
 * before a sync and the lines after one. Pure, so it is tested on its own.
 */
import type {
  MusicAnswer, MusicLibrary, MusicLinkState, MusicQuestion, MusicStickReport, MusicSyncRequest, TreeNode,
} from "@/ipc/types";
import { itunesNodes } from "@/lib/itunes";
import { isItunesList } from "@/lib/tree";

type Translate = (text: string, values?: Record<string, string | number>) => string;

/** What the Sync manager read of Music: shown only when both are in hand. */
export interface MusicShown {
  library: MusicLibrary;
  link: MusicLinkState;
}

/**
 * The iTunes (Music) group's rows: what Choose Playlists ticks, in Music's
 * order, and nothing else. One list decides what rbxport shows.
 */
export function musicGroup(shown: MusicShown | null): TreeNode[] {
  if (!shown) return [];
  return itunesNodes(shown.library, new Set(shown.link.ticks)).filter((n) => n.kind !== "itunes" && n.kind !== "note");
}

/** Whether a row of the group is a playlist a stick can be given. */
export function isMusicPlaylist(node: TreeNode): boolean {
  return isItunesList(node.kind);
}

/**
 * The request for `destinations`, sent only while the window shows Music:
 * without one, every stick keeps every Music playlist it has, so the link
 * off or not yet loaded never takes one off (§2, rule 5). `offered` is every
 * playlist in the window's read of Music, shown or left out by Choose
 * Playlists: one missing from it (iCloud hid it) is never taken for unticked.
 */
export function musicRequest(
  picks: readonly string[],
  offered: readonly string[],
  destinations: readonly string[],
  answers: ReadonlyMap<string, readonly MusicAnswer[]> = new Map(),
): MusicSyncRequest {
  return {
    picks: [...picks],
    offered: [...offered],
    sticks: Object.fromEntries(destinations.map((path) => [path, { kind: "picks" as const, answers: [...(answers.get(path) ?? [])] }])),
  };
}

/** One question of the sheet: a playlist on a stick. */
export interface StickQuestion {
  path: string;
  question: MusicQuestion;
}

/** The questions each stick's estimate asks, that no answer given settles. */
export function questionsOf(
  reports: ReadonlyMap<string, MusicStickReport | undefined>,
  answered: ReadonlyMap<string, readonly MusicAnswer[]> = new Map(),
): StickQuestion[] {
  return [...reports].flatMap(([path, report]) => (report?.questions ?? [])
    .filter((q) => !(answered.get(path) ?? []).some((a) => a.pid === q.pid))
    .map((question) => ({ path, question })));
}

/** What the sheet says of one question. */
export function questionText(q: MusicQuestion, t: Translate): string {
  if (q.kind === "gone") return t("{name} is gone from Music.", { name: q.name });
  if (q.held && q.after >= q.before) {
    return t("{name}: rbxport is holding this playlist after it lost songs in Music.", { name: q.name });
  }
  return t("{name}: Music shows {after} of {before} songs. This can happen while iCloud is syncing.", { name: q.name, after: q.after, before: q.before });
}

/** The choice that goes ahead: Sync Anyway for a drop, Remove for one gone. */
export function goChoice(q: MusicQuestion): MusicAnswer["choice"] {
  return q.kind === "gone" ? "remove" : "syncAnyway";
}

/** Adds the sheet's choices to `answers`, per stick. */
export function withAnswers(
  answers: ReadonlyMap<string, readonly MusicAnswer[]>,
  chosen: readonly (StickQuestion & { choice: MusicAnswer["choice"] })[],
): Map<string, MusicAnswer[]> {
  const out = new Map<string, MusicAnswer[]>([...answers].map(([path, list]) => [path, [...list]]));
  for (const { path, question, choice } of chosen) {
    const list = (out.get(path) ?? []).filter((a) => a.pid !== question.pid);
    list.push({ pid: question.pid, choice, after: question.after });
    out.set(path, list);
  }
  return out;
}

/** The files to add for every stick, each once. */
export function filesToAdd(reports: Iterable<MusicStickReport | undefined>): string[] {
  return [...new Set([...reports].flatMap((r) => r?.toAdd ?? []))];
}

/** What a sync did with Music on one stick, a line each, for the status details. */
export function musicResultLines(device: string, report: MusicStickReport | undefined, t: Translate): string[] {
  if (!report) return [];
  if (report.unreadable) return [t("{device}: Music's playlists couldn't be read, so the stick keeps them as they were.", { device })];
  const lines = report.playlists.map((p) => {
    const parts = [p.songs === 1 ? t("{name}: 1 song on the stick", { name: p.name }) : t("{name}: {count} songs on the stick", { name: p.name, count: p.songs })];
    if (p.notDownloaded.length > 0) parts.push(t("{count} left out (not downloaded)", { count: p.notDownloaded.length }));
    if (p.notAdded.length > 0) parts.push(t("{count} left out (not in your Collection)", { count: p.notAdded.length }));
    return `${device}: ${parts.join(", ")}`;
  });
  const asked = new Set(report.questions.map((q) => q.pid));
  for (const q of report.questions) lines.push(`${device}: ${t("Music changed while syncing: {name} was kept as it was.", { name: q.name })}`);
  for (const k of report.kept.filter((k) => !asked.has(k.pid))) lines.push(`${device}: ${t("{name}: kept as the stick had it", { name: k.name })}`);
  for (const r of report.removed) lines.push(`${device}: ${t("{name}: taken off the stick", { name: r.name })}`);
  for (const a of report.stickAdditions) {
    lines.push(`${device}: ${a.songs === 1
      ? t("1 song added on the stick to {name} was left out: add it in Music.", { name: a.name })
      : t("{count} songs added on the stick to {name} were left out: add them in Music.", { count: a.songs, name: a.name })}`);
  }
  return lines;
}

/** The node id of a persistent ID in hex, as the backend writes it, or null. */
export function musicNodeId(hex: string): string | null {
  // Read as a number: padding and case are not Music's promise.
  try {
    const pid = BigInt(`0x${hex}`);
    return pid > 0n && pid < 1n << 64n ? `music:${pid.toString(16).toUpperCase().padStart(16, "0")}` : null;
  } catch { return null; }
}

/**
 * The node ids of the Music playlists a stick's record names, whether or
 * not Music shows them now: one iCloud hides when the window reads Music is
 * ticked when it comes back, never shown unticked.
 */
export function recordedPicks(recorded: readonly { pid: string }[] | undefined): string[] {
  return (recorded ?? []).flatMap((p) => musicNodeId(p.pid) ?? []);
}

/** Where the main window leaves a Music playlist for the Sync manager to tick ("Sync to USB…"). */
export const SYNC_PICK_KEY = "rbxport.syncMusicPick";
/** Set once the Mac's one-time note about the iTunes group has been dismissed. */
export const MUSIC_NOTE_KEY = "rbxport.syncMusicNoteSeen";
