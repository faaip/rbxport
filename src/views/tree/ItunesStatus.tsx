/**
 * The iTunes link's own bar, above the status bar: a long edit's progress
 * with Stop, and the holds and the suspension after an edit whose outcome
 * was not the one meant (docs/plans/music-app-live-link.md §9.13 item 6),
 * and an edit that was checked, not sent, until dismissed.
 * Nothing shows while there is nothing to say. Progress is heard here, not
 * in the app, so a long edit redraws only this bar.
 */
import { useEffect, useState } from "react";

import { getBackend } from "@/ipc/client";
import type { MusicLinkState, MusicSendProgress } from "@/ipc/types";
import { useTranslation } from "@/i18n";
import { itunesLabel } from "@/lib/itunes";
import type { EditNote } from "@/lib/itunesEdit";
import styles from "./ItunesStatus.module.css";

/** Long edits show their progress, with Stop (§9.13 item 6). */
export const PROGRESS_FROM = 6;

export interface ItunesStatusProps {
  link: MusicLinkState | null;
  /** An iTunes edit is running: its progress is listened for. */
  busy: boolean;
  onStop: () => void;
  onShowLog: () => void;
  /** I've Checked It in Music: the holds after edits rbxport sent, and the suspension. */
  onChecked: () => void;
  /** That Was Me, for one playlist's shrink hold (by node id). */
  onThatWasMe: (id: string) => void;
  /** An Undo or Redo of a Music edit is running: what it is, for the bar. */
  working?: string | null;
  /** The last edit was checked, not sent: said until OK. */
  notSent?: EditNote | null;
  onDismissNotSent?: () => void;
  /** Reads Music's library again: the late warning's Reload. */
  onReload?: () => void;
  /** OK on the late warning. */
  onClearLate?: () => void;
}

export function ItunesStatus({
  link, busy, onStop, onShowLog, onChecked, onThatWasMe, working = null, notSent = null, onDismissNotSent, onReload, onClearLate,
}: ItunesStatusProps) {
  const t = useTranslation();
  const [progress, setProgress] = useState<MusicSendProgress | null>(null);
  useEffect(() => {
    if (!busy) return;
    let stopListening: (() => void) | undefined;
    let live = true;
    void getBackend().then((backend) => {
      if (live) stopListening = backend.onItunesProgress((p) => setProgress(p.total >= PROGRESS_FROM ? p : null));
    });
    return () => {
      live = false;
      stopListening?.();
      setProgress(null);
    };
  }, [busy]);

  const all = link?.holds ?? [];
  // After an edit rbxport sent: one I've Checked It for them all. A
  // playlist that shrank in Music by no edit rbxport sent: That Was Me for
  // it alone, so that button is never the one clearing a serious hold.
  const holds = all.filter((h) => !h.shrink);
  const shrank = all.filter((h) => h.shrink);
  const suspended = link?.suspended ?? null;
  const stuck = holds.length > 0 || suspended !== null;
  // Music has the edit; its library, which the tree is drawn from, shows it
  // some seconds later (docs/plans/responsive-itunes-tree.md).
  const pending = link?.pending ?? [];
  const waiting = working !== null
    ? working
    : pending.length === 1
      ? t("Waiting for Music's library to show: {what}", { what: itunesLabel(pending[0]?.label ?? "") ?? pending[0]?.label ?? "" })
      : pending.length > 1
        ? t("Waiting for Music's library to show {count} edits…", { count: pending.length })
        : null;
  // Music confirmed these, but its library still didn't show them after 2
  // minutes: the tree went back to what the library shows.
  const late = link?.late ?? [];
  if (!progress && !stuck && shrank.length === 0 && waiting === null && notSent === null && late.length === 0) return null;
  return (
    <div className={styles.bar}>
      {progress ? (
        <div className={styles.line} role="status">
          <span>{t("Sending to Music: {done} of {total}", { done: progress.done, total: progress.total })}</span>
          <button type="button" className={styles.button} onClick={onStop}>{t("Stop")}</button>
        </div>
      ) : waiting !== null ? (
        <div className={`${styles.line} ${styles.waiting}`} role="status">
          <span>{waiting}</span>
        </div>
      ) : null}
      {late.length > 0 ? (
        <div className={`${styles.line} ${styles.notSent}`} role="alert">
          <div className={styles.text}>
            {late.length === 1
              ? t("Music's library still doesn't show {what}. rbxport shows what the library shows; check it in Music.", { what: itunesLabel(late[0] ?? "") ?? late[0] ?? "" })
              : t("Music's library still doesn't show {count} edits. rbxport shows what the library shows; check them in Music.", { count: late.length })}
          </div>
          <button type="button" className={styles.button} onClick={onReload}>{t("Reload")}</button>
          <button type="button" className={styles.button} onClick={onClearLate}>{t("OK")}</button>
        </div>
      ) : null}
      {notSent ? (
        <div className={`${styles.line} ${notSent.failed ? styles.alert : styles.notSent}`} role="alert">
          <div className={styles.text}>{notSent.text}</div>
          <button type="button" className={styles.button} onClick={onShowLog}>{t("Show Log")}</button>
          <button type="button" className={styles.button} onClick={onDismissNotSent}>{t("OK")}</button>
        </div>
      ) : null}
      {stuck ? (
        <div className={`${styles.line} ${styles.alert}`} role="alert">
          <div className={styles.text}>
            <strong>{t("Nothing is sent to Music until you check it there.")}</strong>
            {suspended && !holds.some((h) => h.reason === suspended.reason) ? <div>{suspended.reason}</div> : null}
            {holds.map((h) => <div key={h.id}>{t("{name} is on hold: {reason}", { name: h.name, reason: h.reason })}</div>)}
          </div>
          <button type="button" className={styles.button} onClick={onShowLog}>{t("Show Log")}</button>
          <button type="button" className={styles.button} onClick={onChecked}>{t("I've Checked It in Music")}</button>
        </div>
      ) : null}
      {shrank.map((h) => (
        <div key={h.id} className={`${styles.line} ${styles.alert}`} role="alert">
          <div className={styles.text}>
            {t("{name} is on hold: {reason} rbxport won't edit it until you've looked at it in Music.", { name: h.name, reason: h.reason })}
          </div>
          <button type="button" className={styles.button} onClick={() => onThatWasMe(h.id)}>{t("That Was Me")}</button>
        </div>
      ))}
    </div>
  );
}
