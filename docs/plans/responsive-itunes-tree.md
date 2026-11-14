# Proposal: an iTunes section that responds at once (draft, 2026-11-14)

From an Opus design review requested by the user during rollout stage 1. **Not
approved yet**: it changes the §9.1 decision "Wait for Music. No optimistic
overlay", so the user decides first (questions at the end).

## Why the tree lags

- **A send and its read-back take 0.1–0.6 s.** The tree waits for iTunesLibrary.
- **Music writes its database about 2–3 s after a send.** A whole-library read
  then takes about 5–6 s. So a lone edit reaches the tree in about 8–9 s.
- **Today's 13–35 s reads were reads competing with each other:**
  - `refresh()` isn't single-flight; seven calls overlapped at 20:15.
  - After every changed read, `prebuild` loads the whole library a second time
    to build the drop index.
  - At start, the backup's export read overlaps the first read.
- **Every undo first forces a full read** (`step_music` → `refresh_now`), about
  6 s.
- **Reading right after the send doesn't help:** iTunesLibrary has nothing new
  yet. A helper process wouldn't help either: it serves memory, not speed.

**Conclusion:** reads can come down to about 8 s, but not near-instant.
Immediate feedback has to come from Music's own read-back, which already
confirmed the edit.

## The design: one record of what each confirmed edit should show

- **`Expectation` becomes `Awaited { object, shows, at }`.** `shows` is one of:
  - `Count { before, after }`: Append and Remove, as today;
  - `Gone`: the undo of rbxport's Create;
  - `Listed { parent, name, folder }`: Create, and Redo of a Create;
  - `Named { from, to }`: Rename;
  - `Parent { from, to }`: Move.
- **Each entry comes only from an event Music read back as meant.**
- **Each new read judges it** as Shown, Lagging or Other.
- **The shrink watcher keeps its rules** for `Count`, plus the `Gone` rule.
- **`LinkDto.pending`** gives the window what is waiting.

**What the tree shows while waiting:**

| Edit | Shows | When it ends |
|---|---|---|
| Create | A greyed node with the real ID, marked "waiting" | Turns normal once listed. After 2 min: a warning, no hold |
| Rename | The new name, greyed | Ends when the library shows it, or if Music shows something else (dropped and logged) |
| Move | Greyed at its new place | Same as Rename |
| Append / Remove | The count greyed; removed rows struck through | As today, including the holds |
| Undo of Create | Struck through | Ends when the library no longer lists it. After 2 min: logged only |

## Safety rules

- **It shows only what Music's read-back confirmed.** Shadow and not-sent edits
  show nothing, and so does an unknown outcome.
- **Nothing the window sends is built from the overlay.** A pending node has no
  menus, no drop target and no rename. The backend's checks are unchanged.
- **The read stays the truth.** A hold removes the overlay, and Other drops it.
- **There are no queued edits,** and nothing is kept across restarts.
- **Recommended against:**
  - letting edits chain during the lag;
  - an overlay shown before the send;
  - drawing the tree from Apple Event reads.

## Phases

0. **A status line** after a sent edit: "Sent. rbxport shows it once Music's
   library catches up…". One review round.
1. **The false hold on rbxport's own delete** (`gone`). Being done now; full
   review loop.
2. **Read speed:**
   - one read at a time;
   - reads ahead of the drop index and the backup;
   - per-phase timings;
   - a read-only spike: items only for ticked playlists, one library load for
     both the read and the index, `reloadData`.

   One review round.
3. **The `Awaited` record** and `LinkDto.pending`, with re-reads at 30 s and
   2 min for every kind. Full review loop.
4. **The tree and list overlay,** and an accurate "waiting for Music's library"
   refusal for a second edit to the same object during the lag. One review
   round.
5. **Undo waits for the library** (about 20 s, with Stop) instead of forcing a
   read and saying "try again". Full review loop.
6. **Optional:** ghost rows for added tracks, and restructuring the read.

## Questions for the user

1. Replace "No optimistic overlay" with this confirmed overlay?
2. How should it look: greyed with a "waiting" mark? For a rename, the new
   name greyed, or "old → new"?
3. An undone Create: hide it at once, or strike it through until confirmed?
4. A Create, Rename or Move not shown after 2 min: a warning (proposed), or a
   hold?
5. A second edit to the same object during the lag: refuse with an accurate
   message (proposed), or wait?
6. Undo during the lag: wait up to about 20 s (proposed), or keep "try again"?
7. A ticked playlist with 0 entries that vanishes: a note instead of a hold?
8. Ghost rows for added tracks, or is the count enough?

## Safeguards costing more than they give (per the review)

- **A shrink hold for a vanished 0-entry playlist:** nothing can be lost, and
  it never clears by itself.
- **The forced full read before every undo,** where macOS sends change
  notifications.
- **Rebuilding the drop index after every changed read.**

Also: the log says "planned, not sent" for events that *were* sent. That's
misleading; it should be fixed.
