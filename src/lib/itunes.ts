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

/**
 * The section as tree nodes: the heading, then each ticked subtree lifted to
 * one level under it, in Music's order. Until the library has been read,
 * the heading alone; with nothing ticked, the heading and how to tick some.
 */
export function itunesNodes(library: MusicLibrary | null, ticked: ReadonlySet<string>, marks?: ItunesMarks): TreeNode[] {
  const out: TreeNode[] = [{ id: "itunes", name: "iTunes", kind: "itunes", depth: 0, expanded: true }];
  if (!library) return out;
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
      // A folder opens and closes like the playlists' folders; a list says
      // how many of its entries are on this Mac.
      ...(node.kind === "folder" ? { expanded: false } : { childCount: node.count }),
    });
  });
  if (out.length === 1) {
    out.push({ id: "itunes:choose", name: "Right-click iTunes to choose playlists", kind: "note", depth: 1 });
  }
  return out;
}
