/**
 * Choose Playlists: which Music.app playlists and folders the iTunes section
 * shows. A ticked folder covers what is in it now and what is put in it
 * later, so its children are drawn ticked and cannot be unticked alone.
 *
 * Ticking only decides what this window shows. The edit mode below it
 * decides whether rbxport checks edits to Music's playlists: in this build
 * they are checked and logged, never sent (docs/plans/music-app-live-link.md §9).
 */
import { useEffect, useState } from "react";

import dialog from "@/components/ConfirmDialog.module.css";
import type { MusicLibrary, MusicLinkState } from "@/ipc/types";
import { useTranslation } from "@/i18n";
import { tickedRoots } from "@/lib/itunes";
import { toggle } from "@/lib/tree";
import styles from "./ChoosePlaylists.module.css";

export interface ChoosePlaylistsProps {
  library: MusicLibrary | null;
  /** Why Music could not be read, or empty. */
  problem: string;
  ticked: readonly string[];
  mode: MusicLinkState["mode"];
  onSave: (ticked: string[], mode: MusicLinkState["mode"]) => void;
  onCancel: () => void;
}

export function ChoosePlaylists({ library, problem, ticked, mode, onSave, onCancel }: ChoosePlaylistsProps) {
  const t = useTranslation();
  const [picked, setPicked] = useState<ReadonlySet<string>>(() => new Set(ticked));
  const [editMode, setEditMode] = useState(mode);
  const nodes = library?.nodes ?? [];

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
  // root is shallower than it.
  const roots = tickedRoots(nodes, picked);
  const covered = new Set(nodes.filter((node, at) => (roots[at] ?? -1) >= 0 && (roots[at] ?? -1) < node.depth).map((n) => n.id));

  // A tick under a ticked folder is dropped, since the folder covers it; a
  // tick whose playlist Music does not list right now is kept, so a list
  // that vanished in an iCloud hiccup comes back ticked.
  const save = () => onSave([...picked].filter((id) => !covered.has(id)), editMode);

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
            <label key={node.id} className={styles.row} style={{ paddingLeft: 8 + node.depth * 16 }}>
              <input
                type="checkbox"
                checked={covered.has(node.id) || picked.has(node.id)}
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
          ))}
        </div>
        <fieldset className={styles.mode}>
          <legend>{t("Editing these playlists")}</legend>
          <label>
            <input type="radio" name="itunes-mode" checked={editMode === "readOnly"} onChange={() => setEditMode("readOnly")} />
            {t("Read-only")}
          </label>
          <label>
            <input type="radio" name="itunes-mode" checked={editMode === "shadow"} onChange={() => setEditMode("shadow")} />
            {t("Check edits without sending them to Music (shadow mode)")}
          </label>
        </fieldset>
        <div className={dialog.buttons}>
          <button type="button" className={dialog.button} onClick={onCancel}>{t("Cancel")}</button>
          <button type="button" className={`${dialog.button} ${dialog.primary}`} onClick={save}>{t("OK")}</button>
        </div>
      </div>
    </div>
  );
}
