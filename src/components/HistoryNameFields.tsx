import { useId } from "react";

import { useTranslation } from "@/i18n";
import { localDay } from "@/lib/format";
import type { HistoryNameParts } from "@/lib/historyName";
import styles from "./HistoryNameFields.module.css";

/**
 * A history session's day, party, venue and note, and the name they make:
 * rekordbox keeps only a name and a date for a session, so the three go in
 * its name (`src/lib/historyName.ts`).
 */
export function HistoryNameFields({ date, parts, venues, name, disabled = false, onDate, onParts }: {
  date: string;
  parts: HistoryNameParts;
  /** Venues named before, offered as the venue is typed. */
  venues: readonly string[];
  /** The name the session will have. */
  name: string;
  disabled?: boolean;
  onDate: (date: string) => void;
  onParts: (parts: HistoryNameParts) => void;
}) {
  const t = useTranslation();
  const id = useId();
  const field = (key: keyof HistoryNameParts, label: string, list?: string) => <>
    <label htmlFor={`${id}-${key}`}>{label}</label>
    <input id={`${id}-${key}`} type="text" value={parts[key]} disabled={disabled} list={list}
      onChange={event => onParts({ ...parts, [key]: event.target.value })} />
  </>;
  return (
    <div className={styles.fields}>
      <label htmlFor={`${id}-date`}>{t("Played on")}</label>
      <input id={`${id}-date`} type="date" value={date} max={localDay()} required disabled={disabled}
        onChange={event => onDate(event.target.value)} />
      {field("party", t("Party"))}
      {field("venue", t("Venue"), `${id}-venues`)}
      <datalist id={`${id}-venues`}>{venues.map(venue => <option key={venue} value={venue} />)}</datalist>
      {field("note", t("Note"))}
      <output className={styles.preview} aria-label={t("Name")}>
        {date ? `→ ${name}` : ""}
      </output>
    </div>
  );
}
