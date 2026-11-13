/**
 * Editing Music's playlists from the iTunes section: what the tree's menus,
 * drops and renames and the list's Remove from Playlist call
 * (docs/plans/music-app-live-link.md §9.2).
 *
 * Every edit goes to the backend with the state the window showed, which
 * checks it and, in this build, logs it in shadow mode: nothing is sent to
 * Music, and nothing in the window changes. One edit at a time; the window
 * shows what Music holds, never an edit Music has not confirmed.
 */
import { useCallback, useMemo, useRef, useState } from "react";

import { getBackend } from "@/ipc/client";
import type { ConfirmLabels } from "@/ipc/confirmHost";
import type { MusicEdit, MusicExpected, MusicLinkState, TreeNode } from "@/ipc/types";
import { errorMessage } from "@/lib/errorMessage";
import {
  appendPlan, appendRefusal, editRequest, musicHex, shadowNote, tracksToAppend,
} from "@/lib/itunesEdit";
import type { Itunes } from "./useItunes";

/** The typed confirmation: the playlist's name, asked for a third delete in a day. */
export interface TypedPrompt {
  text: string;
  name: string;
  settle: (typed: string | null) => void;
}

export interface ItunesEditing {
  /** Edits are offered: the link is in shadow mode. */
  editing: boolean;
  /** An edit is being checked; others wait. */
  busy: boolean;
  newPlaylist: (parent: TreeNode, folder: boolean) => void;
  rename: (node: TreeNode, name: string) => void;
  remove: (node: TreeNode) => void;
  moveTo: (node: TreeNode, folderId: string) => void;
  /** Tracks dragged onto an iTunes playlist: collection ids or `file:` ids. */
  append: (playlistId: string, ids: readonly string[]) => void;
  /** Remove from Playlist over the selected tracks of an open playlist view. */
  removeTracks: (viewId: number, ids: readonly string[]) => Promise<boolean>;
  /** Resolves to whether it took: a failure has been reported. */
  setMode: (mode: MusicLinkState["mode"]) => Promise<boolean>;
  setTicks: (ticks: readonly string[]) => Promise<boolean>;
  pause: (on: boolean) => void;
  clearAlert: (id: string) => void;
  showLog: () => void;
  typedPrompt: TypedPrompt | null;
}

export interface ItunesEditingDeps {
  itunes: Itunes;
  report: (text: string) => void;
  refuse: (text: string) => void;
  ask: (message: string, labels: ConfirmLabels) => Promise<boolean>;
  /** The Add / Skip question for tracks already in the playlist; null cancels. */
  askDuplicates: (held: number, total: number, name: string) => Promise<boolean | null>;
  untitled: { playlist: string; folder: string };
}

export function useItunesEditing({ itunes, report, refuse, ask, askDuplicates, untitled }: ItunesEditingDeps): ItunesEditing {
  const { library, link, setLink } = itunes;
  const editing = link?.mode === "shadow";
  const [busy, setBusy] = useState(false);
  const running = useRef(false);
  const [typedPrompt, setTypedPrompt] = useState<TypedPrompt | null>(null);

  /** The node the window drew, by node id: its state and its name. */
  const nodeOf = useCallback((nodeId: string) => library?.nodes.find((n) => n.id === nodeId), [library]);
  const expectedOf = useCallback((nodeId: string): MusicExpected | null => nodeOf(nodeId)?.expected ?? null, [nodeOf]);
  const nameOf = useCallback((nodeId: string) => nodeOf(nodeId)?.name ?? "", [nodeOf]);

  const askTyped = useCallback(
    (text: string, name: string) => new Promise<string | null>((settle) => setTypedPrompt({
      text,
      name,
      settle: (typed) => {
        setTypedPrompt(null);
        settle(typed);
      },
    })),
    [],
  );

  /** One edit through the backend: asked about once when it must be, and reported. */
  const send = useCallback(async (edit: MusicEdit, expected: readonly (MusicExpected | null)[], name: string) => {
    if (running.current) {
      refuse("Another iTunes edit is still being checked.");
      return;
    }
    if (expected.some((e) => e === null)) {
      refuse("That playlist changed in Music. Try again once it has been read.");
      return;
    }
    const shown = expected as MusicExpected[];
    running.current = true;
    setBusy(true);
    try {
      const backend = await getBackend();
      let answer = await backend.itunesEdit(editRequest(edit, shown));
      if (answer.verdict.kind === "needsConfirmation") {
        const { count, typed, text } = answer.verdict;
        let typedName: string | null = null;
        if (typed) {
          typedName = await askTyped(text, name);
          if (typedName === null) return;
        } else {
          const deleting = edit.kind === "deletePlaylist" || edit.kind === "deleteFolder";
          if (!(await ask(text, { yes: deleting ? "Delete" : "Remove", no: "Cancel" }))) return;
        }
        answer = await backend.itunesEdit(editRequest(edit, shown, { count, typedName }));
      }
      const note = shadowNote(answer);
      (note.failed ? refuse : report)(note.text);
    } catch (e) {
      refuse(errorMessage(e));
    } finally {
      running.current = false;
      setBusy(false);
    }
  }, [askTyped, ask, refuse, report]);

  const newPlaylist = useCallback((parent: TreeNode, folder: boolean) => {
    const inFolder = parent.kind === "itunesFolder";
    const expected = inFolder ? expectedOf(parent.id) : library?.top ?? null;
    const name = folder ? untitled.folder : untitled.playlist;
    const at = inFolder ? musicHex(parent.id) : null;
    void send(folder ? { kind: "createFolder", parent: at, name } : { kind: "createPlaylist", parent: at, name }, [expected], name);
  }, [expectedOf, library, send, untitled]);

  const rename = useCallback((node: TreeNode, name: string) => {
    void send({ kind: "rename", id: musicHex(node.id), name }, [expectedOf(node.id)], node.name);
  }, [expectedOf, send]);

  const remove = useCallback((node: TreeNode) => {
    const edit: MusicEdit = node.kind === "itunesFolder"
      ? { kind: "deleteFolder", id: musicHex(node.id) }
      : { kind: "deletePlaylist", id: musicHex(node.id) };
    void send(edit, [expectedOf(node.id)], node.name);
  }, [expectedOf, send]);

  const moveTo = useCallback((node: TreeNode, folderId: string) => {
    void send({ kind: "move", id: musicHex(node.id), into: musicHex(folderId) }, [expectedOf(node.id), expectedOf(folderId)], node.name);
  }, [expectedOf, send]);

  const append = useCallback((playlistId: string, ids: readonly string[]) => {
    if (ids.length === 0) return;
    void (async () => {
      try {
        const backend = await getBackend();
        const plan = appendPlan(await backend.itunesMatchTracks(ids, playlistId));
        const why = appendRefusal(plan);
        if (why !== null) {
          refuse(why);
          return;
        }
        const name = nameOf(playlistId);
        const duplicates = await askDuplicates(plan.held.length, plan.tracks.length, name);
        if (duplicates === null) return;
        const tracks = tracksToAppend(plan, duplicates);
        if (tracks.length === 0) {
          report(`Every track is already in ${name}.`);
          return;
        }
        await send({ kind: "append", playlist: musicHex(playlistId), tracks }, [expectedOf(playlistId)], name);
      } catch (e) {
        refuse(errorMessage(e));
      }
    })();
  }, [askDuplicates, expectedOf, nameOf, refuse, report, send]);

  const removeTracks = useCallback(async (viewId: number, ids: readonly string[]): Promise<boolean> => {
    try {
      const backend = await getBackend();
      const { expected, entries, repeated } = await backend.itunesViewEntries(viewId, ids);
      if (expected.kind !== "playlist") return false;
      // The list selects by track, so every copy of a selected track is
      // named: said first, never done silently.
      if (repeated > 0) {
        const tracks = repeated === 1 ? "A selected track is" : `${repeated} selected tracks are`;
        const sure = await ask(`${tracks} in ${expected.name} more than once. Remove every copy (${entries.length} entries)?`, { yes: "Remove", no: "Cancel" });
        if (!sure) return false;
      }
      await send({ kind: "remove", playlist: expected.id, entries }, [expected], expected.name);
      // Shadow mode removes nothing, so the selection stays.
      return false;
    } catch (e) {
      refuse(errorMessage(e));
      return false;
    }
  }, [ask, refuse, send]);

  const call = useCallback(async (run: (backend: Awaited<ReturnType<typeof getBackend>>) => Promise<MusicLinkState>) => {
    try {
      setLink(await run(await getBackend()));
      return true;
    } catch (e) {
      refuse(errorMessage(e));
      return false;
    }
  }, [refuse, setLink]);

  const setMode = useCallback((mode: MusicLinkState["mode"]) => call((b) => b.itunesSetMode(mode)), [call]);
  const setTicks = useCallback((ticks: readonly string[]) => call((b) => b.itunesSetTicks(ticks)), [call]);
  const pause = useCallback((on: boolean) => void call((b) => b.itunesPause(on)), [call]);
  const clearAlert = useCallback((id: string) => void call((b) => b.itunesClearAlert(id)), [call]);
  const showLog = useCallback(() => {
    void getBackend().then((b) => b.itunesShowLog()).catch((e: unknown) => refuse(errorMessage(e)));
  }, [refuse]);

  return useMemo(() => ({
    editing, busy, newPlaylist, rename, remove, moveTo, append, removeTracks, setMode, setTicks, pause, clearAlert, showLog, typedPrompt,
  }), [editing, busy, newPlaylist, rename, remove, moveTo, append, removeTracks, setMode, setTicks, pause, clearAlert, showLog, typedPrompt]);
}
