# Music.app live link (the iTunes source)

Status: **draft for review**, 2026-11-11. The requirements come from an
interview with the user. The technical findings come from read-only research:
Music 1.5.6's scripting dictionary on macOS 15, the iTunesLibrary SDK headers,
static string inspection of AMPLibraryAgent and rekordbox 6.8.5, and web
sources. Nothing has been run against a real Music library yet. Each claim is
marked as either **[verified]** or **[unverified → spike]**.

**The overriding constraint.** The user's Music library and rbxport library
represent years of curation. Losing music, losing playlists or corrupting
either library is unacceptable. Every design choice below bends toward that.
When safety and a requirement conflict, safety wins, and the conflict is
listed in §8.

---

## 1. Requirements (agreed with the user)

| ID | Requirement |
|---|---|
| R1 | A separate **iTunes** source on the source rail, beside Collection and Devices, named "iTunes" as elsewhere in rbxport and rekordbox. |
| R2 | Only **ticked** Music playlists and folders appear. Ticking happens in a *Choose playlists…* control inside the iTunes section. Ticking a folder covers its current **and future** children. The Sync Manager stays as it is. |
| R3 | Playlist edits made in rbxport go to Music: add and remove tracks; create, rename and delete playlists; create folders; move playlists between folders. **Dropped tracks go at the end. Reordering tracks has been dropped** (see §4.3). |
| R4 | **Live in both directions.** An rbxport edit appears in Music within seconds. A change made in Music or on the phone appears in rbxport as soon as it reaches this Mac. |
| R5 | Music is the **only source of truth** for iTunes playlists. rbxport shows an edit immediately, writes it through to Music, and checks the result (§3). |
| R6 | If Music is closed, rbxport launches it **hidden**. |
| R7 | Tracks without a local file (Apple Music catalog, or not downloaded) **never appear** in rbxport. Edits keep their positions in Music unchanged. |
| R8 | Smart playlists and Apple-made playlists can be ticked but are **read-only**. |
| R9 | Every track in a ticked playlist is **auto-added to the Collection and analysed**. If the user does Remove from Collection on such a track, it comes back while it is still in a ticked playlist. |
| R10 | rbxport **never copies, moves or deletes audio**. The Collection points at the files where Music has them. If Music copies a file when rbxport adds it, rbxport repoints to Music's copy and leaves the original alone. If Music moves a file because *Keep Music Media folder organized* is on, rbxport follows it. |
| R11 | Collection tracks can be dragged into iTunes playlists. If Music lacks the file, rbxport adds it to Music first. **FLAC and OGG are refused with a note.** |
| R12 | A ticked playlist can be **exported straight to USB** from the iTunes section. |
| R13 | **Track details sync both ways** for tracks in ticked playlists, including edits made in the Collection: title, artist, album, genre, year, rating and comment. **The newest change wins.** BPM goes **one way**, from rbxport's analysis into Music's BPM field. |
| R14 | **First link:** before anything is written, rbxport shows a diff of the details that already differ. The user chooses Music or rbxport per field (in bulk) or per track. |
| R15 | ⌘Z undo for iTunes edits. Each delete gets exactly one confirmation. When it crosses an S8 threshold, that confirmation is the S8 one (§8c item 1). A **snapshot** of the affected playlists is taken before every write. If a ticked playlist suddenly shrinks a lot, rbxport shows an **alert only**. |
| R16 | **Backups:** the rbxport library ZIP (the existing feature), a copy of the Music library bundle, and a playlist export (Music XML plus m3u8, with paths and persistent IDs). They are taken **before the first write of each session and at least daily**. |
| R17 | Each guard protects only the library it is about. Library Protection and a running rekordbox block **master.db** writes: auto-add, analysis and inbound details. Those wait quietly and catch up later. **Music playlist edits stay live** under both guards. The full design, delegated to a UX evaluation by the user, is in §4.8. |
| R18 | Where the feature lives (upstream, a fork, or split). **Undecided** (§7). |
| R19 | **Unchanged for people who don't use it.** The link is off by default. While it is off, rbxport looks and behaves exactly as today: no rail button, no permission prompts, no helper process, no framework loaded, no files created, no CPU or memory cost, and the existing iTunes import and Sync Manager column are untouched (§4.11). |

### Non-goals

- rbxport's own playlists are not mirrored into Music. The only path into an iTunes playlist is a drag.
- Smart playlist rules are never edited.
- Tracks are never deleted from Music's *library*, only taken off a playlist. Audio files are never deleted.
- Playlists inside a Music folder cannot be ordered by hand, because Music sorts them by name **[unverified → spike]**.
- Large drops are never restored automatically.
- macOS only. Linux already hides iTunes. Windows Music has no scripting.
- No need for `Library.xml`. The existing XML import stays as it is.

---

## 2. Model: Music is the truth, with verified write-through

rbxport keeps **no editable copy** of the iTunes playlists. What it holds:

1. **Read cache.** The last state read from Music. It is only replaced by a new read, never edited locally.
2. **Pending overlay.** In memory only. Edits the UI shows before Music confirms them. It is discarded on restart.
3. **Link store.** A sidecar SQLite file in the app-support folder, **not** in master.db, so rekordbox's schema is never extended. It holds:
   - the ticked set, as Music persistent IDs;
   - the mapping from Music track persistent ID to rbxport content ID;
   - per-field baselines for the detail sync;
   - the snapshot journal (append-only);
   - the queue of operations.

**Why not a synced copy?** A second sync engine on top of iCloud's can push a
stale copy back over phone edits. It can also take in a transient partial
iCloud state and later replay it as real deletions. iCloud is what cost the
user HOUSE and Disco in September 2026, so the design must never amplify an
iCloud glitch.

---

## 3. Safety contract

These are code-level invariants. Each has a test, and any change to one needs a
deliberate review.

| # | Invariant |
|---|---|
| S1 | **Typed write layer.** The Music writer accepts only typed operations: `AppendTracks`, `RemoveEntries`, `CreatePlaylist`, `CreateFolder`, `Rename`, `MovePlaylist`, `DeletePlaylist`, `DeleteFolder`, `AddFileToLibrary`, `SetTrackFields`. None of them can express *delete from library playlist or source*, which would remove a track from the whole library, from every device and from iCloud. A test fails if such an Apple Event can be built. **The user requires this:** deleting a track from the Music library must be impossible from rbxport, and not just unused. A second check runs on the raw Apple Event at the one place events are sent (§8c item 3). |
| S2 | **Checked targets.** A write target must be a ticked `user playlist` or `folder playlist` with `smart = false`, `genius = false`, `special kind = none`, and not a subscription playlist. This is checked against Music just before every write. |
| S3 | **No file operations.** rbxport makes no file-system writes to audio files (R10). |
| S4 | **No master.db writes while rekordbox runs.** Every master.db write goes through the existing writer, edit gate and history. |
| S5 | **Precondition and read-back.** Before each Music write, rbxport reads the target's live ordered persistent IDs and compares them with what the UI showed. A mismatch is a refusal with a conflict. After the write, rbxport reads back and checks the result. There are no blind retries: a retry always re-reads Music first. |
| S6 | **Snapshot before write.** The affected playlists (ordered persistent IDs, paths, names, parent) are journalled before every write. |
| S7 | **Backups first.** The backups in R16 must have succeeded before the first write of a session. If a backup fails, the link stays **read-only** and says why. |
| S8 | **Circuit breakers.** (Superseded by §8c item 1. A playlist delete is counted as the `RemoveEntries` that empties it.) A single operation or sync pass is **held for confirmation** in any of these cases: it would remove more than max(20, 10 %) of a playlist's entries; it would delete a playlist of more than 50 tracks or a non-empty folder; or it would change one detail field on more than 25 tracks. This applies **in both directions**. If iCloud wipes ratings in Music, that must not flow silently into the Collection. Playlist shrinkage that starts in Music only alerts (R15), because it changes nothing in rbxport. |
| S9 | **Never empty a field automatically (proposed).** An inbound change from a non-empty value to an empty one, for example a rating going to 0 or a comment to blank, is never applied automatically. It joins the held changes. |
| S10 | **Kill switch and dry run.** *Pause iTunes link* stops all writes immediately. A dry-run mode logs the planned Apple Events without sending them. |
| S11 | **One write at a time.** A single serial worker sends Music writes, with at most one in flight. |
| S12 | **Guards checked when the write happens.** The backend needs a mirror of Library Protection. Today only the AppleScript bridge has one (`refuse_if_protected`), and it treats "not reported yet" as protected. The link's background writer checks that mirror, and checks for rekordbox, at the moment it writes, not when the work is queued. |
| S14 | **No playlist reference before iCloud knows the file.** iCloud has been reported to silently truncate a playlist that references a local file it hasn't registered yet: 15 entries became 3 after about 15 s (developer.apple.com/forums/thread/844902). After `add` (R11), the new track goes into the user playlist only once its `cloud status` is no longer `unknown`. Until then the drop shows *Waiting for iCloud…*. |
| S13 | **Music edits are never queued.** A Music edit happens now or fails visibly. If Music is busy, the optimistic change is undone with *Try Again*. Replaying stale intentions later is forbidden, for example deleting a playlist that has since been refilled on the iPhone. |

---

## 4. Architecture

### 4.1 Reading Music live

- **iTunesLibrary.framework (`ITLibrary`)**, the same way rekordbox 6.8.5 reads it [verified: rekordbox imports `ITLibrary`].
  - It gives the playlist tree (`persistentID`, `parentID`, `kind`, `distinguishedKind`, ordered `items`). For tracks it gives `location` (nil when cloud-only), `cloud`, `drmProtected` and the track details [verified: headers].
- **Run it in a short-lived helper binary inside the app bundle.** ITLibrary keeps the whole library in memory, and rbxport's idle budget is 120 MB. The helper writes a compact snapshot and exits.
- **Change detection on macOS 13 and later.** Listen for `ITLibraryDidChangeNotification` [verified: header]. Debounce it (500 ms after the last notification, at most 5 s), reload, then diff the ticked playlists only.
  - rbxport's own writes come back as diffs with nothing in them.
  - Phone edits arrive through AMPLibraryAgent's iCloud push and should fire the same notification [unverified → spike].
- **macOS 11 and 12 fallback** (rbxport's minimum is 11.0): reload when the app comes to the front, every 60 s while the iTunes source is visible, and from a manual *Reload iTunes library*, which rekordbox has too.
- **Permissions and signing:**
  - `NSAppleMusicUsageDescription` and the Media & Apple Music prompt.
  - A code-signed build. Neither is in `src-tauri/Info.plist` today.

### 4.2 Writing to Music

- **How.** Raw Apple Events from Rust (`NSAppleEventDescriptor`, objc2 is already a dependency) on one serial worker thread.
  - This gives exact error codes (-1743, -600, -1712, -1728), avoids script injection, and works off the main thread.
  - It needs the `com.apple.security.automation.apple-events` entitlement and `NSAppleEventsUsageDescription`.
  - `AEDeterminePermissionToAutomateTarget` shows the permission state without prompting.
- **Addressing.** Playlists by persistent ID. Tracks through a cached map from persistent ID to `id`, built from one bulk read. Commands send *lists* of references in one event.
- **Music closed.** Launch it with `NSWorkspace` (`activates = NO`), then wait until a `version` event answers.

| Operation | Music scripting | Notes |
|---|---|---|
| Add tracks | `duplicate {refs} to P` [verified: sdef] | **Always appends** [unverified → spike]. One event per batch. |
| Remove tracks | `delete` the specific entries of P | Delete one entry by its per-entry `id` when a track appears twice [unverified → spike]. |
| Create playlist or folder | `make new user playlist` / `make new folder playlist` [verified: sdef] | `at folder` is not verified. The fallback is to make it, then `move`. |
| Move into a folder | `move P to F` [verified: sdef]; `parent` is read-only | The specifier for moving to the top level is unknown → spike. |
| Rename | `set name` [verified: sdef] | Names are not unique, so always key by persistent ID. |
| Delete playlist or folder | `delete P` | Deleting a folder probably deletes its children [unverified]. A non-empty folder needs a confirmation that lists them. |
| Add a file to Music | `add POSIX file … to P` returns the new track [verified: sdef] | Music may copy the file (R10: repoint to the copy). FLAC and OGG are refused before sending. |
| Track details | `set` name, artist, album, genre, year, rating, comment, bpm | Ratings are 0–100 in Music and 0–5 stars in rbxport. Compare in **stars**, so a half-star value in Music doesn't bounce back and forth. |
| Reorder or insert at a position | **Not supported** (`index` is read-only, `move` takes playlists only) [verified: sdef] | Dropped by the user. **PENDING:** a second independent check is running (§4.3). |

### 4.3 Reordering (dropped)

The only route found is a rewrite: remove every entry from the first changed
position onward and re-add them in the new order. Moving one track to the top
of HOUSE rewrites about 900 entries. Each one gets a new "date added to
playlist", and iCloud syncs it as one large edit. If that edit fails halfway,
the playlist is left truncated. The user dropped reordering on that basis,
subject to confirmation.

**Verified independently: no supported route exists.**
- **Music's scripting dictionary:** `index` and `date added` are read-only, and `move` takes playlists only.
- **MusicKit:** every `MusicLibrary` write is `@available(macOS, unavailable)` in the 14.5 and 15.5 SDKs.
- **The Apple Music web API:** its only write appends.
- **Other apps:** Lexicon, FreeYourMusic and Music Assistant all document that they cannot reorder.

**Unsupported routes, kept only as a future spike:**
- An undocumented AppleScript `move <track of P> to end of P`. It worked on Catalina-era Music and is unverified on 1.5.x.
- Music's own *Copy to Play Order*, which works only through UI scripting and only for a single-column sort.

**If reordering ever returns,** it uses the minimal diff: keep the longest in-order run of entries and re-add only the rest. That means re-adding only what is out of order, not the whole tail after the first change.

**What follows from dropping it:**
- Dropped tracks always go at the end.
- Dragging rows to reorder is turned off inside iTunes playlists.
- *Undo of a remove* re-adds the track **at the end**, not in its old position (§8, Q2).

### 4.4 Identity and files

- **Keys.** Music persistent ID (64-bit, hex `{:016X}` over Apple Events) mapped to an rbxport content ID in the link store.
- **Matching an existing Collection track**, in order:
  1. the exact `FolderPath` (master.db matches on exact `FolderPath =` today [verified: `rbl-db/src/write.rs`]);
  2. an **NFC-normalised** path, because macOS file names are often NFD (#458 already hit this);
  3. the file's inode (`rb_file_id`, `file_id.rs`).
  
  If none of these match, rbxport creates a new Collection track.
- **When Music's `location` changes** for a persistent ID (*Keep organized*, or a copy on add), rbxport moves the content row with the existing `relocate` [verified: `write.rs`]. Cues and analysis are kept.
- **Hidden tracks.** Cloud-only and DRM tracks are filtered from the view (R7) but stay in the snapshot. Writes address entries by ID, so their positions in Music are untouched.

### 4.5 Auto-add and analysis (R9)

- Tracks in ticked playlists are added through the existing import path, in batches, under the edit gate. They are then queued for background analysis.
- **Initial details come from Music**, not from the file's tags. Music is where the user curates.
- A track removed from the Collection is re-added on the next pass while it is still ticked. Tracks are **never** removed from the Collection automatically. Unticking, or a track leaving a playlist in Music, leaves the Collection alone.

### 4.6 Detail sync (R13, R14)

- **A three-way merge per field**, against the baseline in the link store:
  - If only one side changed since the baseline, take that side.
  - If both sides changed, the newer one wins. Music's side is its track `modification date`, or rbxport's time of observing the change. rbxport's side is `djmdContent.updated_at`.
  - Whether Music's date moves on metadata edits, and not only on file changes, is **[unverified → spike]**. If it doesn't, rbxport uses the time it observed the change.
- **BPM** is written one way, from rbxport to Music, after analysis.
- **The first link** runs the diff in R14 and writes nothing until the user decides.
- **S8 and S9 apply** to every pass.

### 4.7 Undo (R15)

- iTunes edits are recorded as **reversible inverse operations**. They go through the same precondition check, so an undo is refused if the playlist has changed since, for example from the phone.
- **Undoing a delete** recreates the playlist from the snapshot as a **new** playlist with a new persistent ID, and the ticked set is updated.
- This extends rbxport's history, which currently treats external targets such as USB sticks as *External* with no undo [verified: `docs/reference/library-undo.md`].

### 4.8 Library Protection and rekordbox (R17)

**Rule: each guard protects only the library it is about.** The precedent is
in the code. `device_library::edit_refusal` lets a USB stick be edited with
Library Protection on, and refuses only while rekordbox is running. USB export
and SYNC also run under protection. rekordbox never writes Music, and
rbxport's backups don't cover Music, so neither guard could keep its promise
there.

| State | Music playlist edits | Auto-add, analysis, inbound details (master.db) | Details sent to Music | What the user sees |
|---|---|---|---|---|
| Neither guard on | Live | Live | Live | Progress only: "Adding 12 tracks from Music", "Analyzing…" |
| Library Protection on | Live | **Wait** | New Collection edits are refused, as today. Earlier ones still go out, because sending only *reads* master.db. | A banner in the iTunes section with a count and *Turn Off Library Protection…*. The existing read-only chip. Rows not yet in the Collection are marked. |
| rekordbox or rekordboxAgent running | Live | **Wait** | Same as above | Banner: "12 tracks will join your Collection when rekordbox quits" (it names the agent if only the agent is running) |
| Automation permission declined | Greyed out | As the guards allow | Wait | Banner with *Open System Settings*, and a dot on the rail |
| Media & Apple Music declined | Nothing readable | — | — | An empty section with *Open System Settings* |
| Music closed | Music launches hidden, with "Opening Music…" | Not affected | Music launches hidden if something is waiting to go | — |
| Music busy or not answering | Shown at once. "Waiting for Music…" after ~5 s. Undone with *Try Again* after ~30 s (S13). | Not affected | Retried quietly | Red only for the failed edit |

- **Linking is not a silent exception to Library Protection.** If protection is on, the *Choose playlists…* sheet offers to turn it off, through the existing unlock flow with its backup check. *Not Now* still leaves the Music side live.
- **Library Protection is not widened to cover Music.** The copy under the toggle reads: "Protects your rekordbox library. Music playlists and USB sticks are edited where they live."
- **Catch-up works from current state, not by replaying a queue.** It runs when protection is turned off, when rekordbox quits (the existing 2 s `librarySummary` check), or at launch. It re-reads the ticked playlists, adds what is missing and merges details against the baselines.
  - Baselines move **only when a change actually lands**.
  - A field with an inbound change still waiting is **never pushed out** to Music.
  - Large catch-ups ask once before running: more than 100 adds, or more than 25 detail changes. This works together with S8.
- **Catch-up has no undo**, like imports and analysis today.
- **The rail dot appears only when the user must act**: a permission is off, a Music edit failed, or a shrink alert fired. It never appears just for "waiting", or protection users would see it forever.
- **Waiting work never shows as red.** It never goes through `refuse()`.

### 4.9 Backups and restore (R16)

- **rbxport library.** The existing ZIP backup (`backups::create`). It needs rekordbox closed.
- **Music library bundle.** A copy of `~/Music/Music/Music Library (original).musiclibrary`. The copy must be **consistent**: Music may be writing `Library.musicdb` while it is taken. Use an APFS clone while Music is idle, or quit and relaunch Music hidden **[unverified → spike]**.
  - A local restore is only valid with *Sync Library* turned off first. Otherwise iCloud may overwrite it. This is documented in the restore flow.
- **Playlist export.** For every ticked playlist, or all playlists: Music XML (the `export` command in the sdef [unverified → spike]) **and** rbxport's own m3u8 plus JSON (persistent IDs, paths, order). This is the cloud-independent way back.
  - A restore rebuilds the playlist as a **new** playlist. It never writes into the damaged one.
- **When.** Before the first write of each session, and at least daily. Retention: keep at least 14 sets, never delete the oldest set automatically, and warn when disk space runs low.

### 4.10 UI

- **iTunes source on the rail.**
  - A tree of the ticked folders and playlists, plus a *Choose playlists…* button.
  - Status in the section header: *Live* / *Paused* / *Read-only: reason* / *Waiting for Music*.
  - A badge on the rail icon when not *Live*.
- **Context menu:** New playlist, New folder, Rename, Delete…, Export to device, Untick.
- **Drops:** append. A refused drop explains why (FLAC, a read-only playlist, a held write).
- **Conflict or refusal toast:** "HOUSE changed in Music since you started. Your edit wasn't applied. Showing Music's version."
- **Big-drop alert:** "HOUSE lost 870 tracks in Music. A snapshot from 14:02 is available." with *Open snapshots* and *Dismiss*.
- **First-link diff sheet:** grouped by field. Per field, choose *Use rbxport* or *Use Music*, with per-track overrides.
- **Permissions are asked during setup** (*Choose playlists…*), never at the first drag:
  1. a short explanation;
  2. the Media & Apple Music prompt, for reading;
  3. the Automation prompt, for editing, with Music opened hidden so macOS can ask.
  
  If Automation is declined, the link is read-only but still live.
- **Export check:** "8 of 64 tracks in Friday aren't in your Collection yet, so they won't be exported." Buttons: *Export 56 Tracks* / *Cancel*.
- **Delete confirmations** say the playlist is also removed from the user's iPhone and other devices.

### 4.11 Off by default, no footprint (R19)

- **The toggle.** The link is turned on under **View › Layout › Media Browser › iTunes**. rekordbox has an iTunes source checkbox in that same place, and `ViewPane.tsx` notes that rbxport currently shows only Explorer.
- **While it is off:**
  - no rail button;
  - no helper process;
  - iTunesLibrary is **not loaded** (it is `dlopen`ed only when the link is on, so the binary doesn't link it);
  - no notification observers and no Apple Events, so **no permission prompts**;
  - no link store and no Music backups;
  - no changes to undo history, menus, context menus or the Sync Manager;
  - File › Import iTunes Library behaves as today.
- **Bundle.** The iTunes UI is a lazily loaded chunk, so the initial bundle budget doesn't move.
- **Info.plist usage strings** never prompt on their own. They only matter when the API is used. If the feature is split (§7), the Automation entitlement exists only in the fork.
- **Turning it off** stops the helper and observers immediately. It keeps the Collection tracks that were auto-added and keeps the link store, so turning it back on resumes without a new first-link diff. *Forget iTunes link data* deletes the store.
- **Tests:**
  - With the link off, startup makes no ITLibrary or Apple Event call; a spy fails the test if one is made.
  - The rail, menus and Preferences render identically to today, as a snapshot test.
  - The perf budgets are unchanged.

---

## 5. Phasing

Each phase starts only after its spikes pass under the protocol in §8c item 4.
That protocol replaces the earlier requirement for a test account. Each phase
then gets a dogfood period on the real library with backups (R16) and dry-run
checks. Phases 1 and 2 add value even if write-back never ships.

| Phase | Content | Writes to |
|---|---|---|
| P0 | Spikes (§6) | the sandbox in the real library (§8c item 4) |
| P1 | Live read-only iTunes source, picker, export straight to USB | — (USB only) |
| P2 | Backups, snapshot journal, restore-as-new-playlist | backup folder |
| P3 | Collection auto-add, relink on file moves | master.db |
| P4 | Playlist writes and undo | Music |
| P5 | Drag into iTunes, add file to Music | Music |
| P6 | Detail sync, first-link diff, BPM | Music + master.db |

## 6. Spikes (method for each spike in §8c item 4; `log stream --predicate 'process == "AMPLibraryAgent"'` running)

1. **ITLibrary freshness.** Which notification fires, and how quickly after an edit made in the UI, by script, and on the phone? Does it work with Music closed? How long does a reload take, and what is its RSS on a library of the real size?
2. **Every operation in §4.2.** Measure latency and persistent IDs before and after. Check that the cloud-edit types logged never include a library-wide track delete.
3. **Duplicate entries.** Look at `id`, `database ID` and `persistent ID`, then delete exactly one entry.
4. **`add`.** Try it with copying on and off, with a file Music already has, and with WAV, AIFF and FLAC.
5. **Folders.** Delete a folder that has children. Move a playlist to the top level. Try `make … at folder`.
6. **Offline conflict.** Take the Mac offline, edit on the phone, make a different scripted edit on the Mac, then reconnect.
7. **Track `modification date`.** Does it move on a rating or comment edit?
8. **A consistent Music bundle copy.** Is a clone made while Music is running internally consistent?
9. **Permissions** in a signed build. Which process gets the credit?
10. **Paths.** Compare ITLibrary locations with master.db `FolderPath`: count exact matches, NFC matches and misses, read-only on the real library.

## 7. Where it lives (undecided)

- **Upstream (chrisle/rbxport)** requires a rekordbox counterpart.
  - **P1** has one: rekordbox reads iTunes through ITLibrary and has a linked one-way *Synchronize iTunes playlists* [verified: rekordbox strings].
  - **P2's** playlist export is close to that.
  - **P3–P6 (write-back)** have no counterpart.
- **Split.** Upstream gets P1 and P2, plus a capability seam: the iTunes source reports which edits it allows, and upstream allows none. A fork turns the edits on behind a `music-write` cargo feature. Only the fork's Info.plist carries the Automation entitlement.
- **Fork only.** The whole plan, with the requirements above.

## 8a. Revisions after review (they supersede the text above where they conflict)

Four Opus reviews ran on 2026-11-11, covering data safety, technical
feasibility, product consistency, and a review from a rekordbox and iTunes DJ's
point of view. These fixes change none of the user's decisions:

**Safety**

1. **Detect a restore or a database swap.** The link store records master.db's identity (DBID) and a high-water mark (max `rb_local_usn`) after each pass. If, at start-up, the identity differs or the mark has gone *backwards*, rbxport has been restored from a ZIP or a rekordbox backup. The link then goes read-only and the R14 diff runs again with no defaults. The same applies to Music: the link store records the Music library's identity (the persistent ID of its library playlist). If that changes, because of an Option-launch, a restored bundle or an iCloud rebuild, the link pauses ("a different Music library is open"). It never reads missing IDs as deletions. *Test: restore an older fixture and assert that zero `SetTrackFields` writes happen.*
2. **The R14 diff runs for every existing Collection track that enters scope**, not only at the first link: a new tick, a new child of a ticked folder, the link turned back on, a library restore. Music's details are used as-is only for rows the link itself has just created. For R11 drags, rbxport is the source of truth.
3. **Relocate is guarded.**
   - rbxport follows Music's `location` only when all of these hold: Music's location changed against the baseline; the old path is gone; the new path exists; no other live row holds it; and size and duration match.
   - Otherwise it records a conflict.
   - It never relocates when the location becomes nil (Remove Download).
   - When the user relocates a track in rbxport, that mapping is marked *diverged* and is no longer followed.
   - rbl-db `relocate` gets a new refusal: "another live row holds this path".
4. **NFC matching moves into the writer's duplicate check**, so every import path shares it. An inode match also requires the same device and the same size.
5. **Indeterminate writes.** A timeout (-1712/-609), a crash or sleep between write and read-back makes the outcome *indeterminate*. That playlist is locked until a fresh read settles what happened. A retry is always recomputed from that fresh read, so a second append never doubles the entries. The snapshot journal is written with `synchronous=FULL` and fsynced *before* the Apple Event is sent. The persisted "queue of operations" in §2 is **removed**.
6. **No unfollowable file moves (this replaces S3).** "rbxport makes no file writes itself, and never causes a Music-side file move it cannot follow at once."
   - While master.db is guarded, outbound title, artist, album, album artist, disc and track pushes are held for files inside Music's media folder.
   - Batches that would move files get their own confirmation, which counts the moves.
7. **Merge clocks.** Row-level `updated_at` changes with analysis, relocate and play counts, and Music's `modification date` is a content date. Neither can decide "newest wins" per field. So:
   - The link store keeps **per-field observation times**, using ITLibrary's `modifiedDate` (an absolute NSDate), not the Apple Event's local-time date.
   - If only one side changed, that side is taken.
   - If **both** sides changed, the change is **held for the user** (see §8, Q8).
8. **S8 counts over a rolling 24 h window**, per field and per playlist, so a glitch spread over many passes still trips it. (§8c item 1 replaces the 24 h window with a checkpoint.) `SetTrackFields` gets a compare-and-set: it writes only if Music's field still equals the baseline. BPM is written only when Music's BPM is empty or equals what this Mac last wrote, rounded (master.db stores BPM ×100).
9. **Computed ratings** (`rating kind = computed`, inherited from an album rating) count as unset, in both directions.
10. **S14 widened.**
    - `add` goes to the library only, *without* `to P`; a separate `duplicate` follows once `cloud status` has settled.
    - It applies to every `AppendTracks` whose tracks are unsettled, and only while Sync Library is on.
    - There is a timeout, and a defined set of final states.
    - Delayed re-reads at about 30 s and 2 min alert, with the snapshot, on any mismatch.
11. **Folder delete** is allowed only on an **empty** folder; children are deleted first, each confirmed. Undoing a delete restores the playlist as "HOUSE (restored 14:02)", never deletes anything automatically, and reports any entries it could not re-add.
12. **Shrink and vanish alerts.**
    - They also fire when a ticked playlist or folder **disappears**, which is what happened in September.
    - While a playlist's alert is open, that playlist is **read-only** in rbxport, so the next edit isn't built on a truncated state.
    - The alert clears itself if the count recovers.
    - Smart and Apple playlists are left out.
    - The alert offers *Restore as new playlist*.
    - Exporting to USB a playlist that shrank recently warns first.
13. **Counts include hidden entries.**
    - Headers show Music's real count: "64 tracks · 12 not downloaded".
    - Delete confirmations, S8 and the alerts use the full count.
    - "No local file" means `location == nil`. A file on an offline drive shows as *missing*, as in the Collection, and isn't hidden, so it doesn't trip the alerts.
14. **rekordbox mid-write.** `is_rekordbox_running` is checked again before commit, with a rollback if it has appeared. Auto-add batches stay small. Catch-up waits a grace period after rekordbox quits.

**Backups**

15. **S7 is split per guard.** Music backups (bundle and playlist export) gate Music writes. The ZIP gates master.db writes. (The ZIP *does* run while rekordbox is open, per backups.md; §4.9 was wrong.)
16. **The playlist export is the primary artefact.** It is checked against the live entry counts, and written from `export … as XML` *without* `to` by rbxport itself.
    - The bundle is copied only when its mtimes are stable for N s before and after; otherwise it is skipped with a note.
    - Music is **never** quit for a backup.
    - The bundle's location is read from Music's preferences, not hard-coded.
17. **Retention and disk space.**
    - A new ZIP is skipped if the USN is unchanged.
    - Retention is tiered, and the pre-first-link set is always pinned.
    - The link goes read-only when free space drops below max(10 GB, 2× the size of a set), instead of filling the disk.

**Technical**

18. **Change detection lives in the long-running main process.**
    - Observe `ITLibraryDidChangeNotification` with `NSNotificationSuspensionBehaviorDeliverImmediately`, because rbxport is in the background while the user edits in Music.
    - Resolve the name through `dlsym`.
    - Also trigger on `Library.musicdb` mtime and FSEvents, which is cheap and covers macOS 11–12; this replaces the 60 s full reload.
    - The helper only produces snapshots. Whether a long-lived helper calling `reloadData` beats relaunching it is a spike.
19. **The Music worker never takes `edit_gate`**, so a backup or analysis can't block a Music edit, and an Apple Event can't stall the app. master.db follow-ups (relocate, import) run as short gated sections that re-check state.
20. **History entries are tagged with their target.** Music entries undo without opening the master.db writer, so undo works while rekordbox runs. Clearing history for master.db reasons does not drop Music entries. Auto-add records no history and does not end the user's Redo branch.
21. **Entry addressing.** The precondition read fetches `{id, persistent ID} of every track of P`. Deletes target `track id N of user playlist id M`, with the container class-typed `cUsP`, so a stale id can never resolve to the library playlist. Persistent IDs are compared as `u64`, not as hex strings.
22. **USB export identity.**
    - Music playlists export under a synthetic **iTunes** folder on the stick, with their own identity namespace.
    - So a Music "HOUSE" can never take over the stick's rekordbox "HOUSE", which `playlist_ids` would otherwise match by name.
    - Sync Manager's SYNC keeps them (`keep_unlisted`).
    - *Test: a rekordbox playlist and a Music playlist with the same name.*
23. **Permissions and launch.**
    - Use `NSWorkspaceOpenConfiguration.hides = YES`; `activates = NO` alone does not hide Music.
    - `AEDeterminePermissionToAutomateTarget` needs Music running and must be called off the main thread.
    - Add the Apple Events entitlement and the usage strings to the main bundle. These prompt nothing on their own, so R19 holds without a fork-only split.
    - Dev builds: the permission goes to the terminal, and ad-hoc signing resets grants.
24. **R19 precision.**
    - The View › Layout checkbox only *shows* the section. Consent (and the permission prompts) happen in *Choose playlists…*.
    - The Preferences snapshot test excludes that one new checkbox.
    - iTunes playlists are **not** in AppleScript's `every playlist`, so existing scripts can never touch Music.
    - Rail shortcuts to iTunes playlists hide while the link is off.
    - Sync Manager's iTunes column shows a note pointing to the link.
    - Idle RSS and CPU are manual targets, measured by hand and reported in the PR.
25. **Phasing.**
    - P2 (Music backups) moves to just before P4, since backups only matter once rbxport writes to Music.
    - P1 is a candidate for upstream only through a `needs-product-decision` issue (CONTRIBUTING, parity rule 5), and only after confirming that rekordbox exports iTunes playlists to USB.

## 8b. Decisions revised by the user after review (2026-11-11)

- **R9 → import on use, as rekordbox does.** rekordbox adds an iTunes track to the Collection only when it is dragged into a playlist, loaded onto a deck or exported [recalled, not checked in rekordbox].
  - Tracks in ticked playlists are **not** auto-added.
  - They are imported, as one user-triggered write under the usual guards, when the user exports, drags, loads or analyses them.
  - Remove from Collection works normally, with no re-adding.
  - This drops the auto-add catch-up and its banners from §4.5 and §4.8. The R12 export check then offers *Add, analyse and export* when no guard is on.
  - P3 shrinks to "import on use + relink"; P1 can export on its own.
- **R13 → both ways, conflicts held.** All agreed fields still sync both ways. When both sides changed the same field since the baseline, rbxport holds the change and asks, instead of guessing which is newer (§8a, item 7). Detail sync now covers tracks that are in a ticked playlist **and** in the Collection.
- **R6 confirmed:** rbxport always launches Music hidden when the link needs it.
- **Q5, corrected 2026-11-12:** rekordboxAgent was not running when checked on 2026-11-11. On 2026-11-12, rekordbox 6 and rekordboxAgent were running, so the user does run them at times. The "waits while rekordbox runs" banner (§4.8) matters.
- **Comments contain tool-written text** (Mixed In Key and My Tag). Comment is **off** in the sync by default, and the user can turn it on. If it is turned on, the My Tag block is stripped in both directions (this settles Q4).
- **Recommended, still awaiting the user's OK:**
  - **Q1:** keep S8 and S9, as tightened in §8a item 8.
  - **Q2:** undoing a remove re-adds the track at the end. The DJ reviewer considers this acceptable for crates.

## 8c. Decisions made on 2026-11-12, before phase 2

The user decided these after three Opus reviews of Q1 and an Opus review of
the test-account requirement. Where they conflict with the text above, these
win.

### 1. Q1: circuit breakers (S8, S9). Settled: keep both, in a changed form.

**The user's own edits are never held.**
- An edit the user makes in rbxport that crosses an S8 threshold gets **one confirmation at the moment of the action**, with the count and the stakes: "Remove 140 tracks from HOUSE. This also changes HOUSE on your iPhone." This replaces the R15 delete confirmation, so the user never sees two dialogs.
- Nothing is stored to be sent later. Cancelling, quitting or restarting drops the edit (S13).
- Check order:
  1. build the edit;
  2. run the S8 check;
  3. confirm;
  4. S5 live read;
  5. **run S8 again on that fresh read.**

  If the count has grown since the user confirmed it, or a shrink alert is now open, the edit is refused with *Try Again*.

**Changes that arrive on their own are held.** This covers inbound changes from Music, the iPhone or iCloud, and outbound changes that rbxport works out itself (catch-up, merge, a restored master.db).
- **Held as state, not as an operation.** A held detail change is stored only as "this field differs and is waiting for the user".
  - When the user applies it, rbxport re-reads both sides and works the merge out again, with the compare-and-set from §8a item 8. A stale hold is never replayed.
  - A held field is frozen in both directions: it is never sent out to Music.
  - A hold clears itself if the two values meet again.
- **Thresholds.** Fixed constants, with tests, shown in the hold message, and not user-tunable:
  - more than max(20, 10 %) of a playlist's entries removed;
  - more than 25 distinct tracks with one field changed;
  - more than 50 distinct tracks touched across all fields together;
  - also: any automatic change that would **empty** a ticked playlist, or remove **more than half** of one with at least 4 entries. This closes the small-playlist gap.
- **Which direction the entry thresholds apply to.** They bind outbound playlist edits only. Music is the truth for playlists, so shrinkage that starts in Music raises the shrink alert (§8a item 12) instead of a hold.
- **Whole-link pause.** The whole link pauses with "Something large changed in Music" if one pass would change more than 5 % of the in-scope tracks (and at least 50), or if 3 or more ticked playlists each shrink by more than 10 % or vanish in the same pass. There are no per-field prompts in that case. This is the September scenario, and it sits alongside the restore detection in §8a item 1.
- **Counting.** Counts run from a **checkpoint**, not over a strict 24 h clock.
  - The link store counts distinct tracks per field and direction, and distinct entries per playlist, including hidden entries (§8a item 13).
  - The checkpoint moves only after a successful backup set (R16) or a user confirmation. So anything below a threshold can always be recovered from the last backup.
  - Counts survive restarts. A timestamp in the future, for example from a clock that went backwards, counts as inside the window.
  - Confirmed changes are logged but not counted, so the next single change can't trip the breaker again.
  - Undo and Redo don't count, but they still go through S5.
- **S9 (no automatic emptying).** It is kept, and it applies to **automatic changes in both directions**. It does not apply to a direct edit the user just made.
  - "Empty" also includes: whitespace only; rating 0; a computed rating (§8a item 9); a comment that is blank once My Tag is stripped; placeholders such as "Unknown Artist".
  - A held emptying does not move the baseline.
  - To keep the cost low, held emptyings collect in one line, e.g. "Music cleared 3 ratings", with *Apply* and *Keep*. Clearing a rating on the phone therefore costs one click.
- **BPM.** BPM pushes after analysis ask once per batch ("Write BPM to 900 tracks in Music?"), so they don't keep tripping the field breaker. Choices the user already made in the R14 diff never ask again.
- **Shrink alerts (§8a item 12)** gain a *That was me* button. It clears the alert, unlocks the playlist and makes the current state the new baseline.
- **Deletes.** ~~More than 2 playlist deletes in 24 h needs a stronger confirmation, and a Music backup taken within the last hour.~~ Dropped by the user on 2026-11-14 (§9.8): every delete has the one confirmation.
- **Checkpoints and older backups.** Every backup moves the checkpoint, so a slow glitch could stay under the threshold across several checkpoints. Recovery may therefore need an *older* set. The set taken just before each checkpoint is pinned, so retention never deletes it.
- **Holding UX:**
  - one held-changes list in the iTunes section header, grouped by cause, e.g. "Music: 140 ratings cleared, 12 Nov 14:02";
  - before and after values with the first 5 samples, and *Review…*;
  - explicit verbs on the buttons, with the safe one focused by default;
  - no modal and no toast when something is held;
  - one rail dot while anything is held;
  - nothing applies or expires on its own.
- **Undo.** Applying a held inbound batch becomes one multi-track history entry, so ⌘Z can undo it.

### 2. Q2: undoing a remove re-adds the track at the end. Settled.

### 3. Deleting a track from the Music library is impossible (the user's requirement)

S1 is enforced twice: by the types, and again on the **raw Apple Event** at the single place where events are sent.

**Terminology.** In this plan, *remove* means taking an entry off a playlist. The track stays in the library, in other playlists, in iCloud and on every device, and its file is untouched; this is Music's *Remove from Playlist*. *Delete from library* means removing the track from Music everywhere, and possibly trashing its file. rbxport can never do that.

**Addressing.**
- Mutating commands may target objects only as `… id N`, by database ID. That ID must come from a read made in the same Music process, with the pid and launch time unchanged.
- Reads may use `every` and `whose`, including the persistent ID lookup in §4.2 and the precondition read in §8a item 21. The forms refused below are refused only as the direct object of a mutating command.

**Playlist allowlist.** Before each write, rbxport builds an in-memory allowlist of playlist IDs from a fresh read. A playlist goes in only if:
- its actual class is exactly `cUsP`. A `folder playlist` inherits from `user playlist`, so `user playlist id M` can resolve to a folder, and folders (`cFoP`) are listed separately;
- its `special kind` is `none`. This excludes Library, Music and Purchased Music: deleting a track from the old Music playlist removed it from the library;
- `smart` and `genius` are both false;
- it is ticked (S2).

The raw check refuses any `M` that isn't in this allowlist.

**Folder allowlist.** Built separately, from the same fresh read. A folder goes in only if:
- its actual class is exactly `cFoP`;
- its `special kind` is `folder`;
- it is ticked.

**Per-command rules:**
- **`delete`:**
  - `track id N of user playlist id M`, with `M` in the playlist allowlist;
  - a user playlist in the playlist allowlist that is **empty**. Empty means `count of tracks of P = 0` read by Apple Event immediately before the delete. An ITLibrary count or a filtered count is not enough, because hidden cloud-only entries must count;
  - a folder in the folder allowlist that has **no child playlists at all**. That is counted by a fresh Apple Event read (`playlists whose parent is F`) immediately before the delete, and smart and unticked children count too. `count of tracks` is the wrong test for a folder, because a folder holding only empty or smart playlists has 0 tracks, and deleting it would cascade-delete them.
- **`DeletePlaylist` of a non-empty playlist** runs in two steps:
  1. `RemoveEntries` of every entry, hidden ones included, with S8 and S5 applying;
  2. the delete of the now-empty playlist.

  If step 1 succeeds but step 2 fails or is refused, the playlist stays empty and locked. A toast offers *Restore as new playlist*, and nothing retries automatically (S13).

  A folder is emptied the same way: its children are deleted first, each one confirmed (§8a item 11).
- **`duplicate`:** the source must be track references, and the `to` must be a user playlist in the allowlist. A playlist or a source is never the source.
- **`move`:** only a playlist in the playlist allowlist, to a folder in the folder allowlist or to the agreed top-level specifier (spike 5). Folders themselves are not moved, because R3 asks only for moving playlists between folders.
- **`set`:** only on tracks, and only `name`, `artist`, `album`, `genre`, `year`, `rating`, `comment` and `bpm`. On a playlist in the playlist allowlist, or a folder in the folder allowlist, only `name`. Everything else is refused, including `location` (writable on `file track`), `enabled`, `disliked` and `shufflable`.
- **`make`:** only a `user playlist` or a `folder playlist`. `at` is the top level or a folder in the folder allowlist, and `with properties` may set only `name`.
- **`export`:** never with `to`.
- **`add`:** see below.
- **Reads:** `get`, `count` and `exists`.
- **Refused explicitly:** `open`, `save`, `quit`, `print`, `reveal`, `select`, `play`, `open location` and `search`.
- **Also refused:**
  - a container that is the library playlist, a source or the application, or that is missing. The application has its own `track` elements, so a specifier that loses its playlist container could otherwise act on the whole library;
  - `every`, `whose`, index and range forms;
  - the commands `convert`, `download`, `refresh` and `set location`, and every command not on the allowlist.
- **`add`** is allowed only for allowlisted regular files, never a folder.
- **IDs** come only from a fresh read.
- **Every event is logged.**
- **Version gate.** Writes are enabled only on the Music and macOS builds where the spikes passed: Music 1.5.6 on macOS build 24G517 for now. `delete` broke in the macOS 27 betas (dougscripts.com, July 2026). After an update, the link is read-only until the sandbox suite (item 4) passes again.
- **Tests:**
  - a corpus of events that must be refused;
  - property tests over the typed layer;
  - a *pessimistic* fake Music, which resolves a containerless specifier library-wide, so the firewall is tested against the worst case.

**Playlist edits stay as planned** (R3): adding and removing tracks on playlists, and creating, renaming, moving and deleting playlists. The user confirmed that only deletes from the library are forbidden.

### 4. Testing write behaviour: on the real account, without a test account

**Why there is no test account:**
- A test Apple ID with Sync Library needs its own paid subscription.
- A second Apple ID on this Mac may disturb the real one, through the purchase-account lock.
- A tiny fresh library can't reproduce the real one: 443 playlists, 80,006 entries, 21,443 of them cloud-only.

**Why there is no second local user:** the user found switching accounts too much hassle. Option-launching a second library is ruled out, because preferences carry over to the real library and Music reopens whichever library was used last.

**So everything runs in the user's own account, in this order:**

**Audio files do change.** `SetTrackFields` makes Music rewrite the tags inside the audio file. rbxport itself still makes no file writes. S3, as amended in §8a item 6, holds because the change is an intended tag rewrite and not a move or a delete.

**a. Nothing sent to Music.**
- The firewall and tests from item 3.
- Then **shadow mode (S10)** on the real library for a few days: edits are planned, checked and probed with reads, and logged, but never sent.

**b. Backups before the first event.**
- A fresh copy of the Music library bundle, taken after the user quits Music themselves. rbxport never quits Music (§8a item 16); the user may.
- Music's own File › Library › Export Library… XML.
- **Proof that the backups restore**, before the first event:
  - parse the playlist export, and match every playlist's entry count against the live count (§8a item 16);
  - confirm that Backblaze holds `~/Music`.
- A playlist export, extended with ratings, comments, BPM and play counts. It also records name, artist, album and duration for every cloud-only entry, so those entries can be found again.
- A ZIP of the rbxport library.
- Audio files are covered by the user's Backblaze. The user should check its version-history setting, because the default of 30 days loses a deletion that goes unnoticed for longer.

**c. A sandbox in the real library.**
- **Setup.** The user adds 12 dummy files by hand: unique quiet tones, so iCloud can't match them to catalogue songs; ASCII names; artist "rbxport sandbox". They go in a "rbxport test" folder, and the user waits until their `cloud status` settles. The user has agreed that these appear in iCloud and on the iPhone.
- **Allowlist.** The spike writer may target only the persistent IDs it created inside the sandbox, or the dummy tracks.
- **Every step:**
  1. take a snapshot;
  2. probe with a *read* that uses the identical specifier;
  3. the user presses Enter;
  4. send exactly one event;
  5. read back;
  6. diff once the change notification settles, again at 30 s, and again at 2 min.
- **The diff** comes from ITLibrary only, with no Apple Events. It covers:
  - every playlist's persistent ID, name, parent and ordered entries;
  - every track's persistent ID and writable fields;
  - the size, mtime and inode of every audio file.
- **Abort** (pause, no retry) on any change outside the allowlist, a read-back mismatch, a timeout, an unexpected error, or Music relaunching.
- **A noise baseline before the first event.** Run the diff twice, about 10 min apart, with no events sent. Anything that changes on its own is noise.
  - The diff ignores fields that move on their own: play count, played date, skip count, cloud status and artwork.
  - Step 8 expects mtime and size changes on the dummy files, because Music rewrites their tags. Those changes don't abort the run.
- **During a run:**
  - nothing plays;
  - no edits on **any** device that uses Sync Library: the iPhone and the user's second Mac. That Mac has Sync Library on, with no local files; it streams through iCloud. Music should stay closed on it during a run. The dummy tracks will also show up there;
  - the run happens under `caffeinate -dimsu`. If the Mac sleeps, or anything else opens a gap between the send and the read-back, the result is indeterminate (§8a item 5) and the run aborts.
- **Before each Enter**, show the decoded event (AEPrint), plus the class, special kind and name that the probe resolved. The user approves exactly what will be sent.
- **No batch mode.** Ctrl-C, or the S10 kill switch, stops the run at once.
- **Relaunch Music** after a scripted playlist delete, because of the "ghost playlist" bug (dougscripts.com, 2020).
- **Order of steps:**
  1. make a playlist;
  2. append;
  3. add a duplicate entry and delete one copy;
  4. remove, rename, move into a folder and back to the top level;
  5. delete the emptied playlist, then the empty folder;
  6. `add` without `to`;
  7. append once the cloud status has settled (S14);
  8. set fields on the dummy tracks.
- **Cleanup is done by the user, by hand, in Music.** In Songs, select the artist "rbxport sandbox" and choose Delete from Library. Or keep the sandbox for re-runs after updates. rbxport never deletes from the library.

**d. Rollout.**
1. A sandbox playlist with 3 real tracks that have local files.
2. One small real playlist that the user chooses, with no cloud-only entries. A fresh playlist export is taken immediately before.
3. General use, with S8.

**Changes to the spikes in §6:**
- **Spike 2:** no delete of a non-empty folder.
- **Spike 4:** the user's *Copy files to Music Media folder* and *Keep Music Media folder organized* settings are never toggled; only the current setting is tested. The extra file that `add` brings in also goes up to iCloud, and is covered by the user's consent to the dummy tracks.
- **Spike 1** is mostly answered by phase 1. What remains is reading only: phone edits while Music is closed, and RSS.
- **Spike 3:** read the entry IDs of real playlists that already repeat a track (37 exist), read-only. Delete one copy only in the sandbox.
- **Spike 5:** a cascading folder delete is **not tested**, because rbxport deletes only empty folders.
- **Spike 6** (offline conflict) is skipped. The S5 checks and the re-reads and alerts in §8a handle any outcome.
- **Spike 8:** check the bundle copy only by comparing mtimes and hashes. It is never opened, because that would need Option-launching Music.
- **Spikes 9 and 10** read only.

**Residual risk, which the user accepts.** A scripted edit could set off an iCloud reaction across the whole library. No report of this was found, and scripted edits go through the same library layer as UI edits. The risk is rated low, but that is an estimate. If it happened:
- the extended playlist export rebuilds playlists, but only the entries that have local files;
- the 21,443 cloud-only entries would have to be found again by hand;
- ratings and play counts can be restored from the bundle, but only with Sync Library off.

### 5. Notes from building the read-only part of phase 2 (2026-11-13)

- **Library identity (§8a item 1).** iTunesLibrary gives the library playlist the persistent ID `0000000000000005` on the user's real library. That looks fixed, so it cannot tell libraries apart. The Apple Event `persistent ID` of the library playlist is the same `0000000000000005` (read 2026-11-13). Identity must come from Music's `library-url` and the inode of `Library.musicdb`, or from the library source's persistent ID, which reads `C5B5B3DB316BC99D` (not a placeholder) and is the candidate to test against a second library.
- **How the backup is checked (§8a item 16).** The playlist export is read through iTunesLibrary, not `export … as XML`. It is written, read back, and compared with a second iTunesLibrary read: every playlist's entries and parent. Music's own XML export stays a manual step before the sandbox (item 4b).
- **Title, artist and album (§8a item 6).** The firewall allows these only for tracks in `files_stay_put`: outside Music's media folder, or with Keep Organized off. Until rbxport reads those, the set is empty and the three fields are refused.
- **Reads** name only ids, names, classes and kinds (`ID`, `pPIS`, `pcls`, `pnam`, `pSpK`, `pSmt`, `pGns`, `pPlP`, `pKnd`), never artwork, lyrics or whole objects.
- **Spike 3, partly answered (2026-11-13, shadow run on a test playlist).** Each playlist entry has its own `id` (331183, 331184 and 331185 for three entries), distinct from its track's `id` in the library playlist (161405). `track id <entry> of user playlist id <P>` resolves to that one entry. Deleting one of two copies of a track is still to be tried in the sandbox.
- **Wire details found.** Music answers `id` as `typeUInt32` (`magn`), and `every` must carry kAEAll as an `OSType` in the Mac's byte order. Both are fixed and tested.
- **Spike 2, adding tracks (2026-11-13).** `duplicate` takes **one track per event**. A list of tracks is refused, whether rbxport sends it (-1708) or AppleScript does (-10006, with its `subj`/`csig` attributes). One track to a playlist works, appends at the end, and answers the new entry (`file track id N of user playlist id P`). The library's track count is unchanged, so it adds an entry, not a copy. rbxport now sends AppleScript's attributes too, and the firewall refuses a list in `duplicate`. A full read before and after the manual test showed "sandbox A" as the only change.
- **Sandbox run 5 (2026-11-13), steps 1–10 clean:**
  - steps: make a playlist in a folder; append one track at a time (always at the end); append a second copy; **remove only the second copy by its entry id** (spike 3 answered); remove an entry; rename; make a folder in a folder; move a playlist into it;
  - each step was checked right away, at 30 s and at 2 min, and nothing outside the sandbox changed;
  - step 11 found that `delete` also takes **one entry per event**, refusing a list with -1708. So a playlist delete (`DeletePlaylist`) is one event per entry, then the delete. The firewall now refuses lists in every change.
- **Sandbox run 6 (2026-11-13), steps 11–20 clean; all 20 steps done.** The run resumed at step 11 and again at step 14, after a stray Enter counted as N, with nothing sent.
  - Steps 11–12 removed entries one at a time until the playlist was empty. Steps 13–14 deleted the empty playlist, then the empty folder.
  - **A deleted playlist stays deleted:** after step 13, Music was quit and reopened (a new process), and "sandbox A renamed" did not come back from iCloud.
  - Step 15 added one file. The library went from 37064 to 37065 tracks, exactly one more, and the run then waited for the track's iCloud status to read uploaded or matched.
  - Steps 16–18 made "sandbox B" and appended the new track and a dummy. Steps 19–20 set a rating (60) and a comment on dummy 1.
  - Each step was checked right away, at 30 s and at 2 min, and nothing outside the sandbox changed. The library's track count never moved except at step 15.
  - **Every change kind the firewall allows has now been sent for real once:** make, duplicate, delete of an entry, a playlist and a folder, set name, move, add, and set a track field. Library-track delete has never been sent and cannot be built.
- **Music has no working `whose parent`,** and answers -1728 for `every track` of an empty playlist (2026-11-13). Both are worked around: parents are read one playlist at a time, and tracks are counted first.
- **A folder is empty** only when the Apple Event `whose parent` read and iTunesLibrary's parents agree on it.
- **Before any change is sent (P4).** The sender for changes must re-check, right before sending, that Music is still the process the change was checked against (`CheckedChange::target`), as `send_read` does for reads.

## 8. Decided trade-offs and open questions

**Q1 and Q2 are settled in §8c.**

- ~~**Q1.**~~ Settled in §8c item 1.
- ~~**Q2.**~~ Settled in §8c item 2: re-add at the end.
- **Q3.** Edits made in rekordbox itself while rbxport is closed:
  - **Details.** They look newer through `updated_at`, so the merge pushes them to Music. That is probably the intent; confirm.
  - **Removals.** A track removed from the Collection in rekordbox comes back at catch-up if it is still ticked (R9).
- **Q4.** *Add My Tag to the Comments* rewrites Collection comments. With comment sync on, My Tag text would spread to Music and the iPhone. **Proposed:** strip the My Tag block from comments in both directions.
- **Q5.** rekordboxAgent counts as "rekordbox running" (`is_rekordbox_running`). If it lingers after rekordbox quits, Collection work waits indefinitely. **Proposed:** the banner names the agent and explains how to quit it.
- **Q6.** Do iPhone edits reach the Mac's library, and fire the change notification, while Music is **closed**? If not, "live" means keeping Music open hidden while the link is on. Spike 1 settles this before anyone promises live updates.
- **Existing issues found along the way** (separate from this feature):
  - The Sync Manager's iTunes import writes master.db with Library Protection on, because `canImportItunes` checks only for rekordbox.
  - The Devices tree greys a stick's Create, Rename and Delete under protection, but not drops, and the backend ignores protection for sticks.

---

## 9. P4 plan: playlist edits and undo (2026-11-13, revised after the first Opus review)

### 9.1 Decisions (interview on 2026-11-13)

- **Shadow first.** The first P4 build has the full edit UI, but runs in shadow mode only. Each edit is planned, checked and probed with reads, then logged. Nothing is sent. Sending is a separate step (P4b), taken after a few days of shadow use and its own review.
- **Operations:** add and remove tracks; create a playlist or folder; rename; move a playlist into a folder; delete a playlist or an empty folder; ⌘Z Undo and Redo. Undo is wired in P4b, since nothing in shadow can be undone (§9.3).
- **Wait for Music.** No optimistic overlay (this replaces §2 item 2). The tree and list change only once Music has confirmed the change, the read-back matches, **and** the iTunesLibrary snapshot shows it. Until then the playlist is busy. In shadow mode nothing changes, and a note says what would have been sent.
  - **Superseded on 2026-11-15 by the user** (`docs/plans/confirmed-view.md`). Still not optimistic: nothing is drawn before Music has confirmed it.
    - What Music read back as meant is drawn at once, and edits are checked against it. S5 reads every part of `expected` live, with exact equality, before any send, so a wrong view only refuses.
    - The second witnesses stay on iTunesLibrary's read: delete emptiness, the shrink detector, the baselines and the re-reads.
- **No new files.** Only tracks Music already has can be added. Dropping a file Music lacks is refused with a note. Adding files stays in P5 (R11, S14).
- **Library Protection and a running rekordbox do not block Music edits** (R17, §4.8). They guard master.db, and P4 writes nothing there.

### 9.2 P4a, shadow (this build)

**The binary cannot send a change.** `music_sender::send_change` stays `#[cfg(all(test, target_os = "macos"))]` in P4a. Shadow mode is therefore not a runtime promise: the app build has no code path that sends a change event. Three tests hold this:
- a source test fails if `send_change` is named anywhere outside `music_sender.rs` and `music_sandbox.rs`;
- pipeline tests use a fake Music only;
- any test that builds `RealMusic` is `#[ignore]` and also needs an env var.

**Modes**, owned by the backend, not the window: `ReadOnly` (the default, as today) and `Shadow`, persisted in the link store. `Send` exists only in P4b. A persisted `Shadow` never turns into `Send` without a new, explicit opt-in.

**The backend owns the ticked set** (§2 item 3). The ticks move from the window's `itunesPlaylists` preference into a small link-store file in the app-support folder.
- The link store is created only when the section is turned on, never at app start (R19).
- The move runs only when the link store does not exist yet.
- After the move, ticks change only through a backend command. The old preference is no longer read, and it comes out of the preferences snapshot test (§8a item 24). S2 and the firewall's allowlist (`Known.ticked`) come only from the backend. New Playlist at the top level ticks the new playlist in the backend.

**The edit type.** A new `music_link.rs` holds it:

```
MusicEdit = Append { playlist, tracks: [track pid] }
          | Remove { playlist, entries: [(position, track pid)] }   // positions in Music's full order
          | CreatePlaylist { parent: Option<folder pid>, name }
          | CreateFolder   { parent: Option<folder pid>, name }
          | Rename { id, name }
          | Move { id, into: folder pid }                           // a playlist, never a folder
          | DeletePlaylist { id }
          | DeleteFolder { id }                                     // empty only
```

**Expected state, not a generation.** `generation` is global, and only the newest snapshot is kept, so it can't serve as a precondition. Each request carries the **expected state** of what it touches, taken from the snapshot the window was showing:
- **A playlist:** persistent ID, name, parent, full entry count (including cloud-only entries), and a hash of its ordered track pids.
- **A folder:** persistent ID, name, parent, and its ordered child pids.
- **The top level:** its ordered child pids.
- **Child lists** on both sides, the snapshot and the live read, list only user playlists and folders, filtered the same way, so built-in lists never cause a mismatch.

Names are compared after NFC normalisation. Requests get the expected state from two places:
- **`MusicNodeDto`** carries each node's expected state, built from the same snapshot as the tree. Every request from the tree sends it: rename, delete, a drop onto a node. A Move sends both the playlist's and the destination folder's state.
- **The view handle** stores the expected state of a list view when it opens, for drops into the list and for Remove.

**Create** carries its parent's expected child list. That, together with a request id the journal refuses to see twice, stops a request sent twice from making two playlists. The same expected state also stops a drop sent twice from adding twice.

**The command** is `itunes_edit(edit, expected, confirmed)`. One serial worker runs it (S11) and never takes `edit_gate` (§8a item 19). The steps:

1. **Mode and kill switch.** In `ReadOnly`, the edit is refused. *Pause* (S10) is checked here and again before every event.
2. **Library and version gate.**
   - The Music version and macOS build must be the tested ones (1.5.6, 24G517; §8c item 3).
   - The library identity must match the one recorded at link time: the library source's persistent ID plus `library-url` (§8a item 1, §8c item 5).
   - In shadow mode, a failure here is reported as a failed check, and the remaining steps still run, so the log shows everything.
3. **Target (S2).** The target must be ticked (backend set), a user playlist or folder, not smart, Genius or subscription, with no special kind. Music must be running: P4a does not launch it, and says "Open Music to edit its playlists". A Move's subject must be a playlist, and its destination a ticked folder.
4. **Shrink lock (§8a item 12).** Each library read compares every ticked playlist with a baseline. The baseline is the previous read plus **expectations**.
   - Only events in mode `Send` whose outcome is *sent and read back* add an expectation. Shadow, refused and aborted events never do. A shadow delete of HOUSE must not hide a real vanish of HOUSE.
   - An expectation is cleared as soon as a library read shows it, or after 2 min (matching the re-reads). After that, any difference alerts. A playlist alerts if it loses more than max(20, 10 %) of its entries, or more than half of at least 4, or vanishes beyond that baseline. It is then read-only until *That was me* or recovery. In P4a this state is in memory; P4b persists it.
5. **S8 count.** The thresholds are: remove more than max(20, 10 %) of a playlist's entries; delete a playlist with more than 50 entries; or delete a folder. Any of these needs `confirmed = <count>` from the one confirmation (§8c item 1). Without it, the backend answers "needs confirmation" with the count and the text.
   - ~~More than 2 playlist deletes in 24 h needs a stronger confirmation.~~ Dropped on 2026-11-14 (§9.8).
6. **Backups (S7).** A Matched Music backup set is needed from this app session and from the last 24 h. Otherwise one is taken first ("Backing up Music…", about 20 s). A failure refuses the edit and says why. This step runs in shadow mode too, and the journal counts backups that were not Matched (for example while iCloud is busy), so it shows whether this gate would block real use.
7. **Precondition (S5).** A live Apple Event read of `{id, persistent ID}` of every entry of the target, compared with `expected`. On a mismatch the edit is refused with "HOUSE changed in Music since you started. Your edit wasn't applied." and the library is read again.
   - **Remove** maps each `(position, track pid)` to an entry id from this same read. The pid at that position must match.
   - **Append** reads `cloud status` for every track. A track whose status isn't settled is refused with "Waiting for iCloud" (S14, §8a item 10).
8. **S8 again,** on the fresh read. If the count grew past what was confirmed, the edit is refused with *Try Again*.
9. **Events, in chunks.** One event per track or entry, as the sandbox showed (§8c item 5). Events are checked in chunks of at most 20. Before each event, if the facts are more than 5 s old, the chunk ends there and the facts are refreshed. Facts therefore never reach `MAX_FACT_AGE`, whatever the reads cost.
   - **Removes go from the last entry backwards,** for `DeletePlaylist` and for a multi-entry Remove. For a `DeletePlaylist`, undoing an edit that stopped partway restores the exact order. A partial Remove of scattered entries re-adds them at the end (Q2).
   - **Each chunk (P4b):** re-read the target's count and entry ids, and check that it equals the expected state after the chunks before it. Then refresh the facts, then `check_change` each event in the chunk. Any refusal stops the edit there.
   - **The final delete of a `DeletePlaylist`** is checked only after a re-read shows count 0, once iTunesLibrary agrees, because `read_facts` refuses while the two disagree.
   - **In shadow mode,** nothing was sent, so each chunk's re-read is compared with the *original* expected state. That still catches iCloud changing the target mid-edit. Each chunk gets fresh real facts, and the earlier events are then applied to a copy of them. Events checked this way, and the final delete, are journalled as *Unverified (depends on earlier events)*.
   - Each distinct reference is probed once per edit, not once per event.
10. **Journal (S6, §8a item 5).** `music-journal.jsonl` in the app-support folder, fsynced after each line:
    - a **begin** line, before any probe or send: the edit; the expected state; the affected playlists' full state (pid, name, parent, ordered entry pids); the mode;
    - one line per event, with its AEPrint, its outcome (shadow: Matched, Mismatch or Unverified; P4b: sent, answer, read-back);
    - an **end** line.
    - At startup, a begin line in mode `Send` with no end line marks that playlist *indeterminate* until a fresh read settles it. A shadow begin with no end is logged and ignored. In P4b, whatever did get applied becomes an undoable entry (for example "Remove 7 entries").
    - The format is defined and tested in P4a.
11. **Shadow report.** The window gets what would have been sent, and whether every check and probe matched. Nothing is recorded in the history.

**Rows carry their entry.** `files_of` returns `(position, track pid, path)`. The list view keeps that per-row metadata through sorting and search. Remove sends the metadata, never a view index. A folder's combined view has no Remove. Cloud-only entries are not rows, but they do count toward positions.

**Drop matching** uses a library-wide index from path to track pid, read from iTunesLibrary: NFC first, then device and inode (§8a item 4). The index covers every library track, including tracks in no playlist. Two Music tracks with the same path are refused as ambiguous.

**UI (wait for Music):**
- **Context menus.**
  - The iTunes heading: New Playlist and New Folder, made at Music's top level and ticked automatically.
  - A folder: New Playlist, New Folder (inside), Rename, Delete Folder. Delete Folder is enabled from the snapshot, so the menu opens instantly. The pipeline then reads live that the folder has no children of any kind (smart, unticked, Genius, built-in), and a refusal says what it found.
  - A playlist: Rename, Delete Playlist.
  - Smart and subscription playlists stay read-only.
- **Drops.**
  - Collection or Explorer tracks dropped on an iTunes playlist, in the tree or its open list, are appended.
  - Tracks Music lacks are refused with "N tracks aren't in Music yet".
  - Duplicates get the same Add / Skip question as stick playlists.
  - Dragging a playlist onto a folder moves it there. Folders aren't draggable.
  - Moving a top-level playlist into a folder is allowed, with the note "This can't be undone yet": the move back to the top level is unverified until spike P4-1.
- **Remove from Playlist** in a single-playlist list, from the menu or the Delete key.
- **Progress.** A long edit shows "Adding 37 of 200" with *Stop*. A `DeletePlaylist` has no Stop, so a playlist is never left half-empty on the phone. Stop ends the edit cleanly after the current event, and what was done is journalled (and undoable in P4b). Other edits are refused while one runs.
- **Shadow note.** A non-modal note, for example: "Shadow mode: checked, not sent. Music would remove 2 entries from HOUSE. All checks matched." It offers *Show Log*, which reveals the journal. If a check failed, the note says which one.
- **Delete confirmations** name the full count and the stakes: "Delete HOUSE (64 tracks, 12 not downloaded)? It is also removed from your iPhone and other devices." Each delete has one dialog, which doubles as the S8 confirmation.
- **The mode** is chosen in *Choose Playlists…*, as *Read-only* or *Check edits without sending (shadow)*. Choosing shadow asks for Automation access to Music (§4.10), off the main thread, with `AEDeterminePermissionToAutomateTarget`.
- **R19.** None of this shows while the section is off. In `ReadOnly`, the edit menus are absent, and drops onto iTunes are refused as today.

**Bundle:** `NSAppleEventsUsageDescription` in `Info.plist`, and `com.apple.security.automation.apple-events` in `entitlements.plist` (§8a item 23).

### 9.3 Undo (pure planning in P4a, wired in P4b)

**In P4a,** undo is only pure functions, each tested against a fake Music: each inverse and its precondition. Nothing goes into `EditHistory`, because shadow changes nothing.

**Inverses.** Each one is refused if its precondition fails, and the entry is then dropped (#506):

| Edit | Undo | Its precondition |
|---|---|---|
| Append N | remove the entries that `duplicate` answered, by entry id | those exact entry ids are still the last N, and the rest is unchanged |
| Remove | append the tracks at the end (Q2), with the S14 check | the playlist equals the state after the remove |
| CreatePlaylist / CreateFolder | delete it | still empty, with the same name and parent |
| Rename | rename back | the name is still the new one |
| Move | move back into the old folder | it is still in the new folder. Back to the top level waits for spike P4-1 |
| DeletePlaylist | recreate "HOUSE (restored 14:02)" in the old parent and append its entries in order, with the S14 check | the parent still exists. Entries whose track is gone are reported, never invented (§8a item 11) |
| DeleteFolder | make an empty folder of that name in the old parent | the parent still exists |

**P4b wiring.** These fix the problems the review found with the current history code:
- **Music entries in `EditHistory`,** ordered with master.db entries by one sequence number.
  - `clear`, `clear_redo`, `permanent_edit` and `wrote_outside_history` drop only master.db entries.
  - A Music edit never clears master.db Redo, and the reverse holds too.
  - Labels become `Cow<'static, str>`, for "Undo Remove from HOUSE (iTunes)".
- **`step_history`** branches on a Music entry *before* taking `edit_gate`, and runs it async, through the same pipeline (S5, backups, firewall, journal), without the S8 count (§8c item 1).
- `Stepped` gains a Music variant, so the iTunes view refreshes.
- **Remapping after a recreate.** The new pid replaces the old one in the Undo and Redo stacks, the backend's ticked set, and any open view. If the old pid comes back (the ghost-playlist bug), nothing is remapped, the entry is dropped, and the user is told.
- **Redo** reapplies the edit through the same path. Redo of a delete asks again.

### 9.4 Tests (P4a)

- **Shrink baseline.** A shadow-journalled delete followed by a real vanish still alerts. An expectation that has been used, or has timed out, never hides a later loss.
- **The pipeline on a fake Music.** One test per refusal: mode, pause, version, library identity, S2, Move of a folder, shrink lock (none for an edit sent and read back in mode `Send` on the fake Music; a shadow-journalled edit still alerts), S8 without confirmation, S8 grown, the 24 h delete count, backup missing or failed, precondition mismatch, unsettled cloud status, a firewall refusal mid-chunk. Each refusal must come before the events it guards.
- **Chunks.** A 100-entry Remove and a 60-entry DeletePlaylist on a fake Music, with simulated time and slow reads: no event is checked against facts older than 5 s; removes go last first; in shadow, chunk 2 compares with the original state. The final delete is checked only against count 0.
- **Duplicate requests.** Create sent twice; a drop sent twice.
- **Journal.** Begin before any probe; one line per event; end. A `Send` begin without an end marks the playlist indeterminate at startup; a shadow one is ignored.
- **Rows.** A playlist holding one track twice, sorted by title: removing the second copy sends that copy's position and pid.
- **Drop index.** A track in no playlist matches. Two tracks on one path are refused.
- **Undo planning.** Each inverse is checked against its precondition.
- **Shadow cannot send.** The source test and the `RealMusic` rule from §9.2.
- **Firewall.** It is unchanged: no new change kinds. Its fuzz still runs.
- **Frontend.** Menu entries per kind and mode; drop matching and the refusal note; Remove's metadata; progress and Stop; and R19 (nothing appears while off or in read-only).

### 9.5 Before P4b (sending)

1. **A shadow pass on the real library, ended by evidence, not by days** (decided 2026-11-14, after an Opus review of whether shadow was needed). Shadow can't see the sending code, and what a long soak samples ends as a refusal. What it does test is the pipeline against real data, and that comes per edit:
   - a read-only diff of the child lists, snapshot against live (done 2026-11-14, see §9.7);
   - `real_shadow` on the 3 hardest playlists: the largest, the one with the most cloud-only entries, and one holding a track twice;
   - one in-app shadow session with an edit matrix: every edit kind on a top-level target, a nested folder, a cloud-heavy playlist and a Unicode name; Remove with the table sorted and searched, and Remove of a second copy; a delete over 50 entries, and a third delete (typed name); deliberate negatives (edit on the iPhone after opening, Pause, quit Music).
   - **Done when:** every begin line has an end line; no firewall refusal or probe Mismatch that wasn't deliberate; every refusal explained; backups Matched; fixes merged. Shadow use can go on alongside, and any unexplained Mismatch reopens the gate.
   - **P4b also:** a probe Mismatch, or an Unverified on the edit's own target, stops the edit before sending (today `events()` only journals it).
2. **Sandbox additions**, with `sandbox_run` driving the P4 pipeline rather than hand-built events:
   - **P4-1:** move a playlist to the top level (find the specifier);
   - each undo inverse from §9.3, including recreate-with-entries;
   - a 3-entry `DeletePlaylist` as one multi-event edit;
   - Stop halfway, and an injected failure halfway, each leaving a journalled, undoable partial result (or *indeterminate* for the failure).
3. **P4b changes:**
   - `send_change` is reachable only from the pipeline, in mode `Send`. The existing check in `send()` (Music is still the process the change was checked against) is kept, and gets a test.
   - After each event: verify that exactly that entry went or came, and nothing else in the target changed. Anything else aborts and marks the playlist indeterminate.
   - Read-back at the end, plus re-reads at 30 s and 2 min, with an alert on any mismatch.
   - Launch Music hidden (R6, §8a item 23).
   - Persist the shrink baseline and the per-checkpoint counts (§8c item 1).
   - The undo wiring from §9.3.
   - An allowlist of playlist pids, for rollout steps 1 and 2 (§8c item 4d). Clearing it is general use.
4. **Its own Opus review and green light.**

### 9.6 P4a as built (2026-11-13)

Built in shadow mode only. /simplify ran, then two Opus code reviews, ending GREEN. Differences from §9.2:

- **Remove of a track that appears more than once.** The track table selects by track, not by row, so selecting one copy of a repeated track names every copy. The window says so and asks first ("…in HOUSE more than once. Remove every copy?"). Each row still maps to its exact entry, through `FolderView::origin`. True per-row selection, with a backend check, comes before P4b.
- **Move** is a "Move To Folder" menu, not a drag. There is no "This can't be undone yet" note.
- **Deferred to P4b:**
  - the Progress / Stop UI (shadow sends nothing);
  - ticking a new top-level playlist automatically (shadow creates nothing);
  - asking for Automation access with `AEDeterminePermissionToAutomateTarget` (today the identity read in Choose Playlists triggers the prompt);
  - letting a Music edit through while Library Protection greys the track table's Remove (R17);
  - making an unreadable journal block edits rather than only warn.
- **Smaller limits:**
  - The menu's Remove is greyed for loose rows; the Delete key works.
  - New UI strings aren't translated yet.
  - Append reads each track's cloud status one at a time.
  - The `itunesPlaylists` preference stays, as the one-time source when the backend's ticks are first made.
- **Test caveat:** the source test for the "real-Music tests are ignored and read an env var" rule splits on `#[test]`, so an attribute written just before the next test can land in the wrong block.

### 9.7 Child lists and track titles (2026-11-14)

**Child lists.** A read-only diff on the real library: all 16 folders matched, but the top level differed both ways, so every top-level Create refused.
- iTunesLibrary lists 4 playlists Music doesn't have: older second entries for the smart playlists "Sidst tilføjet", "Recently Played" and "Uhørt!" (other persistent IDs), and an empty "Spoken Text".
- Music lists 2 built-in smart playlists, Favourite Songs and Music Videos (`cUsP`, special kind none), that iTunesLibrary hides (distinguishedKind 52 and 49).

The fix, in `compare()`: `listed()` leaves out every smart playlist on both sides. That needs a live `smart` read per tree read, of every *user* playlist, since `smart of every playlist` answers -1728. An expected child Music has nowhere is skipped too. A child that came, went (but is still in Music) or moved still refuses, so a Create sent twice is still caught. With the rule, the real top level and all folders match.

Left as is: `read_facts`' folder child **count**, which counts every live child. It guards a folder's emptiness for DeleteFolder; on the real library every count matches.

**Track titles.** The journal's event lines and the shadow note carry the titles Music gave for the tracks and entries each event names, so a wrong row can be seen. The note lists up to 5.

**Deferred NITs** from the Opus review (GREEN, round 1):
- `read_smart` pairs two reads by length only; check its pid set against the tree's user playlists.
- A failed title read drops out silently; show a placeholder.
- Tests: a user's own smart playlist inside a folder, `read_smart` length mismatch, and the empty-library path. The shadow Fake answers "every user playlist" with HOUSE only.

### 9.8 Fixes from the first in-app shadow session (2026-11-14)

The user ran the app (`RBXPORT_TEST=1`) in shadow mode: a top-level Create, renames, a Move, Removes and three playlist deletes. Every event was Matched or depended on an earlier one, and the backup was Matched. Changes:
- **The typed confirmation is dropped** (the user's decision). The third playlist delete in a day no longer asks for the name typed or a backup from the last hour. Every delete still has its one count confirmation, and every edit a backup from the last 24 h. Old `link.json` files (`deletes`) and requests (`typedName`) still load.
- **Delete wording.** The user read "Delete Amapiano (1 track)?" plus a note naming the song as deleting the song. Confirmations now say the songs stay in the library, edit text says "song", and the window's note for a playlist delete names no songs (the journal still does).
- **New Playlist and New Folder ask for a name first**, so no "Untitled Playlist" reaches other devices once sending exists.
- **A smart playlist's right-click** shows a greyed "Smart playlists are filled by Music and can't be edited here" instead of nothing.

Still open from that session:
- **Per-row selection.** Clicking one copy of a repeated track selects both. Three Opus designs were compared; the plan is a per-row key made in Rust (Music position, track, and that playlist's count and order hash), resolved against the view for Remove. It gets its own plan and review.
- **rekordbox has the same bug, worse:** removing one copy of a repeated track from a rekordbox playlist removes every copy (`remove_tracks_with_undo`, crates/rbl-db/src/write.rs), and reordering moves every copy. Undo restores them. A separate fix.
- **Dragging Collection tracks onto an iTunes playlist did nothing.** Not reproduced yet.
- **NITs:** NamePrompt has no component test; a second name prompt while one is open would leave the first unsettled; the new strings aren't in `ui.json`.

### 9.9 Plan: one row, one entry (per-row selection, iTunes and rekordbox playlists; revised after Opus review round 1)

**The bug.** The track table selects by track id (`SelectionState.ids`, src/lib/selection.ts). A playlist can hold one track twice, and both copies share that id, so clicking one copy selects and highlights both.
- **iTunes lists:** Remove names every copy, after a "Remove every copy?" question.
- **rekordbox playlists:** it is worse. `remove_tracks_with_undo` (crates/rbl-db/src/write.rs) removes every membership with that ContentID without asking, and a drag to reorder moves every copy. Undo restores both.

Three Opus designs were compared on 2026-11-14. This plan takes the general shape, a row's own entry for every list, with the adversarial key contents. The user asked for both bugs to be fixed.

**The entry key.** It is a new field, `RowDto.entry: Option<String>`, never `key`: `key` is already the musical key. Rust makes it; the window never does. It is skipped when `None`, so every other payload stays byte-identical. Only rows of a view of **one ordinary rekordbox playlist** or **one iTunes playlist** carry one. Every other row keeps using its id: the collection, histories, the Tag List, smart playlists, folder views, Explorer and devices. Format, in a shared module with `format`/`parse` and one fixture string tested from Rust and from TS:

```
entry:<list>:<count>:<hash>:<position>:<trackId>
```

- `list`: the rekordbox playlist id, or the Music playlist's persistent ID in hex.
- `count`, `hash`: the list's entry count and a hash of its ordered track ids, from the very read the view was built from. The hash is FNV-1a 64, as `order_hash`. For iTunes these are `Expected::Playlist`'s `count` and `order`.
- `position`: the entry's 0-based place in the list's own order. For iTunes, cloud-only entries are included (`SourceEntry.position`).
- `trackId`: the row's id, last, so a `file:` id with `:` in it still parses.

The key survives a sort or search, and goes stale as soon as that list changes anywhere.

**One definition of a rekordbox playlist's entries.** It is used by the index, the key and every writer:
- the live memberships (`rb_local_deleted = 0`) whose ContentID is a live track in `djmdContent`;
- in the order `ORDER BY TrackNo, ID`;
- hashed over the ContentIDs as u64.

Today these disagree:
- The index loader orders by `PlaylistID, TrackNo` with no tiebreak, and drops dangling memberships (crates/rbl-index/src/load.rs:892-909).
- The writer reads `ORDER BY TrackNo, ID` without the join (write.rs:2499).
- `renumber_from` and `reorder` order by `TrackNo` alone.

All of them move to one shared query or function. A fixture test covers a playlist with a dangling membership and two rows with the same TrackNo. Visible change: rows with a tied TrackNo now show in ID order. Before, that order was undefined.

**Backend, iTunes.** `itunes_view_entries(view_id, entries)` refuses the whole request, never a part of it, unless every key passes all of these:
- it parses;
- its `list` is the view's playlist;
- its `count` and `hash` equal the view's `expected`;
- the view's `origin` maps a *listed* row to a source entry with that `position` and that track;
- no key appears twice.

It then sends the view's `expected`, as today. The live `compare` and the position-and-track check in `steps` stay the final gates. `repeated` and the "Remove every copy?" question go.

**Backend, rekordbox Remove.** A new `Writer::remove_entries_with_undo(playlist, entries)`, inside one write transaction:
- It reads the entries by the shared definition.
- It refuses with nothing written (`Conflict`, "The playlist changed; select the tracks again.") unless the key's `list` equals `playlist`, the count and hash match, each `position` holds its ContentID, and no key appears twice.
- It marks exactly those membership rows deleted and renumbers.
- It records `PlaylistTrackRemoval { removed: membership ids, order }`, with `order` read in the same transaction, so Undo and Redo are unchanged.

`remove_tracks_from_playlist` accepts only parseable keys for an ordinary playlist and refuses anything else. The by-content `remove_tracks_with_undo` path is deleted. Its only callers are TrackTable through App and SubBrowser, and a silent fallback would bring back "remove every copy".

**Backend, rekordbox Reorder.** `reorder_playlist` takes the full new order as keys. A new `reorder_entries_with_undo`, in one transaction:
- It refuses unless the keys name exactly the positions 0..count, each once, all with that `list`, `count` and `hash`. So it refuses a partial order: a drag or Renumber Track Order while a search or the filter bar narrows the list.
- It reads `before` with `numbered_members` inside the transaction.
- It writes the TrackNo per membership id, and keeps `after`, so Undo and Redo stay exact.

The by-content `reorder` path is deleted too.

**Frontend.**
- **Range reads.** `view_ids_in_range` still answers **track ids**. A new `view_entries_in_range` answers `entry ?? id` and is used only by the selection paths: shift-range, Select All, extend, cursor keys and reorder.
- **`selection.ts`:**
  - a branded `RowKey`;
  - `keyOf(row) = row.entry ?? row.id`;
  - `trackIdOf(key)`;
  - `trackIdsOf(keys)`: the same Set when no key is an entry, otherwise deduplicated in list order.
- **`TrackTable.tsx`.** Every "is this row selected" test, and every place a selection is made, uses `keyOf(row)`. The React row key is `keyOf(row)`, and the `copyAbove` / `#slot` workaround goes. Every other consumer of `selection.ids` gets track ids through one `selectedTrackIds = useMemo(() => trackIdsOf(selection.ids))`. The implementation lists each one:
  - `locateHere`;
  - `onSelectedRow`, `onSelectedTracks` (its title/size logic counts tracks);
  - `recheckMissing`, `openTrackMenu`;
  - `hasLooseId` (three places), relocate, Show in Finder;
  - analysis, Add To, export;
  - the device menu;
  - `onSelection`.
- **Only three callbacks take keys:** `onRemoveFromPlaylist`, `onRemoveFromItunes` and `onReorder`.
- **`carrying`** holds keys for the reorder, plus the track ids for a drag out (`dragTracksToDesktop`), separately.
- **After a refresh,** the selection is trimmed to keys still listed, so a stale highlight never stays. After a reorder, the moved rows are reselected from the new view by their new positions. After a Remove, the selection clears.
- **SubBrowser** gets the same treatment: its remove and reorder paths take keys.
- **`backend-mock.ts`** and `types.ts` are updated.

**Tests.**
- **Rust:**
  - key round-trip (a `file:` path with `:` included);
  - each refusal, iTunes and rekordbox: stale count or hash, wrong list (including a copied playlist with the same contents), a position holding another track, a key hidden by search, a duplicate key, an evicted view, one bad key in a batch (nothing written), a partial reorder, a plain id;
  - removing copy 2 leaves copy 1 (iTunes and rekordbox), and rekordbox Undo and Redo restore the order;
  - reorder moves only copy 2;
  - Renumber in a sorted (not searched) view works;
  - the dangling-membership and tied-TrackNo fixture;
  - non-keyed views serialise without `entry`.
- **TS:**
  - two rows sharing one id: a click highlights one row, Delete sends one key, a shift-range over both selects both;
  - a drag out carries deduplicated track ids;
  - `locateHere` still finds a track in a keyed playlist;
  - a refresh with a changed list prunes stale keys;
  - no "every copy" question;
  - the existing TrackTable tests pass unchanged.

**Phases.**
- **(a)** iTunes only: the entry key on iTunes views, selection, iTunes Remove. Review, then commit. rekordbox views carry no `entry` in (a).
- **(b)** rekordbox: the shared entry definition, `entry` on rekordbox playlist views, Remove and Reorder by key, SubBrowser. Review, then commit. Every rekordbox write test runs on a fixture, never on the real library.

**Implementation notes** (from the GREEN review, round 2):
- **Bump the index cache format version in (b).** A cached index (crates/rbl-index/src/cache.rs) keeps the old member order, so its keys would refuse until a full reload.
- **"Live track" is one function,** shared by the index and the writer. ContentIDs that aren't numbers are dropped on both sides, and a test checks it.
- **A partial reorder says why:** "Clear the search to renumber" rather than "The playlist changed". The command is greyed while a search or the filter narrows the list.
- **Reselect moved rows only after the view has refreshed,** from the new view's keys at the moved positions.

**Known follow-ups, not in this plan:**
- The same "selected by track" behaviour in histories, the Tag List and device playlists.
- SubBrowser allows a reorder with the filter bar set. Phase (b) now refuses that, so the UI should grey it out.
- `canReorder` ignores a descending `trackNo` sort.

**(a) as built (2026-11-14).**
- **Rust.** `row_entry.rs` holds `EntryKey` and its fixture. `itunes_link::entry_key` and `entry_keys` mint the keys from the view's own `ItunesView`. `commands::fetch_rows` sets `entry` on an iTunes view's rows, and the new `view_entries_in_range` serves the selection paths. `itunes_view_entries` takes keys, matches each one exactly against the keys of the rows the view lists, and refuses the whole request otherwise.
- **Window.**
  - `selection.ts` gains `keyOf`, `isEntryKey`, `trackIdOf` and `trackIdsOf`. TrackTable selects by `keyOf(row)` and hands one `selectedIds` to everything that acts on tracks.
  - Only an iTunes Remove gets keys.
  - An iTunes list drops entry keys the rebuilt view no longer lists.
  - The "Remove every copy?" question is gone.
- **Deviations:**
  - There is no branded `RowKey` type: the helpers carry the distinction.
  - The `copyAbove`/`#slot` React-key workaround stays for rekordbox rows until (b).
  - A row whose entry can't be named has no key: a click selects it by id, and a Remove naming it is refused.
  - A range keeps such a row by its id, so list positions stay whole.
  - The prune also drops selected copies that a search hides. That matches the backend, which refuses hidden keys anyway.

**(b) as built (2026-11-14).**
- **One definition of a playlist's entries.** `rbl_db::write::playlist_entries`: live memberships whose `ContentID` is a live track, `ORDER BY TrackNo, ID`. `entry_track` is the "live track" rule (a number other than 0), and the index loader uses it too. `renumber_from` and `reorder` break ties by ID. The index cache is format 18.
- **One order hash:** `rbl_core::order::order_hash`, used by the index, the writer and the Music link.
- **The index.** `View::entry_base` (the playlist id, count and hash from the very rows the view was built from) and `entry_position` (stored track number less one). `row_entry::of_view_row` mints keys in `fetch_rows` and `view_entries_in_range`.
- **The writer:**
  - `remove_entries_with_undo` and `reorder_entries_with_undo` run in one transaction, check count, hash, position and track, refuse duplicates and (for a reorder) a partial order, and keep exact Undo and Redo;
  - `remove_tracks_from_playlist` and `reorder_playlist` accept only keys of that playlist in one state (`row_entry::playlist_refs`);
  - the by-content `remove_tracks_with_undo` and `reorder_with_undo` are deleted.
- **Window.** A rekordbox playlist sends keys for Remove; Renumber sends keys (refused while a search narrows the list); moved rows are selected again after a reorder.
- **Deviations:**
  - **AppleScript's `remove`** (src-tauri/src/scripting/cocoa.rs) called the by-content command, which the plan missed. A script names tracks, not rows, so it now has its own `remove_every_copy_with_undo` and command, used by nothing else.
  - **The by-content `remove_tracks` and `reorder` primitives stay,** used only by rbl-db's own tests and an example.
  - **`copyAbove` stays** for lists without entries (histories, the Tag List).
  - **The browser mock** (src/ipc/backend-mock.ts) still removes and reorders by track, and its rows carry no `entry`: it serves the e2e and dev builds, not the safety path.
  - **The playlist's id and member rows are read under separate locks** in `entry_base_of`. A reload in between could only make the writer refuse.
  - **The rekordbox reorder and Renumber are not yet tested from the window;** the writer tests cover them.

### 9.10 Speed (decided 2026-11-14; after per-row selection)

Two Opus investigations, with numbers measured on the real library:
- An Apple Event read costs about 1.8 ms; the 445 parent reads took 0.79 s.
- `location` of all 41,922 items costs 6.5 s.
- The per-session backup writes for 11 s, and is estimated at 20–30 s in total.

The checks are cheap. The slowness is two whole-library jobs on the click path: the per-session backup, and the drop file index, rebuilt after any Music change. The user chose the changes that keep every rule:
1. Take the backup in the background once shadow mode or the section is on. An edit still waits for a Matched set (S7 unchanged).
2. Build the drop file index in the background on each refresh. `read_facts` still resolves every track live (S5).
3. Make the backup faster: the 5 s still-wait is replaced by a before/after bundle check; the m3u8 files get one F_FULLFSYNC before the manifest, not one each; the bundle is an APFS clone where it can be.
4. One bulk Apple Event for every playlist's parent, if Music answers a full aligned list. Otherwise keep the per-playlist reads. The count bracket and the two-reads-agree rule stay.
5. Instrumentation: `ms` per check, `at` and `ms` on event and end lines, an Apple Event count per edit, and timing for the file index, refresh and backup phases.

Not chosen: reusing a backup across restarts (it would change S7). For P4b: the 58-song delete is estimated at 15–30 s today and 4–10 s with these changes.

### 9.11 Plan: speed (2026-11-14; builds §9.10; revised after Opus review round 1)

**Decisions since §9.10.**
- **Bulk parent read: dropped (§9.10 item 4).** Measured read-only on the real library: `persistent ID of parent of every playlist` fails whole with -1728, because a top-level playlist has no parent; `parent of every playlist` fails the same way; a `whose class is not library playlist` filter fails with -1731. The per-playlist parent reads stay.
- **Background backup only in shadow mode (user, 2026-11-14).** The section being on, read-only, takes no backup.
- **Old sets are pruned, tiered, with pins (user, 2026-11-14).** This makes §4.9's "keep at least 14 sets, never delete the oldest" and §8a item 17's "tiered, pre-first-link set pinned" concrete, and supersedes the music_backup.rs line "Nothing here deletes a set".
  - A set is 372 MB: `Genius.itdb` is 300 MB and rarely changes; `Library.musicdb` is 35 MB. With clones (Phase 4), unchanged files share blocks.
  - **Never deleted:**
    - the oldest set and the oldest Matched set, by name stamp: the library as it was before rbxport touched Music (within this backup folder);
    - any **pinned** set: a `pinned` marker file inside the set. Back Up Now sets are pinned (user). P4b's checkpoint pins (§8c) use the same marker.
  - **Also kept:**
    - the newest 14;
    - every set from the last 7 days;
    - the newest set of each of the last 8 calendar weeks.
- **The drop file index is also built only in shadow mode.** A drop is an edit, and editing needs shadow mode.

Four phases, each one tested, run through /simplify, reviewed by Opus to GREEN, and committed:

**Phase 1: instrumentation.** Nothing changes behaviour.
- `Check` gains `ms`, the time since the previous check (or the start of `run`), taken from `env.now()` so the fake clock keeps tests deterministic. The field uses `#[serde(default)]`.
- `JournalLine::Event` gains:
  - `at`: wall-clock time, from `rbl_core::time::now`;
  - `ms`: how long it took to plan and probe, from `env.now()`;
  - `reads`: the Apple Events it cost, probes included.
- `JournalLine::End` gains:
  - `ended_at`: named so, not to be confused with `EndOutcome::Refused { at }`;
  - `ms`: the whole `run`;
  - `reads`: every Apple Event the edit sent after the gate.
- All the new journal fields are additive with serde defaults; `JournalLine` has no `deny_unknown_fields`. `JOURNAL_VERSION` stays 1.
- Apple Events are counted by a `Counting` wrapper around `env.music()`, made once in `run`. It counts `read()` calls only, never `process()`. `run`, `compare`, `events` and the shadow readers take that wrapper. The gate's `identity()` read uses `RealMusic` directly and is not counted, which is noted in the code.
- Timing logs, at `tracing::info!` with target `music_speed`:
  - backup phases: export read, `playlists.json`, m3u8 files, bundle, verify read, finish, total;
  - `file_index`: ms, and how many files;
  - `refresh`: read ms, and whether anything changed;
  - `itunes_match_tracks`: ms waited for the index, and ms to match.
- Tests:
  - a fake Music counts reads, and the End line's `reads` equals the fake's count;
  - Event and End lines carry `at`/`ended_at` and `ms`;
  - an old journal file with none of these fields, on a line that is not the last one, still reads through `unfinished_sends`.

**Phase 2: background backup, and pruning.**
- **One shared path, `ensure_backup`.** Both `RealEnv::backup` and the background thread use it.
  - **Testable state.** Its state (`BACKING`, `BACKED_UP`) and the backup function are passed in, as `Sources` is to `create_in`. Tests use their own instances, not the process statics.
  - **What it does:**
    1. takes `BACKING` with `try_lock_for(120 s)` (parking_lot); on timeout the edit is refused with "A Music backup is still running";
    2. returns at once if `BACKED_UP` is fresh;
    3. calls `music_backup::take_waiting`, which waits on `RUNNING` (also bounded at 120 s), then checks once more, under `RUNNING`, whether a backup is still needed. That way a Back Up Now that finished meanwhile is used instead of taking a second set;
    4. requires a Matched set;
    5. stores `BACKED_UP = (Instant, set path, library_url)`.
  - **Where `library_url` comes from.** It is the bundle iTunesLibrary actually read: `library_bundle()` is read just before and just after the take. If the two differ, nothing is stored. No Apple Event is involved, so a background backup works with Music closed.
  - **S7 is unchanged:** an edit needs a Matched set from this session, within 24 h, and now also of the library the link records.
    - `Env::backup` becomes `backup(within, &Identity)`, and `BACKED_UP.library_url` must equal the recorded `Identity.library_url`. With no recorded Identity, the backup step refuses with "No library was recorded when editing was turned on." (tested).
    - The full Identity, `source` included, is still checked live by the gate when the edit runs.
    - This closes a gap that existed before: a backup of a library switched away from no longer counts.
  - **Lock order:**
    - `EDITING → BACKING → RUNNING → BACKED_UP` for an edit;
    - `BACKING → RUNNING → BACKGROUND_READ` for the background backup;
    - `INDEXING → BACKGROUND_READ` for the drop index.

    `BACKED_UP` is never held while anything is waited on. Back Up Now takes only `RUNNING → BACKED_UP`. Nothing takes `INDEXING`, `BACKING` or `RUNNING` while holding `BACKGROUND_READ`.
  - **Who takes `BACKGROUND_READ`.** `take_waiting` takes a `background: bool`. Only the background thread passes `true`, which wraps the export reads in `BACKGROUND_READ`. An edit's own backup never takes it.
- **When the background backup starts.** `itunes_link_open` starts it when the stored mode is Shadow. `itunes_set_mode(Shadow)` starts it after releasing `LINK`, and gains `state` for the backup root.
  - At most one background attempt runs at a time. An `AtomicBool` marks it, and a drop guard clears it on every exit, panics included.
  - If the set is ChangedDuringBackup, the thread sleeps 60 s **holding no lock**. Then it checks again that the link is open, in Shadow mode and `ACTIVE`, and that `BACKED_UP` is still empty, before trying once more. Otherwise it gives up and logs.
  - Failures are only logged. The next edit backs up on demand, as today.
- **The check detail says when an edit waited**, for example "a verified Music backup (waited 14 s for the one in progress)".
- **Back Up Now.**
  - A Matched set from the `itunes_backup` command also sets `BACKED_UP`, through the same helper as `ensure_backup`, so the same before/after `library_url` rule applies.
  - `create_in` gains a `pin` option, which writes the `pinned` marker inside the staging folder with `durable::write`, before the rename. Back Up Now sets are pinned whether Matched or not, because you took them on purpose.
  - The command keeps `take`'s Conflict when a backup is already running.
  - Pinned sets never expire. Disk growth from them is limited only by the existing free-space guard, which turns the link read-only when space runs low. An Unpin in the UI may come later.
- **Pruning** is `music_backup::prune(root, keep: &[PathBuf], now)`.
  - **When it runs:** inside `take`/`take_waiting` while `RUNNING` is held, and only right after a new **Matched** set. It never changes the result of the take. Every error is logged and the next set is tried; a NotFound, from another instance that got there first, is ignored.
  - **Candidates.** Only real directories (by `symlink_metadata`) named exactly `music-YYYYMMDD-HHMM` or `music-YYYYMMDD-HHMM-N` that hold both `manifest.json` and `playlists.json`, with a manifest that reads, a `created_at` that parses, and `format <= FORMAT`. Anything else is never touched: `.partial` folders, other names, symlinks, and sets with an unreadable or unparsable manifest, a newer format, or no `playlists.json`.
  - **Ordering.** By manifest `created_at` (UTC), then by name, with N compared as a number.
    - A set dated in the future counts as newest and is kept. A clock that ran ahead can therefore pin sets; that fails safe.
    - The "oldest" pins are chosen by the name stamp instead, so a `created_at` of 1970 from a broken clock can't displace the real first set.
    - "The oldest set is the library before rbxport touched Music" holds only within one backup folder. After the backup destination changes, the new folder's oldest set is just its first. That fails safe.
  - **What it keeps:**
    - the oldest candidate, and the oldest Matched candidate (the first verified set, if the very first set was taken while iCloud was busy);
    - every set with a `pinned` file;
    - every path in `keep`: the set just made, and `BACKED_UP`'s;
    - the newest 14;
    - every set from the last 7 days;
    - the newest set in each of the last 8 calendar weeks (ISO weeks, UTC).
  - **How it deletes.**
    1. First, it removes old leftovers. A leftover must be a real directory named exactly `.pruned-music-YYYYMMDD-HHMM(-N)`; anything else is left alone. Removing them first means a rename can never land on an existing name, which a repeated DST hour could otherwise cause.
    2. Each set to delete is renamed to `.pruned-<name>`, so a half-deleted set never looks like a set to `latest()`.
    3. It is removed with `rbl_core::durable::remove_tree`, after checking again that it is a real directory.
    4. Each deletion is logged.
  - **`.partial` folders** left by a crash are never cleaned up automatically, because one may belong to another instance's running backup. They are listed in the log.
  - **`latest()`** sorts the same way as pruning, so `-10` comes after `-2`.
- **Tests:**
  - an edit waits for an in-progress backup and passes with its set;
  - a backup that finished while waiting on `RUNNING` is reused, not repeated;
  - a background ChangedDuringBackup leaves `BACKED_UP` empty, so an edit during the 60 s gap backs up without waiting;
  - the background flag is cleared after a panic;
  - pruning keeps:
    - the oldest set and the oldest Matched set, by name stamp;
    - pinned sets;
    - `keep`;
    - the newest 14;
    - the last 7 days;
    - one set per week for 8 weeks;
    - sets dated in the future;
    - sets with an unparsable `created_at`;
    - sets with a newer format;
  - pruning never touches partials, symlinks, other names, or folders without a manifest;
  - a symlinked `.pruned-x` is not followed, and its target survives;
  - `.pruned-foo` is left alone;
  - a leftover `.pruned-music-…` is removed;
  - a prune error leaves the take Ok and Matched;
  - pruning is skipped after a non-Matched set;
  - Back Up Now sets are pinned;
  - a background backup taken with Music closed counts for an edit on the same `library_url`, and stops counting once `library_url` changes;
  - a `library_url` that changes during the take stores nothing;
  - the oldest Matched set is kept when the oldest set is ChangedDuringBackup.

**Phase 3: background drop index.**
- **`INDEXING` lock.** `file_index()` holds a blocking `INDEXING` lock, re-checks the cache for the current generation, and builds the index if it is missing. A drop during a background build waits for that build. `native::all_files` sits behind a seam for tests.
- **When a build starts.** After `refresh()` returns a new generation and has released `SNAPSHOT` (in `heard`, and in `itunes_library`), `prebuild()` is spawned if `music_link::app::editing()` (shadow mode) and `ACTIVE` hold.
  - Builds are coalesced through an `AtomicBool`. After clearing it, the builder reads the generation again and loops if it moved on, so a bump that raced the clear is never lost.
  - It stops when shadow mode or `ACTIVE` ends.
- **No stale paths after the section is turned off.** A build stores its index only while `ACTIVE`, and only if `current()` still has the generation it built for.
- **One library load at a time in the background.** The background index build and the background backup take one shared `BACKGROUND_READ` lock around their iTunesLibrary loads.
  - An edit's own checks and backup never take it.
  - A drop can still wait, bounded and with no cycle: it waits on `INDEXING`, which a prebuild may hold while waiting on `BACKGROUND_READ` behind a background backup's export read. So at launch, at most one background load runs beside `refresh`. Phase 1's logs measure peak time; memory is checked by hand in Activity Monitor during the shadow session.
- **S5 is unchanged:** `read_facts` still resolves every dropped track live.
- **Tests:**
  - two concurrent `file_index` calls build once;
  - a build that finishes after `forget()` stores nothing;
  - a generation bump during a build, or racing the flag clear, triggers one more build.

**Phase 4: faster backup.**
- **Quiet check, in place of the 5 s wait.**
  - Before the copy, the newest modification time in the bundle must be at least 5 s old (`QUIET`). That is the same guarantee as today, but an idle Music costs no wait.
  - A modification time in the future counts as not quiet.
  - If the bundle isn't quiet, the check polls every 500 ms for up to 15 s, retaking the before-state each time, then skips with the existing reason.
  - After the copy, the after-state must equal the before-state, as today.
- **APFS clone.**
  - Each bundle file is made with `libc::clonefile(src, dst, CLONE_NOFOLLOW)`, then flushed with `rbl_core::durable::flush`. Each directory gets one `sync_dir` at the end, not one per file.
  - If the clone fails with EXDEV, ENOTSUP or EOPNOTSUPP, that file falls back to `rbl_core::durable::copy`. Any other error leaves the bundle out with a reason, as today.
  - The clone function is injected, so the fallback can be tested.
  - A clone shares blocks with the live library, so a disk-level fault damages both. The backup is already on the same volume, so this is no new shared failure domain.
  - A `#[cfg(target_os = "macos")]` test on the temp directory writes without fsync, clones, and compares bytes: the clone holds unflushed data. It asserts that `clonefile` itself succeeded, so a non-APFS temp directory fails the test instead of quietly passing through the fallback.
- **m3u8 files: one full flush.**
  - Each file is written, then plain-`fsync`ed through a new `rbl_core::durable::fsync` helper (`rustix` is a dependency of rbl-core only). This pushes its data to the drive.
  - The `F_FULLFSYNC` that writes `manifest.json` then flushes the drive cache once for all of them.
  - `sync_dir(m3u8)`, the rename and `sync_dir(root)` stay, and the set becomes visible only after all of them. `playlists.json` keeps its own `sync_all`.
- **Tests:**
  - a bundle with a fresh mtime waits, then copies once it is quiet;
  - one that keeps changing is skipped;
  - a future mtime is not quiet;
  - the clone fallback copies;
  - the existing set tests still pass;
  - `real_music_backup` (ignored) reports its time.

**Expected effect:** the first edit of a session no longer waits 20–30 s for a backup when shadow mode was on at launch, and a drop no longer waits 6.5 s for the file index. The remaining per-edit cost is the Apple Event reads (about 1.8 ms each), which Phase 1 makes visible.

**Phase 2 as built (2026-11-14, after /simplify).** It deviates from the text above in these ways, with the same behaviour:
- **One wait lock, not two.** `music_backup`'s `RUNNING` is bounded at 120 s (`take_waiting`, which re-checks "still needed" once it holds the lock). There is no separate `BACKING` lock. So an edit waits at most 120 s, not 120 s plus another 120 s, and the lock order is `EDITING → RUNNING → session`.
- **The S7 session lives in `music_link`.** `Session`, `Refusal` and `Take` are there, and Back Up Now is `music_link::app::itunes_backup`. `music_backup` only takes sets, so the two modules no longer depend on each other.
- **The background read lock is injected.** `BACKGROUND_READ` is taken in the `read` closure the background caller passes through `Sources`. `music_backup` has no `background` flag.
- **`keep` is only the new set.** S7's set is at most a day old, so the 7-day rule always keeps it.
- **The newest set holding a library-bundle copy is never deleted (Opus review, phase 2).** A set is Matched on its playlist export alone, and the bundle copy is skipped while Music writes. Without this rule, recent bundle-less sets could push out every copy of `Library.musicdb`.
- **S7's 24 h is also checked against wall time.** `Instant` stands still while the Mac sleeps.
- **Pruning is `music_backup::prune`** (`music_backup/prune.rs`). `set_order` and `PINNED` sit in `music_backup`, beside `reserve`, and `latest()` uses the same `whole_sets` as pruning.

**Phase 3 as built (2026-11-14, after /simplify).**
- **The trigger is inside `refresh()`,** after `SNAPSHOT` is released and only on a new generation. That covers `heard`, `itunes_library` and the first read through `snapshot()`. Turning editing on (`itunes_link_open` in shadow mode, `itunes_set_mode(Shadow)`) also asks, through `editing_started`.
- **No coalescing flag.** `prebuild` does nothing unless the section is on, a read exists and editing is on. Otherwise it spawns one short thread per changed read. Reads already come one settled change at a time, and a build for a generation already held is a lookup.
- **Lock order:** `RUNNING → BACKGROUND_READ` for the background backup, and `BACKGROUND_READ → INDEXING` for the prebuild (the reverse of the plan text). An edit's own backup takes only `RUNNING`; a drop takes only `INDEXING`. Nothing holding `INDEXING` takes anything but leaf locks (`held`, `SNAPSHOT`), so there is no cycle. An edit can still wait on a prebuild indirectly (its backup waits on `RUNNING`, held by a background backup waiting on `BACKGROUND_READ`). That wait is bounded, adding up to one index build (~6.5 s). The prebuild reads the generation only once it holds `BACKGROUND_READ`. So a drop never waits on `INDEXING` behind a backup's export, and a request that went stale meanwhile finds the newer index already held.
- **`IndexCache::get` looks for a held index before taking `INDEXING`,** so a drop with the index built never waits.
- **Not done: reusing the index when only playlists changed.** `MusicSnapshot.files` covers only tracks in playlists, so it can't tell whether a file elsewhere in the library changed.

**Phase 4 as built (2026-11-14, after /simplify).**
- **Cloning reuses `backup_copy::try_clone`** (CLONE_NOFOLLOW|CLONE_NOOWNERCOPY; false on EXDEV/ENOTSUP/ENOSYS). It does not have a wrapper of its own.
- **One drive-cache flush per set.** Each cloned or copied bundle file is pushed (plain `fsync`), each folder gets `sync_dir` once, and the `F_FULLFSYNC` of `manifest.json` writes the drive cache for all of them, as for the m3u8 files.
- **Each copy that falls back** goes straight into the private staging folder.
- **The plain-fsync helper is `rbl_core::durable::push`** (called `fsync` in the plan text above). On Windows the target is opened writable for the flush.
- **The quiet check also needs every bundle folder's modification time to be at least `QUIET` old,** so a save by rename or a delete counts as a write (Opus review, phase 4).
- **The quiet check starts from the stat walk the free-space estimate already made.** A bundle that never goes quiet is given up after 30 waits (15 s), with no wait after the last look.
- **Measured on the real library** (debug build, warm cache): a whole set takes 10–14 s, against 21 s before; the library reads vary from run to run. The bundle clone takes 77 ms, the 429 m3u8 files 249 ms, the export read 6.5 s and the verify read 3.3 s. The two library reads are what's left, and in shadow mode they now run in the background.

### 9.12 Decisions after the caution review (2026-11-14)

An Opus review asked whether the remaining process is over-cautious. Its verdict: the code safeguards are about right, the process before P4b is too slow, and two things are under-protected. First, there is no runtime check of the hard rule. Second, an iCloud loss is detected weakly and recovered from not at all. The user decided:

1. **No restore drill or backup copy step.** The user already tracks backups.
2. **Deleting playlists is not needed on day one.** `DeletePlaylist` and `DeleteFolder` stay shadow-only (checked, journalled, never sent) until a later phase.
3. **rbxport will be used as a built app,** not `pnpm dev`. The built app needs its own Automation grant for Music, and that grant must survive re-signing (§8a item 23). R18, where the feature lives, now matters for daily use.
4. **The version gate becomes an automatic canary.** When the Music version or macOS build is not yet known to pass, rbxport runs about 4 events on the sandbox dummy tracks (Append, Remove, Rename, Create and delete of an empty playlist inside the sandbox folder) and checks each one by read-back. Versions that pass are kept in `link.json`. This replaces the hard-coded `TESTED` list and the 20-step manual run. The sandbox folder and the dummies stay.
5. **Review depth now depends on the risk** (CLAUDE.md):
   - The full loop applies to the send path, the firewall, the journal, undo, and anything that deletes.
   - Read-only, UI and speed work gets one round.
6. **What to recover after an iCloud loss: the local DJ crates.** Those are fully local, and m3u8 import already restores them. Restoring cloud-only entries as a new playlist is deferred.

**The resulting path to real use replaces HANDOFF steps 2–4:**
1. **No separate gates before P4b.**
   - The second shadow session is folded into rollout stage 1, where real playlists keep running in shadow.
   - The §9.5 sandbox additions become P4b's acceptance test, run in the app on the sandbox playlists.
   - P4-1 (move a playlist to the top level) is deferred.
2. **The P4b plan (lean).** A short interview comes first, then an Opus review.
   - **Sending:**
     - only from the pipeline, in mode Send, to playlists on an allowlist;
     - everything else stays in shadow;
     - deletes are never sent.
   - **Per event:**
     1. facts at most 5 s old, and the firewall;
     2. stop on any probe Mismatch, and on Unverified only for the target reference;
     3. send exactly one event;
     4. read the target back: count ±1, exactly that entry gone or one new last entry with the right track, everything else unchanged;
     5. **after a Remove, the removed track still resolves in the library, and the library track count is unchanged across the edit** (the runtime check of the hard rule).

     Anything else stops the edit, pauses the link, marks the playlist indeterminate and shows a banner.
   - **Journal:**
     - Music's answer and the read-back go on each event line;
     - an unreadable journal blocks sends;
     - indeterminate playlists are locked at startup.
   - **Background re-reads** at 30 s and 2 min after an edit, raising the shrink alert and lock.
   - **Shrink detection:**
     - the baseline is persisted;
     - the first read after launch is compared with it;
     - a visible banner replaces the "That Was Me" submenu.
   - **The automatic version canary** (decision 4).
   - **Undo** for Append, Remove, Rename, Create and Move between folders.
   - **R17:** Music edits go through under Library Protection.
   - **S14:** a track whose iCloud status is final but not one of the 4 allowed gets a clear refusal, not "Waiting for iCloud".
   - **Deferred:**
     - sending deletes;
     - restore-as-new for cloud-only entries;
     - S8 counts kept across restarts;
     - R6 (launch Music hidden);
     - P4-1;
     - polished progress UI (a Stop for long Appends is enough).
3. **Build P4b in two phases:**
   - (i) the send path and its checks, with the full loop;
   - (ii) undo, the banner, the shrink baseline and the canary.
4. **Rollout:**
   - **Stage 1, the sandbox only, in the built app:**
     - every edit kind and each undo;
     - a 25-event Append burst, then removing it;
     - Stop halfway;
     - quitting Music mid-edit;
     - an iPhone edit mid-edit;
     - a read-only whole-library diff before and after.
   - **Stage 2, after a Back Up Now:**
     - additive edits on all ticked playlists;
     - Remove on 2–3 low-value playlists the user picks.
   - **Stage 3:** Remove everywhere. Deletes come later, in their own phase.
5. **The built app's signing and Automation grant** run alongside the above.

### 9.13 P4b plan: sending (2026-11-14, from §9.12; revised after Opus review round 1)

**Interview decisions:**
- **(a) Per-playlist switches.** Choose Playlists gets a *Send edits* switch on ticked playlists and folders, and one for the top level. Each is off by default. Anything not switched on stays in shadow.
- **(b) The version check asks first.** On the first edit after a Music or macOS change, rbxport asks: "Music was updated. Run a quick check on the sandbox playlists? (about 30 s)". Until a check passes, every edit except the check itself runs in shadow, and its note says "not sent: check first".
- **(c) A self-made certificate, not a Developer ID.** The built app is signed with a stable self-made code-signing certificate, so its Music Automation grant survives rebuilds.
- **(d) No automatic undo.** On an unknown outcome, rbxport stops, suspends sending and holds the playlist. Undo is a separate button.
- **(e) One kind of delete may be sent: undoing rbxport's own Create.** It must be that exact pid, made by a Create rbxport sent, and the live check must show it empty, as the firewall already requires. No other delete is ever sent in P4b. `DeletePlaylist` and `DeleteFolder` from the window stay in shadow whatever the switch says.

**Unchanged from P4a:** every check in §9.2 steps 1–8 before the first event, the firewall, S7, S8, and the journal format (it gains fields).

#### Phase P4b-1: the send path (full review loop)

1. **The send decision, made once at Begin and journalled as `sends`.** A switch changed during an edit does not change it; Pause is still checked before every event. An edit sends only if all of these hold:
   - **(i)** the mode is Shadow (the UI calls it "Editing on");
   - **(ii)** it is not a delete (but see (e));
   - **(iii)** every object it touches is send-enabled:
     - **Append, Remove:** the target.
     - **Rename:** the object.
     - **Move:** the playlist *and* the destination folder.
     - **Create:** the parent folder, or `send_top` at the top level.

     A switch on a folder is inherited by everything inside, by the same walk as `LinkStore::ticked`.
   - **(iv)** this Music version and macOS build have passed the canary;
   - **(v)** the version and library gate (§9.2 step 2) passed. In shadow a failure there is only logged, but it always blocks sending, so a different library never receives edits;
   - **(vi)** sending is not suspended (item 4).

   **The canary is the only exception to (iv),** and only for its own sandbox playlist (P4b-2). **A playlist or folder made by a sent Create** joins both the ticks and the send set at once. The link store gains `send: BTreeSet<u64>`, `send_top: bool`, `holds` and `suspended`, all `#[serde(default)]`.
2. **The send path and its guard.**
   - `send_change` leaves `#[cfg(test)]`. It is called from one place: `Env::send(&CheckedChange)`, which `RealEnv` passes to `music_sender::send_change`.
   - A source test fails if `send_change` is named anywhere other than `music_sender.rs`, that one call in `music_link.rs`, and `music_sandbox.rs`.
   - `send()`'s same-process check stays, and gets a test.
3. **The event loop when sending.** Each event is planned against Music as it is now, not against the pre-edit snapshot.
   - **Facts each event.** Each event gets its own facts; the verified read-back of the event before can serve as them.
   - **Continuity instead of a stale precondition.** Before event N+1, the fresh read must equal event N's read-back state. Where that read-back serves as the facts, the check compares a read with itself, milliseconds apart; no extra read is implied. Event 1 is checked against `expected`, as today. A difference is a *clean stop* (item 4b), not a failure.
   - **No reads against the old snapshot after a send.** These reads do not cross-check the pre-edit `Known` (iTunesLibrary): read-backs, and the facts for events after the first. They use targeted reads:
     - the entries read, counted first and counted again after;
     - `read_name_and_parent`;
     - `read_tree` for a Create.

     Alternatively, each verified event is applied to `Known` before the next read. Either way, a correct Remove that empties a playlist, a Create in a folder and a Move into a folder all pass.

   Per event:
   1. **Facts and firewall:** facts at most `FRESH` old, then `check_change`. A refusal is a clean stop.
   2. **Probes:** stop (clean) on any probe Mismatch, or on an Unverified probe of the edit's own target. An Unverified probe on the library-playlist container of an Append's track is allowed.
   3. **Hard-rule baseline:** just before the send, count `tracks of library playlist`. For a Remove, also note whether the removed track's persistent ID resolves in the library.
   4. **Journal first:** write the event line before sending (AEPrint, `sent: "pending"`).
   5. **Send** exactly one event.
   6. **Complete the line:** Music's answer and the read-back.
   7. **Read back:**
      - **Remove:** the count is one less, that entry id is gone, and the rest of the ordered (entry id, track) list is unchanged.
      - **Append:** the count is one more; the new last entry has the right track, and its id is the one `duplicate` answered; everything before it is unchanged.
      - **Rename:** the name equals the new one (NFC), and the parent is unchanged.
      - **Move:** the parent is the destination, and the name is unchanged.
      - **Create:** the parent's child list (or the top level's) has exactly one new child, of the right class and name. Its pid is recorded.
   8. **Hard-rule check, per event:**
      - **The count:** the library track count must not have *decreased* across this send. An increase is an iCloud or iPhone add.
      - **After a Remove:** if the removed track resolved before, it must still resolve. A playlist entry that was never a library track (an Apple Music track not added to the library) is not checked.

   The read-backs check the target only. Side effects on other playlists are caught by stage 1's whole-library diff and by the shrink detector.
4. **Three kinds of stop:**
   - **(a) Refused before any send.** As today: a note with *Try Again*. No hold.
   - **(b) Clean stop after some sends, with the state known.** Causes: Stop or Pause pressed, a continuity difference (an iPhone edit, say), stale facts, a firewall refusal, or a probe Mismatch on the next event.
     - The edit ends `Stopped { at, reason }`.
     - What was applied is journalled and undoable.
     - The note says how far it got. No hold, no suspension.
   - **(c) Indeterminate.** Causes: a send error or timeout, Music relaunched between send and read-back, a read-back mismatch, or a hard-rule trip. On a send error or timeout, rbxport still reads back and journals whether the event was applied.
     - Every touched playlist gets a **hold**. A top-level Create holds nothing; the suspension covers it.
     - Sending is **suspended** with a reason.
     - The banner shows.
     - A hard-rule trip also marks this version as not passed, so the canary must run again, and the banner names the track and the newest backup set.
   - **Persistence:** holds and the suspension are persisted in the link store at the moment of failure. Only *I've checked it in Music* clears them.
   - **Also set at startup:**
     - an unfinished Send journal sets both (with the reason "an edit was cut off"), whatever it touched;
     - an unreadable journal sets the suspension.
5. **Shrink expectations, judged against Music's own read-back.** A sent edit records (playlist, count before, count after, and for an Append the entry ids `duplicate` answered).
   - **While open (up to 2 min):** each snapshot is judged against the count after. The one exception: a snapshot exactly equal to the count before is lagging, and is tolerated only until the expectation times out.
   - **Alerts:** anything below the count after, by the `shrank` rule, alerts. That includes a count between the two, and a cut to below the count before.
   - **Closing:** the expectation closes when a snapshot shows at least the count after. Another device may have added meanwhile, so the exact count is not needed. If it times out without one, that alerts too: "HOUSE never showed the edit". It never closes silently.
   - **For an Append, the forced re-reads** at 30 s and 2 min (P4b-2) are one Apple Event read of the target's entry ids. Any answered id that is missing becomes a hold: "iCloud dropped N added entries".
6. **UI.**
   - **Choose Playlists:** the *Send edits* switches, including the top level. Turning one on asks once: "Edits to HOUSE will change it in Music, your iPhone and other devices. Deleting stays off for now."
   - **The tree:** a small "live" mark on send-enabled nodes.
   - **The note after a sent edit:** "Sent to Music: removed 2 entries from HOUSE. Checked." After a clean stop: "Stopped after 7 of 25: HOUSE changed in Music. The 7 are in Undo."
   - **Long edits:** an edit of more than 5 events shows progress with *Stop* (`itunes_stop` sets a flag checked before each event).
   - **The banner** lists every hold and the suspension with their reasons, with *Show Log* and *I've checked it in Music*. Held playlists are read-only in the window.
   - **R17:** Library Protection and a running rekordbox no longer grey out iTunes edits, because they don't touch master.db. Find the code that greys Music Remove today and limit it to rekordbox targets. One review round is enough for this, as for item 7.
7. **S14.**
   - **Allowed:** the 4 settled statuses.
   - **"Waiting for iCloud":** shown only for the pending ones (unknown, waiting, not uploaded). The note says how long the track has been in the library, since "not uploaded" may never change.
   - **Final, not allowed (listed explicitly):** ineligible, removed, error, duplicate, no longer available, prerelease. These are refused with "This track can't be added: iCloud lists it as <status>, and might drop it from the playlist."
   - **Unlisted:** any status not on these lists is refused with its raw code.
8. **Store merge-back.** `itunes_edit` merges field by field, and never overwrites the whole store with an old copy: requests, ticks and send for new playlists, holds, the suspension.
9. **Tests** (the Fake applies changes and keeps Music's quirks: -1728 for every track of an empty playlist, no working `whose parent`):
   - **The decision:**
     - the decision table: mode, kind, each edit kind's switches, folder inheritance, version, gate, suspension;
     - the decision is fixed at Begin;
     - a Move into a folder that isn't send-enabled runs in shadow;
     - a non-canary edit never sends while the version is unpassed;
     - deletes never send (except (e), in P4b-2).
   - **False positives:** Remove to empty, Create in a folder and Move into a folder pass their read-backs.
   - **Injected faults:**
     - the wrong entry removed, or two removed;
     - an append to another playlist;
     - an answered id that differs from the one appended;
     - a Create landing at the top level instead of in the folder, or two made;
     - a rename of another playlist;
     - an error after the change was applied;
     - a timeout.

     Each is kind (c): no further event, a hold, the suspension.
   - **The hard rule:**
     - a Fake that deletes the library track on Remove is caught after the first event;
     - an iCloud add mid-edit does not trip the check;
     - an entry that is not a library track does not trip it.
   - **Clean stops:** Stop pressed, and a continuity difference mid-edit (an iPhone edit), each kind (b).
   - **The journal and persistence:**
     - a write failure blocks the send;
     - the event line is written before the send;
     - an unfinished Send journal, and an unreadable one, suspend sending at startup;
     - the suspension survives a restart.
   - **Shrink:**
     - an Append to an empty playlist (0 → 15), then a cut to 3, alerts;
     - an Append to a non-empty playlist (10 → 25), then a cut to 13: below the `shrank` threshold for snapshots, so it is caught by the entry-id re-read (P4b-2), which raises a hold;
     - an iPhone add within the window (25 → 26) closes the expectation without an alert;
     - an expectation that times out with only the count before ever shown alerts;
     - a snapshot lagging at the count before, within the window, does not alert.
   - **Other backend:** the `send_change` source test; the store merge.
   - **Frontend:**
     - the switches, their inheritance, and the confirmation;
     - the banner and *I've checked it*;
     - held playlists are read-only;
     - the notes for each kind;
     - R17.

#### Phase P4b-2: undo, detection, canary (full loop)

1. **Undo** for Append, Remove, Rename, Move between folders, and Create (decision (e)), wired as in §9.3. The pids of sent Creates are recorded in the link store. The pipeline checks the recorded pid where it decides the delete, so a stale or forged history entry can never name another empty playlist.
   - **Wiring:**
     - Music entries go in `EditHistory` with their own sequence;
     - `step_history` branches before `edit_gate`;
     - each inverse runs through the same pipeline and the same per-event checks, with its §9.3 precondition.
   - **What an inverse needs:**
     - Its playlist must still be send-enabled, and not held. Otherwise it is refused and the entry kept.
     - An edit stopped partway is undoable for what was applied, using the journal's event lines.
   - **Not in history:** shadow edits never enter it.
   - **Not undoable yet:** a Move back to the top level.
2. **One shrink detector that survives restarts.**
   - **A persisted baseline:** each ticked playlist's count, saved in the link store at each read. The first read after launch is compared with it, so a loss while rbxport was closed alerts.
   - **Forced re-reads:** a snapshot refresh is forced at 30 s and 2 min after a sent edit, and judged by P4b-1 item 5. For an Append, the answered entry ids are also read.
   - **One kind of hold:** a shrink alert becomes a hold in the same record, with the reason "lost N entries". The banner replaces the *That Was Me* submenu.
3. **The canary** (b) replaces the `TESTED` list.
   - **Passing versions** are kept in `link.json`, seeded with 1.5.6 / 24G517.
   - **Setup, once:** the user confirms the sandbox folder ("rbxport sandbox") and a dummy track (artist "rbxport sandbox"). rbxport records their pids and ticks the folder, so the firewall's allowlist (S2) admits it. No *Send edits* switch is needed, because the canary is the exception.
   - **The canary playlist:** "rbxport canary", made in that folder by a sent Create if missing. Its pid is recorded too. The canary refuses to run if the playlist holds anything other than tracks by "rbxport sandbox".
   - **Events:** Append the dummy, Remove it, Rename the playlist, Rename it back. Each gets the full per-event checks, the hard-rule check included. The Remove is the point: it guards against a Music version where `delete` changes meaning.
   - **A pass** records the version.
   - **A failure** is kind (c), on the canary playlist. Edits stay in shadow.
4. **Tests:**
   - **Undo:**
     - each inverse and its refused precondition;
     - undo of a Create deletes only that empty pid, and is refused once it holds anything, or if the pid is not one rbxport recorded;
     - Undo and Redo ordering against rekordbox entries;
     - undo of a partial edit.
   - **Shrink:**
     - a baseline loss across a restart alerts;
     - a forced re-read after a truncation alerts.
   - **Canary:**
     - pass and fail;
     - a sandbox that is missing, or whose pid changed;
     - a canary playlist holding a foreign track;
     - the ask-first flow and the "not sent: check first" note.

#### Phase P4b-3: the built app (one round)

- **The certificate.** Make a code-signing certificate ("rbxport local", Keychain Access → Certificate Assistant → Code Signing):
  - give it a long validity, because a new certificate means a new Automation prompt;
  - trust it as "Always Trust" for code signing;
  - check it with `security find-identity -v -p codesigning`.
- **Build** with `APPLE_SIGNING_IDENTITY="rbxport local" corepack pnpm tauri build`, and expect a keychain "Always Allow" prompt the first time.
- **Why the grant lasts.** The Automation grant follows the designated requirement (identifier plus certificate leaf), so it lasts across rebuilds. Check it with `codesign -dr -`.
- **Already in place:** the hardened runtime keeps `com.apple.security.automation.apple-events`, which is there, and the usage string is there too.
- **R18:** the build is the user's own. Where the feature lives upstream stays open.

#### Rollout (as §9.12)

The step-by-step checklist for stage 1 is `docs/plans/rollout-stage-1.md`. Its before and after snapshots come from `real_music_backup`, and `scripts/music-backup-diff.mjs` compares them. The app has no Back Up Now button for Music: the `itunes_backup` command isn't wired to the window. Until it is, stage 2's "Back Up Now" also means a `real_music_backup` set.

1. **Stage 1: the sandbox only, in the built app.** Expected outcomes:
   - every edit kind and each undo: sent and checked;
   - a 25-event Append burst, then removing it: sent and checked;
   - Stop halfway: a clean stop, then undo;
   - an iPhone edit mid-edit: a clean stop;
   - quitting Music mid-edit: a clean stop if between events; if during a send, indeterminate, with a hold and a check;
   - the canary: passes;
   - a read-only whole-library diff before and after: only the sandbox changed.

   Real playlists stay in shadow. That is the second shadow session.
2. **Stage 2, after a Back Up Now:**
   - send turned on for additive use on the ticked playlists;
   - Remove on 2–3 low-value playlists the user chooses;
   - a few days of use, then a journal review;
   - measure per-event cost with the §9.11 timings.
3. **Stage 3:** send everywhere. Window deletes get their own phase later.

#### P4b-1 as built (2026-11-14)

/simplify ran, then two Opus review rounds: CHANGES NEEDED, then GREENLIGHT. Differences from the plan above:

- **The journal.**
  - The event line carries `sent: "pending"` before the send. A separate `sent` line follows, with Music's answer, whether the event `applied`, and the read-back.
  - The journal is the lasting record of holds. A sending edit cut off before its end line, or ended `indeterminate`, holds again at each start until a `checked` line follows it.
  - *I've Checked It* writes `cutOff` end lines for edits that were cut off, then a `checked` line. It is refused while the journal can't be read.
- **Holds survive a failed save.** They stay in memory even if `link.json` can't be saved. The end of an edit always saves, and reports a failed save as a check.
- **Versions.** The passed versions now live in `link.json`, seeded with 1.5.6/24G517; the `TESTED` constant is gone, and `gate()` checks the library only.
  - A hard-rule trip takes the version off only when the removed track itself is gone from the library.
  - A smaller library alone could be another device's delete. It holds the playlist and suspends sending, but keeps the version.
- **Shrink expectations.**
  - An expectation is registered after each verified event, since a library read can land mid-edit.
  - While one is open, any count from the lower of before and after upward is the edit part-way shown.
  - When the window ends, an Append that was never shown alerts. A Remove still at or above its count closes quietly.
- **S14.** Music 1.5.6 has no "waiting" status. "How long it has been in the library" needs a `date added` read through the firewall, and is deferred.
- **Creates.** A Create in a folder is switched on through the folder. Only a top-level Create gets its own tick and switch.
- **R17.** In a Music list, only Remove from Playlist is exempt from a read-only library. Analyze and other library writes stay refused.
- **Open NITs from round 2:**
  - record a version taken off on the end line, so a failed save can't bring it back;
  - journal whether the removed-track check ran;
  - wording for a Remove that lost more than expected;
  - tests for `merge_kept` and *I've Checked It*'s journal lines;
  - asking again when editing is turned back on.

#### P4b-2 as built (2026-11-14)

/simplify ran, then three Opus review rounds: CHANGES NEEDED, CHANGES NEEDED, GREENLIGHT. Differences from the plan above:

- **Undo.**
  - **Music entries keep their own Undo and Redo stacks** in `EditHistory`. They are ordered with library entries by one sequence number. Clearing one side's history, or its Redo, leaves the other side's alone.
  - **An inverse is a request rbxport makes itself** (`Purpose::Undo`, never read from the window), run through `run` with its precondition. An undo is sent or refused; it is never run in shadow.
  - **The history entry's fate is decided in one tested function, `settle`:**
    - **Refused because Music no longer holds what the edit left** (`Report.stale`): dropped.
    - **Refused for any other reason** (sending off, a hold, no backup, Music closed): kept.
    - **Stopped partway:** what it did goes to the other stack; the rest stays (`left_after`).
    - **Indeterminate:** dropped.
    - **An inverse that can't be built from a fresh read:** dropped, unless the read still shows the state before the edit and the edit is less than 2 minutes old (iTunesLibrary lags). Then it is kept, with "try again in a moment".
  - **A playlist made again by Redo is remapped** in every entry.
  - **Partial undo uses the per-event read-backs,** the same data the journal's Sent lines hold.
- **The hard rule.** The removed track being gone from the library is now checked before the count, so it takes the version off even when the count fell too. Fewer tracks alone still keeps the version.
- **Shrink detection.**
  - **Alerts are holds.** A plain shrink holds the playlist only; an edit rbxport sent that never showed also suspends sending. *That Was Me* is gone.
  - **Counts are kept in `link.json` `counts`.** The first read after opening is judged against them, and a sent edit moves its count.
  - **Reads are judged in order** (`JUDGING`, released before `prebuild`).
  - **One re-read worker** reads the entry ids added in the last 2 minutes at 30 s and at 2 min. A missing id holds the playlist and suspends sending. *I've Checked It* drops pending re-reads for held playlists.
- **The canary.**
  - **The sandbox.** The person confirms the folder "rbxport sandbox" and the first track by the artist "rbxport sandbox" (found by a `whose artist` read; ARTIST is now readable through the firewall).
  - **"rbxport canary" holds only the recorded dummy,** or the canary refuses to run.
  - **A step refused before sending holds nothing.** The next check repairs the playlist: it accepts a leftover dummy and renames "(checking)" back.
  - **A pass adds the version and writes a `canary` journal line.** The window offers the check once per session after an edit not sent for "check first", and the iTunes menu has *Check Sending to Music…*.
- **Round-2 notes from P4b-1, folded in:**
  - a version taken off is on the End line, and taken off again at start (`Journal::state`);
  - Sent lines carry `removed_in_library`;
  - *I've Checked It*'s journal lines are tested.
- **Open:**
  - **Per-playlist clearing of shrink holds** (a UI decision).
  - **Untested app glue:** `observe` and `reread_pass`.
  - **Undo of an Append right after a Rename of the same playlist** can be dropped while iTunesLibrary lags.
  - **Whether entry ids survive an iCloud rewrite** of a playlist: check in rollout stage 1.

#### P4b-2b as built (2026-11-14): holds, re-reads, quick undo

Decided with the user after P4b-2's reviews. /simplify ran, then two Opus rounds: CHANGES NEEDED, then GREENLIGHT.

- **Two kinds of hold.**
  - **A shrink hold** (`Hold.shrank_from`) is for a playlist that lost entries by no edit rbxport sent.
    - It holds that playlist alone, with no suspension.
    - It clears by itself once the playlist is back to its count, or through its own *That Was Me* row in the banner (`itunes_clear_shrink`).
  - **A sent-edit hold** clears only with *I've Checked It in Music*, which now clears only these and the suspension. Three things raise one:
    - a send problem;
    - an edit that never showed;
    - a cut while a sent edit's expectation is open (iCloud putting back an old copy, say). This also covers a playlist deleted by hand within 2 minutes of an rbxport Append or Remove to it.
  - **A sent-edit hold reaching a shrink hold makes it a sent-edit hold,** never the other way round (`LinkStore::put`, also used by the merge).
  - **Holds saved by P4b-2 load as sent-edit holds.**
  - **That Was Me and clearing by itself are logged.**
- **The re-read checks copies of each added track,** against what the playlist held right after the Append. Ids that changed while every copy is still there are logged ("entry ids rewritten"), not held. Watch for that line in stage 1.
- **A lagging name or folder keeps an undo of an Append or Remove.** It is refused with "try again in a moment" (`Changed.place`), not dropped.
- **Keep or Take Out.** A Music Undo or Redo that can't run yet but may later asks Keep or Take Out. Take Out works only while it is still the next step (`drop_music_step`, by seq).
- **Turning editing back on with Send edits still on asks again** (`stillSending`).
- **Test seams.** `judge_read` and `reread_due` are pure and tested. Reads are judged in order: `judge_latest` at open, and `rebaseline` first in `forget`.
- **Open:**
  - Auto-clear by count alone is the weakest safeguard; another version with the same count clears it.
  - A total-count re-read for small cuts of older entries.
  - The *That Was Me* wording.
  - No App-level test of Keep or Take Out.

#### P4b-3 as built (2026-11-14): the local signed app

/simplify ran, then one Opus round: GREENLIGHT, with NITs only. The user's steps are in `docs/development/local-build.md`. Differences from the plan above:

- **A config overlay, not just `APPLE_SIGNING_IDENTITY`.** The plan's `APPLE_SIGNING_IDENTITY="rbxport local" corepack pnpm tauri build` fails: `createUpdaterArtifacts` needs the release's private key. `corepack pnpm build:local` merges `src-tauri/tauri.local.conf.json` instead. It turns off update archives, builds only the `.app`, and sets `signingIdentity` "rbxport local", so the build can't fall back to an ad-hoc signature by mistake.
- **Its own identifier and name: `com.rbxport.app.local`, "rbxport local.app".** The released rbxport 1.10.0 is installed as `com.rbxport.app`, signed with the release Developer ID. Sharing its identifier would make the two apps undo each other's Automation grant. The executable stays `Contents/MacOS/rbxport`.
- **No self-updates.** The released app swaps itself for a new release without asking. Any build whose identifier isn't `com.rbxport.app` refuses check, download and restart (`local_build_refusal`, through `managed_refusal` in `src-tauri/src/update.rs`), and never contacts the download server. Without this, a release would replace the local build and its grant.
- **The usage string now says rbxport makes edits in Music,** not only reads.
- **Settings start fresh in the new app.** They are kept per bundle, so the iTunes section and the ticked playlists are set again. `link.json` and the journal live under `~/Library/Application Support/rbxport/backups`, shared by every copy.
- **Open:** nothing stops two copies (the dev app and the local build, say) from editing Music at once. The doc says to run one at a time. Before rollout stage 2, add an inter-process lock in `music-link/`; a second copy would then read only. It touches the send path, so it gets the full review loop.

#### The "all" Send switch (2026-11-14, the user, during stage 1)

Added to decision (a); the per-playlist switches stay.
- **What it does.** Choose Playlists has *Send edits to every ticked playlist*. It turns Send on for every ticked, non-smart playlist and folder the dialog shows, and not one inside a ticked folder, which is covered already. It asks one question first, giving the count, the first three names and, when a folder is among them, that it covers everything in it, including playlists added later.
- **When it shows as on.** Only while every such playlist and folder has Send on. It doesn't follow ticks made later.
- **Turning it off** clears every switch, including one for a playlist Music doesn't list right now. It leaves the top-level switch alone.
- **Two fixes came with it.** Questions asked from inside a dialog show above it (`ba1a8df6`); before, the Send question was hidden behind Choose Playlists. And Escape on a question answers No without cancelling the dialog behind it.

#### An empty playlist that vanishes is not held (2026-11-14, the user, during stage 1)

- **What happened.** In stage 1, step 5.2, undoing rbxport's own Create was sent and checked. About 8 s later, the next iTunesLibrary read no longer listed the playlist, and the shrink watcher held it: "it is gone from Music". The hold then refused the next ⌘Z.
- **The first fix, dropped.** It was a "gone" expectation for rbxport's own delete. The Opus review found it couldn't survive a restart during the lag: the counts merge doesn't carry removals, and `EXPECTED` is kept in memory only.
- **The rule instead (the user's choice).** A ticked playlist that held 0 entries and is gone is logged, not held, whoever deleted it. This applies both in `shrink_alerts` and at the first read after a start (`baseline_alerts`), through `lost()`.
  - Nothing can be lost from an empty playlist, and nothing can be sent to a playlist that no longer exists.
  - Such a hold could never clear by itself.
- **Unchanged.** A playlist that held entries and vanishes is still held. A sent-edit expectation that ends in a gone playlist (deleted by hand within 2 min of an Append or Remove) still raises a sent-edit hold.

#### Deleting a playlist: no undo, like Music (2026-11-14, the user)

- **The decision.** When window deletes are sent (their own phase, not yet), Delete Playlist has **no Undo**. It works like Music.app: one confirmation, then it's gone. This replaces "undo of a delete recreates it as a new playlist" (R15, §8c Q2).
- **Why.** Rebuilding a big playlist means a Create plus one Append per song, about 1.5 min for 900 songs. It would also come back with a new persistent ID, and cloud-only songs might fail. The user prefers Music's own behaviour.
- **Recovery.** The verified Music backup S7 takes before the edit holds the playlist (`playlists.json`, `m3u8/`). A restore-as-new from it can come later.
- **For that phase, open.** Whether to delete a playlist with entries in one event, which needs relaxing the firewall's empty-only rule, or to empty it first. Interview first, then the full review loop.

#### A Create's precondition is its folder's identity (2026-11-14, the user)

S5 for a Create no longer compares what its folder, or the top level, holds. It checks only that the folder is still where and what it was. Create and Delete read back by every playlist's persistent ID, read in bulk. Details and the safeguards kept are in `docs/plans/responsive-itunes-tree.md`, "Fixes after the first try".

### 9.13a Requested: drag to reorder inside a Music playlist (the user, 2026-11-15)

- **The request.** Drag tracks within an iTunes playlist to change their order, like Music.app. It should show at once, with the work done in the background through a queue of actions, so the window never waits for Music.
- **Status:** wanted, not designed. It comes after the "just responsive" items 1–4 and needs an interview and its own plan, with the full review loop.
- **What stands in the way** (to settle with the user before designing):
  - **§4.3 dropped reordering:** Music has no supported reorder. The only known route removes and re-adds every entry out of order. Each re-added entry gets a new "date added to playlist", iCloud syncs it as one large edit, and a failure halfway leaves the playlist short. Undocumented routes (`move … to end of P`, Copy to Play Order) are unverified on Music 1.5.x and would need a read-only spike first.
  - **S13, no queued edits:** a background queue replays intentions after the state they were made against may have changed (an iPhone edit, say). A queue would need each queued step to keep its own S5 precondition, built from the confirmed view (item 4, b2), and to stop visibly at the first mismatch, never retry. That relaxes S13 and is the user's call.
  - **The hard rule still holds:** a reorder removes entries from a playlist, never tracks from the library, and each remove keeps the per-event read-back and the "removed track still resolves" check.

- **The user's choice (2026-11-15), after the research** (`docs/plans/reorder-research.md`; summary below): the order must live **in Music itself**. So the read-only sandbox tests come first: `move … to end of P`, `to beginning of`, `before`/`after` an entry, plus a hand drag in Music as the baseline. The research found:
  - Music 1.5.6's dictionary has no supported reorder. An undocumented `move` of an entry worked up to Catalina, and Music's binary has an internal item move.
  - With "to end" only, putting one song first costs n − 1 events, about 2–4 minutes for 900 songs. A working "before" makes it one event.
  - Remove-and-re-add resets "date added to playlist" and can lose Apple Music songs not in the library.
  - Proposed if built: one background reorder per playlist, held in memory. A newer drag replaces its target order, every event is checked against the read-back before it, and it stops at the first mismatch. That needs a narrow rule beside S13 (S13a), for the user to approve.

### 9.13b Settings › iTunes: one switch for sending (the user, 2026-11-21)

The per-playlist *Send edits* switches (§9.13 item 1 (iii)), the top level's
own switch and the Read-only / Editing-on choice in Choose Playlists are
replaced by one switch, Settings › iTunes › **Send edits to Music** (layout
and wording reviewed by two Opus reviewers, approved by the user):

- On (`Mode::Shadow`): an edit goes to everything under iTunes, that is
  every ticked playlist and folder and what is in them, and to the top
  level. §9.13 item 1 (iii) now checks that what an edit touches is under
  iTunes. The other checks still hold an edit in shadow (deletes, the
  version check, holds, Pause, the library check).
- Off (`Mode::ReadOnly`): the playlists under iTunes are read-only.
- Choose Playlists only picks what the section shows.
- The old per-playlist switches (`send`, `sendTop`) are gone. Every store
  this build saves carries `sendsTicked`. A store without it, saved when
  editing on meant only checking or sending only where a switch was on, is
  moved once on the safe side (`LinkStore::move_to_one_switch`): if editing
  was on, it is turned off, so nothing starts sending to a playlist it did
  not before. The person turns it on again in Settings › iTunes.
- Phase 2: sending playlist and folder deletes, with a second switch
  *Delete playlists and folders* under the first (§9.13c). Editing song details stays hidden until it is built.
  Deleting songs from the library stays impossible (§8c item 3).

### 9.13c Sending playlist and folder deletes (the user, 2026-11-21)

The user chose, after the interview the "no undo" note above asked for:

- **A playlist with songs is deleted in one event**, like Music, not emptied
  first. The firewall's delete rule for a playlist is now the playlist
  allowlist alone (ticked, plain user playlist: never smart, genius or
  built-in); a folder is still deleted only with no playlists in it. The
  pessimistic Music agrees: deleting a plain playlist takes only the
  playlist, a built-in one would take library tracks and is never writable.
- **A folder with playlists in it** is deleted after one question that
  lists what is in it. The window then sends one checked delete per
  playlist and folder inside, deepest first, each confirmed for the count
  that question showed, and the folder last. A count that grew since stops
  it; what is left stays in the folder. A smart playlist inside stops it
  before anything is deleted ("Delete it in Music first").
- **Its own switch**, Settings › iTunes › *Delete playlists and folders*,
  under *Send edits to Music*, off by default, asked about when turned on
  (`LinkStore::send_deletes`; not_sent (ii)). `may_delete` lets a window
  delete be sent only for the one playlist or folder the edit names; an
  undo of rbxport's own Create still needs it empty.
- Every delete keeps one confirmation, no Undo, the verified Music backup
  before it, and the hard rule around its event: the library's track count
  is read before and after, and a smaller count holds the playlist,
  suspends sending and takes the version off (tested with a Music that
  drops the songs of a deleted playlist).
- The user's rule: deleting must never delete songs or files from the
  library. Besides the count, the playlist's first, middle and last library
  tracks must still be in the library after its delete; one gone takes the
  version off.
- A sent delete is drawn as waiting but never goes on Edit › Undo. The
  link remembers rbxport's own deletes (`LinkStore::deleted`, the newest
  200, saved as soon as each is read back), so the shrink detector does not
  hold a playlist for going that rbxport deleted.
- The window waits (up to 30 s, reading Music itself every 5th second)
  for Music's library to show each child of a folder gone before the next
  delete, which is checked against that read. A child no longer in the
  folder by then (moved out meanwhile) stops it, untouched.
- Turning *Send edits to Music* off turns deleting off too; it is asked
  about again after sending is turned back on.
- This supersedes the empty-first wording earlier in this plan (the
  operations table in §4, §8c item 3's `delete` rules and §8a item 11's
  step list): a playlist is no longer emptied before it is deleted, and a
  folder's children are deleted by the window after one question, not each
  confirmed.

### 9.14 TODO: make the iTunes window make sense (XML import vs the live link)

- **The problem (the user, 2026-11-14):** the iTunes sync window should make more sense. It offers both choosing a library XML and the live Music.app link we are building, side by side.
- **Where it lives:**
  - the XML route: the Sync Manager's iTunes column (`src/views/sync/SyncManager.tsx`: `chooseItunes`, the "Choose…/Change…" button, the "Share Library XML" empty state, `importItunesSelected`), the menu's `importXmlFromMenu("itunes")` in `src/app/App.tsx`, and `itunes_default_library`, `itunes_library_at`, `import_itunes_selected` in `src-tauri/src/commands.rs`;
  - the live route: the iTunes rail section (`src/views/tree/TreeView.tsx`, `src/views/tree/ItunesStatus.tsx`) and Choose Playlists (`src/views/tree/ChoosePlaylists.tsx`).
- **Status:** a TODO, not designed. No decision is made here.
- **Before designing:** a short interview with the user. For example: when the live link is on, should the XML import be hidden, moved elsewhere, or kept as a separate legacy import? And what should the window show when the live link is off?

### 9.15 At the end: set the version to v1.11

- **The user, 2026-11-14:** when the plan is finished, update the version number to v1.11 (1.11.0; the app is now 1.10.0).
- **How:** `node scripts/sync-version.mjs --version 1.11.0` sets it in `Cargo.toml`, `package.json`, `src-tauri/tauri.conf.json` and the workspace crates in `Cargo.lock`. `pnpm dev` resets the version to the newest `v*` tag, so check that it is still 1.11.0 before committing.
