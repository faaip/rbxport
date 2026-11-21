/**
 * Asks for the name of a new Music playlist or folder before it is made, so
 * no "Untitled Playlist" ever reaches the person's other devices. OK stays
 * greyed while the name is blank; Escape cancels.
 */
import { useEffect, useRef, useState } from "react";

import dialog from "@/components/ConfirmDialog.module.css";
import { useTranslation } from "@/i18n";

/** The name asked for before a new playlist or folder is made. */
export interface NamePromptState {
  title: string;
  initial: string;
  settle: (name: string | null) => void;
}

export function NamePrompt({ prompt }: { prompt: NamePromptState }) {
  const t = useTranslation();
  const [name, setName] = useState(prompt.initial);
  const field = useRef<HTMLInputElement>(null);
  const ok = name.trim() !== "";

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
        <input
          ref={field}
          aria-label={t("Name")}
          value={name}
          onChange={(e) => setName(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && ok) prompt.settle(name.trim());
          }}
        />
        <div className={dialog.buttons}>
          <button type="button" className={dialog.button} onClick={() => prompt.settle(null)}>{t("Cancel")}</button>
          <button type="button" className={`${dialog.button} ${dialog.primary}`} disabled={!ok} onClick={() => prompt.settle(name.trim())}>
            {t("OK")}
          </button>
        </div>
      </div>
    </div>
  );
}
