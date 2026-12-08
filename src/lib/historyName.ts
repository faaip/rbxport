import type { TreeNode } from "@/ipc/types";

/**
 * A history session's name, which is where its party, venue and note live:
 * rekordbox keeps nothing else a person reads for a session.
 *
 *     2026-12-06 Klubnacht @ Tresor · b2b with Selma
 *
 * The day first, so names sort by it and say it outside the year and month
 * folders; then the party, ` @ ` the venue and ` · ` a note, each optional.
 * With none of the three, the session keeps the name rekordbox or the import
 * gives one, `<prefix> YYYY-MM-DD`.
 */
export interface HistoryNameParts {
  party: string;
  venue: string;
  note: string;
}

/** What a session's name says, read back for editing. */
export interface ParsedHistoryName extends HistoryNameParts {
  /**
   * The default name's prefix (`USB HISTORY`, `HISTORY`, `LINK HISTORY`)
   * when the name is a default one; a name to fall back to when every part
   * is cleared.
   */
  prefix: string | null;
  /**
   * Of no shape this reads (typed in rekordbox, say): kept as it is unless
   * the parts are changed, rather than given a day it never had.
   */
  custom: boolean;
}

const VENUE = " @ ";
const NOTE = " · ";
const DEFAULT = /^(USB HISTORY|LINK HISTORY|HISTORY) \d{4}-\d{2}-\d{2}$/;
const DATED = /^\d{4}-\d{2}-\d{2} (.+)$/;

/** The name for a session played on `date` (`YYYY-MM-DD`). */
export function composeHistoryName(date: string, parts: HistoryNameParts, prefix = "USB HISTORY"): string {
  const party = parts.party.trim();
  const venue = parts.venue.trim();
  const note = parts.note.trim();
  if (!party && !venue && !note) return `${prefix} ${date}`;
  let name = date;
  if (party) name += ` ${party}`;
  if (venue) name += `${VENUE}${venue}`;
  if (note) name += `${NOTE}${note}`;
  return name;
}

/**
 * A name read back into its parts. rekordbox's ` (n)`, which tells two
 * sessions of one name apart, is not part of it: the writer adds it again
 * when it is needed. A name of any other shape, typed in rekordbox, is the
 * party, whole.
 */
export function parseHistoryName(name: string): ParsedHistoryName {
  const bare = name.replace(/ \(\d+\)$/, "");
  const fallback = DEFAULT.exec(bare);
  if (fallback) return { party: "", venue: "", note: "", prefix: fallback[1] ?? null, custom: false };
  const dated = DATED.exec(bare);
  if (!dated) return { party: bare, venue: "", note: "", prefix: null, custom: true };
  // A space before, so a name with no party reads ` @ venue` and ` · note`.
  let rest = ` ${dated[1] ?? ""}`;
  let note = "";
  const noteAt = rest.indexOf(NOTE);
  if (noteAt >= 0) {
    note = rest.slice(noteAt + NOTE.length).trim();
    rest = rest.slice(0, noteAt);
  }
  let venue = "";
  const venueAt = rest.lastIndexOf(VENUE);
  if (venueAt >= 0) {
    venue = rest.slice(venueAt + VENUE.length).trim();
    rest = rest.slice(0, venueAt);
  }
  return { party: rest.trim(), venue, note, prefix: null, custom: false };
}

/** The venues the tree's history sessions name, most used first, for a venue field's suggestions. */
export function historyVenues(nodes: readonly Pick<TreeNode, "kind" | "name">[]): string[] {
  const counts = new Map<string, number>();
  for (const node of nodes) {
    if (node.kind !== "history") continue;
    const { venue } = parseHistoryName(node.name);
    if (venue) counts.set(venue, (counts.get(venue) ?? 0) + 1);
  }
  return [...counts.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).map(([venue]) => venue);
}
