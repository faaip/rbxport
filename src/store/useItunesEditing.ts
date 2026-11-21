/**
 * Editing Music's playlists from the iTunes section: what the tree's menus,
 * drops and renames and the list's Remove from Playlist call
 * (docs/plans/music-app-live-link.md §9.2).
 *
 * Every edit goes to the backend with the state the window showed, which
 * checks it, logs it, and sends it to Music while Settings › iTunes › Send
 * edits to Music is on (docs/plans/music-app-live-link.md §9.13b); off,
 * nothing is sent. One
 * edit at a time; the window shows what Music holds, never an edit Music
 * has not confirmed. A playlist on hold takes no edit until checked: the
 * window offers none, and the backend refuses one.
 */
import { useCallback, useLayoutEffect, useMemo, useRef, useState } from "react";

import { getBackend } from "@/ipc/client";
import type { ConfirmLabels } from "@/ipc/confirmHost";
import type { MusicEdit, MusicExpected, MusicLinkState, TreeNode } from "@/ipc/types";
import { errorMessage } from "@/lib/errorMessage";
import {
  ANOTHER_EDIT_RUNNING, appendPlan, appendRefusal, changedMusic, editNote, editRequest, musicHex, tracksToAppend,
  type EditNote, folderContents, folderQuestion,
} from "@/lib/itunesEdit";
import { itunesLabel } from "@/lib/itunes";
import type { Itunes } from "./useItunes";

export interface ItunesEditing {
  /** Edits are offered: editing is on. */
  editing: boolean;
  /** An edit is being checked or sent; others wait. */
  busy: boolean;
  /** Stop: the edit ends cleanly before its next event. */
  stop: () => void;
  newPlaylist: (parent: TreeNode, folder: boolean) => void;
  rename: (node: TreeNode, name: string) => void;
  remove: (node: TreeNode) => void;
  moveTo: (node: TreeNode, folderId: string) => void;
  /** Tracks dragged onto an iTunes playlist: collection ids or `file:` ids. */
  append: (playlistId: string, ids: readonly string[]) => void;
  /** Remove from Playlist over the selected tracks of an open playlist view. */
  removeTracks: (viewId: number, keys: readonly string[]) => Promise<boolean>;
  /**
   * A drag within an open playlist view, shown in Music's order: every
   * row's entry key in the new order (reorder-in-music.md §11).
   */
  reorder: (viewId: number, keys: readonly string[]) => Promise<boolean>;
  /** Resolves to whether it took: a failure has been reported. */
  setTicks: (ticks: readonly string[]) => Promise<boolean>;
  pause: (on: boolean) => void;
  /** I've Checked It in Music: clears the holds after edits rbxport sent, and the suspension. */
  clearHolds: () => void;
  /** That Was Me: clears one playlist's shrink hold. */
  clearShrink: (id: string) => void;
  showLog: () => void;
  /**
   * The version check on the sandbox playlist (§9.13 (b)), asking first
   * for the sandbox when none is set up.
   */
  runCheck: () => Promise<void>;
  /** Reads the link's state again: after an Undo or Redo of a Music edit. */
  refreshLink: () => void;
  /**
   * The last edit was checked, not sent: said until dismissed or the next
   * edit, since it is easy to miss that Music was left as it was.
   */
  notSent: EditNote | null;
  dismissNotSent: () => void;
  /** OK on the late warning. */
  clearLate: () => void;
}

export interface ItunesEditingDeps {
  itunes: Itunes;
  report: (text: string) => void;
  refuse: (text: string) => void;
  ask: (message: string, labels: ConfirmLabels) => Promise<boolean>;
  /** The Add / Skip question for tracks already in the playlist; null cancels. */
  askDuplicates: (held: number, total: number, name: string) => Promise<boolean | null>;
  /** Asks for a new playlist's or folder's name; null when cancelled. */
  askName: (title: string, initial: string) => Promise<string | null>;
  untitled: { playlist: string; folder: string };
}

/** How long a folder's delete waits for Music's library to show each child gone: 30 × 1 s. */
const GONE_TRIES = 30;
const GONE_EVERY_MS = 1000;

export function useItunesEditing({ itunes, report, refuse, ask, askDuplicates, askName, untitled }: ItunesEditingDeps): ItunesEditing {
  const { library, link, setLink, readNow } = itunes;
  const editing = link?.mode === "shadow";
  const [busy, setBusy] = useState(false);
  const [notSent, setNotSent] = useState<EditNote | null>(null);
  const dismissNotSent = useCallback(() => setNotSent(null), []);
  const running = useRef(false);
  /** The version check was offered once this session: not after every edit. */
  const offeredCheck = useRef(false);
  /** The person chose to run it: it starts once the edit has let go. */
  const checkAfter = useRef(false);

  /** Runs the version check, confirming the sandbox first if it is not set up. */
  const runCheck = useCallback(async () => {
    if (running.current) {
      refuse(ANOTHER_EDIT_RUNNING);
      return;
    }
    running.current = true;
    setBusy(true);
    try {
      const backend = await getBackend();
      let answer = await backend.itunesCanary();
      if (answer.kind === "needsSetup") {
        const { folder, track, second, title, secondTitle } = answer.proposal;
        const use = await ask(
          `Use the folder “rbxport sandbox” and the tracks “${title}” and “${secondTitle}” for the check? rbxport makes a playlist “rbxport canary” in that folder if it isn't there, then adds those tracks to it, reorders them, removes them, and renames the playlist and back.`,
          { yes: "Use Them", no: "Cancel" },
        );
        if (!use) return;
        await backend.itunesCanarySetup(folder, track, second);
        answer = await backend.itunesCanary();
      }
      if (answer.kind === "passed") {
        report(`Music ${answer.version.music} on macOS ${answer.version.os} passed the check. Edits are sent to Music again.`);
      }
    } catch (e) {
      refuse(`The check did not pass: ${errorMessage(e)}`);
    } finally {
      running.current = false;
      setBusy(false);
      try {
        setLink(await (await getBackend()).itunesLinkState());
      } catch {
        // The link is not open: nothing to show.
      }
    }
  }, [ask, refuse, report, setLink]);

  // Music's newest read as the window has it, at the moment an edit is
  // sent: an edit that waited for a name typed meanwhile, or ran while a
  // newer read arrived, is checked against what is there now, never against
  // what was drawn when it began (Music's own read, never the waiting overlay).
  const latest = useRef(library);
  useLayoutEffect(() => {
    latest.current = library;
  }, [library]);
  /** The node in Music's newest read, by node id: its state and its name. */
  const nodeOf = useCallback((nodeId: string) => latest.current?.nodes.find((n) => n.id === nodeId), []);
  const expectedOf = useCallback((nodeId: string): MusicExpected | null => nodeOf(nodeId)?.expected ?? null, [nodeOf]);
  const nameOf = useCallback((nodeId: string) => nodeOf(nodeId)?.name ?? "", [nodeOf]);

  /**
   * One edit through the backend: asked about once when it must be, and
   * reported. Resolves to whether it changed Music. `of`: the nodes its
   * `expected` came from, for why one is missing.
   */
  const send = useCallback(async (
    edit: MusicEdit,
    expected: readonly (MusicExpected | null)[],
    of: readonly string[] = [],
    /** Already asked, for this many songs: asking again means more would change, so it stops. */
    preconfirmed?: number,
  ): Promise<boolean> => {
    if (running.current) {
      refuse(ANOTHER_EDIT_RUNNING);
      return false;
    }
    if (expected.some((e) => e === null)) {
      // Drawn as Music confirmed it, before Music's library shows it: no
      // edit is sent from that, only once the library has it.
      const waiting = of.map(nodeOf).find((n) => n?.waiting)?.waiting;
      refuse(waiting
        ? `Wait a moment: Music's library hasn't shown “${itunesLabel(waiting.label) ?? waiting.label}” yet.`
        : "That playlist changed in Music. Try again once it has been read.");
      return false;
    }
    const shown = expected as MusicExpected[];
    running.current = true;
    setBusy(true);
    setNotSent(null);
    try {
      const backend = await getBackend();
      let answer = await backend.itunesEdit(editRequest(edit, shown, preconfirmed === undefined ? undefined : { count: preconfirmed }));
      if (answer.verdict.kind === "needsConfirmation" && preconfirmed !== undefined) {
        refuse(`${nameOf(of[0] ?? "") || "A playlist"} changed in Music since you were asked. Nothing more was deleted.`);
        return false;
      }
      if (answer.verdict.kind === "needsConfirmation") {
        const { count, text } = answer.verdict;
        const deleting = edit.kind === "deletePlaylist" || edit.kind === "deleteFolder";
        const yes = deleting ? "Delete" : edit.kind === "reorder" ? "Reorder" : "Remove";
        if (!(await ask(text, { yes, no: "Cancel" }))) return false;
        answer = await backend.itunesEdit(editRequest(edit, shown, { count }));
      }
      // An edit that changed Music: the next one is checked against what
      // it did, so the tree Music confirmed is taken before letting go.
      if (changedMusic(answer)) {
        const next = await readNow();
        if (next) latest.current = next;
      }
      const note = editNote(answer);
      if (answer.verdict.kind === "checked") {
        // Kept in view in the iTunes bar; in the Log window as the status bar's notes are.
        setNotSent(note);
        void backend.logStatusMessage(note.failed, note.text).catch(() => {});
      } else {
        (note.failed ? refuse : report)(note.text);
      }
      // A sent edit may have held playlists, suspended sending or made a
      // playlist the link now ticks; Music's read follows its own notice.
      setLink(await backend.itunesLinkState());
      // Music or macOS changed since the last check: offer it, once (§9.13 (b)).
      if (answer.verdict.kind === "checked" && answer.verdict.checkFirst && !offeredCheck.current) {
        offeredCheck.current = true;
        checkAfter.current = await ask("Music was updated. Run a quick check on the sandbox playlist? (about 30 s)", { yes: "Run Check", no: "Not Now" });
      }
      return changedMusic(answer);
    } catch (e) {
      refuse(errorMessage(e));
      return false;
    } finally {
      running.current = false;
      setBusy(false);
      if (checkAfter.current) {
        checkAfter.current = false;
        void runCheck();
      }
    }
  }, [ask, nameOf, nodeOf, readNow, refuse, report, runCheck, setLink]);

  const rename = useCallback((node: TreeNode, name: string) => {
    void send({ kind: "rename", id: musicHex(node.id), name }, [expectedOf(node.id)], [node.id]);
  }, [expectedOf, send]);

  const remove = useCallback((node: TreeNode) => {
    const inside = node.kind === "itunesFolder" ? folderContents(latest.current?.nodes ?? [], node.id) : [];
    const deleting = (id: string, folder: boolean): MusicEdit => ({ kind: folder ? "deleteFolder" : "deletePlaylist", id: musicHex(id) });
    if (inside.length === 0) {
      void send(deleting(node.id, node.kind === "itunesFolder"), [expectedOf(node.id)], [node.id]);
      return;
    }
    // A folder with playlists in it (§9.13c): asked once, with what is in
    // it; then each playlist and folder inside, deepest first, as its own
    // checked delete, and the folder last. A stop leaves the rest in place.
    const smart = inside.find((n) => n.kind === "smart");
    if (smart) {
      refuse(`${node.name} holds the smart playlist ${smart.name}. Delete it in Music first.`);
      return;
    }
    // Music's library shows a delete a moment after Music made it; the next
    // one is checked against that read, so it waits for it (bounded).
    const gone = async (id: string) => {
      for (let tries = 0; latest.current?.nodes.some((n) => n.id === id); tries++) {
        if (tries === GONE_TRIES) return false;
        await new Promise((resolve) => window.setTimeout(resolve, GONE_EVERY_MS));
        // Every 5th try reads Music itself, should its change notice not come.
        const next = await readNow(tries % 5 === 4);
        if (next) latest.current = next;
      }
      return true;
    };
    void (async () => {
      if (!(await ask(folderQuestion(node.name, inside), { yes: "Delete", no: "Cancel" }))) return;
      for (const child of [...inside].reverse()) {
        // Moved out of the folder since the question: left alone, and the
        // folder is not deleted around it.
        if (!folderContents(latest.current?.nodes ?? [], node.id).some((n) => n.id === child.id)) {
          refuse(`“${child.name}” is no longer in “${node.name}”, so it wasn't deleted. What's left stays in the folder.`);
          return;
        }
        const folder = child.kind === "folder";
        if (!(await send(deleting(child.id, folder), [expectedOf(child.id)], [child.id], folder ? 0 : child.count + child.notDownloaded))) return;
        if (!(await gone(child.id))) {
          refuse(`Music's library hasn't shown that “${child.name}” is gone yet. Delete “${node.name}” again in a moment; what's left stays in it.`);
          return;
        }
      }
      await send(deleting(node.id, true), [expectedOf(node.id)], [node.id], 0);
    })();
  }, [ask, expectedOf, readNow, refuse, send]);

  const moveTo = useCallback((node: TreeNode, folderId: string) => {
    void send({ kind: "move", id: musicHex(node.id), into: musicHex(folderId) }, [expectedOf(node.id), expectedOf(folderId)], [node.id, folderId]);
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
        await send({ kind: "append", playlist: musicHex(playlistId), tracks }, [expectedOf(playlistId)], [playlistId]);
      } catch (e) {
        refuse(errorMessage(e));
      }
    })();
  }, [askDuplicates, expectedOf, nameOf, refuse, report, send]);

  const removeTracks = useCallback(async (viewId: number, keys: readonly string[]): Promise<boolean> => {
    try {
      const backend = await getBackend();
      // Each selected row is its own entry (§9.9): one copy of a repeated
      // track is that copy alone. A stale key refuses the whole Remove.
      const { expected, entries } = await backend.itunesViewEntries(viewId, keys);
      if (expected.kind !== "playlist") return false;
      // An edit not sent removes nothing, so the selection stays.
      return await send({ kind: "remove", playlist: expected.id, entries }, [expected]);
    } catch (e) {
      refuse(errorMessage(e));
      return false;
    }
  }, [refuse, send]);

  const reorder = useCallback(async (viewId: number, keys: readonly string[]): Promise<boolean> => {
    try {
      const backend = await getBackend();
      // The whole order, by entry: the backend checks it names every entry
      // of the playlist once, as the view showed it.
      const { expected, entries } = await backend.itunesViewOrder(viewId, keys);
      if (expected.kind !== "playlist") return false;
      return await send({ kind: "reorder", playlist: expected.id, order: entries }, [expected]);
    } catch (e) {
      refuse(errorMessage(e));
      return false;
    }
  }, [refuse, send]);

  const call = useCallback(async (run: (backend: Awaited<ReturnType<typeof getBackend>>) => Promise<MusicLinkState>) => {
    try {
      setLink(await run(await getBackend()));
      return true;
    } catch (e) {
      refuse(errorMessage(e));
      return false;
    }
  }, [refuse, setLink]);

  const setTicks = useCallback((ticks: readonly string[]) => call((b) => b.itunesSetTicks(ticks)), [call]);
  const newPlaylist = useCallback((parent: TreeNode, folder: boolean) => {
    const inFolder = parent.kind === "itunesFolder";
    const at = inFolder ? musicHex(parent.id) : null;
    void (async () => {
      const name = await askName(folder ? "New Folder" : "New Playlist", folder ? untitled.folder : untitled.playlist);
      if (name === null) return;
      // Taken after the name is typed, from the newest read.
      const expected = inFolder ? expectedOf(parent.id) : latest.current?.top ?? null;
      await send(folder ? { kind: "createFolder", parent: at, name } : { kind: "createPlaylist", parent: at, name }, [expected], [parent.id]);
    })();
  }, [askName, expectedOf, send, untitled]);

  const pause = useCallback((on: boolean) => void call((b) => b.itunesPause(on)), [call]);
  const refreshLink = useCallback(() => {
    if (link) void call((b) => b.itunesLinkState());
  }, [call, link]);
  const clearHolds = useCallback(() => void call((b) => b.itunesClearHolds()), [call]);
  const clearShrink = useCallback((id: string) => void call((b) => b.itunesClearShrink(id)), [call]);
  const clearLate = useCallback(() => void call((b) => b.itunesClearLate()), [call]);
  const stop = useCallback(() => {
    void getBackend().then((b) => b.itunesStop()).catch((e: unknown) => refuse(errorMessage(e)));
  }, [refuse]);
  const showLog = useCallback(() => {
    void getBackend().then((b) => b.itunesShowLog()).catch((e: unknown) => refuse(errorMessage(e)));
  }, [refuse]);

  return useMemo(() => ({
    editing, busy, stop, newPlaylist, rename, remove, moveTo, append, removeTracks, reorder,
    setTicks, pause, clearHolds, clearShrink, showLog, runCheck, refreshLink, notSent, dismissNotSent, clearLate,
  }), [editing, busy, stop, newPlaylist, rename, remove, moveTo, append, removeTracks, reorder,
    setTicks, pause, clearHolds, clearShrink, showLog, runCheck, refreshLink, notSent, dismissNotSent, clearLate]);
}
