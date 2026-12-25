# Finish the Music link and merge it to the fork's main

**Done means:** faaip/rbxport `main` is upstream 1.14.1 plus live Music, Music editing, Music to USB and the USB import fixes. Tests and Opus reviews pass, and you've completed the hands-on checklist. You're the only user for now. No new features.

**Every phase:** tests, lint, /simplify, then Opus review as CLAUDE.md says ("full loop" = up to 3 rounds). Nothing is pushed to upstream.

## Phase 0: Before the merge
- Done: issues filed on the fork for re-created playlists (#5), stars to Music (#6) and Bluetooth playhead (#7).
- You: turn off "Delete playlists and folders", and don't import cues with a build made from this branch alone.
- You: run Check Sending to Music on your current app, sandbox only (steps: `music-check-phase-0.md`). Music 1.7.2 hasn't passed, so your edits aren't being sent. If it fails, we learn that before the big merge.
- Done: the five outdated rekordbox playlist tests and the `stick_flush` failure are fixed. Opus review: round 1 CHANGES NEEDED (the Music check steps), round 2 GREENLIGHT.

**Baseline before the merge** (2026-12-25, `9ec6869a` plus the Phase 0 fixes, `RB_LITE_TEST=1 cargo test --workspace --no-fail-fast`, 15 min with the build):
- Rust: 2523 passed, 1 failed, 15 ignored, 124 test results. tsc and lint clean, vitest 1793/1793. Clippy, build, budget and e2e not run.
- The failure is `moving_a_loop_keeps_the_engine_head_and_audio_in_the_new_range` (`rbl-deck`, `engine.rs:1506`: head at 44100, not 148837). It passed 20 of 20 alone, 10 of 10 with its file and 60 of 60 under load. Intermittent, cause unknown.
- Under load, `a_drag_sounds_on_a_deck_that_has_only_been_loaded_never_played` failed 4 of 60 runs. This branch doesn't change `rbl-deck`, so both come from upstream 1.10.0. Rerun either on its own before blaming the merge.
- Ignored: 6 that read or write the real Music library or its test tones, 9 timing, benchmark or manual ones.

## Phase 1: Merge upstream v1.14.1 (full loop)
- One merge commit on a new integration branch, not a rebase. 74 files conflict; the USB saving code, sync window and `commands.rs` are the hard ones.
- **Take upstream's:** version number, keep-awake, device list, export format versions, and save progress from their open PR #1418.
- **Keep ours:** live Music, the wait for rekordbox before saving, and entry keys for repeated songs.
- **Combine stick identity:** upstream's plumbing, with the Volume UUID as the value on Mac. Theirs uses the disk slot, which your two sticks share. Also cover Format and Import.
- **Combine fast saving:** extend upstream's FAT-only version to journaled HFS+, so your sticks don't get slower.
- Port the fix from upstream PR #1407 for Music library reads that can stall for up to 3 minutes.
- Check what can break without a conflict: index cache number, Music ids against upstream's id ranges, shared undo order, database writes.
- Move our code out of the busiest shared files only where it makes later upstream merges easier.

- Before the merge's first real use: rbxport's Music backups have lacked the library file since 4 December ("Operation not permitted"). Find out why and fix it before Phase 4's backup.

## Phase 2: USB import fixes, one at a time (full loop each)
- **PR #1, cues:** port by hand. Upstream still has the bug behind the 931 BPM changes.
- **PR #2, history:** keep upstream's import and add only our dating. Sessions you've already imported must not come in twice or raise play counts.
- **PR #3, session naming:** port last. Then close all three PRs with links to the new commits.

## Phase 3: Close the gaps in Music editing (full loop)
- Add a lock so two copies of rbxport can't edit Music or overwrite each other's holds.
- Make the safety check also cover deleting a playlist, since passing it allows that.
- When this Music version hasn't passed the check, say "Run the check first" instead of seeming to accept the edit.

## Phase 4: Hands-on checklist, on the merged build
- Back up rekordbox and Music first. I write the steps, you run them, I check the results and logs.
- **Music:** sandbox add, remove, reorder, delete and undo; compare the whole library before and after; then one low-value real playlist.
- **Sticks:** sync twice, open rekordbox mid-sync, unplug while copying, swap sticks.
- **rekordbox:** on a library copy first. An untouched stick changes 0 tracks, one moved cue changes only that cue, and importing history twice adds nothing.

## Phase 5: Merge
- When all of that passes, fast-forward the fork's `main`, tag it and install it.
- Upstream's checks don't run on the fork, so add one script that runs them all locally. Later, merge each upstream release tag the same way.

## Later: sharing with other DJs (skipped for now)
- Install note, misleading update/Restore/permission/bug-report messages, and Intel Macs.
- Setup help and test songs for the Music check, no built-in pass for Music 1.5.6, and adding songs without Sync Library.
- Tests on a second Mac and on real FAT32 and exFAT sticks.

## Decided
- **Bundle limit:** 350 KB on the fork (`perf-budgets.json`). Upstream's is 340; keep ours when merging.
