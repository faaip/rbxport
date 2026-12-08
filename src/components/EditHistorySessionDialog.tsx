import { useEffect, useRef, useState } from "react";

import { useTranslation } from "@/i18n";
import type { HistorySession } from "@/ipc/types";
import { composeHistoryName, parseHistoryName, type HistoryNameParts } from "@/lib/historyName";
import { HistoryNameFields } from "./HistoryNameFields";
import styles from "@/views/sync/MissingFilesDialog.module.css";

/**
 * Edit Session: a history session's day, party, venue and note. A day in
 * another month files it in that month. A name of no shape the fields read
 * (typed in rekordbox) stays as it is until a field is changed.
 */
export function EditHistorySessionDialog({ session, venues, onSave, onCancel }: {
  session: HistorySession;
  venues: readonly string[];
  onSave: (name: string, date: string) => void;
  onCancel: () => void;
}) {
  const t = useTranslation();
  const dialog = useRef<HTMLDialogElement>(null);
  const [parsed] = useState(() => parseHistoryName(session.name));
  const [date, setDate] = useState(session.date);
  const [parts, setParts] = useState<HistoryNameParts>({ party: parsed.party, venue: parsed.venue, note: parsed.note });
  useEffect(() => {
    const element = dialog.current;
    element?.showModal();
    return () => element?.close();
  }, []);
  const partsChanged = parts.party !== parsed.party || parts.venue !== parsed.venue || parts.note !== parsed.note;
  const name = parsed.custom && !partsChanged ? session.name : composeHistoryName(date, parts, parsed.prefix ?? "HISTORY");
  // The writer keeps a session's own ` (n)`, which the fields leave off.
  const sameName = name === session.name || name === session.name.replace(/ \(\d+\)$/, "");
  const changed = !sameName || date !== session.date;
  const refused = session.refusal !== null;

  return (
    <dialog ref={dialog} className={styles.dialog} aria-labelledby="edit-history-title"
      onCancel={event => { event.preventDefault(); onCancel(); }}
      onKeyDown={event => event.stopPropagation()}>
      <h2 id="edit-history-title" className={styles.title}>{t("Edit Session")}</h2>
      <p className={styles.summary}>{session.refusal ?? t("The day files the session under that month in History. Party, venue and note become its name, which rekordbox shows.")}</p>
      <HistoryNameFields date={date} parts={parts} venues={venues} name={name} disabled={refused}
        onDate={setDate} onParts={setParts} />
      <div className={styles.buttons}>
        <button type="button" onClick={onCancel}>{t("Cancel")}</button>
        <button type="button" className={styles.primary} disabled={refused || !changed || !date}
          onClick={() => onSave(name, date)}>{t("Save")}</button>
      </div>
    </dialog>
  );
}
