/**
 * The iTunes section's state: Music.app's library as last read, and the
 * nodes the tree draws from it.
 *
 * Nothing happens while the section is off, or anywhere but macOS: no read,
 * no listener, so no Media & Apple Music prompt for anyone who never turns
 * it on. While it is on, Music's own change notification reads the library
 * again (macOS 13+); where there is none (11 and 12), the window coming to
 * the front does — an event either way, never a timer.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { getBackend } from "@/ipc/client";
import type { MusicLibrary, MusicLinkState, TreeNode } from "@/ipc/types";
import { errorMessage } from "@/lib/errorMessage";
import { ITUNES_AVAILABLE, itunesNodes, musicOrder } from "@/lib/itunes";

/**
 * Starting and stopping the listener each cross to the main thread on their
 * own, so a stop sent while a start is in flight could land first; chained
 * here, they land in the order asked.
 */
let watching: Promise<unknown> = Promise.resolve();
function setWatch(on: boolean): Promise<boolean> {
  const next = watching.then(async () => (await getBackend()).itunesWatch(on));
  watching = next.catch(() => undefined);
  return next;
}

/** Just past the backend's 2-minute wait for Music's library. */
const PENDING_RECHECK_MS = 125_000;

/** Whether two answers say the same: a new object for the same state redraws nothing. */
function sameLink(a: MusicLinkState, b: MusicLinkState): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

export interface Itunes {
  /** The section's nodes, or none while it is off. */
  nodes: TreeNode[];
  /** Music's whole tree, for Choose Playlists. Null until read. */
  library: MusicLibrary | null;
  /** Why the last read failed, or empty. */
  problem: string;
  /** Changes whenever what Music holds does, so an open list reads again. */
  revision: number;
  /** Reads Music's library again now. */
  reload: () => void;
  /**
   * The tree as the backend draws it now (Music's library with what Music
   * confirmed), without reading Music again: after an edit, so the next one
   * is checked against what that edit did. Null when it can't be had.
   */
  /** Music's library now; `reload` reads Music itself rather than its last read. */
  readNow: (reload?: boolean) => Promise<MusicLibrary | null>;
  /**
   * The link's own state, held by the backend: the ticks, the edit mode and
   * its holds. Null until the section has been turned on.
   */
  link: MusicLinkState | null;
  /** Replaces the link state with the backend's newer answer. */
  setLink: (link: MusicLinkState) => void;
}

/**
 * `legacyTicks` are the ticks the window kept before the backend held them:
 * handed over once, when the backend's store is first made, and not read
 * again after that (docs/plans/music-app-live-link.md §9.2).
 */
export function useItunes(wanted: boolean, legacyTicks: readonly string[]): Itunes {
  const enabled = ITUNES_AVAILABLE && wanted;
  const [library, setLibrary] = useState<MusicLibrary | null>(null);
  const [problem, setProblem] = useState("");
  const [link, setLink] = useState<MusicLinkState | null>(null);
  const legacy = useRef(legacyTicks);
  legacy.current = legacyTicks;
  const opened = useRef(false);

  const read = useCallback(async (reload: boolean) => {
    const backend = await getBackend();
    // A retry after a failed first read shows the spinner again, not the old
    // failure; over a drawn library the tree shows neither.
    setProblem("");
    try {
      // A read can raise or clear a shrink alert, which the link holds; the
      // link is opened once, then only asked how it is.
      const [next, state] = await Promise.all([
        backend.itunesLibrary(reload),
        opened.current ? backend.itunesLinkState() : backend.itunesLinkOpen(legacy.current),
      ]);
      opened.current = true;
      setProblem("");
      setLibrary((current) => (current?.generation === next.generation ? current : next));
      setLink((current) => (current && sameLink(current, state) ? current : state));
    } catch (e) {
      setProblem(errorMessage(e));
    }
  }, []);

  useEffect(() => {
    if (!enabled) {
      setLibrary(null);
      setProblem("");
      setLink(null);
      opened.current = false;
      return;
    }
    let live = true;
    let stop: (() => void) | undefined;
    const onFocus = () => void read(true);
    void (async () => {
      await read(false);
      if (!live) return;
      const backend = await getBackend();
      const stopRead = backend.onItunesChanged(() => void read(false));
      // Settings › iTunes, maybe in its own window, turned sending on or off.
      const stopLink = backend.onItunesLinkChanged(() => {
        backend.itunesLinkState().then(
          (state) => setLink((current) => (current && sameLink(current, state) ? current : state)),
          () => undefined,
        );
      });
      stop = () => {
        stopRead();
        stopLink();
      };
      const heard = await setWatch(true).catch((e: unknown) => {
        console.warn("Music changes will be read when the window comes to the front:", e);
        return false;
      });
      // Without Music's notification, coming back to rbxport after editing
      // in Music, or on the phone, reads what changed meanwhile.
      if (live && !heard) window.addEventListener("focus", onFocus);
    })();
    return () => {
      live = false;
      stop?.();
      window.removeEventListener("focus", onFocus);
      setWatch(false).catch(() => undefined);
    };
  }, [enabled, read]);

  const ticks = link?.ticks;
  const tickedSet = useMemo(() => new Set(ticks ?? []), [ticks]);
  // Marked only while editing is on: a read-only link sends nothing; on,
  // edits go to everything ticked.
  const editing = link?.mode === "shadow";
  const holds = link?.holds;
  const pending = link?.pending;
  // The backend draws edits Music confirmed that its library hasn't shown
  // yet, as waiting nodes with no `expected`, so none is edited from; the
  // window places what is new, renamed or moved where Music's sort will.
  const drawn = useMemo(() => {
    const ordered = library && musicOrder(library.nodes);
    return library && ordered !== library.nodes ? { ...library, nodes: ordered ?? [] } : library;
  }, [library]);
  // The backend lets an edit go after 2 minutes, but only says so when asked:
  // ask once then, so a wait the library never ends doesn't stay drawn.
  const waitingNow = (pending?.length ?? 0) > 0;
  useEffect(() => {
    if (!waitingNow) return;
    const timer = window.setTimeout(() => void read(false), PENDING_RECHECK_MS);
    return () => window.clearTimeout(timer);
  }, [waitingNow, pending, read]);
  const marks = useMemo(
    () => ({ send: editing ? tickedSet : new Set<string>(), held: new Set((holds ?? []).map((h) => h.id)) }),
    [editing, tickedSet, holds],
  );
  // Only drawn while nothing has been read: a reload failing or recovering
  // over a drawn library rebuilds nothing.
  const unread = drawn ? "" : problem;
  const nodes = useMemo(
    () => (enabled ? itunesNodes(drawn, tickedSet, marks, unread) : []),
    [enabled, drawn, tickedSet, marks, unread],
  );
  const reload = useCallback(() => void read(true), [read]);
  const readNow = useCallback(async (reload = false) => {
    try {
      const next = await (await getBackend()).itunesLibrary(reload);
      setLibrary((current) => (current?.generation === next.generation ? current : next));
      return next;
    } catch {
      return null;
    }
  }, []);
  const revision = library?.generation ?? 0;

  return useMemo(
    () => ({ nodes, library, problem, revision, reload, readNow, link, setLink }),
    [nodes, library, problem, revision, reload, readNow, link],
  );
}
