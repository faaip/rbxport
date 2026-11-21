/**
 * Settings › iTunes: whether edits to the playlists under iTunes go to
 * Music. One switch, read from and written to the link itself, not the
 * preferences: Reset to defaults leaves it as it is, and turning it on asks
 * Music which library is open (docs/plans/music-app-live-link.md §8a item 1).
 *
 * On, an edit is sent to every ticked playlist and folder and to the top
 * level; the link's own checks (the version check, Pause, holds) can still
 * keep one in shadow. Under it, Delete playlists and folders lets a delete
 * be sent too (§9.13c). Songs are never deleted from the library (S1).
 *
 * Add songs to the Collection is a preference, not the link's: it only
 * writes the library, as an import does (music-to-usb.md §11).
 */
import { useEffect, useId, useState } from "react";

import { getBackend } from "@/ipc/client";
import type { MusicLinkState } from "@/ipc/types";
import { errorMessage } from "@/lib/errorMessage";
import { usePreferencesContext } from "@/store/usePreferences";
import { Note, Section } from "./controls";
import layout from "./PaneLayout.module.css";
import controls from "./Preferences.module.css";
import option from "./UsbExportPane.module.css";

/** What turning Delete playlists and folders on asks first. */
export const DELETES_QUESTION =
  "Allow deleting playlists and folders? A deleted playlist is removed from Music and your iPhone and other devices, with no Undo. Its songs stay in your library.";

/** What turning Send edits to Music on asks first. */
export function sendEditsQuestion(ticked: number): string {
  const what = ticked === 0 ? "" : ticked === 1 ? "the 1 ticked playlist or folder and " : `the ${ticked} ticked playlists and folders and `;
  return `Send edits to Music? Edits to ${what}new playlists under iTunes will change them in Music, your iPhone and other devices. Songs are never deleted from your library.`;
}

export function ItunesPane() {
  const { preferences, update } = usePreferencesContext();
  const shown = preferences.view.itunes;
  const id = useId();
  const [link, setLink] = useState<MusicLinkState | null>(null);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState("");

  // The link as the main window opened it; read again when any window
  // turns sending on or off.
  useEffect(() => {
    if (!shown) {
      setLink(null);
      return;
    }
    let live = true;
    let stop: (() => void) | undefined;
    void (async () => {
      const backend = await getBackend();
      const read = () => backend.itunesLinkState().then((state) => live && setLink(state), () => live && setLink(null));
      await read();
      if (live) stop = backend.onItunesLinkChanged(() => void read());
    })();
    return () => {
      live = false;
      stop?.();
    };
  }, [shown]);

  const sending = link?.mode === "shadow";
  /** Turns one switch on (asking `question` first) or off. */
  const change = async (on: boolean, question: string, yes: string, set: (on: boolean) => Promise<MusicLinkState>) => {
    if (link === null) return;
    setProblem("");
    const backend = await getBackend();
    if (on && !(await backend.confirm(question, { yes, no: "Cancel" }))) return;
    setBusy(true);
    try {
      setLink(await set(on));
    } catch (e) {
      // Turning it on asks Music which library is open: Music closed, or
      // access declined, says why here.
      setProblem(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const flip = (on: boolean) =>
    change(on, sendEditsQuestion(link?.ticks.length ?? 0), "Send Edits", async (yes) => (await getBackend()).itunesSetMode(yes ? "shadow" : "readOnly"));
  const flipDeletes = (on: boolean) => change(on, DELETES_QUESTION, "Allow", async (yes) => (await getBackend()).itunesSetDeletes(yes));

  return (
    <>
    <Section title="Editing">
      <label className={`${layout.summary} ${option.option}`}>
        <span className={option.details}>
          <strong id={`${id}-send`}>Send edits to Music</strong>
          <span id={`${id}-send-help`} className={option.description}>
            Changes you make to the playlists under iTunes also change them in Music, your iPhone and other devices.
            Songs are never deleted from your library. When off, the playlists under iTunes are read-only.
          </span>
          <span className={option.default}>Default: Off</span>
        </span>
        <input type="checkbox" role="switch" className={controls.toggle}
          aria-labelledby={`${id}-send`} aria-describedby={`${id}-send-help`}
          checked={sending}
          disabled={link === null || busy}
          onChange={(event) => void flip(event.target.checked)} />
      </label>
      {/* Under the first: greyed while edits are not sent (§9.13c). */}
      <label className={`${layout.summary} ${option.option}`} style={{ marginLeft: 24 }}>
        <span className={option.details}>
          <strong id={`${id}-delete`}>Delete playlists and folders</strong>
          <span id={`${id}-delete-help`} className={option.description}>
            Deleting one under iTunes deletes it in Music and on your devices, with no Undo. Its songs stay in your library.
            A folder is deleted with what is in it, after one question that lists it.
          </span>
          <span className={option.default}>Default: Off</span>
        </span>
        <input type="checkbox" role="switch" className={controls.toggle}
          aria-labelledby={`${id}-delete`} aria-describedby={`${id}-delete-help`}
          checked={sending && link?.sendDeletes === true}
          disabled={!sending || busy}
          onChange={(event) => void flipDeletes(event.target.checked)} />
      </label>
      {!shown ? <Note>Turn on iTunes in View › Layout › Media Browser to use this.</Note>
        : link === null ? <Note>Open the iTunes section in the main window to use this.</Note>
          : null}
      {problem !== "" ? <Note failed>{problem}</Note> : null}
    </Section>
    <Section title="Collection">
      <label className={`${layout.summary} ${option.option}`}>
        <span className={option.details}>
          <strong id={`${id}-add`}>Add songs to the Collection</strong>
          <span id={`${id}-add-help`} className={option.description}>
            Songs in the playlists under iTunes that aren't in your Collection are added to it and analysed whenever
            Music changes, so they are ready to sync. A song you remove from the Collection comes back while one of
            those playlists holds it. Music itself is not changed.
          </span>
          <span className={option.default}>Default: Off</span>
        </span>
        <input type="checkbox" role="switch" className={controls.toggle}
          aria-labelledby={`${id}-add`} aria-describedby={`${id}-add-help`}
          checked={preferences.view.itunesAddSongs}
          disabled={!shown}
          onChange={(event) => update("view", { itunesAddSongs: event.target.checked })} />
      </label>
    </Section>
    </>
  );
}
