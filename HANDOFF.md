# HANDOFF: rbxport, finish `feat/itunes-live-source` and merge it to the fork's main

> **Update, 2026-12-25:** Phase 0's code, issues (#5–#7) and baseline are done, uncommitted. Bundle limit decided: 350. Open: the user's Music check (`docs/plans/music-check-phase-0.md`), then their go-ahead for Phase 1. Where the text below differs, `docs/plans/finish-and-merge.md` is right.

Written 2026-12-25 at `9ec6869a`. The plan is `docs/plans/finish-and-merge.md` (uncommitted, like this file). "Verified" below means read in code or run in the last session; "reported" means an Opus investigator found it and it wasn't rechecked.

## 1. Goal

rbxport is a Tauri app (Rust in `src-tauri/` and `crates/`, React/TS in `src/`) for managing a rekordbox library. This branch adds a live Apple Music.app section, playlist edits sent to Music, Music playlists synced to USB sticks for CDJs, and sync safety.

Finish it and make the **fork's** `main` (`faaip/rbxport`, remote `fork`) equal upstream 1.14.1 plus this work plus the three USB import PRs. The user's top rule: never corrupt the Music or rekordbox library or a stick, and never lose music.

What the user decided in the interview:
- Target is the fork's main. Upstream is `origin` = `chrisle/rbxport`, where they have read access only.
- All four parts are in scope: live iTunes section, editing Music, Music to USB, USB import fixes (fork PRs #1–#3).
- Where upstream built its own version of something, **upstream's wins by default** unless ours does something theirs can't.
- They will **keep following upstream** releases, so the carried diff should stay easy to re-merge.
- What they don't trust yet: Music edits, synced sticks, rekordbox library changes, and the upstream merge.
- Done = tests and Opus reviews pass, plus a hands-on checklist they run and Claude checks. No deadline.
- No new features. Three ideas become GitHub issues instead (Phase 0).
- They are the **sole user for the foreseeable future**. Work for other DJs was cut to "Later" in the plan.

## 2. Current state

- All feature work is committed and pushed to `fork/feat/itunes-live-source`. Untracked: this file and the plan.
- Sync safety's revised scope is finished (`5496d686`, `75de003c`, `9ec6869a`, all GREENLIGHT). None of those three is in the installed app, and they have never run on the user's sticks.
- The last session only investigated and planned. No code changed; none of the plan's phases has started.
- The branch is 85 commits on top of `d0ff75b3` (1.10.0), which is also local `main` and `fork/main`. `origin/main` is `54a81211` (1.14.1), 830 commits ahead.
- Tests at HEAD: tsc and lint clean, vitest 1793/1793. No full Rust run at HEAD yet. Known Rust failures:
  - Five in `src-tauri/tests/commands.rs`: `a_playlist_is_made_filled_reordered…`, `a_reorder_is_one_undo…`, `an_xml_import_that_replaces_lists…`, `undo_of_an_add_or_reorder_refuses…`, `library_history_names_and_reverses…`. Stale tests of **rekordbox** playlists: `ebdda69a` made `reorder_playlist` need entry keys, and they still pass track ids.
  - `stick_flush` flags `file.sync_all()` at `crates/rbl-core/src/durable.rs:73`, the non-Apple branch of `push`.
  - `the_space_check_covers_a_large_cluster_stick` failed in earlier sessions but passed 9 of 9 last session; probably timing.

Fork PRs, all open, none in this branch, all three in `local/itunes-with-import-fixes` and the installed app:

| PR | Branch (worktree) | What |
|---|---|---|
| #1 | `fix/usb-cue-import-rewrites` (`../rbxport-cuefix`) | Cue import changes only what the player changed |
| #2 | `fix/usb-history-import` (`../rbxport-histfix`) | History filed on the day it was played |
| #3 | `feat/history-session-edit` (`../rbxport-histedit`) | Name and date a session; stacked on #2 |

Music sending on the user's Mac: they run Music 1.7.2 on macOS 26B131, and only 1.5.6/24G517 is in `passed` in `link.json`. So edits are journalled but **not sent**, including the six from 30 Nov and 5 Dec. Reorder has never been sent by the app. "Delete playlists and folders" is switched on.

## 3. Key decisions & why

**Merge strategy:** one merge commit of the v1.14.1 tag into a new integration branch. Rejected: a rebase (replays 85 commits through the same hot files and drops reviewed SHAs) and a squash (loses history, same diff). Then port the PRs, then fast-forward `fork/main`. Later updates merge each upstream release tag, not `dev`.

**Don't merge PRs #1–#3 on GitHub first.** They look mergeable only because `fork/main` is at 1.10.0; all conflict with 1.14.1. Don't merge `local/itunes-with-import-fixes` either: it forked at `81b26e5f` and is stale. Use it to see how the PRs combine with this branch.

**Overlaps with upstream (reported unless marked):**
- **Stick identity: combine.** Verified: upstream's `volume_id()` (`crates/rbl-devices/src/lib.rs`) is `dev:<st_dev>` on macOS, and the user's two sticks both mount on disk5s2. Use upstream's plumbing with its `persistent_volume_id` as the value, keep the UUID check in `VolumeIdentity`, cover Format and `import_usb` (upstream passes them no picked id), and drop our `stickId`. Don't leave two identity systems. Check rename handling and history receipts, which also use `volume_id()`.
- **Fast saving: combine.** Upstream batches flushes on macOS FAT only; extend that to journaled HFS+, with a hardware test.
- **Save progress: upstream's PR #1418** (still open). Carry it until it lands.
- **Wait for rekordbox before publishing: ours**, with our messages naming changed tracks.
- **Keep-awake and device list during sync: upstream's.** Keep our `try_read_lease` line in `plan.rs`.
- **Reading Music on Mac: ours.** Upstream's column and PR #1407 import a snapshot, with no live tree or edits. Port #1407's keep-one-connection-open fix: our `with_library` opens and releases on every read, the pattern it blames for 180 s stalls. Keep upstream's column on Windows and its Hide setting.
- **Repeated songs in a playlist: ours** (entry keys). Upstream uses track ids.
- **Cue import: PR #1's logic on upstream's staged importer.** Upstream still takes BPM from the first beat (verified), compares raw cue sections, clears the extended grid, and `import_usb_cues` replaces every cue row.
- **History: upstream's import, receipts and play counting, plus PR #2's dating.**

**Fork main holds upstream's version number.** Our 1.11.0 collides with upstream's v1.11.0.

## 4. Gotchas

**Merge traps that don't show up as conflicts (reported)**
- Index cache `FORMAT`: both sides used 18 with different meanings; upstream is at 19. Use a fork-only number range.
- Export versions: upstream `TRANSFORM_VERSION` 7 and `PDB_LAYOUT` 4, ours 1 and 2. Take upstream's; expect a fuller first sync.
- Music ids start at `1<<62`. Upstream tests library ids with `< DEVICE_PLAYLIST_ID_BASE` (`1<<63`), which would treat Music nodes as library playlists. Audit every such check, including new migration and paired-catalog code.
- Upstream added `tag_write` to `EditHistoryDto`; our `history_dto` must carry it. Library and Music undo share one sequence.
- `crates/rbl-db/src/write.rs` merges cleanly but upstream added about 2,700 lines: retest update counters and entry edits.
- Upstream restructured publication (`new_bound`, `new_checked`, `commit_retained_staged_checked`). Re-apply our behaviour on its code; don't pick sides per hunk.
- Hardest files: `commands.rs` (35 hunks), `App.tsx` (23), `SyncManager.tsx` (22), `durable.rs` (17), `TrackTable.tsx` (17), `rbl-export/src/lib.rs` (13).
- `git config rerere.enabled` was unset.

**Import**
- This branch alone still has the cue import that changed 931 BPMs on 2026-12-06. Import cues is on by default. Don't import with a build of this branch.
- PR #2 moves sessions into month folders, but upstream looks for earlier imports only where `ParentID='root'` (`mount_receipt.rs:558-564`). Sessions already imported could come in again and raise play counts.
- `import_usb` must keep both `expected_stick_id` and the history arguments, and the window's second history call (`SyncManager.tsx`, `placed = …`) must pass the id too.

**Environment**
- `source ~/.cargo/env`; `export PATH="$HOME/.local/share/fnm/aliases/default/bin:$PATH"`; pnpm through `corepack pnpm`.
- Cargo builds can take over 10 minutes; run them in the background.
- rekordbox must be closed for sync tests. Ask the user; never quit it.
- Never write tests that run `format_device` or `eject_device`. Never run `real_*` or `sandbox_*` tests without the user: they use the real Music library.
- A test that registers a UUID reader sets it for the whole process (OnceLock).
- New `t()` strings: append to `src/i18n/ui.json`, then `node scripts/fill-missing-locales.mjs`. Not `pnpm locales`. Recheck this after the merge.

**Test commands**
- Now: `npx tsc --noEmit -p .`, `npm run lint`, `npx vitest run`; `cd src-tauri && cargo test --lib` and `cargo test --test commands`; `cargo test -p rbl-core -p rbl-devices -p rbl-export`.
- Upstream's gates, after the merge: `cargo clippy --workspace --all-targets -- -D warnings`, `RB_LITE_TEST=1 cargo test --workspace`, `pnpm lint`, `build`, `test`, `budget`, `e2e`.
- Upstream's CI doesn't run on the fork (it uses its own runners). `support-sync.yml` would run there on pushes to main; it needs disabling.

**Build and install** (when the user asks)
1. `corepack pnpm build:local`
2. `pgrep -fl "rbxport local"`; the user must quit it first.
3. `rm -rf "/Applications/rbxport local.app" && ditto "target/release/bundle/macos/rbxport local.app" "/Applications/rbxport local.app" && open -a "/Applications/rbxport local.app"`

**Workflow:** `CLAUDE.md` (gitignored) sets the per-phase review loop. Commit messages have no attribution lines. The fork is public, so issues and PRs must not contain personal details.

**Data:** logs in `~/Library/Application Support/rbxport/logs/` (UTC); `link.json` and `music-journal.jsonl` in `.../rbxport/backups/music-link/`.

## 5. Open questions / blockers

- The user shaped the plan (cut the DJ phase) and asked for this handoff "before starting". They haven't said to start Phase 0 in so many words.
- GitHub Issues are disabled on the fork. The user asked for the three issues; they were asked whether to turn Issues on and haven't answered.
- Bundle limit: upstream's is 340 KB, this branch's is 350. Suggested: keep 350 on the fork. Unanswered.
- Unknown: whether Music 1.7.2 passes the check. The plan docs cite reports of `delete` breaking in macOS 27 betas (`music-app-live-link.md:525`). The check needs one folder "rbxport sandbox" and two tracks by artist "rbxport sandbox"; the second dummy track is reported missing from the user's library. Tones are in `~/Music/rbxport sandbox tones`.
- No restore function for Music was found. The journal records exact track order before each edit.

## 6. Next steps

1. **Phase 0, issues:** once Issues are on, create three on `faaip/rbxport`:
   - *Re-created playlists:* a playlist that reappears with a new id (same name and folder, not smaller; iCloud does this) should count as the same one, not raise "gone from Music". Holds should name the held ids. Full review loop.
   - *Stars to Music:* a rating changed in rbxport also changes in Music; first step of editing song details. Full review loop.
   - *Bluetooth playhead:* the playhead runs ahead of what is heard by the device's latency (about 170 ms measured). cpal's playback timestamp includes it and `rbl-deck`'s `sink.rs` ignores it. Proposed: a per-deck presentation history, heard position in the tick, and a per-device trim.
2. **Phase 0, user:** turn off "Delete playlists and folders", then run Check Sending to Music… with one copy of the app open.
3. **Phase 0, code:** fix the five stale tests and `stick_flush`; record a full Rust baseline.
4. **Phase 1:** `git config rerere.enabled true`, create the integration branch from this one, merge the v1.14.1 tag using §3 and §4.
5. **Phase 2:** port PR #1, then #2's dating with the compatibility fix, then #3. Close the PRs with links to the new commits.
6. **Phase 3:** lock between app copies (`EDITING` and `LINK` in `music_link.rs` are per process, and each saves all of `link.json`); the check covers playlist delete; "Run the check first" when a version hasn't passed.
7. **Phases 4 and 5:** hands-on checklist, then fast-forward `fork/main`.

## 7. Relevant files

Read first: `CLAUDE.md`, `docs/plans/finish-and-merge.md`, then `docs/plans/sync-safety.md` ("Revised scope" and the review log).

- Music: `docs/plans/music-app-live-link.md` (§8c, §9), `docs/plans/reorder-in-music.md` (§14 is the reorder test), `docs/plans/rollout-stage-1.md`, `docs/plans/music-to-usb.md`; `src-tauri/src/music_link.rs`, `music_firewall.rs`, `music_sender.rs`, `music_shadow.rs`, `music_backup.rs`, `itunes_link.rs`; `scripts/music-backup-diff.mjs`.
- Sync and sticks: `crates/rbl-core/src/durable.rs`, `crates/rbl-export/src/{lib,plan,incremental,reconcile}.rs`, `crates/rbl-devices/src/{lib,format}.rs`, `src-tauri/src/{commands,device_library,device_settings,usb_import}.rs`.
- Window: `src/app/App.tsx`, `src/views/sync/SyncManager.tsx`, `src/views/browser/TrackTable.tsx`, `src/views/tree/TreeView.tsx`, `src/ipc/{client,types}.ts`.
- Upstream conventions: `git show origin/main:CONTRIBUTING.md` and `docs/development/` there.
