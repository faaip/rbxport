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

> **Superseded in part (2026-11-15, item 4 b2, the user's choice):** "Nothing the window sends is built from the overlay" no longer holds. Edits are checked against the confirmed view, which S5 checks live; see `confirmed-view.md`.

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

## Placeholder design (second Opus pass, 2026-11-14; the user asked to build 1–3)

The user asked to build three items:
1. the status line;
2. dropping the forced read before an undo, when it's safe;
3. the placeholders.

**Look.** A waiting node is italic and dim, with a one-word badge in the
`.live` style:
- **new**, **renamed**, **moved** or **deleted**: a struck-through node for an
  undone Create;
- **held** beats **waiting**, and **waiting** beats **live**.

There is no spinner in the tree. Counts show the new value, dimmed. A status
line reads "Waiting for Music's library: Rename “A”." (or "(3 edits)").

**Rules for waiting nodes and edits.**
- **Each part shows only while the library still shows the exact "before"
  state.** Then the library wins, in either arrival order, and nothing is
  ever shown twice.
- **A waiting node is read-only.**
  - There are no edit menu rows, no drop, no drag, no rename and no Move
    target. A folder whose child list is waiting isn't a target either.
  - Its open list is read-only.
  - A new playlist that is still waiting opens an empty list with a note.
- **A second edit, or a ⌘Z, on a waiting object or its parent is refused**
  with "Wait a moment: Music's library hasn't shown “X” yet." Nothing is
  queued, and the refusal comes without a forced read or a Keep/Take Out
  question.
- **After 2 minutes,** the placeholder is dropped and a warning shows, with
  Reload. There is no hold.

**Safety.**
- **Merged nodes carry `expected: null`,** which `send` already refuses.
- **The editing hook reads the raw library only.**
- **The backend refuses edits to waiting objects.**
- **The shrink watcher's inputs stay as they are.** `Awaited` is built beside
  them, from the same `sent()` hook.

**Data.**
- `LinkDto.pending`: `{ id, label, listed?, named?, parent?, count?, gone?,
  late }`. These are parts, not one kind, to leave room for the later delete
  phase. `at` is the time of the last event.
- A pure function, `withPending(library, pending)`, in `src/lib/itunes.ts`.

**Fix first.** `selectedNode` in App.tsx is a copy kept from the click. Look
it up by id in the current tree instead, so a hold that arrives, or a node
that stops waiting, takes effect.

**Delete Playlist (later phase).**
- **It has no Undo, by the user's decision.**
- **The count must be moved to 0 from read-backs,** and saved, before the
  empty playlist is deleted. The "empty playlist gone, no hold" rule then
  covers it.

## As built (2026-11-14)

- **Backend.**
  - `music_pending.rs` keeps the edits waiting. `PENDING` in `music_link::app` is a leaf lock, built and settled outside any other lock.
  - `LinkDto.pending` gives them to the window.
  - Edits and Undo/Redo on what is waiting are refused, never past 2 minutes. On macOS 11 and 12 rbxport reads once first, because Music's notice may not come.
  - `itunes_link::read_is_current` lets an Undo skip its forced read. A read that began before the read kept is now left rather than kept (`keeps`), so a slow overlapping read can't make an old library look current.
- **Frontend.**
  - `withPending` draws the waiting edits in the tree.
  - Badges: new, renamed, moved, changed, deleted. Labels are italic and dim; a deleted one is struck through.
  - Waiting nodes are read-only.
  - The iTunes bar shows "Waiting for Music's library to show: …" and "Undoing in Music: …".
  - The open list's edit check now reads the current tree.
- **Deferred.**
  - The "late" warning with Reload after 2 minutes. An expired entry is only logged and dropped.
  - Struck-through rows for Removes in the open list.
  - Forced re-reads at 30 s and 2 min for Create, Rename and Move.
  - Serialising `itunes_watch` toggles, so `NOTIFYING` follows the registered observer exactly (review N4).
  - **Folders whose child list is waiting are still offered.** As Move To targets and for New Playlist/Folder; the backend refuses them with the accurate message.
  - **A new playlist still waiting opens an empty list without the planned note.**
  - **The screen-reader announcement of the waiting line.**
- **Open, for the user.** A playlist with songs being added stays read-only for the ~8 s lag, so batch drags into the same playlist wait between batches. The S5 count check would refuse a second Append in that window anyway, so this needs relaxing `expected` for appends: a send-path change.

## Fixes after the first try (2026-11-14, the user's choices)

- **An edit on something waiting is refused at once.** There's no read
  first, and nothing freezes. On macOS 11 and 12 one read runs in the
  background, one at a time, so the window catches up. This replaces "reads
  once first" above.
- **A Create is no longer refused for waiting siblings.** Only a folder that
  is itself waiting stops it. This replaces "a folder whose child list is
  waiting refuses New Playlist/Folder" above.
- **A Create's precondition is its folder's identity:** live name and parent,
  class, smart, genius and ticked. What the folder holds isn't part of it.
  `Known.reads` (`Reads::Identity`) sets the folder's child count to unknown.
- **Create and Delete read back by every playlist's persistent ID and class,**
  read in bulk (`read_pids`), with `read_made` reading the new playlist's
  name, folder and class. About 460 per-playlist parent reads are gone from
  each.
- **Refused journal lines carry the edit and the `expected` it was asked
  against.** The window takes `expected` from the newest read when it sends.
- **Library reads run one at a time.** A caller may take a read that began
  after it asked; a failed read is never taken.
- **Safeguards kept on purpose** (review):
  - the live name/parent check of a Create's folder;
  - the read-back's "exactly one new, none gone, right class, name and
    folder";
  - DeleteFolder's two-read child count, and Delete's exact set;
  - the library-count hard rule.

## Proposal: "just responsive" (Opus, 2026-11-15) — awaiting the user's choice

**The finding.** Almost every wait has one cause. Preconditions and inverses
are built from the iTunesLibrary snapshot, which always lags, while Music's
own read-back already holds the exact state. iTunesLibrary is a lagging copy
of the same source, so for a precondition it adds only staleness. It is a
useful second witness in three places only:
- the emptiness checks before a delete;
- the shrink detector;
- the per-read baseline.

**Ranked options.**

1. **(d) Top level "not sent" made visible.** One review round.
   - Creating at the top level while sending there is off says so before the
     name is typed: "Send edits is off for the top level: this will only be
     checked, not made in Music."
   - It offers "Turn on for the top level", through the existing switch and
     its question.
   - A "Checked, not sent" note becomes a sticky warning.
2. **(a) Narrow the refusals to what reads them.** Full review loop.
   - An Undo or Redo of a playlist's Create or Delete is blocked only by the
     object itself, or by a folder that is itself waiting. Undo of a folder's
     Create still waits for its children.
   - Move and folder Rename read the folder's identity, not its contents.
   - The "two reads disagree about empty" check runs only for deletes.
   - This fixes the double-⌘Z case, a Move next to a waiting sibling, and
     Append after emptying a playlist.
3. **(b) A confirmed view.** The biggest win; full review loop, in two stages.
   - **The view:** the raw snapshot plus the read-backs Music confirmed (a
     chain of states per object). It drives the tree, the open list,
     `expected`, the target check, ticks, sending and `inverse`.
   - **Raw stays raw** for the second witnesses: the delete emptiness checks,
     the shrink detector, the baselines and the re-reads. A `Confirmed` type
     keeps them apart.
   - **The view is dropped** on an S5 mismatch, a hold, a suspension, a Music
     relaunch, a read showing something else, after 2 minutes, and at
     restart.
   - **Result:** rename or drag into a just-made playlist, several batches,
     repeated removes, rename twice, ⌘Z then ⇧⌘Z all work at once.
   - **Staging:** b1, display and view only (one round); then b2, the
     preconditions (full loop).
   - **It reverses** "Display only: nothing here is a precondition". That is
     the user's call.
4. **(e) Speed and polish.** One review round each.
   - Rebuild the drop index only when tracks change.
   - Collapse the double read after each edit.
   - Warm the Apple Event path at launch, so the first Create isn't ~1 s.
   - Fix the "planned, not sent" log wording.
   - Ignore key repeats while Undo runs.
   - Clearer iPhone-conflict wording.
5. **(c) Automatic wait-and-retry.** Not recommended. With a refreshed
   `expected` it lets a conflict through (the S13 hazard); without one it adds
   only delay.

**Must not be dropped:**
- S5's live read with exact equality;
- the per-event read-back and the hard rule;
- the journal, holds and suspension;
- the one empty delete, with its checks;
- DeleteFolder's two-read count and Delete's exact set;
- a raw shrink detector;
- no queued edits (S13);
- S7 and S8.

**The user's choice (2026-11-15):** build all four, in the order 1, 2, 3, 4 (4 in stages b1, then b2). Added by the user: a placeholder for a new playlist or folder must sit where Music.app puts it, sorted alphabetically among its siblings, not at the bottom.

## Item 2 as built (2026-11-15): narrower waits

/simplify ran, then two Opus rounds (full loop): CHANGES NEEDED, then GREENLIGHT.

- **The waits.** An edit, Undo or Redo waits only for what it reads.
  - A Create, the Undo of a playlist's Create, and any Redo of a Create wait only for the object itself, or its folder itself, still waiting. That fixes the double ⌘Z case.
  - A Move or Rename, and their Undos, wait the same way, so a Move next to a waiting sibling goes ahead.
  - An Append, a Remove and a delete still wait for anything waiting on or in what they touch.
  - The Undo of a folder's Create still waits for anything in or beside the folder, as planned. The review judged the "beside" part a cost with no benefit, since that Undo never reads its siblings: put to the user.
- **What is read.** `Known.reads` (`Reads::{Contents, Identity, Delete}`) replaces `contents_unread`.
  - A Create, Move or Rename reads its folders by identity: name, parent and kind, not what they hold.
  - Only a delete counts a folder's children, and only a delete runs the "two reads disagree about whether this playlist is empty" check.
  - The sandbox's real delete still runs every check (`Reads::Delete` on every step).
- **A folder Rename** decides it is a folder from the class Music read, not from the folder tree, which is no longer read for it.
- **Still open, for item 4 b2.** An Append right after emptying a playlist still meets that playlist's own waiting record, and a stale `expected` count.
- **Deferred NIT.** One shared "what an edit reads" rule for `known_for` and the refusals; today it is written in each.

## Item 3 as built (2026-11-15): speed and polish

/simplify ran, then one Opus round: GREENLIGHT, with NITs fixed.

- **The drop index is kept across reads that changed only playlists.**
  - It is kept while every playlist track's file is the same (`basis`), for at most 10 minutes.
  - A drop that misses with a kept index is matched again against a fresh build.
  - The log showed a 7–10 s rebuild after every changed read.
  - The one gap, judged low-harm: a second track with the same file, added outside any playlist within those 10 minutes, isn't seen as ambiguous.
- **One read after a send, not two.**
  - For 3 s after an event rbxport sent, the read that Music's notice starts waits for Music to write its library (`WRITTEN_AFTER`).
  - The log showed an unchanged read right after each edit, with the read that showed it queued about 9 s later.
- **A warm-up when editing starts.** The reads a Create's read-back makes (`warm_up`), reads only, never with Music closed.
  - Each sent event now logs Music's own time (`answer_ms`) apart from the checks after it (`checked_ms`).
  - The journal put the slow first Create's time in the "sent" step, not the checks, so the warm-up may not be what helps. Read the new line in stage 1.
- **Log wording.** "Checked by the firewall" replaces "planned, not sent".
- **Undo and Redo grey while a Music step runs,** and key repeats are ignored (`holdLibraryHistory`).
- **Conflict wording** names the playlist and adds "perhaps in Music, on your iPhone or on another Mac".
- **Not done.** Counting every library track in the index's basis would close the duplicate gap, but may cost each read time. Measure in stage 1 before adding it.

## Item 4 b1 groundwork: Music's order among siblings

Checked against the user's newest Music backup: 449 playlists, 18 sibling groups, all matched.
- **Kinds first:** folders, then smart playlists, then plain playlists.
- **Then by name:** within each kind, `Intl.Collator("en", { numeric: true, sensitivity: "base" })` (ICU root collation).
  - Case- and accent-insensitive, numbers by value ("Vol. 9" before "Vol. 10").
  - Punctuation and emoji before digits; "æ" as "ae".
- **Not the person's locale.** Danish collation puts æ, ø and å after z, and breaks 3 groups.
- **Equal names** (two "Recently Played"): a new one goes after those already there.
