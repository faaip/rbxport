# Sync safety: stick identity, conflicts, faster publish, resume

Written 2026-11-21 after a user session with two sticks both named "Frederik
Tollund" (`/Volumes/Frederik Tollund` and `/Volumes/Frederik Tollund 1`). Three
Opus explorations and one stuck-publish investigation found four things to
fix; the user said "do that" to all four. Revised after two Opus plan reviews
(round 1: both CHANGES NEEDED; see §Review log). Each phase follows CLAUDE.md
(tests and lint, /simplify, Opus review to GREENLIGHT, commit).

The user's top rule: never corrupt a stick, the rekordbox library or Music,
and never lose music.

**Order:** 1a, 1b, 2a, 2b, 4a, 4b, 3. Phase 4 comes before 3 because it sets
the flush pattern Phase 3's receipts rely on.

**Revised scope (2026-12-04), replacing 2a–3 below.** After Phase 1, three Opus
reviewers (cost vs benefit, a safety audit, and evidence from the user's
logs) agreed that Phase 1 closed the safety hole. The logs from Nov 16–21
showed about 13 syncs: one conflict (rekordbox open for 36 s), one 8-minute
save, and no cancelled, full or unplugged syncs. The user chose this smaller
plan:

0. Build and install Phase 1 and test it on the real sticks. Record each
   stick's Volume UUID with `diskutil info`, FAT32 sticks included.
1. **Phase 1 gaps (full loop):**
   - Format compares the Volume UUID from the `diskutil info` it already
     reads before erasing;
   - `import_usb` takes `expected`;
   - a path first listed with `""` that later gets an id is forgotten;
   - `expectedStickId` is required in the window's types;
   - rename takes the id when editing starts.
2. **rekordbox and conflicts (full loop):**
   - after copying, and before the end checks and `commit_retained`, wait
     (with Stop) while rekordbox runs, then run the end checks; never refuse;
   - 2a smaller: each of the three end checks gives its own message, with up
     to two titles, as `ErrorKind::Conflict` with the list in its detail and
     the full list logged;
   - correct the unplug message (commands.rs:2715): an unplug while copying
     does not pick up from there.
3. **Saving (full loop):**
   - 4a progress, with "Don't unplug" on the saving stage;
   - in `commit`, `push` each staged file and folder, then one
     `F_FULLFSYNC` before `publication.json`.

Dropped: 2b's background poller. Deferred: `finish`'s fast path (4b's
per-rename folder flushes) and Phase 3.

## Facts (measured read-only, or read in the code)

- Both sticks are HFS+, both roots inode 2; `st_dev` 16777237 (disk4s2) and
  16777241 (disk5s2): a device number is the disk slot, which the next stick
  plugged in can get. Volume UUIDs differ (`14EDB5E9-…`, `1BE0E3E4-…`).
- `VolumeIdentity` and `Publication::check_root` (`rbl-core/src/durable.rs`)
  compare `same_file::Handle` = (dev, ino) on Unix; on Windows it is the
  volume serial and file index, which already tells sticks apart.
- Once `Publication::new` runs (`rbl-export/src/lib.rs:1168`), every write
  goes through a stage with a random name **on the original stick**
  (durable.rs:511-515); on a swapped stick `commit` fails writing
  `stage/publication.json` (durable.rs:575) before any journal lands, and the
  database/analysis recheck (lib.rs:2232) would also catch it. So a swap
  **mid-publish** cannot publish onto the other stick. The real hole is the
  time **before** `Publication::new`: the Sync manager's questions,
  `music_part` (commands.rs:1472, after the reservation), recovery.
- The repo reads Disk Arbitration descriptions in <1 ms
  (`rbl-devices/src/lib.rs:294-321`, `objc2_disk_arbitration`); `diskutil
  info` costs 100–200 ms per stick.
- The 185 GB publish took ~8 min in "Saving verified export": staged files are
  flushed one by one with `F_FULLFSYNC` in `commit`, and `finish` flushes each
  parent folder after every rename; nothing reports progress.

## Phase 1a: every write goes to the stick the user picked (full loop)

**Problem.** A different stick can be written in the gap between the user's
pick and the start of staging, by every command that writes or erases a
stick: a sync (B synced "as itself": its unlisted music and playlists
deleted), **Format** (erases by path; `format.rs:97` resolves the disk at
call time, so a stick swapped while the confirm dialog is open is erased),
the Devices tree's playlist edits (`device_playlist_edit`/`apply_edit`,
device_library.rs:283, 426: Delete/Rename by node id), adding files to a
stick's playlist (`device_playlist_add_files`, device_library.rs:301),
Export Playlist (commands.rs:1361) and Export Tracks (commands.rs:1721).
Eject takes a path too (low harm).

**Design.**
1. **Stick id = the Volume UUID**, read from Disk Arbitration
   (`kDADiskDescriptionVolumeUUIDKey`) on macOS — never the disk/partition
   UUID (MBR sticks have none; it survives a reformat). macOS derives a
   Volume UUID for FAT32/exFAT from the volume serial. Linux:
   `/dev/disk/by-uuid` (resolving `/dev/mapper` links), else None. Windows:
   the volume serial from `GetVolumeInformationW` on the root (so the window
   can clear state there too). The reader
   lives in `rbl-devices` (which already has the DA dependency) and is passed
   to `rbl-core` as a provider (`fn(&Path) -> Option<String>`), so tests fake
   it. Two `dd`-cloned sticks share a UUID and fall back to dev/ino: accepted.
2. `Device` gains `stickId` (`""` where none can be read).
3. `VolumeIdentity::capture(root, uuid_provider)` keeps the handle and the
   UUID. `check` fails on a handle change (as today) or a **UUID mismatch**.
   An unreadable UUID **at the start**, when the device list had one, is a
   refusal; an unreadable UUID later (check_root, finish) is logged and the
   handle check stands (the stage already blocks a swapped publish; a
   transient read failure must not throw away a long sync).
   `Publication::new(root, name, &VolumeIdentity)` takes the identity, and
   right after it the export compares the expected UUID once more — the
   essential check, closing the gap up to staging.
4. **`expected`**: every writing command takes an optional
   `expected: {path: stickId}` (or one `expectedStickId` for one-stick
   commands): `sync_devices`, `export_playlist`, `export_tracks_to_device`,
   `format_device`, `device_playlist_edit`, `device_playlist_add_files`,
   `eject_device`, and the stick-settings writers in
   `src-tauri/src/device_settings.rs`: `write_device_defaults` (285),
   `ensure_device_library` (340, publishes a library onto the stick),
   `save_device_settings` (392). Also `device_playlist_import`
   (device_library.rs:565): it reads a stick's playlist into the rekordbox
   library, so a swapped stick's playlist would be imported. A mismatch is
   refused before anything is written or imported: "This isn't the USB you
   picked. Pick it again." Absent `expected` keeps today's behaviour (old
   callers); `expected == ""` (no id could be read when listed) means
   "compare the handle only", never a mismatch. Recovery and `finish` replay
   need no UUID: the journal lives on the stick it belongs to.
   `Publication::new` checks the identity **before** its journal replay and
   `remove_leftovers` (and, after Phase 3, before setting a kept stage
   aside), so a swapped stick's own files are never touched before the
   refusal; the existing check at lib.rs:1151 stays and now includes the
   UUID.
5. The estimate (`estimate_sync`) takes `expected` too and answers a
   mismatch as that stick's error, so a swapped stick's estimate is never
   shown for the picked one.

**Tests.** Fake UUID provider: same handle, other UUID fails `check`; UUID
unreadable at start with a listed id is refused; unreadable at the end is not
refused; no UUID on either end behaves as today. A swap between the
reservation and `Publication::new` is refused. `format_device`, `apply_edit`,
`device_playlist_add_files`, `export_playlist`, `export_tracks_to_device`,
`eject_device`, `write_device_defaults`, `ensure_device_library`,
`save_device_settings` and `device_playlist_import` refuse a mismatch; without `expected`, as today. Music answers
keyed by path (`music.for_stick`, commands.rs:1482) are not applied to a
swapped stick (the mismatch refuses first). Real FAT32/exFAT sticks: record
what DA reports (and for a zero serial) before relying on it.

## Phase 1b: the window keeps sticks apart (one round)

- The Sync manager records each stick's `stickId` **when it is ticked**, and
  passes it as `expected` at the click (the click refreshes the list first,
  so capturing at the click would capture a swapped stick).
- It clears a path's per-stick state (read state, ticks, estimate, results,
  export report, Music-ready) when the `stickId` there changes or the path
  disappears; an estimate whose `stickId` no longer matches is dropped.
- The other windows pass `expected` from the device row they act on:
  Format's confirm, the Devices tree's edits and adds, Export Playlist /
  Tracks, Eject, the stick-settings rows and the playlist import.
- When two sticks have the same name, each row shows its size and "last
  synced" under the name. *(Built as: not needed. Rows are named from the
  mount path, so macOS's second "Frederik Tollund" already shows as
  "Frederik Tollund 1"; on Windows each has its own drive letter.)*
- Tests: a stick unticked and ticked again recaptures its id; a different
  `stickId` at the same path clears its state and drops its estimate; the
  Format, settings, tree-edit and import rows pass the id they show.

Not in Phase 1: `volumeId` (dev number) in `renamedDevice` and the
play-history import key; changing the history key re-imports sessions once.

## Phase 2a: say what changed (one round)

`ExportError::Changed(ConflictDetail { stick_databases, stick_analysis,
sources: [{path, kind: Audio|Analysis|Artwork, title, artist}] })` from the
three comparisons at lib.rs:2232, worked out **after** the yes/no result is
fixed (the `||` chain stops at the first mismatch; the outcome must not
change — a test pins it). Also the trusted-media (lib.rs:2230) and cache.rs
conflicts. Handled in `sync_error` (commands.rs:2758, as `ErrorKind::Conflict`
with the list in `with_detail`) and device_library.rs:212. Summary names up
to two titles: "Not published: 8 tracks' analysis changed during the sync
('Dreamlover (Def club mix)', 'Atom' and 6 more). This USB was left as it
was. Sync again." It says "rekordbox re-analysed" only when rekordbox was
seen running during the sync (2b) and the changed files are analysis files;
otherwise "changed on disk" (a ctime-only change, e.g. Spotlight, counts as
changed). Full list in the detail and the log (capped at 100). Parameterised
strings in ui.json.

## Phase 2b: rekordbox opening mid-sync

- **Warn (one round):** one shared background poller (not one per stick)
  asks `rbl_db::is_rekordbox_app_running()` every 3 s while any export runs;
  `export:progress` carries `rekordboxOpen`, and the stick's row says
  "rekordbox opened during the sync. Quit it now, or Stop." Until 4a there is
  no progress event during publishing, so the poller, not the progress
  callback, drives this.
- **Last check (full loop):** a callback passed into `ExportOptions`
  (rbl-export doesn't depend on rbl_db) is asked after the end checks
  (lib.rs:2232) and right before `commit_retained` (lib.rs:2236); when
  rekordbox runs, the publish is refused ("Quit rekordbox, then sync again").
  After Phase 3 the stage is kept after this refusal too, and a resumed
  sync (which reaches the publish quickly) runs the same last check.

## Phase 4a: progress while saving (one round)

`commit` and `finish` report done/total per journal entry through a callback;
the stage shows "Saving verified export 1,234 / 19,000".

## Phase 4b: fewer full flushes where it is safe (full loop)

- Decide by filesystem (`statfs`; HFS+ journaling by `f_flags &
  MNT_JOURNALED`, not the name): **HFS+ with journaling on, and APFS**
  (metadata journaled in order) get the fast path; **FAT/exFAT keep today's
  per-rename flushes** (msdosfs can half-write a cross-folder rename; on
  exFAT `sync_dir` already does nothing). Windows: unchanged (`sync_dir` is a
  no-op there).
- Fast path: each staged file gets a plain `fsync` (`push`) when written;
  **one** `F_FULLFSYNC` before the journal rename; `finish` (and
  `create_dir_all` inside it) collects parent folders and flushes each once,
  children before parents, **before `finish` returns at
  `.verification-required`** (durable.rs:555) — rollback needs `.previous`
  durable — not only before `retire`.
- Crash tests at every step, including power loss after the renames but
  before the folder flush: recovery publishes whole or rolls back whole.

## Phase 3: keep copied audio when a sync doesn't finish (full loop)

1. **Receipts:** a staged audio file gets `push` when written; every N files
   or seconds a checkpoint does one `F_FULLFSYNC` and then appends the
   receipt lines for the files up to it to `<stage>/.resume.jsonl` (flushed).
   A receipt holds: format and transform versions, conversion profile,
   published path (NFC), source path, source revision **taken before the
   copy and checked again after** (a source edited mid-copy gets no receipt),
   source hash, `copied_hash` (the staged file's hash, computed while
   copying), staged size and mtime.
2. **Kept in every failure:** the stage is marked resumable when it is
   created, so a crash or unplug (DeviceGone) leaves it as well as Conflict,
   Cancelled, StorageFull and 2b's refusal; `Drop` keeps a marked stage
   **only if it holds a receipt past a checkpoint** (an empty one is
   removed, so it can never displace a kept one). A run that stops before
   adoption leaves the earlier kept stage untouched.
3. **Set aside in `Publication::new`, adopted after the plan.** In `new`,
   under the write lock, after the journal replay (durable.rs:176-178), the
   newest kept stage is renamed `.rbxport-resume-*` (spared by
   `remove_leftovers`); other stages are removed as today. Adoption runs
   **after the plan** (`plan::from_baseline`, lib.rs:1231) and before the
   space check: a file is moved into the new stage only when its receipt's
   (published path, source path) equals a **planned copy's**, and that copy
   is then skipped. `staged_files` publishes everything in the stage, so
   nothing else may enter it: deselected tracks and paths the plan now gives
   to another source are never adopted. The stage is on this stick by
   location; its receipts also record the stick id, checked (a stick with
   no id, or a `dd` clone, falls back to location alone). A file is
   adopted only when: its receipt is complete and before the last checkpoint;
   versions and profile match; its source revision equals now; its staged
   size and mtime equal the receipt; **its content re-hashes to
   `copied_hash`** (reading over USB, far cheaper than copying; this covers
   exFAT, where a receipt can reach the stick before its data); its path
   validates. Adoption only renames within the stick (matching names by NFC,
   as macOS lists FAT/exFAT names in NFD). Everything unclaimed is deleted
   **before the free-space check** (lib.rs:1233), and adopted bytes are
   subtracted from the space needed, so a kept stage never makes the next
   sync fail for space.
   An adopted file's receipt is carried into the new stage's
   `.resume.jsonl`, so a second interruption keeps it too.
   Re-hashing a large kept stage reads it over USB (minutes for 100+ GB):
   it reports progress and can be stopped; a stop then keeps the kept stage.
4. **Estimate:** "N GB kept from an unfinished sync", with Discard. One kept
   stage at most; no expiry (the next sync of that stick adopts or deletes
   it; Discard and Format remove it).
5. FAT stores local time: after a time-zone change every receipt mismatches
   and nothing is adopted (safe; logged).

**Tests:** a Conflict at publish, then a retry copies 0 bytes and the stick
is byte-identical to an uninterrupted export; Cancel mid-file; unplug and
crash (leaked stage after file N, truncated last receipt, a listed file
truncated or with changed content but the same stamp → re-hash catches it);
source touched, profile or transform version changed → recopied; a nearly
full stick with a kept stage for deselected tracks → no StorageFull; a
receipt with `../` → refused; two leftover stages → only the newest kept; a
kept stage holding a deselected track → not published; an empty stage from
an up-to-date run does not displace a kept one.

## Optional, later

Accept a source whose size and mtime are unchanged but whose ctime moved,
after hashing it against the staged copy.

## Review log

- **Plan review round 1 (2 Opus reviewers): CHANGES NEEDED, revised.**
  Phase 1: the mid-publish swap is already blocked by the stage; the real
  hole is before staging; Format, device playlist edits/adds, Export
  Playlist/Tracks and Eject were missing; Disk Arbitration instead of
  `diskutil`; Volume UUID only; no end-of-sync failure on an unreadable UUID;
  capture at tick time; split into 1a/1b. Phases 2–4: Phase 3 missed crash
  and unplug, needed a content re-hash (exFAT ordering), fought Phase 4's
  flushes (so 4 before 3, checkpoints), and would fail the next sync's space
  check; Phase 4's fast path is safe only on journaled HFS+/APFS and must
  flush folders before `.verification-required`; 2b's poller can't ride the
  progress callback during publish; the 14-day expiry was dropped.
- **Round 2: CHANGES NEEDED, revised.** Phase 1: the stick-settings
  writers and `device_playlist_import` were added to `expected`; `""` means
  handle only; `Publication::new` checks identity before touching anything.
  Phase 3: adoption moved after the plan (only planned copies; a kept stage
  is set aside in `new`), empty stages are not kept, re-hash shows progress;
  4b checks `MNT_JOURNALED`; a resumed sync runs 2b's last check.
- **Round 3: GREENLIGHT from both reviewers.** NITs folded in: refusal
  tests for the four added commands, the settings and import rows named in
  1b, adopted receipts carried forward.
- **Phase 1a built** (Volume UUID via Disk Arbitration / udev / volume
  serial; `VolumeIdentity` and `Publication::new_for` compare it; `expected`
  on every writer, a sent map's missing path refused; Format checks after the
  export lock; Eject refuses only a definite mismatch). Code review round 1:
  CHANGES NEEDED (refusal tests per command; Format after the lock;
  finalize/rollback; import re-check; settings order; Linux escapes and the
  visible mount; Windows root). Round 2: GREENLIGHT.
- **Phase 1b built** (the window passes each picked stick's id: the Sync
  manager's `listed: Map<path, stickId>` taken before the click's refresh,
  `forgetSticks` on a different id or a gone path, `""` as unknown; the
  Devices tree records the id with the tree it read and every tree write
  takes it before its dialog; the device panel saves with the id it read;
  Export Track, Export Playlist and Eject take it at handler start). Review
  round 1: CHANGES NEEDED (tree edits and device settings read the id after
  their dialog / from the current stick); fixed and re-checked: GREENLIGHT.
  Left as NITs: rename takes the id at commit, not when typing starts (worst
  case a playlist name on the other stick); more 1b tests (state clearing,
  each writer's id); an in-flight `readDevice` landing after a swap; result
  lines of a pulled stick dropped from the next summary; the same-name
  subtitle (not needed, see above).
- **Revised scope, step 1 built (Phase 1 gaps).** First, Phase 1 was tested on
  the real sticks (2026-12-08). Both mount as `/Volumes/Frederik Tollund` on
  disk5s2. A sync of stick 1 worked; swapping in stick 2 while a Delete
  confirm was open was refused ("This isn't the USB you picked"). The sticks'
  Volume UUIDs are `1BE0E3E4-…` and `1A789634-…`; both are Journaled HFS+.
  The user uses no FAT32 or exFAT sticks. Then step 1:
  - Format compares the Volume UUID in the `diskutil info` report that names
    the disk to erase;
  - `import_usb` takes `expected_stick_id` and checks it first, inside
    `blocking`;
  - a path listed with `""` that later shows an id is forgotten and read
    again;
  - `expectedStickId` and `expected` are required in the window's IPC types;
  - a device rename takes the id in `beginRename`, and it travels with the
    rename to `onDeviceRename`.

  /simplify: the rename id moved from an App-wide ref into TreeView;
  `NOT_PICKED` is shared from `rbl_devices::format`. Opus review round 1:
  GREENLIGHT. NITs fixed: a missing UUID says "couldn't be identified";
  Format's refusal is `NotFound`; a test that the matching id gets past the
  import's check. NITs left: `onDeviceRenameStart` is optional beside
  `onDeviceRename`; a stale `readDevice` result can show after a forget
  (display only, since writes carry the listed id).
- **Revised scope, step 2 built (rekordbox and conflicts).**
  - **The wait.** `ExportOptions.rekordbox_running` (the app passes
    `rbl_db::is_rekordbox_app_running`; tests pass `None`) makes the export
    wait after staging and before the end checks, asking once a second.
    - It can be stopped, and it never refuses.
    - An unplug during it is `DeviceGone` at once.
    - After it, the volume identity is checked again.
    - Its stage, `waitingForRekordbox`, doesn't keep the Mac awake.
  - **Smaller 2a.** Every "changed while the sync ran" end check returns
    `ExportError::Changed` with its own message ("Not published: … This USB
    was left as it was. …"), and `sync_error` maps it to
    `ErrorKind::Conflict`. That covers the source hashes, trusted media,
    stick databases, stick analysis and sources.
    - `incremental::changed_inputs` compares the two reads with no I/O and
      names up to two titles.
    - The message says "rekordbox re-analysed" only when rekordbox was seen
      during the wait and only analysis changed.
    - Unlike the plan, the list is logged (for up to 100 tracks) and not put
      in the error's detail: the Sync manager shows the full message on one
      line.
  - **Unplug message.** It no longer says the sync "picks up from there".
  - **/simplify.** One list of analysis extensions; `not_published` builds
    the messages.
  - **Opus review round 1: GREENLIGHT.** NITs fixed: keep-awake during the
    wait, unplug and swap while waiting, tests for the stick's library
    opened while waiting and for first-change order, and asking once a
    second. NITs left: the messages are English only (as other sync errors
    are); old locale keys are orphaned; cache.rs conflicts are unchanged.
- **Revised scope, step 3 built (saving).**
  - **4a.** `Publication::commit_with` (behind `commit` and
    `commit_retained_with`) and `finish` report how far saving is, in four
    steps per file: one while it is pushed, three while it is published,
    and the whole once it's done. The export's `publishing` stage carries
    done/total. The window measures it and labels it "Saving verified
    export. Don't unplug the USB."
  - **The cheap half of 4b.** `commit` pushes each staged file and folder
    (plain `fsync`). The flush inside `write(publication.json)` is the one
    `F_FULLFSYNC` for all of them, before the journal's rename. That is
    documented on `write`. `sync_dir` and `push_dir` share `dir_with`, so
    exFAT's unsupported directory flush is still skipped.
  - **The ancestor walk** stops at a folder already listed.
  - **Opus review round 1: GREENLIGHT.** The reviewer confirmed that
    `F_FULLFSYNC` flushes the whole device's cache (`DKIOCSYNCHRONIZECACHE`),
    and that exFAT behaves as before. NITs fixed: the bar is weighted 1:3 and
    ends at 100%, and a test comment was corrected. NITs left:
    - no test guards the barrier (only the doc on `write` does);
    - a plain directory `fsync` on FAT32 has not been run on hardware (the
      user has no FAT sticks; an unexpected error fails before the journal
      rename, so it fails safe);
    - the old "Saving verified export" locale key is orphaned.
  - **`finish`'s fast path and Phase 3 stay deferred.** This completes the
    revised scope.
