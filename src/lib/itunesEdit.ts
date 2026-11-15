/**
 * Edits of Music's playlists from the iTunes section, as the window builds
 * and reports them (docs/plans/music-app-live-link.md §9).
 *
 * Pure functions, so the requests and notes are testable without a backend.
 * An edit is sent to Music only where Send edits is on; elsewhere it is
 * checked and logged without sending, and the notes say which and why.
 */
import type { MusicEdit, MusicEditReport, MusicEditRequest, MusicExpected, MusicLinkState, MusicTrackMatch } from "@/ipc/types";

/** A node id (`music:…`) as the persistent ID an edit names. */
export function musicHex(nodeId: string): string {
  return nodeId.startsWith("music:") ? nodeId.slice("music:".length) : nodeId;
}

/** A fresh request: its id is new each time, so a retry is a new request. */
export function editRequest(
  edit: MusicEdit,
  expected: readonly MusicExpected[],
  confirmed?: MusicEditRequest["confirmed"],
): MusicEditRequest {
  return { request: crypto.randomUUID(), edit, expected: [...expected], confirmed: confirmed ?? null };
}

/** What turning a Send edits switch on asks first. */
export function sendQuestion(name: string): string {
  return `Edits to ${name} will change it in Music, your iPhone and other devices. Deleting stays off for now.`;
}

/**
 * Said in the name prompt before a playlist or folder is made at the top
 * level while editing is on and the top level's Send edits switch is off:
 * the Create would only be checked. Null when it would be sent, or when
 * editing is off (nothing is offered then).
 */
export function topLevelOff(link: MusicLinkState | null): string | null {
  return link?.mode === "shadow" && !link.sendTop
    ? "Send edits is off for the top level: this will only be checked, not made in Music."
    : null;
}

/** A warning said in the name prompt, with a button that may resolve it. */
export interface NameWarning {
  text: string;
  action: string;
  /** Resolves to whether it took: the warning then goes. */
  run: () => Promise<boolean>;
}

/** What the window says after an edit, and whether it went wrong. */
export interface EditNote {
  text: string;
  failed: boolean;
}

/** "remove 2 entries from HOUSE" as done: "removed 2 entries from HOUSE". */
function done(what: string): string {
  const [verb = "", ...rest] = what.split(" ");
  const past: Record<string, string> = { add: "added", remove: "removed", make: "made", rename: "renamed", move: "moved", delete: "deleted" };
  return [past[verb] ?? verb, ...rest].join(" ");
}

/** What an edit's report says to the person: whether it was sent, what it did, and whether every check held. */
export function editNote(report: MusicEditReport): EditNote {
  const verdict = report.verdict;
  switch (verdict.kind) {
    case "refused":
      return { text: `Not changed: ${verdict.reason}`, failed: true };
    case "needsConfirmation":
      return { text: verdict.text, failed: false };
    case "sent":
      return { text: `Sent to Music: ${done(report.what)}${trackList(report)}. Checked.`, failed: false };
    case "stopped":
      return {
        text: `Stopped after ${verdict.done} of ${verdict.total}: ${verdict.reason} The ${verdict.done} sent are in Music, each checked.`,
        failed: !verdict.byYou,
      };
    case "indeterminate":
      return {
        text: `Stopped after ${verdict.done} of ${verdict.total}: ${verdict.reason} What it touched is on hold, and nothing more is sent to Music until you check it there.`,
        failed: true,
      };
    case "checked": {
      const failedCheck = report.checks.find((c) => !c.passed);
      const failedEvent = report.events.find((e) => "Err" in e.check || e.outcome === "mismatch");
      const why = failedCheck
        ? `A check failed: ${failedCheck.detail}`
        : failedEvent
          ? `An event did not check out: ${"Err" in failedEvent.check ? failedEvent.check.Err : failedEvent.what}`
          : "All checks matched.";
      return {
        text: `Checked, not sent (${verdict.notSent}). Music would ${report.what}${trackList(report)}. ${why}`,
        failed: !verdict.sound,
      };
    }
  }
}

/**
 * The playlists and folders whose Send edits switch is still on, by name
 * (and the top level), when editing is turned back on: sending would resume
 * without the question each switch asked when it was turned on.
 */
export function stillSending(
  before: { mode: string; send: readonly string[]; sendTop: boolean } | null,
  next: { mode: string; send: readonly string[]; sendTop: boolean },
  nameOf: (id: string) => string,
): string[] {
  if (next.mode !== "shadow" || before?.mode === "shadow") return [];
  // Only switches already on: one turned on just now was asked about.
  const kept = next.send.filter((id) => before?.send.includes(id)).map(nameOf);
  return next.sendTop && before?.sendTop ? [...kept, "the top level"] : kept;
}

/** Whether an edit changed Music: sent whole, or partway. */
export function changedMusic(report: MusicEditReport): boolean {
  const verdict = report.verdict;
  return verdict.kind === "sent" || ((verdict.kind === "stopped" || verdict.kind === "indeterminate") && verdict.done > 0);
}

/** The titles Music gave for the tracks an edit acts on, so the person can
 * see it would act on the songs they meant: `: "A", "B" and 3 more`. */
function trackList(report: MusicEditReport, shown = 5): string {
  const titles = report.events.flatMap((e) => e.tracks);
  if (titles.length === 0) return "";
  const named = titles.slice(0, shown).map((t) => `“${t}”`).join(", ");
  const more = titles.length - shown;
  return more > 0 ? `: ${named} and ${more} more` : `: ${named}`;
}

/** What a drop of tracks onto an iTunes playlist comes to. */
export interface AppendPlan {
  /** Every track Music has, in drop order, a track dropped twice twice. */
  tracks: string[];
  /** Duplicates: copies the playlist already holds, and second drops of one track. */
  held: string[];
  /** Tracks the playlist already holds. */
  inPlaylist: string[];
  /** Dragged tracks Music has no track for. */
  missing: number;
  /** Dragged tracks more than one Music track shares a file with. */
  ambiguous: number;
}

export function appendPlan(matches: readonly MusicTrackMatch[]): AppendPlan {
  const plan: AppendPlan = { tracks: [], held: [], inPlaylist: [], missing: 0, ambiguous: 0 };
  const dropped = new Set<string>();
  for (const match of matches) {
    if (match.kind === "track") {
      // Two dragged files that are one Music track: the second is a
      // duplicate too, asked about like one the playlist already holds.
      if (match.held || dropped.has(match.id)) plan.held.push(match.id);
      if (match.held && !plan.inPlaylist.includes(match.id)) plan.inPlaylist.push(match.id);
      dropped.add(match.id);
      plan.tracks.push(match.id);
    } else if (match.kind === "missing") {
      plan.missing += 1;
    } else {
      plan.ambiguous += 1;
    }
  }
  return plan;
}

/** Why a drop is refused before anything is asked of Music, or null. */
export function appendRefusal(plan: AppendPlan): string | null {
  if (plan.ambiguous > 0) {
    return plan.ambiguous === 1
      ? "One track's file belongs to more than one Music track, so which to add is unclear."
      : `${plan.ambiguous} tracks' files belong to more than one Music track, so which to add is unclear.`;
  }
  if (plan.missing > 0) {
    return plan.missing === 1
      ? "1 track isn't in Music yet. Adding new files to Music comes later."
      : `${plan.missing} tracks aren't in Music yet. Adding new files to Music comes later.`;
  }
  if (plan.tracks.length === 0) return "Nothing to add.";
  return null;
}

/**
 * The tracks to append after the Add / Skip question. Add takes every one as
 * dropped; Skip leaves out what the playlist holds and adds a track dropped
 * twice once.
 */
export function tracksToAppend(plan: AppendPlan, addDuplicates: boolean): string[] {
  if (addDuplicates) return plan.tracks;
  const holds = new Set(plan.inPlaylist);
  const added = new Set<string>();
  return plan.tracks.filter((id) => {
    if (holds.has(id) || added.has(id)) return false;
    added.add(id);
    return true;
  });
}

/** Said when an iTunes edit is asked for while another runs. */
export const ANOTHER_EDIT_RUNNING = "Another iTunes edit is still running.";

/** What the reorder gate reads of the open iTunes playlist and the list. */
export interface ReorderState {
  /** The playlist as the tree draws it: its name, hold and Send edits mark. */
  node: { name: string; held?: true; live?: true };
  /** Shown in Music's own order: no column sort, no search, no filter. */
  inMusicOrder: boolean;
  /** Its entries rbxport doesn't show (not downloaded, or not in the library). */
  hidden: number;
  /** Another iTunes edit is running. */
  busy: boolean;
}

/**
 * Why the open iTunes playlist can't be dragged into a new order now, or
 * null when it can (reorder-in-music.md §11). The backend checks the drag
 * again, whatever this says.
 */
export function reorderRefusal({ node, inMusicOrder, hidden, busy }: ReorderState): string | null {
  if (node.held) return `${node.name} is on hold.`;
  if (!inMusicOrder) return "Sort by Music's order and clear the search to reorder.";
  if (!node.live) return `Send edits is off for ${node.name}.`;
  if (hidden > 0) {
    return `${node.name} has ${hidden === 1 ? "1 song" : `${hidden} songs`} rbxport doesn't show (not downloaded, or Apple Music songs not in your library), so it can't be reordered here. Reorder it in Music.`;
  }
  if (busy) return ANOTHER_EDIT_RUNNING;
  return null;
}
