/**
 * Asks for the name of a new Music playlist or folder before it is made, so
 * no "Untitled Playlist" ever reaches the person's other devices. OK stays
 * greyed while the name is blank; Escape cancels.
 *
 * A Create that would only be checked, not sent (the top level's Send edits
 * is off), says so before the name is typed, with a button that turns it on
 * through the same question Choose Playlists asks.
 */
import { useEffect, useRef, useState } from "react";

import dialog from "@/components/ConfirmDialog.module.css";
import { useTranslation } from "@/i18n";
import type { NameWarning } from "@/lib/itunesEdit";

/** The name asked for before a new playlist or folder is made. */
export interface NamePromptState {
  title: string;
  initial: string;
  settle: (name: string | null) => void;
  /** Said before the name is typed, with a button that may resolve it. */
  warning?: NameWarning | undefined;
}

export function NamePrompt({ prompt }: { prompt: NamePromptState }) {
  const t = useTranslation();
  const [name, setName] = useState(prompt.initial);
  const field = useRef<HTMLInputElement>(null);
  const ok = name.trim() !== "";
  const [warning, setWarning] = useState(prompt.warning ?? null);
  const [acting, setActing] = useState(false);
  const act = async (w: NameWarning) => {
    setActing(true);
    try {
      if (await w.run()) setWarning(null);
    } catch {
      // The warning stays; whatever failed has been reported.
    } finally {
      setActing(false);
      field.current?.focus();
    }
  };

  useEffect(() => field.current?.select(), []);
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      prompt.settle(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [prompt]);

  return (
    <div className={dialog.backdrop} role="presentation">
      <div className={dialog.window} role="dialog" aria-modal="true" aria-label={t(prompt.title)}>
        <div className={dialog.title}>{t(prompt.title)}</div>
        {warning ? (
          <p className={dialog.message} role="alert">
            {t(warning.text)}{" "}
            <button type="button" className={dialog.button} disabled={acting} onClick={() => void act(warning)}>{t(warning.action)}</button>
          </p>
        ) : null}
        <input
          ref={field}
          aria-label={t("Name")}
          value={name}
          onChange={(e) => setName(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && ok && !acting) prompt.settle(name.trim());
          }}
        />
        <div className={dialog.buttons}>
          <button type="button" className={dialog.button} disabled={acting} onClick={() => prompt.settle(null)}>{t("Cancel")}</button>
          <button type="button" className={`${dialog.button} ${dialog.primary}`} disabled={!ok || acting} onClick={() => prompt.settle(name.trim())}>
            {t("OK")}
          </button>
        </div>
      </div>
    </div>
  );
}
