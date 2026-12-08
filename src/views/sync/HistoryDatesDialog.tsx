import { useEffect, useRef, useState } from "react";

import { HistoryNameFields } from "@/components/HistoryNameFields";
import { useTranslation } from "@/i18n";
import { CONTINUE_HISTORY, type HistoryNeedsDate } from "@/ipc/types";
import { localDay } from "@/lib/format";
import { toggle } from "@/lib/tree";
import { composeHistoryName, type HistoryNameParts } from "@/lib/historyName";
import styles from "./MissingFilesDialog.module.css";

/** Where the import puts each session, and the names they are filed under. */
export interface HistoryChoices {
  /** A day (`yyyy-mm-dd`), or {@link CONTINUE_HISTORY}, by session key. */
  places: Record<string, string>;
  /** The name a session is filed under, when the user gave it one. */
  names: Record<string, string>;
}

const NO_PARTS: HistoryNameParts = { party: "", venue: "", note: "" };

/**
 * Asks where each of a stick's play history sessions goes: a player without
 * a clock keeps no date, so the user gives the day it was played, and it is
 * filed under that day in History. A day starts on today. The party, venue
 * and a note go in its name; a session after the first can be the same gig
 * as the one above it, taking its day and name. A session whose first plays
 * are an imported one's can instead add its new plays to that one, when the
 * user ticks it: played on, or a new session that opened the same way, only
 * the user knows.
 */
export function HistoryDatesDialog({ device, sessions, venues, onChoose }: {
  /** The stick, by name and where it is mounted: two can share a name. */
  device: string;
  sessions: readonly HistoryNeedsDate[];
  /** Venues named before, offered as the venue is typed. */
  venues: readonly string[];
  /** Where each goes and what it is called, or null to import none of them. */
  onChoose: (choices: HistoryChoices | null) => void;
}) {
  const t = useTranslation();
  const dialog = useRef<HTMLDialogElement>(null);
  const today = localDay();
  const [days, setDays] = useState<Record<string, string>>(() => Object.fromEntries(sessions.map(s => [s.key, today])));
  const [parts, setParts] = useState<Record<string, HistoryNameParts>>({});
  // Never on its own: a later session that opened the same way is as likely.
  const [continuing, setContinuing] = useState<ReadonlySet<string>>(() => new Set());
  const [sameGig, setSameGig] = useState<ReadonlySet<string>>(() => new Set());
  useEffect(() => {
    const element = dialog.current;
    element?.showModal();
    return () => element?.close();
  }, []);
  // A session the same gig as the one above takes that one's day and name,
  // which may itself be the one above's; not one that continues another.
  const sameAsAbove = (i: number) => {
    const above = sessions[i - 1];
    const session = sessions[i];
    return above !== undefined && session !== undefined && sameGig.has(session.key) && !continuing.has(above.key);
  };
  const effective = sessions.map(s => ({ date: days[s.key] ?? "", parts: parts[s.key] ?? NO_PARTS }));
  sessions.forEach((_, i) => {
    const above = effective[i - 1];
    if (sameAsAbove(i) && above) effective[i] = above;
  });
  const choices: HistoryChoices = { places: {}, names: {} };
  sessions.forEach((s, i) => {
    const { date, parts: given } = effective[i] ?? { date: "", parts: NO_PARTS };
    if (continuing.has(s.key)) {
      choices.places[s.key] = CONTINUE_HISTORY;
      return;
    }
    choices.places[s.key] = date;
    if (given.party.trim() || given.venue.trim() || given.note.trim()) choices.names[s.key] = composeHistoryName(date, given);
  });
  // A date input gives a whole day or nothing.
  const complete = Object.values(choices.places).every(Boolean);

  return (
    <dialog ref={dialog} className={styles.dialog} aria-labelledby="history-dates-title"
      aria-describedby="history-dates-summary"
      onCancel={event => { event.preventDefault(); onChoose(null); }}
      onKeyDown={event => event.stopPropagation()}>
      <h2 id="history-dates-title" className={styles.title}>{t("When was this played?")}</h2>
      <p id="history-dates-summary" className={styles.summary}>
        {t("The player keeps no date for its play history. Choose the day each session on {device} was played; it is filed under that date in History. A party, venue and note go in its name.", { device })}
      </p>
      <ul className={styles.list} aria-label={t("Play history sessions")}>
        {sessions.map((session, i) => {
          const continues = continuing.has(session.key);
          const previous = sessions[i - 1];
          const same = sameAsAbove(i);
          const shown = effective[i] ?? { date: "", parts: NO_PARTS };
          return <li key={session.key} role="group" aria-labelledby={`history-session-${session.key}`}>
            <strong id={`history-session-${session.key}`}>{session.name}</strong>
            <span className={styles.path}>
              {session.plays === 1 ? t("1 play") : t("{count} plays", { count: session.plays })}
              {session.undated ? ` · ${t("imported before, undated")}` : ""}
            </span>
            {session.continues ? <label>
              <input type="checkbox" checked={continues}
                onChange={() => setContinuing(current => toggle(current, session.key))} />
              {" "}{session.newPlays === 1
                ? t("Add its 1 new play to {session}", { session: session.continues })
                : t("Add its {count} new plays to {session}", { count: session.newPlays, session: session.continues })}
            </label> : null}
            {!continues && previous && !continuing.has(previous.key) ? <label>
              <input type="checkbox" checked={same}
                onChange={() => setSameGig(current => toggle(current, session.key))} />
              {" "}{t("Same gig as above")}
            </label> : null}
            {continues ? null : <HistoryNameFields date={shown.date} parts={shown.parts} venues={venues} disabled={same}
              name={choices.names[session.key] ?? `USB HISTORY ${shown.date}`}
              onDate={date => setDays(current => ({ ...current, [session.key]: date }))}
              onParts={given => setParts(current => ({ ...current, [session.key]: given }))} />}
          </li>;
        })}
      </ul>
      <div className={styles.buttons}>
        <button type="button" onClick={() => onChoose(null)}>{t("Cancel")}</button>
        <button type="button" autoFocus className={styles.primary} disabled={!complete} onClick={() => onChoose(choices)}>{t("Import")}</button>
      </div>
    </dialog>
  );
}
