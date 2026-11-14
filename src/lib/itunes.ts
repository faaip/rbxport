/**
 * The iTunes section of the tree: the Music.app playlists and folders that
 * were ticked in Choose Playlists, under one heading.
 *
 * Pure functions over the backend's answer, so the shape is testable without
 * Music or a DOM. A ticked folder brings everything under it, including what
 * is put in it later (on the phone, say): ticks name ids, and a folder's
 * children are found from the library each time, never stored.
 */
import type { MusicLibrary, MusicNode, MusicPending, TreeNode } from "@/ipc/types";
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

/** What the tree marks on Music's nodes: sent to Music, on hold, or waiting for Music's library. */
export interface ItunesMarks {
  send: ReadonlySet<string>;
  held: ReadonlySet<string>;
  waiting?: ReadonlyMap<string, NonNullable<TreeNode["waiting"]>>;
}

function waitingOf(marks: ItunesMarks | undefined, id: string): Pick<TreeNode, "waiting"> {
  const waiting = marks?.waiting?.get(id);
  return waiting ? { waiting } : {};
}

/** A Music edit's history label ("Rename A (iTunes)") without its tag, or null when it isn't one. */
export function itunesLabel(label: string): string | null {
  return label.endsWith(" (iTunes)") ? label.slice(0, -" (iTunes)".length) : null;
}

const WAIT_TIP = "Music has it. Waiting for Music's library…";

/**
 * Where a node's subtree ends in depth-first order: the index after its last
 * descendant, by `tickedRoots`' rule (a subtree ends at the first node no
 * deeper than its root).
 */
function subtreeEnd(nodes: readonly MusicNode[], at: number): number {
  const depth = nodes[at]?.depth ?? 0;
  let end = at + 1;
  while (end < nodes.length && (nodes[end]?.depth ?? 0) > depth) end++;
  return end;
}

/**
 * The library as the tree draws it, with each edit Music confirmed but its
 * library hasn't shown yet (docs/plans/responsive-itunes-tree.md). A part
 * applies only while the library still shows the state before it, so once
 * the library shows the edit, or anything else, the library wins, whichever
 * arrives first, and nothing is drawn twice. Display only: every node it
 * adds or changes has no `expected`, so no edit can be sent from it, and
 * editing reads the library itself, never this.
 */
export function withPending(
  library: MusicLibrary | null,
  pending: readonly MusicPending[] | undefined,
): { library: MusicLibrary | null; waiting: Map<string, NonNullable<TreeNode["waiting"]>> } {
  const waiting = new Map<string, NonNullable<TreeNode["waiting"]>>();
  if (!library || !pending || pending.length === 0) return { library, waiting };
  let nodes = [...library.nodes];
  const find = (id: string) => nodes.findIndex((n) => n.id === id);
  const mark = (at: number, badge: NonNullable<TreeNode["waiting"]>["badge"], tip: string, change: Partial<MusicNode> = {}) => {
    const node = nodes[at];
    if (!node) return;
    nodes[at] = { ...node, ...change, expected: null };
    waiting.set(node.id, { badge, tip });
  };
  for (const p of pending) {
    let at = find(p.id);
    if (p.listed && at < 0) {
      const { parent, name, folder } = p.listed;
      const under = parent === "" ? -1 : find(parent);
      if (parent !== "" && under < 0) continue;
      const insert = under < 0 ? nodes.length : subtreeEnd(nodes, under);
      const depth = under < 0 ? 0 : (nodes[under]?.depth ?? 0) + 1;
      nodes.splice(insert, 0, { id: p.id, parentId: parent, name, kind: folder ? "folder" : "playlist", depth, count: 0, notDownloaded: 0, expected: null });
      waiting.set(p.id, { badge: "new", tip: WAIT_TIP });
      continue;
    }
    if (at < 0) continue;
    if (p.gone) {
      mark(at, "deleted", "Deleted in Music. Waiting for Music's library…");
      continue;
    }
    if (p.named && nodes[at]?.name.normalize("NFC") === p.named.from.normalize("NFC")) {
      mark(at, "renamed", `Renamed from “${p.named.from}”. ${WAIT_TIP}`, { name: p.named.to });
    }
    if (p.parent && nodes[at]?.parentId === p.parent.from) {
      const dest = p.parent.to;
      const end = subtreeEnd(nodes, at);
      const moving = nodes.slice(at, end);
      // Taken out first, so it can't land inside itself.
      const rest = [...nodes.slice(0, at), ...nodes.slice(end)];
      const under = rest.findIndex((n) => n.id === dest);
      if (under >= 0) {
        const shift = (rest[under]?.depth ?? 0) + 1 - (moving[0]?.depth ?? 0);
        const moved = moving.map((n, i) => ({ ...n, depth: n.depth + shift, ...(i === 0 ? { parentId: dest } : {}) }));
        const cut = subtreeEnd(rest, under);
        nodes = [...rest.slice(0, cut), ...moved, ...rest.slice(cut)];
        at = find(p.id);
      }
      // Waiting all the same where its new folder isn't listed yet.
      mark(at, "moved", WAIT_TIP);
    }
    const node = nodes[at];
    if (p.count && node && node.count + node.notDownloaded === p.count.before) {
      const count = Math.max(0, node.count + p.count.after - p.count.before);
      if (!waiting.has(node.id)) mark(at, "changed", `${itunesLabel(p.label) ?? p.label}. ${WAIT_TIP}`, { count });
      else nodes[at] = { ...node, count };
    }
  }
  return { library: { ...library, nodes }, waiting };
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
      ...(waitingOf(marks, node.id)),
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
