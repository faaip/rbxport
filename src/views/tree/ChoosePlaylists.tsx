/**
 * Choose Playlists: which Music.app playlists and folders the iTunes section
 * shows. A ticked folder covers what is in it now and what is put in it
 * later, so its children are drawn ticked and cannot be unticked alone.
 *
 * Ticking only decides what this window shows. The edit mode below it
 * decides whether rbxport edits Music's playlists at all; with editing on,
 * an edit is sent to Music only where its *Send edits* switch is on, and
 * checked and logged without sending everywhere else
 * (docs/plans/music-app-live-link.md §9.13). A folder's switch covers what
 * is in it, as its tick does.
 */
import { useEffect, useMemo, useState } from "react";

import dialog from "@/components/ConfirmDialog.module.css";
import type { MusicLibrary, MusicLinkState } from "@/ipc/types";
import { useTranslation } from "@/i18n";
import { inSubtrees } from "@/lib/itunes";
import { toggle } from "@/lib/tree";
import styles from "./ChoosePlaylists.module.css";

/** What Choose Playlists saves. */
export interface PlaylistChoice {
  ticks: string[];
  mode: MusicLinkState["mode"];
  /** Node ids switched to Send edits. */
  send: string[];
  sendTop: boolean;
}

export interface ChoosePlaylistsProps {
  library: MusicLibrary | null;
  /** Why Music could not be read, or empty. */
  problem: string;
  ticked: readonly string[];
  mode: MusicLinkState["mode"];
  send: readonly string[];
  sendTop: boolean;
  /** Asks this question (`sendQuestion`) once before a switch is turned on; resolves to whether to. */
  confirmSend: (question: string) => Promise<boolean>;
  onSave: (choice: PlaylistChoice) => void;
  onCancel: () => void;
}

/** What turning a Send edits switch on asks first. */
export function sendQuestion(name: string): string {
  return `Edits to ${name} will change it in Music, your iPhone and other devices. Deleting stays off for now.`;
}

/**
 * What the "all" switch asks first: how many playlists and folders it turns
 * on, the first few by name, and, when a folder is among them, that it covers
 * what is in it.
 */
export function sendAllQuestion(items: readonly { name: string; folder: boolean }[]): string {
  const counted = (n: number, noun: string) => (n === 0 ? [] : [`${n} ticked ${noun}${n === 1 ? "" : "s"}`]);
  const folders = items.reduce((n, i) => n + (i.folder ? 1 : 0), 0);
  const what = [...counted(items.length - folders, "playlist"), ...counted(folders, "folder")].join(" and ");
  const named = items.slice(0, 3).map((i) => `"${i.name}"`).join(", ") + (items.length > 3 ? ` and ${items.length - 3} more` : "");
  const inside = folders === 0 ? "" : `, and to everything in ${folders === 1 ? "that folder" : "those folders"}, including playlists added to ${folders === 1 ? "it" : "them"} later`;
  const it = items.length === 1 ? "it" : "them";
  return `Send edits to ${what} (${named})${inside}? Edits to ${it} will change ${it} in Music, your iPhone and other devices. Deleting stays off for now.`;
}

export function ChoosePlaylists({ library, problem, ticked, mode, send, sendTop, confirmSend, onSave, onCancel }: ChoosePlaylistsProps) {
  const t = useTranslation();
  const [picked, setPicked] = useState<ReadonlySet<string>>(() => new Set(ticked));
  const [sending, setSending] = useState<ReadonlySet<string>>(() => new Set(send));
  const [top, setTop] = useState(sendTop);
  const [editMode, setEditMode] = useState(mode);
  const nodes = useMemo(() => library?.nodes ?? [], [library]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      onCancel();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onCancel]);

  // A node is covered when a folder above it is ticked: its own subtree
  // root is shallower than it. The switches follow the same rule.
  const covered = useMemo(() => inSubtrees(nodes, picked, true), [nodes, picked]);
  const sendCovered = useMemo(() => inSubtrees(nodes, sending, true), [nodes, sending]);
  const shown = (id: string) => picked.has(id) || covered.has(id);
  const editing = editMode === "shadow";

  /** Turning a switch on asks once; turning it off does not. */
  const askOn = (on: boolean, question: string, set: (on: boolean) => void) => {
    if (on) set(false);
    else void confirmSend(question).then((yes) => yes && set(true));
  };
  const flip = (id: string, name: string) =>
    askOn(sending.has(id), sendQuestion(name), (on) => setSending((current) => (on ? new Set(current).add(id) : toggle(current, id))));

  // The "all" switch: Send on every ticked playlist and folder the section
  // shows, by their own boxes (a folder's covers what is in it). It is on
  // when they all are. Turning it off turns every switch off, a playlist
  // Music doesn't list right now included: off is the safe side.
  const roots = useMemo(
    () => nodes.filter((n) => n.kind !== "smart" && picked.has(n.id) && !covered.has(n.id)),
    [nodes, picked, covered],
  );
  const allOn = roots.length > 0 && roots.every((n) => sending.has(n.id) || sendCovered.has(n.id));
  const flipAll = () =>
    askOn(
      allOn,
      sendAllQuestion(roots.map((n) => ({ name: n.name, folder: n.kind === "folder" }))),
      (on) => setSending((current) => (on ? new Set([...current, ...roots.map((n) => n.id)]) : new Set())),
    );

  // A tick under a ticked folder is dropped, since the folder covers it; a
  // tick whose playlist Music does not list right now is kept, so a list
  // that vanished in an iCloud hiccup comes back ticked. A switch is kept
  // the same way, and only on what the section shows.
  const save = () => {
    const listed = new Set(nodes.map((n) => n.id));
    onSave({
      ticks: [...picked].filter((id) => !covered.has(id)),
      mode: editMode,
      send: [...sending].filter((id) => !listed.has(id) || (shown(id) && !sendCovered.has(id))),
      sendTop: top,
    });
  };

  return (
    <div className={dialog.backdrop} role="presentation">
      <div className={`${dialog.window} ${styles.window}`} role="dialog" aria-modal="true" aria-label={t("Choose Playlists")}>
        <div className={dialog.title}>{t("Choose Playlists")}</div>
        <p className={dialog.message}>
          {t("Pick the Music playlists and folders to show under iTunes. A folder includes playlists added to it later.")}
        </p>
        {problem !== "" ? <p className={`${dialog.short} ${styles.problem}`}>{problem}</p> : null}
        <div className={styles.list}>
          {library === null && problem === "" ? <div className={styles.row}>{t("Reading your Music library…")}</div> : null}
          {nodes.map((node) => (
            <div key={node.id} className={styles.row} style={{ paddingLeft: 8 + node.depth * 16 }}>
              <label className={styles.pick}>
                <input
                  type="checkbox"
                  checked={shown(node.id)}
                  disabled={covered.has(node.id)}
                  onChange={() => setPicked((current) => toggle(current, node.id))}
                />
                <span className={styles.name}>{node.name}</span>
                {node.kind === "folder" ? null : (
                  <span className={styles.count}>
                    {node.notDownloaded > 0
                      ? t("{count} · {missing} not downloaded", { count: node.count, missing: node.notDownloaded })
                      : node.count}
                  </span>
                )}
              </label>
              {editing && node.kind !== "smart" ? (
                <label className={styles.send} title={t("Send edits to Music")}>
                  <input
                    type="checkbox"
                    aria-label={`Send edits to ${node.name}`}
                    checked={sendCovered.has(node.id) || sending.has(node.id)}
                    disabled={!shown(node.id) || sendCovered.has(node.id)}
                    onChange={() => flip(node.id, node.name)}
                  />
                  {t("Send")}
                </label>
              ) : null}
            </div>
          ))}
        </div>
        <fieldset className={styles.mode}>
          <legend>{t("Editing these playlists")}</legend>
          <label>
            <input type="radio" name="itunes-mode" checked={editMode === "readOnly"} onChange={() => setEditMode("readOnly")} />
            {t("Read-only")}
          </label>
          <label>
            <input type="radio" name="itunes-mode" checked={editing} onChange={() => setEditMode("shadow")} />
            {t("Editing on: edits are sent to Music only where Send is ticked; elsewhere they are checked, not sent")}
          </label>
          {editing ? (
            <>
              <label className={styles.top}>
                <input type="checkbox" aria-label="Send edits to every ticked playlist" checked={allOn} disabled={roots.length === 0} onChange={flipAll} />
                {t("Send edits to every ticked playlist")}
              </label>
              <label className={styles.top}>
                <input type="checkbox" aria-label="Send edits to the top level" checked={top} onChange={() => askOn(top, sendQuestion("the top level"), setTop)} />
                {t("Send new playlists and folders made at the top level")}
              </label>
            </>
          ) : null}
        </fieldset>
        <div className={dialog.buttons}>
          <button type="button" className={dialog.button} onClick={onCancel}>{t("Cancel")}</button>
          <button type="button" className={`${dialog.button} ${dialog.primary}`} onClick={save}>{t("OK")}</button>
        </div>
      </div>
    </div>
  );
}
