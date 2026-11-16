import { useEffect, useRef, useState } from "react";

import { useTranslation } from "@/i18n";
import type { MusicAnswer } from "@/ipc/types";
import { goChoice, questionText, type StickQuestion } from "@/lib/musicSync";
import styles from "./MissingFilesDialog.module.css";

/** A sheet shown with `showModal`, closed when it goes. */
function useModal() {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const element = dialog.current;
    element?.showModal();
    return () => element?.close();
  }, []);
  return dialog;
}

/**
 * The Music playlists that dropped a lot, or went from Music, before
 * anything is written (docs/plans/music-to-usb.md §6): one row
 * per playlist and stick, each starting on keeping the stick's version.
 */
export function MusicQuestionsDialog({ questions, deviceName, onChoose }: {
  questions: readonly StickQuestion[];
  deviceName: (path: string) => string;
  /** The choice for each row, in order; null to cancel the sync. */
  onChoose: (choices: MusicAnswer["choice"][] | null) => void;
}) {
  const t = useTranslation();
  const dialog = useModal();
  const [choices, setChoices] = useState<MusicAnswer["choice"][]>(() => questions.map(() => "keep"));
  const several = new Set(questions.map((q) => q.path)).size > 1;
  const set = (at: number, choice: MusicAnswer["choice"]) => setChoices((current) => current.map((c, i) => (i === at ? choice : c)));
  const label = (q: StickQuestion, go: boolean) => q.question.kind === "gone"
    ? (go ? t("Remove from the Stick") : t("Keep on the Stick"))
    : (go ? t("Sync Anyway") : t("Keep the Stick's Version"));
  return (
    <dialog ref={dialog} className={styles.dialog} aria-labelledby="music-questions-title"
      onCancel={(event) => { event.preventDefault(); onChoose(null); }}
      onKeyDown={(event) => event.stopPropagation()}>
      <h2 id="music-questions-title" className={styles.title}>{t("Check these Music playlists")}</h2>
      <p className={styles.summary}>
        {t("Music shows far fewer songs, or playlists gone, since this stick was last synced. Keep the stick's version unless you made these changes.")}
      </p>
      <ul className={styles.list} aria-label={t("Music playlists to check")}>
        {questions.map((q, at) => (
          <li key={`${q.path}:${q.question.pid}`}>
            <strong>{questionText(q.question, t)}</strong>
            {several ? <span className={styles.path}>{deviceName(q.path)}</span> : null}
            <span>
              {([false, true] as const).map((go) => {
                const choice = go ? goChoice(q.question) : "keep";
                return (
                  <label key={choice} style={{ marginRight: 12 }}>
                    <input type="radio" name={`music-q-${at}`} checked={choices[at] === choice} onChange={() => set(at, choice)} />
                    {" "}{label(q, go)}
                  </label>
                );
              })}
            </span>
          </li>
        ))}
      </ul>
      <div className={styles.buttons}>
        {questions.length > 1 ? <button type="button" onClick={() => setChoices(questions.map((q) => (choices[0] === "keep" ? "keep" : goChoice(q.question))))}>{t("Same for All")}</button> : null}
        <button type="button" onClick={() => onChoose(null)}>{t("Cancel")}</button>
        <button type="button" className={styles.primary} autoFocus onClick={() => onChoose(choices)}>{t("Continue")}</button>
      </div>
    </dialog>
  );
}

/** Why songs can't be added to the Collection now, if they can't. */
export type CannotAdd = "protection" | "testMode" | null;

const CANNOT_ADD: Record<Exclude<CannotAdd, null>, string> = {
  protection: "{count} songs from Music aren't in your Collection, and Library Protection is on, so they can't be added. Sync without them?",
  testMode: "{count} songs from Music aren't in your Collection, and rbxport was started in test mode (RBXPORT_TEST), which never writes to your library, so they can't be added. Sync without them?",
};

/**
 * Songs of the Music playlists that aren't in the Collection yet: added and
 * analysed before the sync (§4). When rbxport may not write to the library
 * (Library Protection, test mode), the sheet says why and offers only Sync
 * Without Them.
 */
export function AddSongsDialog({ paths, cannotAdd, onChoose }: {
  paths: readonly string[];
  cannotAdd: CannotAdd;
  onChoose: (choice: "add" | "without" | null) => void;
}) {
  const t = useTranslation();
  const dialog = useModal();
  const [shown, setShown] = useState(false);
  return (
    <dialog ref={dialog} className={styles.dialog} aria-labelledby="add-songs-title"
      onCancel={(event) => { event.preventDefault(); onChoose(null); }}
      onKeyDown={(event) => event.stopPropagation()}>
      <h2 id="add-songs-title" className={styles.title}>{t("Songs not in your Collection")}</h2>
      <p className={styles.summary}>
        {cannotAdd
          ? t(CANNOT_ADD[cannotAdd], { count: paths.length })
          : paths.length === 1
            ? t("1 song from Music will be added to your Collection and analysed before syncing.")
            : t("{count} songs from Music will be added to your Collection and analysed before syncing.", { count: paths.length })}
        {" "}{t("Nothing in Music is changed.")}
      </p>
      <button type="button" onClick={() => setShown((open) => !open)}>{shown ? t("Hide") : t("Show")}</button>
      {shown ? <ul className={styles.list} aria-label={t("Songs to add")}>
        {paths.map((path) => <li key={path}><span className={styles.path}>{path}</span></li>)}
      </ul> : null}
      <div className={styles.buttons}>
        <button type="button" onClick={() => onChoose(null)}>{t("Cancel")}</button>
        <button type="button" onClick={() => onChoose("without")}>{t("Sync Without Them")}</button>
        {cannotAdd ? null : <button type="button" className={styles.primary} autoFocus onClick={() => onChoose("add")}>{t("Add and Sync")}</button>}
      </div>
    </dialog>
  );
}
