/**
 * Settings › iTunes › Add songs to the Collection (docs/plans/music-to-usb.md
 * §11): whenever Music changes, the songs in the playlists ticked under
 * iTunes that the Collection lacks are added to it and analysed, so a sync
 * finds them ready.
 *
 * Only adds: nothing in Music changes, and nothing leaves the library. A file
 * the import reached is tried once a session, so one it refuses (a format it
 * can't read) isn't tried again at every change Music makes; so is a batch
 * answered Not Now, or Stopped. A write refused or failed as a whole (rekordbox
 * opened meanwhile) is tried again at the next change. Turning the switch off
 * and on tries everything again.
 */
import { useEffect, useRef } from "react";

import { getBackend } from "@/ipc/client";
import type { ImportReport } from "@/ipc/types";
import { importReloading, type SlicedImport } from "@/lib/bulkJobs";
import type { JobContext } from "@/lib/jobQueue";

/** A batch larger than this asks first: ticking a big folder can mean hours of analysis. */
export const ASK_ABOVE = 100;

export interface MusicAutoAdd {
  /** The switch is on and the iTunes section is shown. */
  enabled: boolean;
  /**
   * The library can be written: known, rekordbox isn't open, Library
   * Protection is off, and it isn't `RBXPORT_TEST`.
   */
  writable: boolean;
  /** Changes whenever Music's library, or what is ticked, does. */
  trigger: string;
  /** Asks before adding `count` songs, more than {@link ASK_ABOVE}. */
  ask: (count: number) => Promise<boolean>;
  /**
   * Adds `paths` (as {@link importMusicSongs}) and settles, never rejecting,
   * with the ones to count as tried; whatever happens to the job, it settles.
   */
  add: (paths: string[]) => Promise<readonly string[]>;
}

/**
 * One batch's job: `paths` imported in slices, the library re-read once,
 * and whatever landed queued for analysis, even when a later slice failed.
 * Answers the paths the import reached; all of them when it was stopped, as
 * a Stop is the user's Not Now. Throws as the import does, after `tried`
 * hears what was reached.
 */
export async function importMusicSongs(
  paths: string[],
  backend: { importPathsSlice: (paths: string[]) => Promise<ImportReport>; reloadLibrary: () => Promise<unknown> },
  { signal, update }: JobContext,
  analyse: (tracks: SlicedImport["tracks"]) => void,
  tried: (paths: readonly string[]) => void,
): Promise<SlicedImport> {
  let sofar: SlicedImport | null = null;
  try {
    return await importReloading(paths, backend, signal, (reached, done) => {
      sofar = done;
      update({ done: reached });
    });
  } finally {
    const done = sofar as SlicedImport | null;
    if (done && done.tracks.length > 0) analyse(done.tracks);
    tried(signal.aborted ? paths : paths.slice(0, done?.reached ?? 0));
  }
}

export function useMusicAutoAdd({ enabled, writable, trigger, ask, add }: MusicAutoAdd): void {
  const tried = useRef(new Set<string>());
  const running = useRef(false);
  const again = useRef(false);
  const on = enabled && writable;
  const live = useRef(on);
  live.current = on;
  const calls = useRef({ ask, add });
  calls.current = { ask, add };

  useEffect(() => {
    if (!enabled) tried.current.clear();
  }, [enabled]);

  useEffect(() => {
    if (!on) return;
    // One pass at a time; a change heard during one is looked at after it.
    if (running.current) {
      again.current = true;
      return;
    }
    running.current = true;
    void (async () => {
      try {
        const backend = await getBackend();
        do {
          again.current = false;
          const paths = await backend.itunesSongsToAdd().catch(() => [] as string[]);
          const fresh = paths.filter((path) => !tried.current.has(path));
          if (fresh.length === 0 || !live.current) continue;
          const yes = fresh.length <= ASK_ABOVE || await calls.current.ask(fresh.length);
          // Turned off, or the library locked, while it asked: asked again
          // later, whatever the answer.
          if (!live.current) continue;
          const done = yes ? await calls.current.add(fresh) : fresh;
          // Not after the switch was turned off meanwhile: it cleared them.
          if (live.current) for (const path of done) tried.current.add(path);
        } while (again.current && live.current);
      } finally {
        running.current = false;
      }
    })();
  }, [on, trigger]);
}
