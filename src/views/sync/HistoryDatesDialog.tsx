import { useEffect, useRef, useState } from "react";

import { useTranslation } from "@/i18n";
import { CONTINUE_HISTORY, type HistoryNeedsDate } from "@/ipc/types";
import { localDay } from "@/lib/format";
import styles from "./MissingFilesDialog.module.css";

/**
 * Asks where each of a stick's play history sessions goes: a player without
 * a clock keeps no date, so the user gives the day it was played, and it is
 * filed under that day in History. A day starts on today. A session whose
 * first plays are an imported one's can instead add its new plays to that
 * one, when the user ticks it: played on, or a new session that opened the
 * same way, only the user knows.
 */
export function HistoryDatesDialog({ device, sessions, onChoose }: {
  /** The stick, by name and where it is mounted: two can share a name. */
  device: string;
  sessions: readonly HistoryNeedsDate[];
  /** Where each goes by session key, or null to import none of them. */
  onChoose: (places: Record<string, string> | null) => void;
}) {
  const t = useTranslation();
  const dialog = useRef<HTMLDialogElement>(null);
  const today = localDay();
  const [days, setDays] = useState<Record<string, string>>(() => Object.fromEntries(sessions.map(s => [s.key, today])));
  // Never on its own: a later session that opened the same way is as likely.
  const [continuing, setContinuing] = useState<ReadonlySet<string>>(() => new Set());
  useEffect(() => {
    const element = dialog.current;
    element?.showModal();
    return () => element?.close();
  }, []);
  const places = Object.fromEntries(sessions.map(s => [s.key, continuing.has(s.key) ? CONTINUE_HISTORY : days[s.key] ?? ""]));
  // A date input gives a whole day or nothing.
  const complete = Object.values(places).every(Boolean);

  return (
    <dialog ref={dialog} className={styles.dialog} aria-labelledby="history-dates-title"
      aria-describedby="history-dates-summary"
      onCancel={event => { event.preventDefault(); onChoose(null); }}
      onKeyDown={event => event.stopPropagation()}>
      <h2 id="history-dates-title" className={styles.title}>{t("When was this played?")}</h2>
      <p id="history-dates-summary" className={styles.summary}>
        {t("The player keeps no date for its play history. Choose the day each session on {device} was played; it is filed under that date in History.", { device })}
      </p>
      <ul className={styles.list} aria-label={t("Play history sessions")}>
        {sessions.map(session => <li key={session.key}>
          <strong>{session.name}</strong>
          <span className={styles.path}>
            {session.plays === 1 ? t("1 play") : t("{count} plays", { count: session.plays })}
            {session.undated ? ` · ${t("imported before, undated")}` : ""}
          </span>
          {session.continues ? <label>
            <input type="checkbox" checked={continuing.has(session.key)}
              onChange={event => {
                const on = event.target.checked;
                setContinuing(current => {
                  const next = new Set(current);
                  if (on) next.add(session.key); else next.delete(session.key);
                  return next;
                });
              }} />
            {" "}{session.newPlays === 1
              ? t("Add its 1 new play to {session}", { session: session.continues })
              : t("Add its {count} new plays to {session}", { count: session.newPlays, session: session.continues })}
          </label> : null}
          {continuing.has(session.key) ? null : <label>
            {t("Played on")}{" "}
            <input type="date" value={days[session.key] ?? ""} max={today} required
              onChange={event => setDays(current => ({ ...current, [session.key]: event.target.value }))} />
          </label>}
        </li>)}
      </ul>
      <div className={styles.buttons}>
        <button type="button" onClick={() => onChoose(null)}>{t("Cancel")}</button>
        <button type="button" autoFocus className={styles.primary} disabled={!complete} onClick={() => onChoose(places)}>{t("Import")}</button>
      </div>
    </dialog>
  );
}
