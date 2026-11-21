# Music playlists to USB sticks: build plan

The decisions are in `music-to-usb-decisions.md` (interview, 2026-11-15). This
plan builds them. It is R12 of `music-app-live-link.md` ("a ticked playlist can
be exported straight to USB") and settles §9.14 there (the XML route next to
the live link). It also uses §8a item 22 (USB export identity) and §8b R9
(import on use).

## 1. What is decided

- **Music playlists are sync sources.** The Sync manager shows them in their
  own group, beside the rekordbox playlists. Each stick remembers which ones it
  gets. Every sync reads them fresh from Music. They are not imported into
  rekordbox as playlists.
- **One list.** The group offers only what Choose Playlists ticks. Which stick
  gets which playlist is stored on the stick, as for rekordbox playlists.
- **On the stick** they go in a folder named **iTunes**, in Music's tree order
  (a ticked Music folder keeps its folders under it). They have their own
  identity there, so a Music "HOUSE" never takes over the stick's rekordbox
  "HOUSE".
- **Songs not in the Collection** are added and analysed before the export, and
  the sync screen says how many first (import on use, §8b R9).
- **Songs not downloaded, or cloud-only**, are listed and left out. rbxport
  never starts a download.
- **A big drop asks.** When a Music playlist has more than max(20, 10 %) fewer
  songs than the stick got at its last sync, or rbxport holds it after a
  shrink, the sync asks about that playlist: *Sync Anyway* / *Keep the Stick's
  Version*. A playlist that grew syncs without a question.
- **Unticked or gone from Music:** like rekordbox's Sync Manager, it comes off
  the stick on the next sync. Its songs stay on the stick in no playlist
  unless "Delete music not in any playlist" is on, for a rekordbox playlist
  as for a Music one (changed after U2–U4 by the user's decision: the
  option now means what it says). Gone from Music asks first (§6).
- **No "iTunes" folder** (the user's decision after U2–U4): Music's folders
  and playlists sit at the stick's top, after the library's, in Music's
  order. A stick an earlier build wrote with the folder has them moved up
  and the folder taken off at its next sync with picks (no migration: only
  the user's test stick has one).
- **The last sync's playlists are ticked** when the Sync manager opens
  (kept on the Mac): rekordbox's and Music's, with no stick, a new one or
  any other. A ticked stick still adds its own recorded playlists; the
  memory never unticks one.
- **The XML route on the Mac** leaves the Sync manager and becomes File ›
  Import › iTunes Library XML…. On Windows it stays where it is: the live link
  is Mac-only (`ITUNES_AVAILABLE`, `src/lib/itunes.ts`).
- **Nothing in Music changes.** A sync never sends an Apple Event that writes.

## 2. The hard rules

1. **No write to Music from the sync path.** The Music side of a sync reads
   iTunesLibrary's snapshot (`itunes_link::latest`, after a fresh read) and
   nothing else. `music_export` and the sync commands never reach
   `music_sender`, `music_link::run` or anything firewall-gated. Two tests:
   the Fake Music sees no change event across a sync, and a structural test
   fails if `music_export.rs` or the sync commands name `music_sender`,
   `music_link::run` or `send_change`. (The fresh read may write the link
   store, as every read does: a shrink hold. That is rbxport's own state.)
2. **Only the stick and the Collection change.** The stick is written by the
   existing exporter. The Collection only gains tracks through the existing
   import path, under its guards.
3. **A drop never empties a stick silently** (§6).
4. **A Music playlist never matches a rekordbox playlist on the stick**, by
   name or by id (§5).
5. **A Music playlist comes off a stick only for one of two reasons:** the
   person unticked it (for that stick in the Sync manager, or in Choose
   Playlists), or a successful fresh read shows it gone from Music (asked
   first when more than one goes at once: §6). Anything else that leaves it
   out of the picks (the link off or not yet loaded, Windows, a failed read,
   *Keep the Stick's Version*) keeps it as the stick has it, still rbxport's
   (§5, "kept").
6. **Absence never deletes.** The backend's per-stick Music instruction is
   explicit (§5, "The per-stick instruction"): a request without one keeps
   every Music node on the stick.

## 3. Reading a Music playlist for export (backend, read-only)

**`music_export::plan(snapshot, picks, collection)`** (and `plan_in` with the library), a new pure module
(`src-tauri/src/music_export.rs`). `picks` are Music persistent IDs
(playlists, and folders standing for everything under them), deduped: a
playlist picked itself and through a ticked folder is planned once. For each
playlist, in Music's tree order:

- **entries:** its items in Music's order. A track with a local file is
  *shown*. A track with no file (`snapshot.files` is `None`, or missing) is
  *not downloaded*: listed, left out. (These are the entries the window
  calls hidden: cloud-only, DRM, not downloaded. The snapshot has no titles,
  so U1 lists them by persistent ID; U4 reads their titles to show them.)
- **matched:** each shown file mapped to a Collection track the way the
  iTunes view does it, `Library::row_for_path` on the path key
  (`crates/rbl-index/src/folder.rs`): case and Unicode composition fold,
  every other character counts (the key once dropped punctuation and
  symbols, and the first real sync matched 14 songs to dead twins such as
  `_Track 5.mp3`, and `⑉` to `⑆`). There is no `rb_file_id` fallback:
  a song the Collection holds at another path (a Music Media copy beside a
  `~/DJ` copy) is not matched and is added as a second Collection track. The
  add question (§4) lists the paths, so the person sees it. Copies stay
  copies: one Collection track can be at several places.
- **to add:** shown files with no Collection track.
- **folders:** each picked folder, and the folders between a picked playlist
  and the picked root, so the stick keeps the shape.

A smart Music playlist exports like a plain one (it is read, never edited).

**Freshness.** The sync reads Music again first (`itunes_link`'s refresh)
and plans from that read. iTunesLibrary reads without Music running; what
fails is the framework read, the permission, or the iTunes section being off
(`refresh_now` does nothing then, `itunes_link.rs:326`). In every one of
those cases the Music playlists on each stick are **kept** (§5) and the
rekordbox side syncs, with one note: "Music's playlists couldn't be read, so
the stick keeps them as they were." iTunesLibrary may lag an edit made a
moment ago; the sync screen says "as of Music's last save".

## 4. Adding songs to the Collection (import on use)

- **The estimate** (`estimate_sync`) gains the Music picks and answers,
  beside its sizes, `toAdd` (the paths), `notDownloaded` (per playlist) and
  `drops` (§6), per stick.
- **Songs of playlists kept on a stick are not added** for it (a song only
  kept playlists name is left out of `toAdd`).
- **The space check uses the estimate after the answers** (the first one,
  with none, sizes every drop as kept).
- **When `toAdd` is not empty,** SYNC asks first: "12 songs from Music will
  be added to your Collection and analysed before syncing." with the paths
  under *Show*. *Add and Sync* / *Sync Without Them* / *Cancel*.
- **An awaited step,** new: `syncImport(paths)` in the window runs the
  existing import (the Import To Collection backend calls, in the same
  slices, under the same status-bar job), then analysis of exactly those
  tracks, whatever the auto-analysis setting. It resolves to *stopped* or
  *done*; a track that failed to import or analyse is not a stop. Then
  `reloadLibrary`, then the estimate again (§6's order), then the sync.
- **After the import, the re-plan never asks to add again:** a file still
  without a Collection track (the import skipped it) is left out of its
  playlist and listed in the result. A track that failed analysis goes on
  the stick unanalysed, and is listed.
- **Stop** during the import or the analysis: nothing is synced. What was
  imported stays in the Collection (as Import To Collection does today).
- **Library Protection on:** adding is refused with its usual message. The
  question then offers *Sync Without Them* / *Cancel*. *Sync Without Them*
  syncs those playlists without the songs, and the result lists them. (The
  Sync manager already refuses SYNC while rekordbox is open,
  `SyncManager.tsx:698`, so that case never reaches here.)

## 5. Writing the stick

**Identity.**
- A new id range for Music nodes in the exporter, `MUSIC_ID_BASE = 1 << 62`,
  below `DEVICE_PLAYLIST_ID_BASE` (`reconcile.rs:12`). A Music playlist or
  folder gets `SourcePlaylist.id = MUSIC_ID_BASE + n`, `n` assigned each
  export in tree order. Kept Music nodes number after the selection's
  highest, in `retained_id` (`reconcile.rs:508`), whose fallback today
  would give them `DEVICE_PLAYLIST_ID_BASE + device`, the stick's-own shape. The iTunes folder is `MUSIC_ID_BASE + 0`. `parent_id`
  links within the range, so a Music folder can be a parent
  (`playlist_ids`' "Missing parent folder" check holds).
- One helper decides the namespace: `is_library_id(id) = id != 0 && id <
  MUSIC_ID_BASE`. Every place that today reads a library playlist as
  `id != 0 && id < DEVICE_PLAYLIST_ID_BASE` uses it: the sync record's
  `ticked` and `tree` (`lib.rs:2087`, `lib.rs:1205`), `device_additions`
  (`reconcile.rs:187`, `:239`), the old-manifest match (`:438`) and
  `identities` (`:505`). So rekordbox's playlists3.sync never names a Music
  node, and `playlist_ids` matches a Music node only by its `music` pid.
- `SourcePlaylist` gains `music: Option<u64>` (the pid; `Some(0)` for the
  iTunes folder), and `ManifestPlaylist` gains the same `music` and
  `music_count: Option<u32>`: for a node written from Music, the plan's
  shown count (local-file entries, the measure §6 compares, whatever was
  left out after *Sync Without Them* or a failed import);
  for a kept node, the previous manifest's `music_count`, copied with its
  `music` pid by `export_id` in the retained path (`retain_device_only`
  rebuilds it from the stick's rows, which may hold songs a CDJ added), so
  the next sync asks again. `library_id` stays 0. The `n` of
  `MUSIC_ID_BASE + n` is not stored: it is assigned each export, in tree
  order, and only the pid identifies a Music node across syncs (the
  export_id carries over by pid in `playlist_ids`). Older manifests read as
  no Music playlists.
- **Every place that identifies a stick's playlist learns the pid**, not
  only `playlist_ids`:
  - `identify_playlists` (`reconcile.rs:430-445`) matches a Music node to
    the stick's by `music` pid, with the same "still there, same kind"
    check against `before`, and sets its `device_id`. So the stick's iTunes
    folder is the selection's, never kept a second time.
  - `reconcile::all` (`reconcile.rs:858-882`, used by adding files in place,
    `lib.rs:993`, and the format conversion, `lib.rs:2405`) rebuilds Music
    nodes from the manifest's `music` pid: id `MUSIC_ID_BASE + n` in tree
    order, `parent_id` within the range, `music` carried. So neither path
    flattens the iTunes folder or loses the pids.

**Kept, still rbxport's.** `kept_owned` (`reconcile.rs:494`) keys by owner,
`Library(id)` or `Music(pid)`, instead of library id alone. A Music playlist
is kept owned when:
- the export keeps unlisted playlists (Export Playlist, Export Track), as a
  library playlist is today; or
- its pid is in the stick's `keep` list (new, per stick): the drop question's
  *Keep the Stick's Version*, or Music not readable (§3), or a Music
  playlist the window can't show (the link off, Windows).

A kept Music playlist keeps its tracks, its `music` pid and its
`music_count`, so it is never mistaken for the stick's own (`device_only`)
playlist, and a later SYNC can still take it off or update it. **Its
ancestor folders are kept the same way**, as `Music(pid)` (the iTunes folder
as `Music(0)`), never `device_only`, and a folder the selection also holds is
the selection's (matched by pid in `identify_playlists`), not a second copy.
The test: HOUSE kept after a drop while Disco syncs in the same folder.

**The per-stick instruction.** Each destination of `sync_devices` carries
`music: MusicOnStick`:
- `Picks { answers: Vec<Answer> }`: the window could show Music (link on
  and loaded). Each `Answer` is `{ pid, choice: Keep | SyncAnyway | Remove,
  after: u32 }`: what the person chose for that playlist on that stick, and
  Music's count the question showed (0 for a gone one). `for_stick` first
  **takes each kept pid out of the selection** (a kept pid is usually also a
  pick: only ticked playlists are asked about):
  - its playlist row, and **every track only kept playlists name**, with
    each remaining `track_indices` renumbered (they are positions in
    `tracks`), so no song of Music's version is written or recorded as
    `loose`;
  - its ancestor folders stay as the selection has them, picked or there
    for shape; a folder left with only kept children is still matched by
    pid, and with every Music node kept the ancestor walk keeps the stick's
    iTunes folder as `Music(0)`.

  The stick then holds the remaining picks plus the kept nodes, and every
  other Music node of its manifest comes off.
- `KeepAll`: the window couldn't show Music (link off or not loaded,
  Windows), or the backend's fresh read failed (§3). Every Music node of the
  manifest is kept.
- Missing in the request: `KeepAll`. Absence never deletes.

The Music picks are shared by every stick, as the rekordbox ticks are
(`sync_devices` takes one `playlists` list); only the instruction is per
stick.

**The selection per stick.** `sync_devices` still builds the shared
selection once (each track read once). Each stick's instruction is applied
in `for_stick`, which is already per stick, **before** its early returns
(`commands.rs:2085`, `:2093`: cleanup on, or no loose tracks), so it is never
skipped. `for_stick_inspected` no longer rebuilds the selection from
playlist ids when it adds the stick's loose tracks: it extends the selection
with those tracks, so the Music playlists survive (today they would be
dropped).

**What comes off.** A SYNC makes the stick hold exactly the ticked set plus
its `keep` list (`keep_unlisted = false`, as today). A Music playlist the
person unticked, or one gone that they chose to remove, comes off. Its song
files stay in no playlist (`ExportOptions::keep_tracks`, every track the
stick holds carried as it has it) unless "Delete music not in any playlist"
is on, for rekordbox playlists alike (§1).

**Where Music's go:** at the stick's root, after the library's playlists
(Music nodes sort after the tree); the stick's own playlists (made on a
player) follow them, as `retain_device_only` appends them. A kept Music
playlist moves to the end of its folder, as a kept library playlist does
under a SYNC (`keep_stick_order` runs only with `keep_unlisted`). Same names
side by side are fine: identity is the pid. The "iTunes" folder that
b1f154f9 (unreleased) wrote has no migration: a sync with picks takes it
off as an unticked Music node; only the user's test stick has one.

**Songs added on the stick to a Music playlist** (on a CDJ): the playlist
is rewritten from Music, so they come off it. `device_additions` skips Music
nodes, so the listing is its own diff: the stick's current entries of each
Music playlist against its manifest entries. The result lists them ("2
songs added on the stick to HOUSE were left out: add them in Music"). Their
files stay unless cleanup is on, as for any track no playlist names.

**Another library's stick** has no manifest of ours: its Music playlists
are new, as its rekordbox playlists are. A stick rekordbox synced on top
shows the iTunes folder as the stick's playlists, and rbxport's next sync
finds them by its manifest.

## 6. A big drop

- **The rule** is `music_link`'s `shrank(before, after)` (more than max(20,
  10 %) fewer, or more than half of 4 or more: the second clause asks more
  often for small playlists, which is the safe side). `before` is the
  manifest's `music_count` for that playlist on that stick, `after` the
  plan's shown entries: both count local-file entries, so songs Music's
  Optimize Storage evicted ask too. A playlist rbxport holds after a shrink
  alert (`LinkStore.holds` with `shrink`) asks too, whatever the counts.
- **The question,** per playlist and per stick, before anything is written:
  "HOUSE: Music shows 3 of 64 songs. This can happen while iCloud is
  syncing." *Sync Anyway* / *Keep the Stick's Version* (default).
- **Keep the Stick's Version** puts the pid in that stick's `keep` list (§5):
  its entries, files and `music_count` stay, so the next sync asks again
  until Music recovers or the person chooses *Sync Anyway*.
- **No question** when a playlist grew, or is new to the stick.
- **Gone from Music** asks, one playlist or many (changed after U2–U4 by the
  user's decision: iCloud can drop one playlist, or re-create it under a new
  persistent ID, as easily as several): "Disco is gone from Music."
  *Remove from the Stick* / *Keep on the Stick* (default), the kept ones in
  `keep`. Remove stands while it is still gone; Keep asks again next sync.
- **One answer for all.** The questions come together in one sheet, one row
  per playlist and stick, with *Same for all*.
- **The facts the checks need** travel with the selection:
  `ExportSelection.music_read: { pids, shown }`, every pid the fresh read
  holds and each pick's shown count. "Gone" is a manifest pid not in `pids`,
  never "not in the picks" (an unticked playlist is not gone).
- **The sync's own read is judged too.** In `for_stick`, before its early
  returns, the drop rule, the hold check and the more-than-one-gone check
  run on the sync's one fresh read against that stick's manifest (pure
  comparisons; no second read per stick). A drop or a gone playlist is
  answered when an `Answer` names its pid and Music's count is not below the
  answer's `after`; then the answer stands (*Sync Anyway* writes Music's,
  *Remove* takes it off). Anything else (no answer, or a further drop since
  it) is kept as the stick has it, and the result says "Music changed while
  syncing: HOUSE was kept as it was." Exactly **one** gone playlist with no
  answer comes off (decision 3); more than one unanswered are kept. *Remove*
  stands only while the playlist is still gone. The order: these checks
  first, then what they keep joins the answered *Keep* pids, then the
  take-out.
- **Order.** The drop and gone questions come first, from the first
  estimate. Then the add question (§4). After the import, the re-plan keeps
  the answers given, and asks only about a drop or a gone playlist it did
  not ask about.
- There is no whole-link pause in the code, so none is used here.

## 7. The window

**Sync manager (`src/views/sync/SyncManager.tsx`):**
- **Sources column** gets two groups: *rekordbox* (today's tree) and
  *iTunes (Music)*, fed by `useItunes`'s ticked nodes (not by the XML
  `ItunesLibrary`). Its rows show "64 songs · 12 not downloaded". Tick-only:
  no rename, no drag, no Send marks.
  - Link off, or no playlist ticked: one row, "Show your Music playlists
    here: Choose Playlists…", which opens the existing sheet.
- **The picks decide deletions on the stick**, so the window sends each
  stick's instruction (§5): `Picks { keep }` only when the link is on and
  its library loaded, else `KeepAll`. With `Picks`, a pid unticked in the
  Sync manager or in Choose Playlists, or gone from Music, is not in the
  picks and comes off (after §6's questions).
- **`device_sync_state`** reports a stick's Music playlists in their own
  field (`music: [{ pid, name }]`), not as `libraryId: "0"` rows, so
  `restoreSelection` ticks them by pid.
- **The XML column** is hidden on the Mac. On Windows it is as today.
  File › Import › iTunes Library XML… keeps the one-off import on both
  (`importXmlFromMenu("itunes")` exists).
- **Labels:** the XML column's button "Import to Collection" (Windows); the
  device button "Sync to USB"; the middle column's heading "rekordbox".
- **Footer, when an iTunes playlist is ticked:** "Reads from Music (as of
  its last save). Only this stick and your Collection change. Nothing in
  Music is changed."
- **After a sync,** per Music playlist: "HOUSE: 61 songs on the stick, 3 left
  out (not downloaded) [Show]".
- **"Delete music not in any playlist"** decides whether an unticked
  playlist's songs stay on the stick.
- **Songs that can't be added** (Library Protection, test mode, rekordbox
  running, which stops the sync before it): the add sheet says why before it
  opens and offers only *Sync Without Them* (`LibrarySummary.testMode`).
- **A note once on the Mac,** the first time the Sync manager opens after
  this ships: "iTunes playlists now come straight from Music. Tick them here
  and they stay up to date on every sync. To import a Library.xml once, use
  File › Import › iTunes Library XML."

**The iTunes tree's menu:** "Sync to USB…" on a playlist or folder opens the
Sync manager with it ticked (R12's entry point).

## 8. Phases and review depth (CLAUDE.md)

| Phase | Content | Review |
|---|---|---|
| U1 | §3: `music_export::plan`, the fresh read, matching, not downloaded, folders, dedupe; its tests | one round (read-only) |
| U2 | §5 and §6 in Rust: `MUSIC_ID_BASE` and `is_library_id`, manifest fields, the iTunes folder, `kept_owned` by owner, the per-stick `keep` list, `for_stick_inspected` extending, `held_on_stick` and `device_sync_state` with Music, the drop rule; `sync_devices` and `estimate_sync` taking Music picks; the no-write tests | full loop (writes and deletes on the stick) |
| U3 | §4: the awaited import and analysis, the re-plan, *Sync Without Them* | full loop (writes master.db) |
| U4 | §7: the window, which decides the picks and `keep` lists | full loop (its picks delete on the stick) |

U2 and U3 can be one batch, as the reorder batches were.

**Tests that must exist:**
- a Music playlist with copies, a not-downloaded song and a song not in the
  Collection plans to the right entries, list and adds; one picked twice is
  planned once;
- a Music folder with playlists exports with its parents (no "Missing parent
  folder");
- a rekordbox and a Music playlist of the same name on one stick keep their
  own identity across two syncs; a rekordbox folder named "iTunes" too;
- playlists3.sync names no Music node;
- an unticked Music playlist comes off; one a successful read shows gone
  comes off; its own song files go as an unticked rekordbox playlist's do;
- the link off, a failed read, and a Windows-like sync with no Music picks
  each keep every Music playlist as the stick has it, owned (a later SYNC
  with it unticked still takes it off);
- Export Playlist while Music can't be read keeps them owned, and the next
  SYNC doesn't duplicate them;
- a stick with loose tracks (Export Track) and cleanup off keeps its Music
  playlists through `for_stick_inspected`;
- a drop asks; *Keep the Stick's Version* leaves that playlist's database
  rows and files as they were and asks again next time; *Sync Anyway*
  writes Music's; two sticks with different answers each get their own;
- HOUSE kept after a drop while Disco syncs in the same Music folder: one
  iTunes folder, no "Ambiguous playlist identity";
- adding files in place and the format conversion (`reconcile::all`) keep
  the iTunes folder's tree and every pid;
- a request with no Music instruction keeps every Music node;
- `Picks` with no Music picks and an empty `keep`, on a stick with Music
  nodes: all come off, and no empty iTunes folder is left;
- the sync's own read showing a drop the estimate didn't (and two gone):
  kept, and said;
- a kept pid that is also picked: its entries, and the tracks only it names,
  stay unchanged;
- a kept playlist whose Music version has a song new to the stick: that
  song is not written, not in `loose`, and not added to the Collection;
- *Sync Anyway* and *Remove Them* take effect when the sync's read shows the
  same drop; a further drop after the answer is kept and said;
- two synced Music playlists gone in one read ask; one comes off;
- a held (shrink-alert) playlist asks;
- the add refused (Library Protection) offers *Sync Without Them*, which
  syncs and lists them; Stop during the import or analysis syncs nothing;
- songs added on the stick to a Music playlist are listed;
- no Apple Event that writes is sent during a sync (Fake and structural);
- Windows: no Music group, the XML column as today (a vitest on the gate).

## 9. Rollout

1. A spare stick. Sync two small Music playlists (one with a song not
   downloaded, one with a song not in the Collection), one Music folder, and
   one rekordbox playlist of the same name as one of them.
2. Check on a CDJ (or rekordbox's device view): the iTunes folder, both
   "HOUSE"s, the order, grids on the newly added songs.
3. Remove a song in Music, sync: it comes off. Untick a playlist, sync: it
   comes off. Turn the iTunes section off, sync: the Music playlists stay.
4. **The stick check (the user, 2026-11-16):** sync the spare stick, plug
   it into the Mac, and have Claude read it, read-only: both databases'
   trees (the iTunes folder, both "HOUSE"s, Music's order and copies), the
   manifest's `music` pids and `music_count`s, the files each playlist
   names, and `playlists3.sync` naming no Music node. Only then the next
   step.
5. Then the real sticks.

## 10. Review log

- **Round 1: CHANGES NEEDED.** Fixed: Music node ids (B1, `MUSIC_ID_BASE`);
  kept Music playlists stay owned (B2, `kept_owned` by owner); loose tracks
  no longer drop them (B3); *Keep the Stick's Version* and per-stick lists
  (B4, the `keep` list); no whole-link pause (B5); an awaited import and
  analysis with a re-plan (B6); the link off or Windows keeps, never drops
  (B7, hard rule 5; U4 now a full loop). Adopted the two safeguard notes:
  Music unreadable keeps and syncs the rest; a refused add offers *Sync
  Without Them*. NITs: matching described as the code does it, failure
  cases, one count measure, dedupe, stick additions listed, other
  libraries, the structural no-write test, the shrink rule's second clause.
- **Round 2: CHANGES NEEDED.** Fixed: `identify_playlists` and kept
  ancestors by pid (X1); `reconcile::all` and `SourcePlaylist.music` (X2);
  the explicit per-stick instruction, `KeepAll` by default (X3, hard rule
  6); more than one playlist gone at once asks (X4; confirmed by the
  user after round 3). NITs: the instruction before
  `for_stick`'s early returns; a failed analysis or import is not a stop,
  and the re-plan never asks to add again; the order of the questions and
  *Same for all*; the rekordbox-running case removed; the iTunes folder's
  real place; Music rows in `device_sync_state`; the stick-additions diff;
  shared picks stated.
- **Round 3: CHANGES NEEDED** (the last round CLAUDE.md allows). X1–X4
  confirmed fixed. Its two BLOCKING findings are written in above, **not yet
  reviewed**: the sync's own read is judged too (B1), and a kept pid is taken
  out of the selection first (B2). NITs written in: kept Music nodes number
  after the selection's; `music_count` from `track_indices.len()`; the test
  for "link on, everything unticked". No safeguard named as costing more
  than it protects.
- **Round 4 (asked for by the user): CHANGES NEEDED.** Round 3's B1 and B2
  confirmed in substance; two BLOCKING gaps in them, written in above, **not
  yet reviewed**: a kept playlist's tracks are taken out with it and the
  indices renumbered (no song of Music's version written or left `loose`);
  the per-stick answers carry every choice and the count it was given for,
  so *Sync Anyway* and *Remove Them* take effect and a further drop is
  kept. NITs written in: which `music_count` a kept node has, `retained_id`
  named, ancestors, songs of kept playlists not added. No safeguard named as
  costing more than it protects.
- **Round 5 (asked for by the user): GREENLIGHT.** Round 4's two fixes
  confirmed against the code. NITs written in: `music_read` carries the
  fresh read's pids and shown counts, so "gone" is never "unticked"; one
  measure (shown count) for `music_count` and `after`; one gone playlist
  comes off unasked, more are kept; *Remove* stands only while still gone;
  the order of checks, keep and take-out; the test wording; the space check
  after the answers. No safeguard named as costing more than it protects.
- **U1 as built: Opus review GREENLIGHT (one round).** `music_export::plan`
  and `plan_in`, `itunes_link::read_for_export` (re-checks the section is on
  after the read). A parent that isn't a folder counts as the top; a pick
  under a parent loop is left out but stays in `pids` (U2 must not read it
  as a drop). Not-downloaded entries are by persistent ID (titles in U4).
- **U2–U4 as built** (one batch, review below). The exporter: `MUSIC_ID_BASE`
  and `is_library_id` (`reconcile.rs`), `SourcePlaylist.music:
  Option<MusicSource { pid, count }>`, `ManifestPlaylist.music` and
  `music_count` (a written node records its entries; a kept one its count
  from before), `ExportOptions.keep_music` (`None` keeps every Music node),
  `identify_playlists` and `playlist_ids` by pid, kept Music nodes and their
  ancestor folders owned and numbered after the selection's, `reconcile::all`
  keeping pids. A selected Music playlist the stick edited is written from
  Music, and the songs a player added stay on the stick in no playlist and
  are listed (`ExportReport::music_stick_additions`). The judgement is
  `src-tauri/src/music_sync.rs` (`judge`, pure); the selection is
  `ExportSelection::for_sync` with `MusicSide` (not asked, unreadable, read),
  and `for_stick` applies each stick's instruction before its early return,
  takes kept pids out with the tracks only they name (`without_music`), and
  extends the loose tracks instead of rebuilding (`add_loose`). The estimate
  plans from the newest read (`latest_for_export`); a sync reads Music again.
  The window: an "iTunes (Music)" group under the rekordbox tree on the Mac
  (read through the link state first, so a section that is off is never
  asked to read Music), the questions sheet and the add sheet
  (`MusicSyncDialogs.tsx`), adding and analysing in the Sync manager itself
  with Stop, "Sync to USB…" on the iTunes tree handing its pick over through
  the storage both windows share, the XML column on Windows only. Not done:
  not-downloaded songs are counted, not named (the read has no titles).
- **U2–U4 review round 1: CHANGES NEEDED, fixed.** A written node records
  the shown count (B1); Music is judged from the stick's manifest whatever
  rekordbox library last wrote it, as the exporter keeps or takes off by it
  (B2); the window tells the picks only to a stick whose own Music playlists
  were read and ticked back, the rest keep theirs (B3); tests added for two
  sticks' own answers, the kept version's files, unticked songs, in-place
  adds, and the window's questions, adding, Library Protection and Stop
  (B4). NITs: `KeepAll` with a read keeps every Music node as the stick has
  it; the Sync window reads only `itunes_library_shown` (never starts a read
  of Music); every gone pid counts for "more than one"; an empty read is
  unreadable; a stale "Sync to USB…" pick expires after a minute; a stick
  with only Music playlists is ticked on open. Found while testing: an
  unticked playlist takes the songs only it put there off the stick even
  with "Delete music not in any playlist" off, for rekordbox playlists as
  for Music (§1 corrected; the user decides whether that should change).
  The Fake Music "no change event" test is not possible on the sync path,
  which holds no Music handle at all: the structural test covers every sync
  function instead.
- **U2–U4 review round 2: CHANGES NEEDED, fixed.** Round 1's four fixes
  confirmed. R2-B1: a stick counted as read stayed so after another stick
  took its path (eject, pull, format, a same-named stick), and could be told
  the old picks; now a stick is read only while its record says what was
  read (`musicReady` keyed by the read's Music list), tested. NITs: §5 and
  §8 now say what §1 says about song files; comments on `KeepAll` and on
  `reconcile::all`'s numbering.
- **U2–U4 review round 3: CHANGES NEEDED, fixed** (round 4 asked for by the
  user). R3-B1: a recorded Music playlist iCloud hid when the window read
  Music was never ticked back, so if it came back before the sync it showed
  unticked and came off unasked. Now the window ticks a stick's recorded
  playlists by persistent ID whether Music shows them or not
  (`recordedPicks`, `musicNodeId`), and the request carries `offered`, every
  playlist in the window's read of Music (shown or left out by Choose
  Playlists, so unticking there still takes one off, as §7 says): `judge` takes a playlist not picked for
  unticked only when it was offered, and keeps any other as the stick has it
  (an older request without the list unticks nothing). NIT fixed: just
  before writing, each stick's record is read again, and one that changed
  since it was ticked back is told nothing (`KeepAll`). NIT left: a
  different stick with the very same Music record at the same path counts as
  read; its record names the same playlists, so the picks mean the same.
  Tested in `music_sync.rs`, `commands.rs`
  (`a_music_playlist_the_window_did_not_show_stays_on_the_stick`) and the
  window (hidden on open, back ticked; swapped while the questions are open).
- **U2–U4 review round 4: GREENLIGHT.** NIT 1 fixed: `offered` was the
  shown rows only, so a playlist unticked in Choose Playlists never came
  off; it is now every playlist in the read (iCloud's hidden ones are not in
  it), tested. NITs left: exactly one playlist gone from both reads comes
  off unasked (§6 decision 3, for the user to confirm); a hidden playlist's
  tick stays for the session (the safe side); the same-record stick.
- **After U2–U4, the user's decisions (one batch).** No "iTunes" folder:
  Music's at the stick's top. "Delete music not in any playlist"
  off keeps an unticked playlist's songs on the stick
  (`ExportOptions::keep_tracks`). Every playlist gone from Music asks. The
  add sheet knows up front why it can't add. The Sync manager opens on the
  last sync's playlists (`src/lib/syncMemory.ts`), and Clear selection
  clears Music's too.
  `keep_tracks` keeps the stick's own copy, not a re-read from the
  Collection (the `add_loose` route), so a song deleted from rekordbox stays
  on the stick too until the option is on: nothing goes unless asked.
- **That batch's review: round 1 and 2 CHANGES NEEDED, round 3
  GREENLIGHT.** R1-B1: the estimate counted the stick's carried copies as
  both new and removed (a space refusal on the default untick path); a
  carried `preserve` copy whose file is there is now Reuse and its record
  entry seen, matched by device id and audio path. R2-B1: the export's own
  report did the same ("N added, N removed"); carried copies are now matched
  to their record entries before the stale pass. NITs fixed: no analysis
  bytes planned for carried copies, stale comments, the sheet's title, a
  test for the old-folder stick. Left: carried tracks are recorded with
  library id 0 (an adoption byte-compare if re-ticked), plan.rs passes
  `delete_unlisted_music = false` to the estimate (older), an empty old
  "iTunes" folder may linger under KeepAll (test stick only).

- **2026-11-17, after the first full sync:** a read-only check of the stick
  found 36 playlists short by 11 songs and 2 holding the wrong one: the path
  key dropped everything but letters, digits and spaces, so a Music song
  matched a twin Collection entry differing only by punctuation (often a dead
  one, skipped as missing). The key now folds only case and composition,
  as the export's own `path_key`. Across the user's 19,521 Music songs with a
  file, 26 match differently: 14 now their real entry, 10 the same file
  through a differently encoded duplicate, and 2 (`⑈`, `Grids (I).mp3`) no
  longer match a wrong file and are added on use. With it, a sync holds the
  Mac awake (`src-tauri/src/awake.rs`): an `NSProcessInfo` user-initiated
  activity from the first export reservation to the last, let go after 10
  minutes without progress.

## 11. Add songs to the Collection (auto-import)

The user's decisions (2026-11-21 interview):
- **Which songs:** those in every playlist ticked under iTunes (Choose
  Playlists, folders covering what is in them), not only the last sync's.
- **When:** whenever Music changes: each read of Music's library (Music's
  notification, the window coming to the front), the first read included,
  and whenever the ticks change.
- **Switch:** Settings › iTunes › *Add songs to the Collection*, off by
  default. A preference (`view.itunesAddSongs`), not the link's: it never
  touches Music.
- **Analysis:** always, with the saved analysis settings, whatever
  auto-analysis says (as §4's add step does).

How:
- **Backend, read only:** `itunes_songs_to_add` plans `music_export::plan_in`
  over the newest read (`latest_for_export`, never a new read) and the
  ticked set (`music_link::app::ticked`), and answers its `to_add`: shown
  files no Collection track has, by `path_key`, in Music's order. Empty while
  the section is off. Covered by the sync's never-sends-to-Music test.
- **Window** (`useMusicAutoAdd`, `importMusicSongs`, `App.addMusicSongs`):
  one pass at a time; a change heard during a pass runs one more after it.
  Files tried this session are left out, so a file the import refuses isn't
  tried at every change; turning the switch off and on tries them again.
  *Tried* is what the import reached; a slice refused or failed whole
  (rekordbox opened meanwhile) is tried again at the next change. More than
  100 at once asks first (*Add Songs* / *Not Now*); Not Now, a Stop, and a
  job dropped while it waited count every file as tried. The import is
  Import To Collection's (`importReloading`: `importPathsSlice` in slices
  under a status-bar job, one library re-read, `edit_gate` serialising it
  with a sync's add step, Stop keeping the slices that landed), then
  `analysis.add` of whatever landed, even when a later slice failed.
- **Not while** the library isn't known yet, rekordbox is open, Library
  Protection is on, or `RBXPORT_TEST` is set: it starts when the library
  can be written again.
- **Accepted:** a sync's add step racing a pass finds the pass's files
  already held and doesn't analyse them itself; they are in the analysis
  queue. Turning the switch off doesn't stop a job already queued (Stop
  does). A copy of a Collection song at another path is added without a
  question below 101 files, as §3 matches by path.
- **Never** deletes, from Music or the library (S1). A song the user removes
  from the Collection is added again while a ticked playlist holds it; the
  switch's help says so.

- **§11 review round 1: CHANGES NEEDED, fixed.** A unix-only test ungated
  for Windows CI; a job dropped while queued never settled, leaving the
  hook stuck (JobQueue `onDropped`); a refused write counted the whole batch
  as tried and left landed songs unanalysed (tried = reached; analysed in
  `finally`; `testMode` and an unknown library count as not writable). NITs:
  the switch toggled during the question; strings through `t()`.
