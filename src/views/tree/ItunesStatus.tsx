/**
 * The iTunes link's own bar, above the status bar: a long edit's progress
 * with Stop, and the holds and the suspension after an edit whose outcome
 * was not the one meant (docs/plans/music-app-live-link.md §9.13 item 6).
 * Nothing shows while there is nothing to say. Progress is heard here, not
 * in the app, so a long edit redraws only this bar.
 */
import { useEffect, useState } from "react";

import { getBackend } from "@/ipc/client";
import type { MusicLinkState, MusicSendProgress } from "@/ipc/types";
import { useTranslation } from "@/i18n";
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
}

export function ItunesStatus({ link, busy, onStop, onShowLog, onChecked, onThatWasMe }: ItunesStatusProps) {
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
  if (!progress && !stuck && shrank.length === 0) return null;
  return (
    <div className={styles.bar}>
      {progress ? (
        <div className={styles.line} role="status">
          <span>{t("Sending to Music: {done} of {total}", { done: progress.done, total: progress.total })}</span>
          <button type="button" className={styles.button} onClick={onStop}>{t("Stop")}</button>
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
