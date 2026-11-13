/**
 * The stronger confirmation for a third playlist delete in a day
 * (docs/plans/music-app-live-link.md §8c item 1): the playlist's name typed
 * out. Delete stays greyed until it matches; Cancel is focused, and Escape
 * cancels.
 */
import { useEffect, useRef, useState } from "react";

import dialog from "@/components/ConfirmDialog.module.css";
import { useTranslation } from "@/i18n";
import type { TypedPrompt } from "@/store/useItunesEditing";

export function TypedConfirm({ prompt }: { prompt: TypedPrompt }) {
  const t = useTranslation();
  const [typed, setTyped] = useState("");
  const field = useRef<HTMLInputElement>(null);
  const matches = typed.normalize("NFC") === prompt.name.normalize("NFC");

  useEffect(() => field.current?.focus(), []);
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
      <div className={dialog.window} role="alertdialog" aria-modal="true" aria-label={t("Delete Playlist")}>
        <div className={dialog.title}>{t("Delete Playlist")}</div>
        <p className={dialog.message}>{prompt.text}</p>
        <p className={dialog.message}>{t("Type the playlist's name to delete it:")}</p>
        <input
          ref={field}
          aria-label={t("Playlist name")}
          value={typed}
          onChange={(e) => setTyped(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && matches) prompt.settle(typed);
          }}
        />
        <div className={dialog.buttons}>
          <button type="button" className={dialog.button} onClick={() => prompt.settle(null)}>{t("Cancel")}</button>
          <button type="button" className={`${dialog.button} ${dialog.primary}`} disabled={!matches} onClick={() => prompt.settle(typed)}>
            {t("Delete")}
          </button>
        </div>
      </div>
    </div>
  );
}
