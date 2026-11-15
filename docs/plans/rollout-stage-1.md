# Rollout stage 1: the sandbox, in "rbxport local"

The checklist for stage 1 of the Music link rollout
(`music-app-live-link.md` §9.13 "Rollout"). Every edit goes to the sandbox
folder in Music. Every real playlist stays checked but not sent.

Work through it in order. At each step, compare what you see with
**Expect**. Stop at the first surprise and send it to Claude before going on.

## 0. Before you start

1. **Run only "rbxport local".** Quit the dev app and the released rbxport.
   Music stays open the whole time.
2. **Close Music's own edit windows** (Get Info, smart playlist rules). Don't
   edit playlists in Music, on this Mac, the iPhone or the other Mac, during
   the steps, except where a step says to. Otherwise the comparison at the end
   can't show that rbxport changed nothing outside the sandbox.
3. **Check the duplicates setting.** In "rbxport local", open rbxport local ›
   Settings… › Advanced and make sure "When a track is already in the playlist" is **Ask
   every time**. The bursts below add each dummy twice.

## 1. Set up the sandbox in Music

Your newest backups have no "rbxport sandbox" folder any more, and
"rbxport dummies" is empty. Set them up again, **in Music**:

1. **The dummy tracks.** In Songs, search for `rbxport sandbox`.
   - If the 13 tracks "rbxport sandbox 01"–"13" aren't there, choose
     File › Import… and pick the folder `~/Music/rbxport sandbox tones`.
   - Their **Artist** must be exactly `rbxport sandbox`. If it isn't, select
     all 13, choose Song › Info, and set it.
2. **The folder.** File › New › Playlist Folder, named `rbxport sandbox`, at the
   top level (not inside another folder).
3. **The source playlist.** Drag "rbxport dummies" into "rbxport sandbox".
   Add the 13 dummies to it **twice**, so it holds 26 entries. When Music says
   the songs are already in the playlist, choose **Add Anyway**.

**Expect:** a folder "rbxport sandbox" with one playlist, "rbxport dummies",
holding 26 entries, all by "rbxport sandbox". If you just imported the dummies,
wait until Music has finished uploading them to iCloud (the cloud status
column no longer shows them as waiting): the check refuses a track whose
iCloud status hasn't settled.

## 2. The "before" snapshot

This is a read-only, full backup of Music: every playlist with its entries,
plus a copy of the library bundle. It goes in a folder of its own, which
rbxport never prunes. In Terminal:

```sh
cd ~/Programming/rbxport/src-tauri
RBXPORT_MUSIC_BACKUP_TO=~/Backups/2026-11-14-stage1/before cargo test --lib real_music_backup -- --ignored --nocapture
```

**Expect:**
- The first run compiles for a few minutes; the backup itself then takes
  about a minute.
- It prints the path of the new set, such as
  `~/Backups/2026-11-14-stage1/before/music-20261114-2215`. **Note that path**:
  step 11 needs it.
- Then the manifest, over several lines. Its last part must say `"outcome":
  "matched"` under `"verified"`. If it says anything else, stop here.
- If it fails to read Music's library, give Terminal access in System Settings
  › Privacy & Security › Media & Apple Music, and run it again.

## 3. Turn on sending for the sandbox only

In "rbxport local", right-click the iTunes section and choose **Choose
Playlists…**:

1. **Tick "rbxport sandbox".** Its playlists come with it.
2. **Choose "Editing on".**
3. **Tick Send on "rbxport sandbox" only**, and confirm when asked. The
   playlists inside follow it. Leave Send off everywhere else. Leave **Send
   edits to every ticked playlist** and "Send new playlists and folders made
   at the top level" off.
4. **Click OK.**

**Expect:** "rbxport sandbox" and "rbxport dummies" in the iTunes section.
Every other ticked playlist still says Send is off when you edit it.

## 4. The check (canary)

Right-click the iTunes section and choose **Check Sending to Music…**.

**Expect:**
- It asks: Use the folder "rbxport sandbox" and the track "rbxport sandbox NN"
  for the check? (NN is whichever dummy Music lists first.) Click **Use Them**.
- After about 30 s it says the check passed, naming Music 1.5.6 on macOS
  24G517.
- A playlist "rbxport canary" now exists inside "rbxport sandbox" in Music,
  with its name unchanged and no songs.

## 5. Each edit kind, with Undo and Redo

Do each step in "rbxport local". After each one, look in Music too. Undo is
Edit › Undo (⌘Z) and Redo is Edit › Redo (⇧⌘Z).

**Since 282b81e6 (the confirmed view):**
- **Changes show at once:** a change shows in the iTunes section as soon as Music confirms it, in italics with a badge (new, renamed, moved, changed, deleted), and turns plain once Music's library shows it, about 8 s later.
- **No need to wait:** the next step can follow at once.
- **Undoing a just-made folder** (5.4) waits until Music's library lists it, with "Wait a moment: Music's library hasn't shown … yet."; press ⌘Z again a few seconds later. That is expected, not a finding.
- **A new log line:** after each sent event, the log (`~/Library/Application Support/rbxport/logs/`) has a `music_speed` line "Music event sent and read back" with `answer_ms` (Music's own time) and `checked_ms` (rbxport's checks after it). Note them for 5.1 and 5.4.
- **Not a finding:** the warning "Music's library still doesn't show …" with Reload is expected only if Music's library lags by more than 2 minutes. If it appears, say so.

Undo history lives only while the app runs. After a restart, Redo is
unavailable: make the item again instead.

| # | Do this | Expect in Music |
|---|---|---|
| 5.1 | Right-click "rbxport sandbox" › Create New Playlist, name it `stage1 A`. | "stage1 A" appears in the folder, empty. |
| 5.2 | ⌘Z. | "stage1 A" is gone. This is the one delete rbxport ever sends: the undo of its own Create, of an empty playlist. |
| 5.3 | ⇧⌘Z. | "stage1 A" is back (a new playlist with a new ID). |
| 5.4 | Right-click "rbxport sandbox" › Create New Folder, name it `stage1 sub`. ⌘Z, then ⇧⌘Z. | The folder comes, goes and comes back. |
| 5.5 | Open "rbxport dummies", select dummies 01–03 (one row each), and drag them onto "stage1 A". | "stage1 A" holds 01, 02, 03. If the drop does nothing, stop and say so: an earlier drag onto an iTunes playlist once did nothing, and it was never reproduced. |
| 5.6 | ⌘Z, then ⇧⌘Z. | The three go, then come back. |
| 5.7 | Open "stage1 A", select 02, right-click › Remove from Playlist. | 02 is gone; 01 and 03 stay. The track itself is still in the library (search Songs). |
| 5.8 | ⌘Z. | 02 is back, **at the end** (01, 03, 02). That is by design. |
| 5.9 | Right-click "stage1 A" › Rename, to `stage1 A renamed`. ⌘Z, then ⇧⌘Z. | The name changes, back, and again. |
| 5.10 | Right-click "stage1 A renamed" › Move To Folder › "stage1 sub". ⌘Z. | It moves into "stage1 sub", then back to "rbxport sandbox". |
| 5.11 | Right-click "stage1 A renamed" › Delete Playlist, and confirm. | **Nothing changes in Music.** Deletes from the window are never sent in P4b. The edit log notes it as not sent. |
| 5.12 | Open "rbxport dummies", and drag one dummy onto a **real** ticked playlist whose Send is off (any one you don't mind). | **Nothing changes in Music.** rbxport says it was checked, not sent, because Send edits is off for that playlist. The comparison in step 11 proves it. |

Open the edit log (right-click the iTunes section › Show iTunes Edit Log)
after 5.12. **Expect:** every step above shows as sent and checked, except
5.11 and 5.12, which show as not sent.

## 6. A 26-event burst

**A drag carries each song once** (plan §9, "a drag out carries
deduplicated track ids"): dragging all 26 rows of "rbxport dummies" adds 13.
So a full playlist takes two drags, and the 26-event burst is the Remove.
The Stop button is the line "Sending to Music: N of M" under the iTunes
section in the rail, not in the track list.

1. **Create** a playlist `stage1 burst` in "rbxport sandbox" (as in 5.1).
2. **Append twice:** in "rbxport dummies", select all rows (⌘A) and drag them
   onto "stage1 burst". **Expect** 13 added. Drag again: it asks about
   duplicate tracks; choose **Add duplicates**, and leave "Remember my
   choice" unticked. **Expect** 13 more, 26 in all.
3. **Wait 2 minutes.** rbxport reads the playlist again at 30 s and at 2 min.
   - **Expect:** no hold and no banner.
4. **Remove:** open "stage1 burst", select all 26 rows, and choose Remove from
   Playlist. It asks first, because that's the whole playlist; confirm with
   **Remove**.
   - **Expect:** a progress count to 26, then "stage1 burst" is empty, and all 13
     dummies are still in the library.

## 7. Stop halfway

A 13-song drag takes about a second, too short to stop. Stop a Remove
instead:

1. Drag "rbxport dummies" onto "stage1 burst" three times (Add duplicates),
   so it holds 39.
2. Select all 39, Remove from Playlist › Remove, and click **Stop** in the
   rail at once: it takes about 2.5 s, so it is tight.
   - **Expect:** "Stopped after N of 39", and Music holds exactly 39 − N. No
     hold.
3. Press ⌘Z.
   - **Expect:** the N come back, at the end: 39 again.
4. Remove all 39 without stopping. "stage1 burst" is empty.

## 8. A change elsewhere during an edit

iCloud may take minutes to bring a phone's change over, or not at all while
testing. A change made in Music on this Mac tests the same check.

1. In **Music**, drag one dummy into "stage1 burst".
2. Right away, in rbxport, drag all of "rbxport dummies" onto "stage1 burst"
   (Add duplicates, if asked).
   - **Expect** one of three outcomes, all fine; note which:
     - **The change lands during the burst:** "Stopped after N of 13", with
       the reason.
     - **It landed before the drag:** the drag is refused, ""stage1 burst"
       changed in Music since rbxport showed it … Try again once rbxport
       shows the change."
     - **The burst finishes first:** nothing is wrong.
3. Undo what rbxport added (⌘Z), so "stage1 burst" holds only Music's song.
   If the Undo refuses, select rbxport's rows and use Remove from Playlist.

## 9. Quitting Music during a burst

1. Drag "rbxport dummies" onto "stage1 burst" five times (Add duplicates),
   so the Remove takes a few seconds (about 4 s in stage 1).
2. Select all, Remove from Playlist › Remove, then at once ⌘Tab to Music and
   **quit it** (⌘Q).
   - **Expect** one of two outcomes:
     - **A clean stop** ("Stopped after N of M: Music quit or restarted
       during the edit.") if Music quit between two sends. No hold.
     - **An unknown outcome** if Music quit during a send. The banner then says
       sending is suspended and "stage1 burst" is held.
3. Open Music again. Check what "stage1 burst" holds against what rbxport says.
4. If there's a hold, click **I've Checked It in Music** in the banner.
   - **Expect:** the banner clears, and sending works again.
5. Remove the rest, so "stage1 burst" is empty.
6. **Expect in the log:** "entry ids rewritten" on "stage1 burst" after
   Music reopens. Music numbers a playlist's entries afresh when it
   relaunches; rbxport finds the songs under their new ids. Not a finding.

## 10. The check again

Right-click the iTunes section › **Check Sending to Music…**.

**Expect:** it passes, and "rbxport canary" is empty with its own name.

## 11. The "after" snapshot and the comparison

Wait 2 minutes after the last edit. Then, in Terminal:

```sh
cd ~/Programming/rbxport/src-tauri
RBXPORT_MUSIC_BACKUP_TO=~/Backups/2026-11-14-stage1/after cargo test --lib real_music_backup -- --ignored --nocapture
cd ..
node scripts/music-backup-diff.mjs "<before path from step 2>" "<after path printed just now>"
```

Use the two exact paths the backups printed, each in quotes. The script
refuses a set that wasn't verified, didn't finish, or is newer than the
"after" one, and exits 2 without comparing.

**Expect:**
- **Inside "rbxport sandbox":** "stage1 A renamed", "stage1 sub", "stage1
  burst" and "rbxport canary" are new. Nothing else changed there.
- **Outside the sandbox:** "no changes". The one known exception is an Apple
  Music playlist that updates itself, such as "Footwork"; it would show here
  too. Anything else is a finding.
- **Smart playlists:** Music's own changes, such as Recently Played. Fine.
- **Tracks in no playlist any more:** "none".
- **The last line's exit code** (`echo $?` right after): 0 is clean; 1 means
  something outside the sandbox changed, or a track dropped out of every
  playlist.

## 12. Send it to Claude

Paste the comparison's output, and say which outcomes you saw in steps 8 and
9. Claude then reads the journal and the log itself:

- the journal: `~/Library/Application Support/rbxport/backups/music-link/music-journal.jsonl`;
- the log: `~/Library/Application Support/rbxport/logs/`.

Claude looks for:
- every event sent and checked;
- the hard-rule check passing on every Remove;
- the timings (§9.11);
- and whether "entry ids rewritten" appears, which would mean iCloud
  rewrites entry ids.

Stage 2 starts only after that review.

## Result (2026-11-15)

Stage 1 passed in "rbxport local" (built from b3fcdd6f):
- **The comparison:** exit 0. Outside the sandbox no changes; no smart
  playlist changed; no track left every playlist.
- **The journal since the "before" set:** 75 edits, 483 events sent, each
  applied and read back. Every Remove (225) read back
  `removed_in_library: true`. Every delete sent (7 playlists, 1 folder) was
  the Undo of rbxport's own empty Create in the sandbox.
- **Timings, 462 events:** `answer_ms` p50 15, p95 31, max 81 (the first
  Create: Music's time is not the slow part); `checked_ms` p50 47, p95 66,
  max 578.
- **Outcomes:** step 8, the drag was refused (Music's change came first);
  step 9, a clean stop after 10 of 68. "Entry ids rewritten" appeared only
  after Music relaunched.
- **Findings:** Remove from Playlist was greyed in the menu over rows the
  library doesn't hold (fixed, b3fcdd6f); the stop reason when Music quit
  read as a mismatch (reworded); this doc's burst steps assumed a drag
  carries duplicates (rewritten above). A drop once waited about 8 s with
  no feedback, for later.
