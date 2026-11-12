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
import { useCallback, useEffect, useMemo, useState } from "react";

import { getBackend } from "@/ipc/client";
import type { MusicLibrary, TreeNode } from "@/ipc/types";
import { errorMessage } from "@/lib/errorMessage";
import { ITUNES_AVAILABLE, itunesNodes } from "@/lib/itunes";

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
}

export function useItunes(wanted: boolean, ticked: readonly string[]): Itunes {
  const enabled = ITUNES_AVAILABLE && wanted;
  const [library, setLibrary] = useState<MusicLibrary | null>(null);
  const [problem, setProblem] = useState("");

  const read = useCallback(async (reload: boolean) => {
    const backend = await getBackend();
    try {
      const next = await backend.itunesLibrary(reload);
      setProblem("");
      setLibrary((current) => (current?.generation === next.generation ? current : next));
    } catch (e) {
      setProblem(errorMessage(e));
    }
  }, []);

  useEffect(() => {
    if (!enabled) {
      setLibrary(null);
      setProblem("");
      return;
    }
    let live = true;
    let stop: (() => void) | undefined;
    const onFocus = () => void read(true);
    void (async () => {
      await read(false);
      if (!live) return;
      const backend = await getBackend();
      stop = backend.onItunesChanged(() => void read(false));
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

  const tickedSet = useMemo(() => new Set(ticked), [ticked]);
  const nodes = useMemo(() => (enabled ? itunesNodes(library, tickedSet) : []), [enabled, library, tickedSet]);
  const reload = useCallback(() => void read(true), [read]);
  const revision = library?.generation ?? 0;

  return useMemo(
    () => ({ nodes, library, problem, revision, reload }),
    [nodes, library, problem, revision, reload],
  );
}
