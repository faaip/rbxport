# Drag to reorder inside a Music playlist: build plan

Date: 2026-11-15. Builds on `reorder-research.md` (§6a, §6b), `reorder-options.md` (option A), the live-link plan §9.1, §9.2, §9.9, §9.13, §9.13a, and `confirmed-view.md`. Nothing in this plan was sent to Music.

## 1. What is decided

- The order lives **in Music**, built only on `move (tracks i thru j of P) to end of P` (R10). It is one **foreground** edit with progress and Stop, like every other edit. S13 is unchanged. There is no S13a and no background retargeting.
- **Any selection** may be dragged, contiguous or not.
- **Undo and Redo** of a reorder. **⌘Z of a Remove from Playlist** puts the songs back where they were (append, then range moves), as one history entry.
- Reorder works wherever **Send edits** is on. There is no extra switch. The canary gains a range-move step.
- rbxport **asks first** only when an edit (or an undo) needs **more than 10 move events** (appends never count).
- A playlist with entries rbxport doesn't show is **refused** for reorder.
- No library track is ever deleted. The only delete rbxport sends is still the undo of its own empty Create.

**Facts the design rests on (Music 1.5.6):**
- Only `to end of` works. `beginning`, `before` and `after` are silently treated as `end`, and Music answers them as a success.
- A range moves in one event and keeps its internal order. A list is refused (-1708).
- Moved entries get new ids. Ids also renumber by themselves, and swap between copies of the same track.
- So **(position, track pid) from a fresh read is the only identity**.
- `track i of P` is the i-th entry in play order.
- A move never changed any count.

## 2. The edit shape

Two new `MusicEdit` variants in `music_link.rs`:

```
Reorder { playlist, order: Vec<Entry> }            // from the window: every entry, in the new order
Arrange { playlist, target: Vec<u64>, add: Vec<u64> } // rbxport's own: Undo/Redo only
```

### `Reorder` (window)

- `order[k]` is the `Entry { position, track }` that should end up at place k.
- Positions are in Music's full order, the same as Remove uses.
- The window gets `order` from a new command, `itunes_view_order(view_id, keys)` in `itunes_link.rs`. It takes every row's entry key, as `reorderPlaylist` already sends them. It reuses `chosen_entries` and also refuses unless:
  - the keys name every entry of the view exactly once: `keys.len() == view.entries.len() == expected.count`;
  - so no search or filter narrowed the list, and no entry is hidden.

**`check_target` (for `Reorder`) refuses:**
- a target that isn't a ticked plain playlist;
- an empty order, or an order that names a position twice;
- positions that are not exactly `0..count` of `expected`;
- an order whose **track sequence** equals the current one ("Nothing to reorder."). This covers positional identity and also swapping two copies of a track;
- for `Purpose::Window` only: an order that is **not one lift-and-insert** of the shown order. "Lift-and-insert" means: the entries that stay keep their order, and the moved ones form one run, in their old relative order. Every drag passes this. A list shown sorted by a column does not, so a sorted view can never be written to Music as a re-sort. The message is: "Show the playlist in Music's order and drag again."
- a playlist that holds entries with no file here (the rule below).

**Hidden entries are refused** in the backend, not only in the window. In `check_target`, every item of the playlist in the confirmed snapshot must have a file (`snapshot.files.get(track) == Some(Some(_))`). Otherwise:

> "HOUSE has 12 songs rbxport doesn't show (not downloaded, or Apple Music songs not in your library), so it can't be reordered here. Reorder it in Music."

This covers Apple Music entries that aren't in the library too. They sit in `MusicPlaylist.items` with no file (confirmed-view §1: `count + notDownloaded == items.len()`, which S5 enforces).

The refusal applies to `Reorder` only. `Arrange` (an Undo or Redo of a reorder, or the Undo of a Remove) stays allowed in playlists with hidden entries: moving them is safe, and their positions are counted in Music's full order.

**`steps()` (for `Reorder`), against the fresh S5 read:**
1. Each `order[k].position` must hold `order[k].track` live. Otherwise: "A track is no longer where it was in Music."
2. The permutation `π[k] = order[k].position` goes to the planner (§3).

### `Arrange` (internal)

- It is refused unless `Purpose::Undo`.
- `target` is a whole track sequence. `add` lists the tracks to append first, and is empty for a reorder's Undo or Redo. `MusicEdit::tracks()` returns `add`, so `read_facts` resolves only those tracks and `cloud_check` (S14) checks them.
- `steps()`:
  1. Checks that live plus `add` equals `target` as a multiset.
  2. Appends `add` in target order.
  3. Matches the result to `target` by stable k-th-occurrence matching (copies of a track are interchangeable).
  4. Plans the moves.
- It never removes anything.

`describe`, `target`, `touched`, `known_for` (`Reads::Contents`), `event_target`, `canary_edit` and the TS `MusicEdit` union all gain the two variants.

## 3. The planner (new pure module `music_reorder.rs`)

**Input:** a permutation `π` of `0..n`, where target place k takes current item `π[k]`. Helpers turn a track target into `π`.

**Output:** `Vec<RangeMove { first, last }>`, 0-based in the sequence as it is when that move is sent. Each move is sent as `tracks first+1 thru last+1`.

**Algorithm:**
1. Split the target into **blocks**: maximal runs where `π[k+1] == π[k] + 1`. A block is a run of the target that is already contiguous and in order now. Call the block count m.
2. Let t be the largest number such that blocks β1…βt start at increasing current positions. That is the in-order prefix of blocks.
3. Move βt+1, …, βm to the end, in that order. Each move takes the block's current range, found by simulating the moves before it.
4. Two refinements, both pure:
   - when the next blocks to move sit directly after the one being moved in the current sequence, move them in the same range;
   - stop as soon as the simulated sequence equals the target.

**Why it is correct (sketch):**
- Taking a contiguous range out and appending it keeps every other disjoint contiguous range contiguous. So every block not yet moved is still one range, and each move is a valid `i thru j`.
- After the blocks βt+1…βi are moved, the sequence is the unmoved items in their current order, then βt+1 … βi.
- At the end, the unmoved items are β1…βt. They start at increasing positions and each one is contiguous, so they read as β1β2…βt.
- So the result is the target. Merging two adjacent blocks into one range gives the same result as moving them one after the other.

**Bounds:**
- events ≤ m − t ≤ m, the number of blocks of the result. That is at most 1 event per block, better than the aimed-for 2.
- **One contiguous block dragged anywhere takes ≤ 2 events.**
  - Up from p to q: the blocks are prefix, X, then the rows from q to p, then the rest. The first two are in order, so t ≥ 2 and m ≤ 4.
  - Down is the mirror case.
  - Dragging to the very top or bottom gives m = 3, t = 1 for the top, and 1 event for the bottom.
- **A lift-and-insert of k runs:** at most k + 1 events when every run lies on one side of the drop point, and at most 2k + 1 when the runs lie on both sides.
- **Undo** of a permutation has the same block count as the permutation, so undoing one block drag also takes ≤ 2 events.
- **Undo of a Remove:** appending k songs, then about one move per run of removed songs. Removing one song undoes in 2 events: 1 append and 1 move.
- **Not optimal in general.** When copies of a track can be matched freely, the fewest blocks is the minimum common string partition problem, which is NP-hard. Window reorders use the positions the user dragged. Arrange uses stable matching, which is exact when the playlist has no duplicates.

**Tests** (`music_reorder.rs`, property-based with the repo's small `Rng` as in `music_firewall.rs`):
1. **Random permutations** (n = 0…40, and some at n = 905): applying the plan gives the target, every range is within 1…n, and no move is empty. The events never exceed m − t.
2. **Random lift-and-insert drags:** one block gives ≤ 2 events; k runs give ≤ k + 1 one-sided and ≤ 2k + 1 mixed; the identity gives 0; the undo of a one-block drag gives ≤ 2.
3. **Duplicates:** random sequences over 2–3 tracks with stable matching; the result equals the target track sequence. Also R12 exactly: [x1…x7] with x5 to the top plans `1 thru 4`, then `2 thru 3`.
4. **Brute force for n ≤ 7:** BFS over every range move. The plan is never shorter than the BFS optimum, and for one-block drags it equals it.
5. **`lift_and_insert(π)`** accepts every generated drag and refuses sorted orders.

## 4. The firewall arm (`music_firewall.rs`)

`(CORE, MOVE)` dispatches to a new `Gate::move_range` when the direct object's form is `FORM_RANGE`. Every other shape goes to `move_playlist`, which is unchanged and still needs `FORM_ID`.

**`build::move_range(playlist, i, j)` builds exactly what AppleScript compiles:**

```
core/move
  ----: Object{ cTrk, form 'rang',
                key: Typed{ kind 'rang', [('star', Object{cTrk, indx, Int(i), Other{'ccnt', []}}),
                                          ('stop', Object{cTrk, indx, Int(j), Other{'ccnt', []}})] },
                from: user playlist id P (of Null) }
  insh: Insertion{ object: user playlist id P (of Null), position: END }
```

That this is AppleScript's own encoding was checked read-only in batch 2 (`AEDebugSends=1 osascript` of `get name of (tracks 2 thru 3 of user playlist id 1)`): the same `rang` record of `star`/`stop`, each `indx` on `ccnt`. The canary's range step (R6) is the first send of it.

**`move_range` accepts only:**
- parameters exactly `[insh]`;
- `insh` an `Insertion` with position `END` whose object is `playlist_ref` P (a bare P is refused here);
- a direct object of class exactly `cTrk` (not `cFlT`, `cPly` or a playlist range), form `rang`, whose container is `playlist_ref` of the same P;
- `writable_playlist(P)`;
- a key that is a `'rang'` record with exactly `star` and `stop`, each a `cTrk indx Int` on `ccnt`;
- `1 ≤ i ≤ j ≤ facts.playlists[P].track_count`.

A new refusal, `Refusal::OutOfRange { playlist, first, last, count }`, covers bad bounds.

Send-enablement is **not** added to `Facts`. It is decided once at Begin (`not_sent`, item (iii)), and the firewall's job is shape and containment.

**Refusal corpus**, added to `other_mutations_keep_to_their_one_shape` and `deleting_a_track_from_the_library_is_refused_in_every_spelling`. Each of these is refused:
- a list of entries;
- `every track of P`, or a `whose` test;
- a single `track id E of P` or `track 3 of P`;
- `beginning of`, `before` or `after` (`bgng`/`befo`/`afte`);
- a range of the library playlist, of the special Music playlist, of a folder, of a smart or an unticked playlist;
- a range of P moved to end of Q;
- boundaries by id, or with an explicit container (`track 2 of library playlist`);
- i = 0, a negative index, j < i, or j > count;
- `Text` indices;
- `playlists 1 thru 3 of source`;
- extra parameters.

**The pessimistic fake:**
- `resolve_spec` learns `FORM_RANGE`. A plain playlist container resolves to every entry of it. The library, the Music playlist, a folder or a boundary not on `ccnt` resolve to `Library`.
- `effects` for `MOVE` with `Entries(p)` to `Playlists([q])`: when p == q, a new `Effect::Reordered(p)`. Otherwise (Cocoa's remove-then-insert) `EntryRemoved` from p and `Appended(q)`. `Library` gives `LibraryTrackDeleted` for every track.
- `assert_safe` allows `Reordered(p)` only on `plain(p)`.
- `the_pessimistic_music_sees_a_library_delete` gains:
  - `move (tracks 1 thru 2 of library playlist) to end of HOUSE`;
  - the same of the Music playlist.
- The fuzz's `valid` list gains `build::move_range(HOUSE, 1, 2)`. `random_spec` generates range forms. The coverage assertion counts the two kinds of move separately, each at least 20.

## 5. The pipeline: steps, checks, read-back

**New step:** `Step::MoveRange { first: u32, last: u32, after: Arc<Vec<u64>> }`, where `after` is the planned track sequence once this event is done. `build_event` sends `build::move_range(P, first + 1, last + 1)`.

**`run`, in order:**
- **Step 5 (S8 slot):** plan from the confirmed snapshot's items, which equal `expected` by hash. If it needs **more than 10 move events**, answer `NeedsConfirmation { count: moves }` with this text:

  > "Reorder HOUSE in Music in 14 steps? Your iPhone may show it in a mixed order for a moment."

  Only moves count. Appends never ask from the window, so an Undo of a Remove isn't asked about because of its appends.
- **Step 7:** S5 as today, an exact count and order hash against the live read.
- **Step 8:** the plan is built by `steps()` from the live read. Given S5's hash and `Precondition::Tracks`, it is the step 5 plan, so this step only asserts that it is (a difference is refused with *Try Again*).
- **Before Begin:** apply the plan to the live sequence in the pure simulator. The final sequence must equal the target, or the edit is refused as an internal error. This check is pure and cheap.

**Before each event** (`send_events`, unchanged apart from these):
- Pause and Stop are checked first, as today.
- **Facts:** the previous verified read-back, if it is at most `FRESH` old. Otherwise `read_again`, whose **continuity** check compares the **track sequence** with the last read-back. Entry ids are not compared (§12).
- **Firewall:** `check_change`.
- **Probes:**
  - P is probed through `insh`.
  - `references()` also adds the two boundary references `track indx i of user playlist id P` and `track indx j of user playlist id P`. Each probe reads 3 properties, so that is 6 reads per event.
  - `Ids::expected` must **check the form first**. Today it keys on an `Int` key whatever the form, so `track indx k of P` would be looked up as entry id k, come out Unverified, and `judge` would refuse every reorder. With the fix, `(cTrk, FORM_INDEX k, P)` maps to the track at k−1 in that read, and `FORM_ID` keeps today's lookup.
  - These index references are **never put in `seen`**: the same index names another track after a move.
  - A Mismatch is a clean stop, which turns a misread index into a refusal before anything is sent.
- **Baseline:**
  - the library count, as today;
  - `moved: Option<(first track, last track)>` of the range, where each is a library track (`in_library`, 2 reads).

**Read-back** (a new arm in `read_back`) uses one `read_facts` of P (counted twice, ids, pids). The event is **as meant** only if:
1. P's count is unchanged;
2. P's multiset of tracks is unchanged;
3. P's track sequence equals `after` exactly.

Music's answer is logged and never trusted. Positional forms were answered as success, and the shape of a range's answer is unknown. An error answer is still kind (c).

**The hard rule for a permutation** (`hard_rule`):
- the library count must not decrease;
- the range's first and last tracks, if they were library tracks before, must still resolve after. If they don't, the version comes off.

Together with points 1 and 2 above, this is the hard rule for an edit that only permutes.

**Shadow (Send off):** `events()` treats `MoveRange` as `DependsOnEarlier` after the first one, and `apply()` changes nothing: counts are constant. A `DependsOnEarlier` event **skips the boundary probes**, because unsent earlier moves would make them read the wrong tracks. Ids are not permuted in `apply`.

**Speed:** keep the full per-event read-back. With 1–3 events the lean check saves almost nothing. At the measured 15 ms per answer and 47 ms of checks per event, plus HOUSE-sized list reads, a drag in HOUSE should take about 0.2–0.6 s. Measure it with the `music_speed` lines in stage 2.

## 6. A mismatch: clean stop or hold

| Outcome | Kind | Why |
|---|---|---|
| Stop, Pause, continuity difference, firewall refusal, probe Mismatch, stale facts | (b) clean stop (today's rule) | nothing was sent for this event |
| Read-back: same count and multiset, library kept, but **order ≠ planned** (including Music ignoring the move) | **(b) clean stop, no hold, no suspension**; reorder's version pass is withdrawn (`reorder_passed`, §10) | nothing can be lost by a permutation; but Music's `move` may mean something new, so the canary must prove it again |
| P's count or multiset changed, library count fell, moved track gone | (c) hold and suspend; version off if a moved track is gone | not a permutation: an entry or a track may be lost |
| Send error or timeout, Music relaunched between send and read-back, read-back unreadable | (c) | Music may still apply the move after the read-back |
| Startup: a reorder's Begin without an End | (c), today's rule | cheap to keep; no special case |

- **After an order-only stop:** the `Recorded` carries the order Music actually shows, so Undo takes it back to the order before the edit. The note says:

  > "Stopped: HOUSE is in another order than planned. Nothing was lost. Undo puts it back. Run Check Sending to Music before reordering again."
- **An iPhone add between two moves** changes the count, so it is kind (c), as it is for Remove today. It is accepted as rare: the window is under a second.

## 7. Journal

**`JournalLine::Begin`** gains `#[serde(default)] plan: Option<ReorderPlan>`:

```
ReorderPlan { target: Vec<u64> (hex list), add: Vec<u64>, moves: Vec<[u32; 2]> }   // 1-based i, j
```

- The base sequence is `state[0].entries`, Music's live read, already in the line.
- `Event` lines carry the AEPrint as today.
- **`Sent` lines** carry `read_back: Ok("905 entries, order <hash>, as planned after move 1 of 2")` or the mismatch class. They also carry a new `#[serde(default)] moved_in_library: Option<bool>`.

**Notes:**
- An HOUSE-sized `Reorder` line is about 40–60 kB. Watch the journal's size in stage 2.
- An older build cannot read the new variants. It treats the journal as unreadable and suspends sending, which is safe for a local build.

## 8. Undo and Redo

### The new and changed `Recorded` variants

```
Reordered { playlist, before: Vec<u64>, entries: Vec<(i64,u64)>, states: Vec<(u64, String)> }
Removed   { playlist, before: Vec<u64>, removed: Vec<Removal{entry, position, track}>, entries }
Restored  { playlist, before: Vec<u64>, inserted: Vec<u32>, entries, states }
```

- `entries` is the read-back after the edit.
- `states` holds the (count, order hash) of every verified state, oldest first, for the confirmed view.
- `Removed.before` is the full track sequence before the Remove.
- `Removal.position` is the place in that sequence. It is exact because a Remove goes last first.

**Inverses** (`Recorded::inverse`). Each uses a new `Precondition::Tracks(Vec<u64>)`, which replaces `Entries` (§12): the live track sequence must equal the edit's `entries` tracks.

| Recorded | Inverse |
|---|---|
| `Reordered` | `Arrange { target: before, add: [] }` |
| `Removed` | `Arrange { target: before, add: tracks of the removals }`, which puts every song back at its old position, as **one** history entry |
| `Restored` | `Remove` of the `inserted` positions with their tracks, which records a `Removed` again (a loop, so Redo and Undo alternate cleanly) |
| `Added` | unchanged (`Remove` of the last N, by position) |

`recorded()` decides what an `Arrange` was:
- `Restored` if any append was sent;
- otherwise `Reordered`.

`inserted` follows the appended items through the simulated moves. That is safe because every read-back proved the simulation's track sequence.

**`left_after`:**
- `(Reordered{before: B}, done)` gives `Reordered { before: B, entries: done.entries }`.
- `(Removed{before: B, ..}, done: Restored)` gives `Removed { before: B, removed: those not back yet, entries: done.entries }`.
- The old `(Removed, Added)` arm goes.

So an undo that stopped partway keeps the rest on Undo, and its done part goes to Redo, as `settle` already does.

**Asking above 10 move events:**
- `inverse` must **not** set `confirmed` for `Arrange` or `Reorder`. Today it confirms the S8 count itself, so if it did the same here `Ask` would never fire.
- When an Undo needs more than 10 **moves**, `run` answers `NeedsConfirmation`. Appends are not counted.
- `settle` gains `(Verdict::NeedsConfirmation{count, text}, _) => Err(Unsettled::Ask { count, text })`, which **leaves the entry on its stack**. Today it falls into `_` and drops the entry.
- `step_music` returns `Stepped::Ask`. The window asks ("Undo" or "Redo" / "Cancel"), then calls the history step again with `confirmed: Some(count)`. The history step command takes a new optional `confirmed`.

**Re-reads** (`merge_reread`):
- `Restored` pushes a `Reread` of its appended tracks, where copies decide (§9.13 P4b-2b).
- `Reordered` changes nothing. A recent Append's ids that a move changed are logged as "entry ids rewritten", never held.
- The `Removed` arm uses `Removal.entry`.

**Gate:** an `Arrange` with moves needs `reorder_passed` (§10), like a reorder. An **Undo of a Remove** therefore needs it too, which is new. Until the check has run, that Undo is refused and kept, and the existing check-first offer ("Run a quick check…") appears on that path.

**Existing tests to update** (`music_link_tests.rs`):
- `undo_of_a_remove_appends_the_tracks_at_the_end_in_order` becomes "…puts them back where they were";
- `undo_of_a_partial_edit_takes_back_what_was_applied`;
- `an_undo_stopped_partway_leaves_the_rest_on_undo_and_the_part_on_redo`;
- `a_refused_undo_is_kept_or_dropped_by_why_and_a_sent_one_moves_to_redo`;
- the `merge_reread` tests;
- the `music_pending` tests that build `Recorded::Removed`.

**Docs to update during the build:** live-link §9.3 (the Remove row), stage-1 step 5.8, §9.13a.

## 9. The confirmed view and the shrink detector

**No new part is needed.** `Shape` is already (count, order hash), so a reorder is a change of `entries`.

- **Intermediate states.** `Parts::of` builds the chain **through every state** in `Recorded.states`, with a new `Chain::through(Vec<T>)` (length ≥ 2).
  - `Parts::then`'s `join` (`music_pending.rs`, about line 203) must keep every state of the newer chain. Today it takes only `states[0..2]`.
  - A test chains a reorder onto an earlier edit and checks that its middle states are still Waiting. A lagging iTunesLibrary read showing the base or a state halfway through is `Waiting(j)`, not `Other`. Only an order the edit never passed through lets the overlay go. `rows` is the last read-back, so the open list (`open_view` → `entries_of` over the view) shows Music's new order as soon as Music confirmed it, about 0.2–0.6 s after the drop. Nothing is drawn before then (§9.1 stays: not optimistic).
- **The next drag** builds its keys and `expected` from that view (b2). S5 still reads them live.
- **Shrink.** A reorder registers `Expectation::new(P, n, n)`. Its read-backs feed it, as for other edits. `Restored` behaves like an Append. Tests: no alert across a reorder with the raw read at the base, halfway or at the end; and an alert if a raw read shows a cut during it.

## 10. The canary

**Setup.** `CanarySetup` gains `second: Option<u64>`, a second dummy found by the existing `tracks_by("rbxport sandbox")` read. An old setup without it asks for the sandbox again. "rbxport canary" may then hold only those two dummies.

**New steps,** after today's Append:
1. Append B, B. The playlist then ends …A, B, B.
2. `Reorder` with the order (…, B₂, A, B₁). The planner sends one range, `tracks n−2 thru n−1` → end, so the playlist ends …B, A, B.
   - The read-back tells this apart from a single-track move, a reversed range and an ignored move.
3. Remove the three added entries, then Rename and rename back, as today.

**Gate. It lands in R4, before anything can send a range move;** the canary step lands in R6.
- `LinkStore` gains `reorder_passed: Passed` (`#[serde(default)]`). Nothing can add to it before R6, so a reorder built in R4 or R5 runs in **shadow only** ("check first") until R6. From R6 on, a canary pass adds the version to both lists.
- `not_sent` (iv) requires `reorder_passed` for `Reorder` and for `Arrange` with moves. Otherwise it answers "check first: the check now covers reordering". The existing check-first offer runs it, once, about 30 s.
- An order-only mismatch takes the version off `reorder_passed` alone, and journals it on the End line as `reorder_off`.
- A canary failure fails the whole check, as today, so every send goes back to shadow on that version.

## 11. The window

**`useItunesEditing`** gains `reorder(viewId, keys)`:
1. Calls `itunesViewOrder`.
2. Then `send({ kind: "reorder", playlist, order }, [expected])`.
3. The confirmation's labels are "Reorder" / "Cancel". The history question's are "Undo" or "Redo" / "Cancel".

**`App.tsx`** gives the iTunes list `onReorder` only when all of these hold:
- `itunesPlaylistEditable`;
- Send edits is on for it (the tree's existing "live" mark);
- the list is in Music's own order: the view's natural order, with no column sort, no search and no filter;
- `notDownloaded === 0`.

Library Protection does not block it (R17). The implementer must confirm which `sortState` means Music's order for an iTunes view. The backend's lift-and-insert check stands behind it anyway.

**`TrackTable`:**
- It reuses `reorderDrop`, `carrying` and `reselect` unchanged. The full key order goes to `onReorder`, and the moved rows are selected again once the view's token changes.
- A new prop, `reorderBlocked?: string`. When a drag within the list is dropped and `onReorder` is absent, it calls `onDragError(reorderBlocked)` and draws no drop line. The reasons, in English:
  - "Sort by Music's order and clear the search to reorder."
  - "Send edits is off for HOUSE."
  - "HOUSE has N songs rbxport doesn't show…"
  - "HOUSE is on hold."
  - "Another iTunes edit is still running."
- Progress and Stop show as for any edit of more than 5 events.

**Types and mocks.** `ipc/types.ts` gets the `MusicEdit` reorder variant and `itunesViewOrder`. `backend-mock.ts` gets them too.

**vitest:**
- each gate reason;
- a drop sends every key;
- a refused reorder reselects nothing;
- the confirmation path.

## 12. The shipped Remove and entry ids: a fix is needed (its own phase)

What I checked in `music_link.rs`:
1. **`Step::Remove { entry }` holds an entry id taken from the first read.** Later events send it unchanged. If Music swaps the ids of two copies between reads, the delete takes the other copy. The read-back then trips as kind (c): a hold, not a loss.
2. **The Remove read-back** (`now == meant` over (entry id, track)), **continuity** (`read_again`: `now == entries` over (entry id, track)) and **`Precondition::Entries`** all compare entry ids. A renumbering on its own then gives a false hold, a false clean stop, or a dropped Undo.
3. **Reorder makes point 2 certain.** Moved entries get new ids. After Append, Reorder, Undo, Undo, the Append's undo precondition fails and the entry is **dropped**.

**Fix (phase R1):**
- `Step::Remove { position, track }`, resolved to an entry id in `build_event` from the facts of *that* event. Last-first order keeps the positions valid.
- The Remove read-back compares the track sequence with the one before, minus that position, and the count with one less.
- Continuity compares track sequences.
- `Precondition::Tracks(Vec<u64>)` replaces `Entries`.
- The other places that key on an entry id move to (position, track) as well:
  - `apply` (shadow): `entries.remove(entry)`;
  - `Sending::verified`: `progress.removed`, found by entry id;
  - `baseline`: `removed`, found by entry id;
  - `Changed::refuse`, which matches `Precondition::Entries`.
- Entry ids stay only where they are needed: to address the next event, the firewall's `NotAnEntry` check, and `Added.added` (consistency of what was recorded).
- **Remaining risk.** The id is resolved from facts up to `FRESH` (5 s) old, and a probe can't tell copies of a track apart. A copy swap just before the send can still remove the other copy. The read-back then sees a different track sequence and holds the playlist (kind (c)). Nothing is lost, and when the two copies are adjacent the result is identical anyway.
- **Tests:** a Fake quirk `renumber` swaps the ids of copies after every change and between reads. With it, every existing Remove, Undo and continuity test still passes, and a wrong copy is still caught.

**R1 as built (batch 1):**
- `Step::Remove { position, track }`; `build_event` and shadow `apply` resolve the id with `entry_id_at` from the event's own facts. `entry_at(read, position, track)` is the one (position, track) lookup, used by `steps`, `verified`, the read-back and `entry_id_at`.
- The Remove and Append read-backs, `read_again`'s continuity and `Precondition::Tracks` compare track sequences (`same_tracks`, `tracks`). `baseline` takes the track from the step.
- **Beyond the plan's list, needed for the same reason:**
  - The Append read-back's prefix check is by tracks. Its answer check accepts an answer naming *any* entry of the added song in the read-back, since the copies' ids may have swapped since the answer.
  - `Recorded::Added.added` is the ids of the last N entries of the final read (`last_ids`), N = Appends read back as meant (`Progress.appended`). Before, it was the ids as each read-back saw them, which a swap between events made inconsistent with `entries`.
  - `left_after(Added, Removed)` is positional: the rest are the last `added − removed` entries of the undo's last read. Before, it matched ids across reads.
- One test changed meaning: `undo_of_an_append_is_refused_and_dropped_once_the_playlist_changed`, same tracks under new ids, now undoes by position (it was refused).
- **The Fake:**
  - `swap_copies` moves every entry id on to the next copy of its track at each read of a playlist's ids. It does not do this after a change too: with two copies, two swaps would cancel.
  - `renumber(id)` shifts all of a playlist's ids.
  - `Fault::OtherCopy` removes another copy of the named track.
- **Left for R5** (the /simplify altitude review):
  - `Added.added` could become a count, since it is now always the tail of `entries`.
  - `merge_reread`'s Removed arm still matches entry ids across reads. It is harmless because copies decide the holds. The deeper fix is a `Reread` without ids, which also retires the `by_id` "ids rewritten" log line.
- **Opus review: GREENLIGHT in round 1, no BLOCKING findings.** Its NIT tests were added: a real change still stops or refuses while copies swap, and an adjacent-copy Remove passes.
- **Open, for the user, from that review** (safeguards whose cost may exceed their benefit; not changed):
  - **The Append answer check.** After the relaxation, it adds little beyond the read-back by tracks. If Music renumbers between the answer and the read-back, it gives a false hold and suspends sending. The options are to keep only its playlist part, or to log a mismatch instead of failing.
  - **For R2 and R4.** A renumber between a read and its send makes Music answer an error while the tracks are unchanged (`applied = Some(false)`). Today that holds the playlist and suspends sending. With many move events it may happen more often. The option is a clean stop when `applied == Some(false)` and Music answered an error.
  - `Precondition::Tracks` is redundant with `expected`'s count and order hash. It is cheap, so it is a candidate for R5.

## 13. Phases and review depth (CLAUDE.md)

| Phase | Content | Review |
|---|---|---|
| R1 | §12: identity by (position, track) in the shipped Remove, continuity and undo preconditions | full loop |
| R2 | §4: `build::move_range`, `Gate::move_range`, the corpus, the pessimistic fake, the fuzz | full loop |
| R3 | §3: `music_reorder.rs` and its property tests (pure; nothing sends) | one round |
| R4 | §2, §5–§7, §9: `Reorder` through `run`; **`LinkStore.reorder_passed` and the `not_sent` (iv) branch** (so reorder is shadow-only until R6); the hidden-entry refusal, `itunes_view_order`, read-back, the hard rule, outcomes, the journal, ask above 10 moves, `Recorded::Reordered` and its view chain (`Chain::through`, the `join` fix); Fake range moves with the faults *reversed*, *ignored*, *single*, *drops an entry*, *deletes a library track*, *renumber* | full loop |
| R5 | §8: `Arrange`, the inverses, `Restored`, `Removed`'s new inverse, `settle`/`left_after`, `Stepped::Ask`, re-reads | full loop |
| R6 | §10: the canary's range step, which is the only thing that adds to `reorder_passed` | full loop |
| R7 | §11: the window | one round |
| R8 | the stage test (§14), by the user | n/a |

**Build in four batches (the user's choice, 2026-11-15).** Nothing can send a reorder before R6, so the review loops are grouped. Each batch gets one full loop (tests and lint, /simplify, Opus review, up to 3 rounds to a GREENLIGHT), one commit per batch after the GREENLIGHT, and one rebuild by the user:

| Batch | Phases | Why grouped |
|---|---|---|
| 1 | R1 alone | it changes the shipped Remove, which sends today |
| 2 | R2 + R3 | the firewall arm and the pure planner; nothing sends |
| 3 | R4 + R5 | pipeline and Undo, shadow-only (`reorder_passed` empty) |
| 4 | R6 + R7 | the canary step switches sending on; its review also covers the whole feature end to end |

**Until R6, ⌘Z of a Remove keeps today's behaviour** (re-add at the end, no `reorder_passed` needed). R5 builds the in-place inverse behind a switch that R6 turns on with the canary step, so no build in between refuses an Undo that works today.

Each phase follows the repo's phase workflow (CLAUDE.md): tests and linter, /simplify, then an Opus review of the phase's goal, the plan section and the diff. The reviewer is asked to name safeguards whose cost exceeds their benefit.

**Batch 2 (R2 + R3) as built:**
- **R2, the firewall:**
  - `build::move_range(P, i, j)` and `build::entry_range`.
  - `check_change` sends a `MOVE` whose direct object has form `rang` to `Gate::move_range`; every other `MOVE` goes to the unchanged `move_playlist`.
  - The gate accepts exactly what §4 lists. Out-of-range bounds give `Refusal::OutOfRange`.
  - The sender's round-trip test covers the range descriptor.
  - The pessimistic fake:
    - learns `rang`: boundaries not counted in `ccnt` resolve to the whole library;
    - has `Effect::Reordered`;
    - treats a range moved to another playlist as remove-then-append, and a range of the library as library deletes.
  - The fuzz counts range moves apart, and accepts at least 20 of them.
  - The encoding matches AppleScript's, checked read-only (§4). The canary's range step (R6) is its first send.
  - **Opus review: GREENLIGHT in round 1.** Its NITs were done:
    - The fake treats a range moved to another playlist as `Unknown`, which keeps the oracle stricter than the gate.
    - An Append answer naming *another playlist* is still a failure. Only an answer naming no entry of the song, in the right playlist, is a log line.
    - The planner tests check that no move is at the end already, and that a plan is at most twice the BFS optimum for every order up to n = 7.
- **R3, the planner:** `music_reorder.rs`, with `plan`, `shape` (m, t), `apply`, `permutation` (stable k-th copy matching) and `lift_and_insert`. Its property tests:
  - every random permutation from n = 0 to 40, and n = 905, is planned exactly, in at most m − t moves;
  - one block dragged anywhere takes ≤ 2 moves, and so does its undo;
  - a drag of k runs takes ≤ k + 1 moves from one side and ≤ 2k + 1 from both;
  - copies are matched in order;
  - R12 is planned exactly (`1 thru 4`, then `2 thru 3`);
  - checked by BFS over every order up to n = 7: the plan is never shorter than the optimum, and one-block drags are optimal;
  - `lift_and_insert` equals its brute-force definition over every order up to n = 7.
- **The user's decision (2026-11-15), built here:** the Append read-back no longer fails on Music's answer. An answer naming no entry of the added song is a `warn` log line; the read-back by tracks decides.

**Batch 3 (R4 + R5) as built:**
- **Edits and checks.**
  - `MusicEdit::Reorder` and `MusicEdit::Arrange`.
  - `check_reorder` (in `check_target`, which now takes the purpose) refuses:
    - hidden entries;
    - positions that aren't exactly `0..count`;
    - the same track order ("Nothing to reorder.");
    - from the window, an order that isn't a lift-and-insert.
  - An `Arrange` is refused unless it is an Undo.
- **The plan.**
  - `arrangement()` builds the appends, then each range move with the sequence it leaves. It simulates them to the target, or refuses before Begin.
  - Step 5 (`shown_count`) plans from the confirmed view and asks above 10 moves. Appends never count.
  - Step 8 plans again from S5's read. That plan is the one that is sent, and S8's "more than you confirmed" holds it to the count asked about.
  - Step 8 doesn't compare the two plans. S5's exact count and order hash already make them the same, so /simplify called the comparison a safeguard that costs more than it protects.
- **Each event.**
  - `Step::MoveRange(RangeMove)` sends `build::move_range`.
  - No order is stored per move. The read-back expects the order before it (proved by the last read-back, or by `read_again`'s continuity) with the move applied. This is as strict, and it avoids an O(n × moves) memory cost for a large Undo.
  - Its two ends are probed by index (`boundaries`, `plan_probing_also`) and never `seen`. `Ids::expected` reads the form first.
  - In shadow, a `DependsOnEarlier` move probes no ends.
  - `Baseline.moved` holds the ends that are library tracks; the hard rule checks they are still there, and the version comes off if one is gone.
  - The read-back's arm requires an unchanged count and multiset, then the sequence `after`.
- **Outcomes (§6).** An order-only mismatch is a clean stop. What Music shows is recorded. The version comes off `reorder_passed` alone (journalled as `End.reorder_off`). There is no hold and no suspension. An entry lost, a library track gone, an error answer or a timeout are kind (c).
- **Journal.** `Begin.plan` (`ReorderPlan`), `Sent.moved_in_library`, `End.reorder_off`.
- **Gate.** `LinkStore.reorder_passed` starts empty; nothing adds to it before R6. `not_sent` (iv) requires it for a `Reorder` or an `Arrange` that moves ("check first: the check now covers reordering").
- **Records and undo.**
  - `Recorded::Reordered` and `Restored`.
  - `Removed` gains `before` and `Removal { entry, position, track }`.
  - The inverses follow §8. `Removed`'s inverse is the in-place `Arrange` only with `UNDO_REMOVE_IN_PLACE`, which is `false` until R6. The tests reach the in-place path through `inverse_with`.
  - `left_after` covers every new pair.
  - `merge_reread` reads a `Restored`'s appended entries again.
  - `settle` answers `Unsettled::Ask`, and the entry stays. `step_music` gives `Stepped::Ask`, and the history DTO's `ask` carries it. `undo_edit` and `redo_edit` take an optional `confirmed`. The window side is R7.
- **The confirmed view.**
  - `Chain::through` covers every state; `Chain::then` / `join` keep every state of the newer chain.
  - `Parts::of` no longer takes the expected state: every record now carries its own state before, a `Removed` too.
- **The window's command:** `itunes_view_order(view_id, keys)`. `view_order` refuses unless the keys name every entry exactly once.
- **The Fake:** range moves, giving moved entries new ids; the faults *reversed*, *ignored*, *single*, *drops an entry* and *deletes a library track*, plus the existing swaps; index reads; every track with a file.
- **Opus review, round 1: CHANGES NEEDED.** Its one BLOCKING finding was B1, an order-only stop during an in-place Undo of a Remove:
  - **The bug:** `inserted` was replayed from the *plan*, so the Restored record pointed at another song, and Redo would remove it.
  - **The fix:** `inserted` now comes from the last read itself (stable copy matching of `before ++ appended` onto it). A test covers it: Music ignores the move, then Redo removes the right song alone.
  - **The NITs, done:**
    - The stop note says "Run Check Sending to Music, then Undo puts it back".
    - A failed journal write on that path is reported.
    - Step 5 says "wait" (and keeps the entry) while the view lags an Undo's playlist.
    - A history confirmation carries its entry's `seq`: `ConfirmedStep`, `AskDto.seq`.
    - The tests now cover a reorder with copies' ids swapping, a relaunch during a move, a refused move, and a timeout.
  - An ignored move records nothing to undo, since nothing changed.
- **Round 2: CHANGES NEEDED.**
  - **B2:** an Undo that Music refused or ignored, with nothing changed, ended Stopped with no record and was dropped from the history. `settle` now keeps `(Stopped, None)`, with a test.
  - **NITs, done:**
    - `ReadBack.off_plan: Option<OffPlan { OtherOrder, Ignored, Refused }>` replaces a flag and the second check in `send_events`.
    - An ignored or refused move counts as not done and adds no state, so the view's chain never has a repeated state.
    - The note for an ignored move says "did not reorder … nothing changed".
    - The fake uses the sender's `REFUSED` wording.
    - A refused move partway keeps what was done.
  - **Open for R6, before `UNDO_REMOVE_IN_PLACE` goes on (round 2's N1):** copies are matched in order, so the appended copy of a removed track always takes the *last* copy's place. Removing the first T of [x,T,y,z,T] and undoing in place restores the order, but a Redo then removes the second T: [x,T,y,z], not [x,y,z,T]. No song is lost; the order differs. The fix is to carry each `Removal.position` into the Arrange, so appended copies are matched to the places they came from, with the same tie-break in `recorded()`, plus a test with copies.
- **Round 3: GREENLIGHT.** Its NITs, done:
  - The doc for `EndOutcome::Stopped` now covers a sent move that changed nothing.
  - The progress count leaves such a move out.
  - `End.reorder_off` is applied again at start (`JournalState.reorder_off`, lifted by a passed canary), like `version_off`.
- **Left as the user's option** (round 3 named it as costing more than it protects): one refusal from Music, with nothing changed, takes the version off `reorder_passed`. That blocks every reorder and in-place Undo until the check runs again. A cheaper rule would stop only that edit and count repeated refusals.
- **The two decisions, settled by that review** (the user asked for them to be decided here):
  - (a) **Confirmed:** an order-only mismatch is a clean stop that withdraws `reorder_passed`, with no hold (§15's open default).
  - (b) **For range moves only:** when Music *answered* with an error (`music_sender::answered_with_error`, not a failed or timed-out send) and the read-back shows the playlist exactly as before, it is a clean stop that withdraws `reorder_passed` ("Music refused to reorder …, and nothing changed"). It is not counted as done. Timeouts stay kind (c). An Append or a Remove refused stays kind (c): one done later would be a loss with no record.

**Batch 4 (R6 + R7) as built:**
- **R6, the canary.**
  - `CanarySetup.second`. A setup from before it is asked for again (`needs_sandbox`); a setup again in the same folder keeps its "rbxport canary" playlist.
  - `propose_sandbox` takes the first two tracks by "rbxport sandbox". The confirmation names both.
  - The steps: Append A; Append B, B; wait (≤ 30 s, `wait_for_view`) until iTunesLibrary's read shows the adds, since a Reorder is planned from that read as a drag is; Reorder to …B₂, A, B₁ (one range move), checked to end in B, A, B; Remove the three; Rename and back.
  - A pass adds the version to `passed` and `reorder_passed`. Every wrong move fails the check in its §6 kind (tested for reversed, single, ignored, refused, a dropped entry and a library delete). An order-only or refused move is a clean stop: plain sends stay on for a version already passed, and reorder stays off until a check passes (this refines §10's "every send back to shadow", which still holds for a loss).
  - The playlist may hold only the two dummies. A failure after the adds leaves dummy entries, which the next check accepts.
- **R6, the in-place Undo of a Remove is on** (`UNDO_REMOVE_IN_PLACE = true`). It needs `reorder_passed` when it moves anything.
  - **N1 fixed.** `MusicEdit::Arrange.places` (each added track's place in `target`; `serde(default)`) and `music_reorder::permutation_placing` put each copy back where that copy was. `Progress.who` follows each entry through the events read back, so `Restored.inserted` names the copies put back; only a last read off the plan is matched by copies in order. Tested with and without Music swapping copies' ids: Redo removes the same copy.
  - **An Undo plans from what its edit left** (`Precondition::Tracks`), not from the view, which may lag its edit by seconds. S5's live read judges a playlist changed since (stale, and dropped). A drag still needs the view to be the one it was asked against ("The playlist changed in Music since it was shown. Try again.").
- **R7, the window.**
  - `useItunesEditing.reorder(viewId, keys)`: `itunesViewOrder`, then `send` of the `reorder` edit. The question above 10 moves is "Reorder" / "Cancel".
  - The gate is `reorderRefusal` (`lib/itunesEdit.ts`): on hold; not in Music's order (`trackNo` ascending, no search, no filter); Send edits off; songs not shown; another edit running. `TrackTable` gets `onReorder(order, viewId)` and `reorderBlocked`, said when a drag is let go within the list, with no drop line.
  - Undo and Redo: an `ask` is confirmed with "Undo"/"Redo" / "Cancel", then stepped again with `ConfirmedStep`. Asked again means Music changed: nothing ran.
- **Opus review, round 1: GREENLIGHT.** NITs done: a test for the drag refused against a view Music moved on from; the setup without a second track keeps its playlist; doc comments. **Left open:**
  - An in-place Undo stopped after its appends and before its moves leaves a record without `places`; a second ⌘Z matches those copies in order. No song is lost; copies of one track may swap places.
  - Leftover dummies from failed checks are never emptied.
  - The round-3 option, now dearer: one refusal withdraws `reorder_passed`, which also blocks every in-place Undo of a Remove that moves until the check runs again. Cheaper: stop only that edit and count repeats, or fall back to re-adding at the end.

**R4's must-have tests:**
- drags up, down, to the top, to the bottom, a block, a scattered selection, and copy 2 of a duplicate, each at its event bound;
- every fault in its §6 kind;
- an iPhone reorder between events gives a clean stop with the partial result recorded;
- a playlist with hidden entries, a sorted order and a no-op by track sequence are refused before Begin;
- 11 moves asks; 10 moves plus appends does not;
- shadow, with no boundary probes on `DependsOnEarlier` events;
- an empty `reorder_passed` gives check-first and sends nothing;
- `Ids::expected` on an index reference;
- the journal's plan;
- the view chain through intermediate states.

## 14. Rollout and the stage test

**Stage R-1, the sandbox, in the built app.**

Before:
- run one copy of rbxport;
- close Music's edit windows; make no phone edits;
- run `caffeinate -dimsu`;
- take a `real_music_backup` "before" set, and require `"outcome": "matched"`.

Setup, inside "rbxport sandbox":
- "reorder stage" with dummies 01–08 and 01 again (9 entries);
- "reorder big" with dummies 01–12 twice (24 entries).

Both are ticked through the folder, with Send edits on.

1. **Check Sending to Music…** passes. The journal has a `canary` line, and the playlist shows the B, A, B step.
2. **The first range move.** Drag row 3 below row 6. Expect 2 events read back as planned, the list in the new order within about 1 s, and Music showing the same order.
3. One song to the top (2 events); one to the bottom (1 event); a block of 3 rows up.
4. A scattered selection (rows 2, 5 and 7) dropped below row 8.
5. The second copy of 01 to the top. Only that copy moves.
6. ⌘Z through every step, then ⇧⌘Z, then ⌘Z back to the start. The order matches the setup.
7. **Remove from Playlist** of rows 2 and 6. ⌘Z puts both back in place, as one entry. ⇧⌘Z removes them again; ⌘Z once more.
8. **Ask first.** In "reorder big", select every other row from 2 to 22 and drag them to the top. It asks (more than 10 steps).
   - Cancel: nothing is sent.
   - Again with Reorder: progress shows. Press **Stop** halfway: a clean stop, then ⌘Z back to the start.
9. **Refusals.**
   - Sorted by a column, and with a search: the drag says why.
   - Send edits off for "reorder stage": it says why.
   - Optional: a playlist with a not-downloaded song is refused with the message.
10. **Quit Music** during step 8's run. Expect a clean stop, or a hold with I've Checked It.
11. After 2 minutes, the iPhone shows each final order.
12. **After.** Take the "after" set and run `music-backup-diff.mjs` (exit 0). Only the two sandbox playlists differ, and the library count is unchanged. In the journal, every reorder `Sent` line reads "as planned", and there is no `moved_in_library: false`.

**Stage R-2, everywhere Send is on.**
- Use one low-value real playlist first: a few drags, an Undo, an Undo of a Remove, the iPhone at 2 minutes.
- Then normal use.
- Review the journal after a few days: `checked_ms` for HOUSE-sized moves, the journal's size, any order-only stops.

## 15. Safeguards whose cost exceeds their benefit, and one open default

**Left out, because they cost more than they protect:**
- **A hold on an order-only mismatch.** Replaced by a clean stop and a canary re-check (§6).
- **A lean read-back.** There are only 1–3 events, so keep the full read.
- **Background retargeting and S13a.** A drag finishes in under a second.
- **`Send` inside the firewall's `Facts`.** It would duplicate the decision made at Begin.

**Kept, because they are cheap:**
- the lift-and-insert check;
- the boundary probes (6 reads);
- `in_library` on the range's ends (2 reads);
- the hold after a crash mid-reorder (one click).

**The hidden-entry refusal is the user's choice, not a safety need.** It covers `Reorder` only. If it becomes painful, the safe relaxation is to keep each hidden entry after the visible entry it follows.

**Open default, settled in batch 3's review:** an order-only mismatch withdraws reorder's canary pass without holding the playlist. Confirmed. A range move Music refused, with nothing changed, is handled the same way.
