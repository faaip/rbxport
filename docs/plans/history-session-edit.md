# Name and date a history session

A DJ gives each gig's history session the day it was played, the venue, the
party and a note, both when a USB stick's history is imported and afterwards.

## The name

`djmdHistory` has a name and a `DateCreated` and nothing else a user reads, so
venue, party and note go into the name:

```
2026-12-06 Klubnacht @ Tresor · b2b with Selma
```

- `yyyy-mm-dd`, then the party, then ` @ venue`, then ` · note`; any of the
  three may be empty (`2026-12-06 @ Tresor`, `2026-12-06 Klubnacht`).
- With none of them the name is the session's default: `USB HISTORY
  yyyy-mm-dd` for one imported from a stick, rekordbox's `HISTORY`/`LINK
  HISTORY yyyy-mm-dd` for its own.
- The writer adds rekordbox's ` (n)` when another history node has the name
  (`unused_history_name`), so two sessions of one gig stay told apart.
- The dialog reads a name back into its fields by the same rule (the ` (n)` is
  dropped first). A name that does not fit (typed in rekordbox) goes whole
  into Party.
- The name is composed and parsed in the window (`src/lib/historyName.ts`);
  the writer takes a name and a date.

## Phase 1: the library writer (rbl-db), full review loop

- `UsbHistoryPlace::OnDay` gains an optional name; the import files a new
  session, or moves an undated one, under it instead of `USB HISTORY date`.
- The move out of the undated branch of `import_usb_history` becomes
  `move_history_session(conn, id, parent, at)`: out of its parent closing the
  gap, into `parent` at `Seq` `at` (shifting those from it down) or appended.
- `Writer::edit_history_session_with_undo(id, name, date)`:
  - a session (`Attribute = 0`), not deleted; a valid date; a non-empty name;
  - refused for a session imported before sessions were dated (it is found
    again by its name: import its stick to date it first), and for today's
    `HISTORY yyyy-mm-dd`, which rekordbox and rbxport still add plays to by
    name;
  - name through `unused_history_name`, the session itself left out;
  - a new day in another month moves it to that month's folder (made when
    missing, appended); the same month keeps its place;
  - `DateCreated` = `date` with the old time of day kept;
  - `UUID` never changes: a dated USB session is found again by it;
  - empty folders a move leaves are kept;
  - one `next_history_usn` for every row it touches, `set_counter`.
  - Returns `HistorySessionEdit { id, before, after }`, each a parent, `Seq`,
    name and `DateCreated`.
- `undo_`/`redo_history_session_edit`: refused as a conflict unless the row
  still has the other side's parent, name and date and the parent it goes
  back to is still there; puts the session back at its `Seq`.
- `history_session(conn, id)`: its name and date, for the dialog.
- Tests in `crates/rbl-db/tests/writes.rs`.

## Phase 2: commands (src-tauri), full review loop

- `LibraryEdit::HistorySession`, `touched_by` → `Touched::Histories`,
  `apply_history`, label "Edit History Session".
- Commands `edit_history_session(id, name, date)` and `history_session(id)`.
- `import_usb` takes `historyNames` beside `historyDates`.

## Phase 3: the window, one review round

- `src/lib/historyName.ts`: compose and parse.
- The import dialog: Party, Venue (suggested from names in the library), Note,
  "Same gig as above" from the second session on, and the name it will get.
- A history session's tree menu: Edit Session…, also on double-click; the
  dialog has Date, Party, Venue, Note and the name.
