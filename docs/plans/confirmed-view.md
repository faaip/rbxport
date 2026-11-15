# Item 4: the confirmed view (design, 2026-11-15)

An Opus design pass for item 4 of `responsive-itunes-tree.md` ("Proposal: just responsive", option (b)). The user approved building it in two stages: b1, display only, with one review round; then b2, the preconditions, with the full review loop. It reverses the earlier rule "pending is display only, never a precondition".

## 0. The idea and the invariant

- **The view.** `Confirmed` is the raw iTunesLibrary read plus an overlay. The overlay is made of chains of states that Music read back after rbxport's own sent events.
- **The rule for each part.** A part applies only while the raw read still shows a state in its chain before the last one (§3).
- **The safety argument for b2.** Everything from the overlay that a send depends on is one of two things:
  - **(a) In `expected`:** name, parent, entry count and order hash, folder children. S5 re-reads all of it live, with exact equality.
  - **(b) A policy set:** ticks and Send. These are the person's ticks expanded over the tree. A wrong parent there means a wrong `expected.parent`, and S5 refuses.

  So a wrong overlay can only cause a refusal, never a wrong event. Kinds (class, smart, genius) are read live by `read_facts` and the firewall.
- **The witnesses never see the overlay.** These are `Known.children`, `Known.entries`, the shrink detector, `counts` and the baselines, and the re-reads. `Confirmed` has no `Deref` to `MusicSnapshot`; its inner snapshot is reached only through `view()`, from an allowlist that a source test enforces.

## 1. The data model (`music_pending.rs`)

```rust
/// One part's states, oldest first: states[0] is the state before the first
/// edit, last() what Music confirmed last. len >= 2.
pub struct Chain<T> { states: Vec<T>, seen: usize }
enum Judged { Waiting(usize), Shown, Other }
// judge(raw): the smallest j >= seen with states[j] == raw: the last one is
//   Shown, an earlier one Waiting(j); none is Other.
// inert(raw): last == raw, so it applies nothing.
// then(before, after): extends when last == before, else starts over.
pub struct Shape { count: u64, order: String }            // what S5 compares
pub struct Rows { entries: Vec<(i64, u64)>, files: Vec<(u64, PathBuf)> }
pub struct Made { parent: Option<u64>, name: String, folder: bool }
pub struct Parts {
    made: Option<Made>,
    exists: Option<Chain<bool>>,         // Create [false, true]; its undo then(true, false)
    named: Option<Chain<String>>,        // compared after NFC
    parent: Option<Chain<Option<u64>>>,
    entries: Option<Chain<Shape>>,
    rows: Option<Rows>,                  // entries' last state: Music's read-back
}
pub struct Awaited { object: u64, label: String, at: Instant, process: Option<MusicProcess>, parts: Parts }
pub struct Pending { list: Vec<Awaited>, epoch: u64 }       // epoch bumps on every change
pub struct Confirmed { view: Arc<MusicSnapshot>, marks: BTreeMap<u64, Mark>, ghosts: Vec<MusicPlaylist> }
pub struct Mark { badge: Badge, resort: bool, renamed_from: Option<String> }
pub enum Badge { New, Renamed, Moved, Changed, Deleted }
```

- **A playlist.** Its ordered entries are `rows.entries`. Its count and order are the last `Shape`. Its name and parent are the last states of `named` and `parent`.
- **A folder.** Its identity is id, name, parent and kind. Its children are never stored: they follow from the children's own parents. So a Create in F, or a Move into F, changes F's `Expected::Folder.children` in `Confirmed` with nothing extra.

**Chaining** (`add`):
- Each part of the new record joins the existing record's part with `then`. Parts the new record lacks are kept.
- `label`, `at` and `process` become the newest.
- A record whose `exists` ends in false clears every other part.
- A Redo of an undone Create makes a new pid, with its own record. The old pid's record is inert and expires quietly.

**`Confirmed::of(raw, pending, now)`** is pure:
- Skip records past `WAIT_FOR`. Take the rest oldest first, so a folder placeholder comes before what is made in it.
- **When raw lacks the object** and `exists` waits with a last state of true: push a `MusicPlaylist` built from `made`, plus the last states of the other parts. Its parent must be None or already in the view; otherwise skip the record.
- **When raw lists it:** judge `named`, `parent` and `entries`.
  - Any Other: skip the whole record.
  - Apply the waiting parts that are not inert. A Move's destination must be in the view.
  - Its items become the rows' tracks, and `rows.files` are added only where the view has none for that track.
- **When `exists` ends in false and raw still lists it:** take the node out of the view and keep it as a ghost (Deleted, struck through).
- **When nothing applies:** the view is `Arc::clone(raw)`, with no copy.
- **Marks:** New, Renamed (with `from`), Moved, Changed, Deleted. `resort` is set for New, Renamed and Moved.

**Cloud-only entries: resolved.**
- `MusicPlaylist.items` from iTunesLibrary includes entries with no file, so `count + notDownloaded == items.len()`.
- S5 compares count and order hash exactly against Music's live entries. So a playlist whose iTunesLibrary list differs from Music's entries can never pass S5, and never gets an entries overlay.
- If iTunesLibrary later shows a different list for an overlaid playlist, that is Other: the overlay is dropped.
- Overlay rows are Music's own entries. A row with no file counts as not downloaded, so the sum always equals the entry count.

## 2. Each edit's read-back as a confirmed state

| Recorded | Part | Before | After |
|---|---|---|---|
| `Added { playlist, added, entries }` | entries, rows | `Shape` of `expected[0]`; it must equal `entries` minus the added tail, or no entries part (logged) | `Shape` of `entries`; rows = `entries` |
| `Removed { playlist, removed, entries }` | entries, rows | `Shape` of `expected[0]` | `Shape` of `entries` |
| `Renamed { id, from, to }` | named | `from` | `to` |
| `Moved { id, from, to }` | parent | `Some(from)` | `Some(to)` |
| `Created { id, parent, name, folder }` | made, exists | false | true |
| `Deleted` (the undo of a Create) | exists `then(true, false)`, others cleared | true | false |

- **What `Recorded` carries.** Added and Removed carry the full entries after the edit, as read back. A partial Stop carries the last read-back.
- **What it lacks, and where that comes from:**
  - Removed's before-state comes from `request.expected[0]`, available in `run_one`.
  - Track files are looked up (§4.3).
  - The Music process comes from `env.music().process()`.

## 3. Settling

`settle(pending, raw, now)` runs in `observe` under JUDGING, before LINK, as today:
- **Past `WAIT_FOR`:** dropped, with a warn line. An inert one gets only an info line.
- **Each part:**
  - Shown: the part is removed.
  - Waiting(j): `seen` = j.
  - Other: the whole object is dropped and logged.
- A record with no parts left is removed. The epoch bumps on any change.

Today's rule still holds: each part shows only while the raw read shows an exact earlier state of its chain.
- **An intermediate raw state** keeps the part waiting.
- **A raw read going backwards** (before `seen`) is Other.
- **A round trip** (A→B→A, or Append then its Undo) with the raw read still at A is inert. It applies nothing, has no badge and blocks nothing. It ends when the raw read shows B then A, or quietly at 2 minutes. This guards against a later raw read showing B as if it were true.

## 4. b1: the view, display only (one review round)

### 4.1 `music_pending.rs`
- The types in §1, plus `Awaited::of`, `add`, `settle` and `Confirmed::of`.
- `Confirmed` has `pub(crate)` accessors `view()`, `marks()` and `ghosts()`.
- **The refusals are unchanged in b1.** Chains only grow past two states in unit tests.

### 4.2 `music_link.rs::app`
- `PENDING: Mutex<Pending>`.
- `overlay(now)` prunes expired records and clones the list.
- **`run_one`.** After `merge_kept`:
  1. Outside PENDING, compute the files for rows the raw read lacks, and the Music process.
  2. Under PENDING, `add`.
  3. Then `settle` against `latest()`, and emit `itunes:changed`.
- **`pending_dto`** is built from the parts, so `ItunesStatus` is unchanged. Inert records are skipped.
- **`forget`** clears PENDING: it holds paths.

### 4.3 `itunes_link.rs`
- **The cache.** `CONFIRMED`, a leaf lock, is keyed by (raw generation, epoch) and has its own view generation. The drop index keeps the raw generation.
- **`library_dto(confirmed, raw, generation)`:**
  - nodes come from the view, plus ghosts;
  - `expected` (b1) comes from the raw read, with None for marked nodes and ghosts;
  - `top` comes from the raw read;
  - new fields: `waiting: { badge, tip }` and `resort`.
- **`open_view`** uses the view. A view built from a marked node is flagged; in b1, `itunes_view_entries` refuses it with the wait message.
- **Appended tracks the raw read has no file for.** `RECENT_FILES` holds the track → path pairs that the last drops matched. It is bounded and cleared by `forget`. `files_for` looks in order:
  1. the raw read's files;
  2. `RECENT_FILES`;
  3. a look into the drop index already held, never a build.

  A track still unresolved counts as not downloaded until the raw read shows it.

### 4.4 The lock order in b1
- `confirmed()` takes SNAPSHOT, then PENDING, then CONFIRMED, each released before the next. It is never called under READING, SNAPSHOT, JUDGING, LINK or PENDING, and never from `observe`.
- `run_one` holds EDITING, then takes LINK (the merge) and releases it, then the file leaves, then PENDING.

### 4.5 The frontend
- `MusicNode.waiting?` and `resort?`.
- `withPending` is deleted. `musicOrder(nodes)` sorts the `resort` nodes into place.
- `itunesNodes` takes badges from `node.waiting`.
- `useItunesEditing` is unchanged in b1: marked nodes carry `expected: null`, which `send` already refuses.

### 4.6 Sorting (frontend; Rust has no ICU)
- **The order:** folders, then smart playlists, then plain playlists. Within each kind, `Intl.Collator("en", { numeric: true, sensitivity: "base" })`.
- **Where a node goes:** each `resort` node goes before the first remaining sibling it sorts before, so after any equal names. Subtrees move with their root, and nodes without the flag keep Music's order.
- **The evidence:** this matches all 18 sibling groups of the user's library (`responsive-itunes-tree.md`, "Item 4 b1 groundwork").

### 4.7 Tests for b1
- **`Chain`:** judging Waiting, Shown and Other with `seen`; a raw read going backwards; a round trip that is inert and expires quietly.
- **`add` and `Awaited::of`:** `add` extends or replaces; `Awaited::of` for each `Recorded`.
- **`Confirmed::of`:**
  - a placeholder;
  - a playlist inside a folder placeholder;
  - a parent missing from the view;
  - parts applied only at a chain state;
  - ghosts;
  - `count + notDownloaded == entries`;
  - the raw `Arc` shared when nothing applies.
- **`settle`:** Other drops the whole object.
- **`library_dto`:** marked nodes have `expected` None, and the rest equal the raw read.
- **The open view of an overlaid playlist:** positions count cloud-only entries, and a track found through `RECENT_FILES` gets a row.
- **A source test:** no `Deref` for `Confirmed`, and `view()` used only from the allowlist.
- **vitest, `musicOrder`:**
  - kinds first;
  - "Vol. 9" before "Vol. 10";
  - case and accents ignored;
  - "æ" as "ae";
  - punctuation before digits;
  - an equal name goes after;
  - a moved subtree keeps its depth;
  - unflagged siblings keep their order.

## 5. b2: preconditions (full review loop)

### 5.1 The call sites

| Call site | Uses |
|---|---|
| `run`: names, `link.ticked` for `check_target` and `Known.ticked` | `Confirmed` |
| `check_target(edit, expected, &Confirmed, &ticked)` | `Confirmed` |
| `not_sent`: `link.sending(..)` | `Confirmed` |
| `Recorded::inverse(&Confirmed)`, `label_now` | `Confirmed` |
| `library_dto` expected and top, `ItunesView.expected`, the drop's `held` | `Confirmed` |
| `known_for`: children, entries, reads | **raw** (only ticked from `Confirmed`) |
| `read_facts` witnesses: the two-read folder count, Delete emptiness | **raw** |
| `compare` (S5) | the live read only, unchanged |
| `shrink_alerts`, `judge_read`, `counts_of`, `baseline_alerts`, `lost`, `app::ticked` | **raw** |
| `reread_pass`, `read_entries`, `reread_due` | **raw** |
| `Recorded::not_shown_yet` | **raw** |
| The canary | **raw**: it waits for iTunesLibrary itself |

`Env` gains `confirmed()`: `RealEnv::open` takes it before LINK, and the Fake builds it from its own pending list.

### 5.2 S5 against the window's `expected`
- `compare` is unchanged and exact.
- **When to drop.** When a compare fails, the same live read is compared with `Expected::of(confirmed.view(), id)`. The overlay is dropped only if that also fails. Otherwise the window was stale: the edit is refused and the overlay kept.
- **The window waits.** After an edit that changed Music, it waits for the refreshed library before it lets go of `running`, so its next `expected` is the new view.

### 5.3 Refusals in `music_pending`
- **Edits:** the refusal is dropped for Append, Remove, Rename, Move and Create. It is kept for DeletePlaylist and DeleteFolder, against records that are not inert.
- **Steps:** the refusal is dropped for Added, Removed, Renamed, Moved and Deleted.
  - **Created, a playlist:** waits only while the raw read lists it with entries that differ from the confirmed ones (see Q1 for while it isn't listed at all).
  - **Created, a folder:** waits while the raw read lacks the folder, or while something not inert waits inside it. The "beside" wait is dropped (Q2).
- **`Changed::place`** is dead and removed.
- **The forced read before an Undo** is skipped when every object the inverse reads has a confirmed record.

### 5.4 Where the overlay is dropped

| Event | Where | What |
|---|---|---|
| S5 mismatch against `Confirmed` | `run_one` | those objects |
| A continuity stop, or Indeterminate | `run_one` | the touched objects |
| A hold | `overlay()` prune; `observe` after `judge_read`; `merge_kept` | the held ids |
| A suspension | same | everything |
| Music relaunched or closed | `overlay()`, against `Awaited.process` | records from another process |
| Other | `settle` | that object |
| 2 min | `overlay()`, `settle` | that object |
| Restart | memory only | everything |
| Section off | `forget()` | everything, plus CONFIRMED and RECENT_FILES |

The overlay is pruned physically, not masked, so clearing a hold never brings it back.

### 5.5 The lock order
- **`confirmed()`:** read the Music process before taking any lock; then SNAPSHOT, released; then LINK, then PENDING under it, both released; then CONFIRMED.
- **`RealEnv::open`:** EDITING, then `confirmed()`, then LINK.
- **`observe`:** JUDGING, then PENDING (settle), released; then LINK (`judge_read`), then pruning PENDING under LINK.
- **The rule:** nothing takes READING, SNAPSHOT or JUDGING while holding LINK, PENDING or CONFIRMED.

### 5.6 S13 and the shrink detector
- **No queue.** Edits run at once, one at a time, each checked by S5. Nothing waits and retries.
- **`EXPECTED` merges batches.** Otherwise there is a false sent-edit hold: Append 0→25, then 25→50, with the raw read still at 0.
  - `Expectation` gains `low` and `high`.
  - When an open expectation's `after` equals the new `before`, they merge.
  - Closing: n == `after`, or `after > before && n > high`.
  - Tolerated: `low ≤ n ≤ high`.
  - An alert: `n < low` and `shrank(after, n)`.
  - A single edit behaves exactly as today, and the detector is still fed only by read-backs.

### 5.7 Tests for b2 (the Fake)
1. A drag into a just-made playlist; several batches; repeated Removes; Rename twice; ⌘Z, ⇧⌘Z, ⌘Z. All with no raw read, each sending exactly the events meant.
2. An iPhone edit during the lag: refused as stale, the overlay dropped, nothing sent. A stale window with a correct overlay keeps the overlay.
3. A raw read at an intermediate state, for A→B→C and for Append batches, with no shrink alert. A raw read going backwards: Other.
4. A restart mid-lag: no overlay, S5 refuses, nothing is sent.
5. A hold mid-chain drops that playlist's overlay. A sent-edit hold drops it all, and I've Checked It brings nothing back.
6. A Music relaunch drops the overlay.
7. The one delete: ⌘Z of a just-made playlist sends only the empty delete of `link.created`. With the raw read listing stale entries, it waits. A folder's undo waits until the raw read lists the folder.
8. A placeholder whose folder was deleted on the iPhone is not drawn, and an edit to it is refused as stale.
9. The shrink detector gives the same alerts with and without an overlay.
10. The source and type test.

### 5.8 Recording the reversal
- `responsive-itunes-tree.md`: this supersedes its "Safety rules" bullets.
- `music-app-live-link.md` §9.1, "Wait for Music".
- The header of `music_pending.rs`.

## 6. Risks
- **The firewall's tick list comes from `Confirmed`.** S5 catches a wrong parent, but this needs explicit review.
- **A witness given the overlay by mistake.** Guarded by the type, the `view()` allowlist and the source test.
- **The `EXPECTED` merge changes a must-keep safeguard's inputs.** It is identical for single edits. Full review loop.
- **Music crashing before it writes its library.** Covered by the relaunch drop and the 2-minute Append alert. Every later edit is checked live.
- **A stale window.** Handled by waiting for the refreshed library, and by the refined drop rule.
- **The cost of the view.** Cached by (raw generation, epoch), with no copy when nothing applies. Measure it in stage 1.
- **Safeguards whose cost exceeds their benefit in b2**, all dropped:
  - the "beside" wait;
  - the forced read before Undo for overlaid objects;
  - `Changed::place`;
  - the b1 `ItunesView` refusal;
  - most `music_pending` refusals.

  DeleteFolder's two-read count is kept, though it costs about 8 s on ⌘Z of New Folder.

## 7. Questions for the user (b2)
1. **⌘Z of a just-made playlist before iTunesLibrary lists it.** It would go ahead on Music's live empty count (read twice), the firewall's empty-only rule, the `link.created` record and the exact read-back, without iTunesLibrary as a second witness. Recommended: yes. A folder keeps waiting.
2. **The "beside" wait on undoing a folder's Create.** Drop it?
3. **The deferred "late" warning with Reload.** Build it in b2? An overlay that expires now visibly puts the old state back.

## b1 as built (2026-11-15)

/simplify ran, then one Opus round: GREENLIGHT, with NITs fixed.

- **As designed.**
  - `music_pending.rs` holds `Chain`, `Parts`, `Awaited`, `settle` and `Confirmed::of`.
  - `itunes_link::confirmed()` caches the view by (raw generation, epoch), and `library_dto` and `open_view` draw from it.
  - Every `expected` comes from the raw read, and a marked node has none. A list drawn as waiting refuses Remove with the wait message.
  - `withPending` is gone. `musicOrder` places new, renamed and moved nodes, and the window draws badges from `node.waiting`.
- **Different from the design.**
  - **A deleted node still listed stays in the view,** marked Deleted. There are no ghosts; b2 takes it out of what an edit is checked against.
  - **No `Awaited.process` yet** (b2).
  - **An Append's state before is told from its own read-back** (its entries without those just added), not from `expected[0]`. A Remove's is from `expected[0]`, trusted only when its count adds up.
  - **An edit whose state before can't be told draws nothing,** where the old code kept a count part.
- **Fixed after the review.**
  - An undone Create that is shown goes quietly.
  - Expired records are pruned before a new one is added.
  - Nothing is added after the section is turned off.
  - The window says "Wait a moment…" for a node drawn as waiting.
  - A source test keeps `Confirmed` to the drawing code.
- **Open, for b2.**
  - Skip inert records in `pending_dto`, with an info line at their expiry.
  - The `ItunesView` refusal goes once `expected` comes from the view.
  - Choose Playlists gets the unsorted library: harmless.
  - Tests still to add: an open view of an overlaid playlist (positions, a row from `RECENT_FILES`), and `count + notDownloaded` for a row with no known file.

## The user's answers for b2 (2026-11-15)

1. **⌘Z of a just-made playlist goes ahead at once,** before iTunesLibrary lists it. It keeps Music's live empty count (read twice), the firewall's empty-only rule, `link.created` and the exact read-back. A folder's undo keeps waiting for what is in it.
2. **The "beside" wait on undoing a folder's Create is dropped.** It still waits for anything waiting inside the folder.
3. **b2 adds the "late" warning with Reload.** When Music's library still hasn't shown a confirmed edit after 2 minutes, a line in the iTunes bar says so, with Reload.

## b2 as built (2026-11-15)

/simplify ran, then the full Opus loop: CHANGES NEEDED, then GREENLIGHT in round 2.

- **What edits are checked against.** `run` builds `Confirmed::of(raw, env.pending())`. Names, ticks, `check_target` and the send decision use the view.
  - `known_for` (delete emptiness, the folder's two-read count) uses the raw read.
  - Undo and Redo are built from the view (`Recorded::inverse`), while `not_shown_yet` stays raw.
  - The tree, the open list and the drop's held set come from the view.
  - A node waiting to be deleted has no `expected` (`Mark::leaving`).
- **What still waits.**
  - A delete (window deletes stay shadow-only).
  - Undo of a folder's Create, for the folder itself and what waits inside it, not beside it.
  - Undo of a playlist's Create, only while the raw read lists it with entries.
  - Everything else goes ahead at once.
- **When the view is let go** (`music_pending::forget` and `prune`):
  - a "music state" refusal where the window's `expected` was the view itself;
  - an Indeterminate end, or a stop not made by the person;
  - a hold or a suspension;
  - a record from another Music process, or one without a process;
  - a read showing something else;
  - 2 minutes;
  - the section turned off, or a restart.
- **The late warning.** `LATE` is kept for 10 minutes and shown in `LinkDto.late`, with Reload and OK (`itunes_clear_late`). A timer (`warn_when_late`) makes it show on time.
- **The shrink detector merges.** `Expectation` gains `low`, `high` and `from`. `expect()` joins each event of an edit, and a next batch, into one expectation, so a raw read still at the start of the first batch isn't a cut. A single edit behaves as before, and the detector is still fed only read-backs.
- **The window.** After an edit that changed Music, it waits for the tree as confirmed (`readNow`) before taking the next. Waiting nodes are editable, except those waiting to be deleted.
- **Different from the design.**
  - No ghosts: a node waiting to be deleted stays in the view, with no `expected`.
  - `Confirmed::of` is built once per edit, not shared with the window's cached view.
  - `Changed::place` is kept (P4b-2b); a wrong view in that case is let go by the rule above.
- **Open NITs.**
  - A merged round trip (Append then its Undo) can close early, at the count the library lags at.
  - `e.from == new.before` could, contrived, join an unrelated edit.
  - Tests still to add: a hold mid-chain through `overlay()`, and the detector's parity with and without a view.
