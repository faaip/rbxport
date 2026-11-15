/**
 * Editing Music's playlists from the iTunes section: what the tree's menus,
 * drops and renames and the list's Remove from Playlist call
 * (docs/plans/music-app-live-link.md §9.2).
 *
 * Every edit goes to the backend with the state the window showed, which
 * checks it, logs it, and sends it to Music only where Send edits is on
 * (docs/plans/music-app-live-link.md §9.13); elsewhere nothing is sent. One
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
  ANOTHER_EDIT_RUNNING, appendPlan, appendRefusal, changedMusic, editNote, editRequest, musicHex, sendQuestion, topLevelOff, tracksToAppend,
  type EditNote, type NameWarning,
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
  setMode: (mode: MusicLinkState["mode"]) => Promise<boolean>;
  setTicks: (ticks: readonly string[]) => Promise<boolean>;
  setSend: (send: readonly string[], sendTop: boolean) => Promise<boolean>;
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
  /** Asks for a new playlist's or folder's name, saying `warning` first; null when cancelled. */
  askName: (title: string, initial: string, warning?: NameWarning) => Promise<string | null>;
  untitled: { playlist: string; folder: string };
}

export function useItunesEditing({ itunes, report, refuse, ask, askDuplicates, askName, untitled }: ItunesEditingDeps): ItunesEditing {
  const { library, link, setLink, readNow } = itunes;
  const editing = link?.mode === "shadow";
  const [busy, setBusy] = useState(false);
  const [notSent, setNotSent] = useState<EditNote | null>(null);
  const dismissNotSent = useCallback(() => setNotSent(null), []);
  const linkNow = useRef(link);
  useLayoutEffect(() => {
    linkNow.current = link;
  }, [link]);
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
        report(`Music ${answer.version.music} on macOS ${answer.version.os} passed the check. Edits are sent again where Send edits is on.`);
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
  const send = useCallback(async (edit: MusicEdit, expected: readonly (MusicExpected | null)[], of: readonly string[] = []): Promise<boolean> => {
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
      let answer = await backend.itunesEdit(editRequest(edit, shown));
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
  }, [ask, nodeOf, readNow, refuse, report, runCheck, setLink]);

  const rename = useCallback((node: TreeNode, name: string) => {
    void send({ kind: "rename", id: musicHex(node.id), name }, [expectedOf(node.id)], [node.id]);
  }, [expectedOf, send]);

  const remove = useCallback((node: TreeNode) => {
    const edit: MusicEdit = node.kind === "itunesFolder"
      ? { kind: "deleteFolder", id: musicHex(node.id) }
      : { kind: "deletePlaylist", id: musicHex(node.id) };
    void send(edit, [expectedOf(node.id)], [node.id]);
  }, [expectedOf, send]);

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

  const setMode = useCallback((mode: MusicLinkState["mode"]) => call((b) => b.itunesSetMode(mode)), [call]);
  const setTicks = useCallback((ticks: readonly string[]) => call((b) => b.itunesSetTicks(ticks)), [call]);
  const setSend = useCallback((ids: readonly string[], top: boolean) => call((b) => b.itunesSetSend(ids, top)), [call]);
  /** Turns the top level's Send edits on, asking first as Choose Playlists does; the other switches as they are then. */
  const sendTop = useCallback(async () => {
    if (!(await ask(sendQuestion("the top level"), { yes: "Send Edits", no: "Cancel" }))) return false;
    const now = linkNow.current;
    return now !== null && setSend(now.send, true);
  }, [ask, setSend]);
  const newPlaylist = useCallback((parent: TreeNode, folder: boolean) => {
    const inFolder = parent.kind === "itunesFolder";
    const at = inFolder ? musicHex(parent.id) : null;
    // A Create at the top level with its Send edits off is only checked: said before the name is typed.
    const off = inFolder ? null : topLevelOff(linkNow.current);
    const warning = off === null ? undefined : { text: off, action: "Turn on for the top level", run: sendTop };
    void (async () => {
      const name = await askName(folder ? "New Folder" : "New Playlist", folder ? untitled.folder : untitled.playlist, warning);
      if (name === null) return;
      // Taken after the name is typed, from the newest read.
      const expected = inFolder ? expectedOf(parent.id) : latest.current?.top ?? null;
      await send(folder ? { kind: "createFolder", parent: at, name } : { kind: "createPlaylist", parent: at, name }, [expected], [parent.id]);
    })();
  }, [askName, expectedOf, send, sendTop, untitled]);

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
    setMode, setTicks, setSend, pause, clearHolds, clearShrink, showLog, runCheck, refreshLink, notSent, dismissNotSent, clearLate,
  }), [editing, busy, stop, newPlaylist, rename, remove, moveTo, append, removeTracks, reorder,
    setMode, setTicks, setSend, pause, clearHolds, clearShrink, showLog, runCheck, refreshLink, notSent, dismissNotSent, clearLate]);
}
