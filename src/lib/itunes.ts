/**
 * The iTunes section of the tree: the Music.app playlists and folders that
 * were ticked in Choose Playlists, under one heading.
 *
 * Pure functions over the backend's answer, so the shape is testable without
 * Music or a DOM. A ticked folder brings everything under it, including what
 * is put in it later (on the phone, say): ticks name ids, and a folder's
 * children are found from the library each time, never stored.
 */
import type { MusicLibrary, MusicNode, TreeNode } from "@/ipc/types";
import { detectPlatform } from "./shortcuts";

/**
 * Music.app exists only on macOS, so only there can the iTunes section be
 * turned on, or run: a preference carried over from a Mac does nothing on
 * Windows or Linux.
 */
export const ITUNES_AVAILABLE = detectPlatform().mac;

/**
 * For each node in the library's depth-first order, the depth of the ticked
 * node whose subtree it is in — itself, or a folder above it — or -1. The
 * one rule both the tree and Choose Playlists follow: a subtree ends at the
 * first node no deeper than its root.
 */
export function tickedRoots(nodes: readonly MusicNode[], ticked: ReadonlySet<string>): number[] {
  let root = -1;
  return nodes.map((node) => {
    if (root >= 0 && node.depth <= root) root = -1;
    if (root < 0 && ticked.has(node.id)) root = node.depth;
    return root;
  });
}

const KINDS = { folder: "itunesFolder", smart: "itunesSmartPlaylist", playlist: "itunesPlaylist" } as const;

/**
 * The ids in a subtree whose root is in `roots`, by the same walk as the
 * ticks: the roots too, or with `below` only what is under them. A folder's
 * Send edits switch covers what is put in it later the same way
 * (docs/plans/music-app-live-link.md §9.13).
 */
export function inSubtrees(nodes: readonly MusicNode[], roots: ReadonlySet<string>, below = false): Set<string> {
  const depths = tickedRoots(nodes, roots);
  return new Set(nodes.filter((node, at) => {
    const root = depths[at] ?? -1;
    return root >= 0 && (!below || root < node.depth);
  }).map((n) => n.id));
}

/** What the tree marks on Music's nodes: sent to Music, or on hold. */
export interface ItunesMarks {
  send: ReadonlySet<string>;
  held: ReadonlySet<string>;
}

/** A Music edit's history label ("Rename A (iTunes)") without its tag, or null when it isn't one. */
export function itunesLabel(label: string): string | null {
  return label.endsWith(" (iTunes)") ? label.slice(0, -" (iTunes)".length) : null;
}

const WAIT_TIP = "Music has it. Waiting for Music's library…";

/** Waiting to be deleted in Music: nothing is edited on its way out. */
export function leaving(node: Pick<TreeNode, "waiting">): boolean {
  return node.waiting?.badge === "deleted";
}

/** How the tree draws a node Music has an edit for that its library hasn't shown. */
function waitingOf(node: MusicNode): Pick<TreeNode, "waiting"> {
  const w = node.waiting;
  if (!w) return {};
  const tip = w.badge === "deleted"
    ? "Deleted in Music. Waiting for Music's library…"
    : w.badge === "renamed" && w.renamedFrom !== undefined
      ? `Renamed from “${w.renamedFrom}”. ${WAIT_TIP}`
      : w.badge === "changed"
        ? `${itunesLabel(w.label) ?? w.label}. ${WAIT_TIP}`
        : WAIT_TIP;
  return { waiting: { badge: w.badge, tip } };
}

/**
 * Music's own order among siblings, as checked against a real library
 * (docs/plans/responsive-itunes-tree.md, "Item 4 b1 groundwork"): folders,
 * then smart playlists, then plain ones, each by name in ICU's root
 * collation, numbers by value, case and accents ignored. Never the
 * person's locale: Danish puts "æ" after "z", where Music puts it as "ae".
 */
const COLLATOR = new Intl.Collator("en", { numeric: true, sensitivity: "base" });
const RANK: Record<MusicNode["kind"], number> = { folder: 0, smart: 1, playlist: 2 };

function musicBefore(a: MusicNode, b: MusicNode): boolean {
  return RANK[a.kind] !== RANK[b.kind] ? RANK[a.kind] < RANK[b.kind] : COLLATOR.compare(a.name, b.name) < 0;
}

/**
 * The nodes with each new, renamed or moved one (`resort`) placed where
 * Music will put it among its siblings: before the first it sorts before,
 * so after any of the same name. Its subtree moves with it; every other
 * node keeps Music's own order, sorted or not.
 */
export function musicOrder(nodes: MusicNode[]): MusicNode[] {
  if (!nodes.some((n) => n.resort)) return nodes;
  const children = new Map<string, MusicNode[]>();
  for (const node of nodes) {
    const siblings = children.get(node.parentId);
    if (siblings) siblings.push(node);
    else children.set(node.parentId, [node]);
  }
  const out: MusicNode[] = [];
  const walk = (parent: string) => {
    const all = children.get(parent) ?? [];
    const kept = all.filter((n) => !n.resort);
    for (const moving of all.filter((n) => n.resort)) {
      const at = kept.findIndex((n) => musicBefore(moving, n));
      kept.splice(at < 0 ? kept.length : at, 0, moving);
    }
    for (const node of kept) {
      out.push(node);
      walk(node.id);
    }
  };
  walk("");
  return out;
}

/**
 * The section as tree nodes: the heading, then each ticked subtree lifted to
 * one level under it, in Music's order. The tree does not draw the heading
 * (`shownForSource`), so those subtrees are its top level. Until the library has been read,
 * the heading and a line saying it is being read, or why it could not be;
 * with nothing ticked, the heading and how to tick some.
 */
export function itunesNodes(
  library: MusicLibrary | null, ticked: ReadonlySet<string>, marks?: ItunesMarks, problem = "",
): TreeNode[] {
  const out: TreeNode[] = [{ id: "itunes", name: "iTunes", kind: "itunes", depth: 0, expanded: true }];
  if (!library) {
    out.push(problem === ""
      ? { id: "itunes:loading", name: "Reading your Music library…", kind: "note", depth: 1, loading: true }
      : { id: "itunes:problem", name: problem, kind: "note", depth: 1 });
    return out;
  }
  const roots = tickedRoots(library.nodes, ticked);
  const live = marks && marks.send.size > 0 ? inSubtrees(library.nodes, marks.send) : new Set<string>();
  library.nodes.forEach((node, at) => {
    const root = roots[at] ?? -1;
    if (root < 0) return;
    out.push({
      id: node.id,
      name: node.name,
      kind: KINDS[node.kind],
      depth: node.depth - root + 1,
      ...(live.has(node.id) && node.kind !== "smart" ? { live: true as const } : {}),
      ...(marks?.held.has(node.id) ? { held: true as const } : {}),
      ...waitingOf(node),
      // A folder opens and closes like the playlists' folders; a list says
      // how many of its entries are on this Mac.
      ...(node.kind === "folder" ? { expanded: false } : { childCount: node.count }),
    });
  });
  if (out.length === 1) {
    out.push({ id: "itunes:choose", name: "Right-click here to choose playlists", kind: "note", depth: 1 });
  }
  return out;
}
