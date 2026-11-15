# Reordering songs inside a Music.app playlist from rbxport: research and design

Date: 2026-11-15. Scope: research and design only. Nothing was sent to Music. No Apple Event, AppleScript, JXA, Shortcuts, UI scripting or MusicKit call was made, and no Music library file was opened.

What I did read locally, all read-only:
- Music.app's scripting dictionary (`/System/Applications/Music.app/Contents/Resources/com.apple.Music.sdef`, Music 1.5.6 on macOS 15.7.4, 24G517);
- `strings` of the Music binary;
- the timing fields of rbxport's own journal (`~/Library/Application Support/rbxport/backups/music-link/music-journal.jsonl`);
- the repo.

Labels used below:
- **[V]**: verified, with its source.
- **[R]**: reported by others, not verified on 1.5.6.
- **[G]**: my own guess or inference.

---

## 0. The short version

1. **Music has no supported reorder** [V]. In the 1.5.6 sdef, `index` is read-only ("the index of the item in internal application order") and `date added` is read-only. Note that `date added` is described as "the date the track was added to *the playlist*", so it is a per-entry value. `move` is documented as "Move playlist(s) to a new location".
2. **One undocumented route has real evidence:** `move <track of P> to end of P`.
   - It worked on iTunes in 2006 and 2016 [R].
   - It worked on Catalina's Music in January 2020 [R]: MacScripter, Jono and Yvan Koenig.
   - In the same 2020 thread, `to beginning of` compiled but **was ignored**: the track landed at the end. The same happened for `duplicate … to beginning` [R].
   - Nobody has reported on Music 1.5.x. It needs a sandbox spike.
3. **Every append-only mechanism costs the same in its worst case** [V: proof in §2]. With only "put this entry at the end", moving one song to the front of an n-entry playlist needs **n − 1 operations**. For HOUSE (about 900 entries) that is 899 `move` events, or 1,798 remove and re-add events. In rbxport's checked pipeline that comes to roughly 1.5–4 minutes and 3–8 minutes respectively [G, from measured costs: §2].
4. **Only a positional insert makes "move to the front" cheap** (1 event): `move … to before track id F of P`, or `beginning of`.
   - It was never tested in the public reports. Only `beginning` was, and it was ignored.
   - Music's binary has `doReorderItemsWithIdentifiers:beforeItem:` and an `eMovePlaylistItem` edit kind [V: strings]. So a positional move exists inside Music. Whether Apple Events reach it is unknown.
   - **This is the single most valuable spike.**
5. **Remove and re-add is the fallback, and it is a bad one:**
   - it resets every moved entry's "date added to playlist";
   - for a moment each moved entry is missing;
   - it **cannot re-add an Apple Music entry that isn't in the library**, nor an entry whose iCloud status is final, such as "no longer available". Those would be lost.
6. **Recommendation:**
   1. Run read-only and single-event spikes in the sandbox first (§6).
   2. If `move … before` works, build reorder on it. It is cheap and never shortens the playlist.
   3. If only `move … to end` works, build it limited to the sandbox and opted-in playlists, with the cost shown before a big move.
   4. If neither works, don't build Music-side reorder. Build a **rbxport-side "DJ order"** instead, which is instant and carries no risk to Music.
   - In every case the queue is **one retargetable background edit per playlist, in memory only**. It is not a queue of stored edits. §3 gives the narrow S13 rule this needs.

---

## 1. Mechanisms

For each one: how it works, the evidence, its effect on entries, iCloud, cost for 900 entries, and how it fails.

Two notes before the table:
- **Per-entry data.** Each playlist entry has its own `id`, separate from its track's id. This was seen in rbxport's spike 3, 2026-11-13 [V, plan §8c item 5]. Each entry also has its own "date added" [V: sdef].
- **Entry PIDs and moves.** The Music binary has `MovePlaylistItemSocialInfoFromPIPIDToPIPID` and `MoveCollaborativePlaylistItemDataFromPIPIDToPIPID` [V: strings]. These suggest that inside Music, **moving an item gives it a new playlist-item PID** and copies its per-entry data across [G]. If so, entry ids may change even with a true move. The design must not assume they survive (§3.4).

### 1.1 Undocumented `move <entry of P> to end of P`

**How.** Send `core/move` with:
- direct object `track id E of user playlist id P`;
- `insh` = insertion location `end` of `user playlist id P`.

One event per entry.

**Evidence:**
- **iTunes era:** `move track 1 of playlist "My Playlist"` moves it to the end (applescript-users, March 2006). `move trk to end of playlist "myPlayList"`, "working as of January 2016 in OSX 10.10.5", with the comment "I've not found any other mechanism to change a playlist order" (256stuff.com).
- **Music 2020:** MacScripter, January 22–23, 2020: "using 'end' does work". Their working script moves track 1 to the end, count − 1 times, to bring an appended track to the top.
- **sdef 1.5.6:** `move` is typed with a `playlist` direct parameter [V]. A track direct object is therefore **undocumented**. Music may still take it, since its event handlers predate the dictionary text [G].

**Status:** undocumented, unverified on 1.5.x.

**Date added:** unknown. A true move should keep it. If Music re-inserts the entry, it may reset [G]. The spike must read `date added` before and after.

**Entry ids:** unknown. They may change (see the note above). Read them back.

**Cloud-only, Apple Music and greyed-out entries:** a move needs no re-add, so it should work for every entry kind [G]. The spike must cover a cloud-only entry at least.

**Duplicates:** addressed by entry id, so each copy moves on its own [G].

**iCloud:** every intermediate state is a **permutation**: the same entries, in a different order. A half-applied reorder never shortens the playlist on another device; it only shows a mixed order [G, if the move is atomic inside Music]. How many uploads AMPLibraryAgent makes for a burst of moves is unknown. Watch it with `log stream` in the spike.

**Cost:** k events, where k = n − (the longest prefix of the target that is already in order in the current list) (§2). Moving to the front costs 899 events. Moving to the end costs 1.

**Failure modes:**
- **Ignored or misplaced:** the entry stays put, or lands somewhere else. The read-back catches this.
- **Interpreted as remove and re-add:** a new id and date, and a short-lived gap. The read-back catches it.
- **Errors** -1708 or -10000.
- **The worst case [G]:** under Cocoa-Scripting-style semantics, a move whose source and destination containers *differ* is "remove from source, insert into destination". If the source were ever the library playlist, that would be a **library delete**. The firewall must require the direct object's container to be exactly the destination playlist (§4.1). rbxport never builds any other shape, and no spike tries one.

### 1.2 `move <entry> to before/after <entry F of P>` or `to beginning of P` (positional)

**How:** the same event, with the insertion location set to `befo`, `afte` or `bgng`.

**Evidence:**
- **`beginning`:** compiled but was ignored and landed at the end, for both `move` and `duplicate` (MacScripter 2020) [R].
- **`before item 1 of`:** suggested in 2018, never reported tested [R].
- **Inside Music:** `doReorderItemsWithIdentifiers:beforeItem:`, `acceptDropFromOutsideTable:beforeItem:`, `eMovePlaylistItem` and `OnPlaylistItemMovedEdit(... afterItem ...)` exist in the binary [V: strings]. So the library layer and the collaborative-playlist edit protocol have a native "move this item after that item" [V that the symbols exist; G that the scripting handler reaches them].

**Status:** undocumented, untested.

**If it works:** moving one song to the front is **1 event**, and moving a block of r rows is r events. It is the same kind of edit as Music's own drag.

**Failure modes:**
- **The dangerous one:** silently treated as `end`, as `beginning` was in 2020. The read-back must check the position, not just the count.

### 1.3 Remove and re-add: delete the entry, then `duplicate` the library track to the end

**How:** uses only events rbxport already sends:
- `delete track id E of user playlist id P`;
- `duplicate track id T of library playlist id L to P`.

Each pair acts as "move to the end". The minimal diff is computed the same way as in §2.

**Evidence:** both events have been sent and checked for real in the sandbox runs [V, plan §8c item 5]. A March 2026 MacScripter thread rebuilt playlists by `delete every track` followed by re-`duplicate`, after "Track index s in playlist are read only" [R]. rbxport would never send `delete every`.

**Status:** supported commands, used for an unsupported purpose.

**Date added:** **reset to "now"** for every moved entry [G, near certain: it is a new entry]. That hurts anyone who sorts a playlist by "Recently Added", which the iPhone's playlist sort offers.

**Entry ids:** new for every moved entry [V: an Append answers a new id].

**Cloud-only entries:** re-adding needs `duplicate` of a cloud-only library track. That is still to verify (HANDOFF §5, "duplicate of cloud-only tracks").

**Apple Music entries not in the library:** **cannot be re-added**. The firewall's `duplicate` takes only `track id N of library playlist`, and such entries have no library track [V: code; plan §9.13 item 3.8 notes these entries]. A remove would lose them.

**Entries whose iCloud status is final** (removed, no longer available, ineligible): `may_add` refuses them [V: code]. Removing one loses it.

**Pending iCloud statuses:** refused (S14).

**Duplicates:** fine by entry id. A re-add adds a new copy.

**iCloud:** every moved entry is absent for one event (about 100 ms). If AMPLibraryAgent uploads in that moment, other devices briefly see n − 1 entries.

**Interrupted between remove and add** (a crash, Music quitting, Mac sleep): the playlist is **short by one** in iCloud and on every device until it is put back. That is the "half-applied" failure from §4.3, at one entry per interruption rather than the whole tail.

**Cost:** 2k events (1,798 for "to the front" on HOUSE).

**Other effects:**
- S8: the per-edit remove count would exceed max(20, 10 %), so a reorder needs its own count rule (§4).
- The shrink detector sees transient n − 1 counts.

### 1.4 Build a new playlist in the new order and swap it in

**How:**
1. Create P′ in the same folder.
2. Append n entries in order.
3. Rename both.
4. Delete P.

**Cost:** about 903 events, around 1.5 minutes, as the plan measured for a recreate [V, plan §9.13 "Deleting a playlist"].

**What breaks:**
- **A new persistent ID:**
  - rbxport's ticks, Send switches, holds, counts and history must be remapped;
  - shared or published playlist links die;
  - playlist artwork and the description are lost unless copied;
  - "Recently Played" and Siri references to the playlist are lost;
  - anything else keyed by pid, such as another Mac's smart playlist that uses "Playlist is HOUSE", breaks [G].
- **Every entry's date added resets.**
- **Apple Music non-library entries and greyed-out entries are lost.**
- **It needs a delete of a non-empty playlist,** which is forbidden today (firewall rule: empty only, and window deletes are never sent).
- **iCloud sees the old playlist deleted.**

**Verdict:** rejected.

### 1.5 `duplicate t to beginning of P`, or an insert at a position

**Evidence:** reported ignored: it lands at the end (MacScripter 2018 and 2020) [R]. The rbxport firewall refuses any insertion location other than `end` [V: `end_of`, `playlist_location`]. There is no `make new track at …`.

**Verdict:** worth one line in the spike (1.2) only.

### 1.6 Copy to Play Order (Music's own command)

**How:**
1. Sort the playlist's view by a column, a view setting only.
2. Choose Copy to Play Order, which writes the view order as the playlist's order.

**Evidence:**
- It is not scriptable: "AppleScript actions for iTunes do not seem to have this command" (MacRumors) [R].
- `kCopyToPlayOrderCommand` and `kResetPlayOrderCommand` exist in the binary [V: strings].
- It is reachable only by UI scripting (Doug's Playlist Views Manager sets a playlist's sort through GUI scripting) [R].

**What it does:** it reorders to a **column sort**, not an arbitrary order. It is likely one native edit [G].

**Getting an arbitrary order** through it would need a per-track sort key, such as `sort name`. Those fields are library-wide, sync through iCloud, and are written into file tags [G]. That would be 900 metadata edits to make one reorder.

**Verdict:**
- rejected as a mechanism;
- worth keeping as a **manual tip**: "To sort HOUSE by BPM in Music: sort by BPM, then Song › Copy to Play Order".

### 1.7 UI scripting a drag in Music's window

**How:**
1. Get the Accessibility permission for rbxport.
2. Bring Music to the front.
3. Select the playlist and set its sort to the # column.
4. Scroll the row into view.
5. Synthesize the mouse-down, drag and drop (CGEvent).

**Evidence:**
- Music's playlist table supports drag reorder, the UI action users take [V].
- No public script does this. Doug's GUI-scripting tools set views and sorts only [R].

**Effects:** this is Music's own reorder, probably one native edit, with what Music itself does to date added and ids [G]. It is the gold standard for the result, and the spike's baseline (§6, R6).

**Failure modes:**
- It takes over the user's screen and mouse.
- It breaks with window size, scrolling, virtualized rows, the language, a Music update or a dialog.
- It can drop on the wrong row, or **onto another playlist in the sidebar** (that adds; it does not delete).
- It cannot run in the background.
- The firewall cannot check it: it is not an Apple Event to Music.

**Verdict:** rejected. It contradicts "handled in the background" and the firewall model.

### 1.8 Editing `Library.musicdb` directly

**What the file is:** a proprietary binary, AES-encrypted and zlib-compressed. Read-only parsers exist (AppMusicLibParser, rclancey/itunes `mdb`) [R]. No writer exists.

**Why it is dangerous:**
- Music and AMPLibraryAgent hold the file open.
- It holds iCloud sync state, which a write would put out of step.
- A malformed write can corrupt the whole library.
- Sync Library may then "repair" from the cloud, or push the corruption to the cloud. That is the September 2026 failure mode, on the whole library.
- It needs Music closed, and rbxport never quits Music.

**Verdict:** rejected outright. It would also violate S3 (no file operations) in spirit.

### 1.9 MusicKit, MediaPlayer, iTunesLibrary and the Apple Music API

**MusicKit:**
- `MusicLibrary.edit(_:name:description:authorDisplayName:items:)` replaces a playlist's items. That would be a true reorder.
- It is `@available(macOS, unavailable)`, as are all `MusicLibrary` writes:
  - 14.5 and 15.5 SDKs [V, plan §4.3];
  - 26.5 SDK [R, Apple developer forums].
- Apple engineers say an app may edit only **playlists it created** [R, forums thread 707609].
- On iOS 16+ it would work only for rbxport-made playlists, through an iPhone companion app [G]. Out of scope.

**MediaPlayer (iOS):** `MPMediaPlaylist` only appends [R].

**iTunesLibrary.framework:** read-only [V, headers per plan §4.1].

**Apple Music API (public):** append only. Delete and PUT were removed (403) in August 2018 [R, forums 107807]. "Destructive functionality … is not offered" [R, Apple engineer in 707609]. Music Assistant tested a PUT on 2026-11-12 and got 401 [R, music-assistant backlog #221].

**The private web-player API (`amp-api.music.apple.com`):**
- Reportedly has PUT "replace or reorder tracks from a start to an end index" [R, forum poster].
- It needs a token scraped from music.apple.com.
- Music Assistant declined it as "too risky".

**Verdict on the private API:** rejected:
- it is against the terms;
- it is unstable;
- it edits the iCloud copy behind Music.app's back, bypassing the firewall;
- the Mac would then receive it as an inbound change.

### 1.10 Private frameworks (AMPLibrary.framework, the AMPLibraryAgent XPC)

**What exists:** `AMPLibrary.framework` is in `/System/Library/PrivateFrameworks` [V].

**Why not:** calling it means reverse-engineered XPC, almost certainly behind private entitlements a self-signed app can't have [G]. It would break on any update and bypasses Music.app.

**Verdict:** rejected.

### 1.11 Shortcuts

**What it offers:** the Music actions on macOS are Find, Add to Playlist and Create Playlist. There is no reorder [G: from knowledge; not checked live].

**Verdict:** rejected. It is also on the user's forbidden list for experiments.

### 1.12 Importing a playlist file (m3u or XML) as a new playlist

**What it does:** File › Library › Import Playlist, or `add` of an .m3u. This creates a **new** playlist (a new pid), the same as 1.4. Cloud-only entries have no file path to reference. The firewall refuses `add` of playlist files (`NOT_ADDABLE`) [V].

**Verdict:** rejected.

### Summary table (HOUSE, n ≈ 900, one song to the front)

| Mechanism | Status | Events | Never shortens playlist | Keeps date added | Keeps non-library entries | Background-safe |
|---|---|---|---|---|---|---|
| `move … before F` (1.2) | untested | **1** | yes [G] | likely [G] | likely [G] | yes |
| `move … to end` (1.1) | [R] Catalina, untested 1.5.6 | 899 | yes [G] | unknown | likely [G] | yes |
| Remove and re-add (1.3) | supported commands | 1,798 | **no** (1 entry at a time) | **no** | **no** | with holds |
| New playlist and swap (1.4) | supported commands | about 903, plus a forbidden delete | no | no | no | no |
| UI drag (1.7) | possible | 1 gesture | yes | Music's own behaviour | yes | **no** |
| Copy to Play Order (1.6) | UI only | n/a | yes | n/a | yes | no, sorts only |
| DB edit, MusicKit, web API, private frameworks | rejected | | | | | |
| rbxport "DJ order" (§5) | rbxport only | **0** | n/a | n/a | n/a | yes |

---

## 2. Moving one song to the front: the cost

**Claim [V, by proof]:** if the only primitive is "move entry e to the end", then:
- the entries never moved keep their relative order and end up at the front;
- the moved ones follow, in the order they were moved.

So for a target order B, the unmoved set must be a **prefix of B** that is a **subsequence of the current order A**. The minimum is

> moves = n − k, where k is the largest value such that B[0..k] is a subsequence of A.

The plan is then: move B[k], B[k+1], …, B[n−1] to the end, in that order.

This is the correct form of §4.3's "longest increasing subsequence" idea. For an append-only primitive, a plain LIS is wrong: entries kept by the LIS still have to sit *before* everything moved.

**Consequences:**

| Change | Moves |
|---|---|
| Song from position p to the **front** | n − 1 (always, unless already first) |
| Song **up** to position q | n − q − 1 |
| Song **down** to position q | n − q |
| Song to the **end** | 1 |
| Undo of "p to the front" | n − p (cheap only if it came from near the end) |
| Block of r rows to the front | n − r |

There is **no cleverer sequence** for the front with append-only primitives. Moving to the front is the worst case for every append-only mechanism (1.1, 1.3, 1.4).

**Measured per-event costs [V, rbxport journal, 2026-11-14/15, sandbox playlists of a few entries]:**

| Sent edit | Total time | Apple Event reads |
|---|---|---|
| Append of 1 | 101 ms | 36 |
| Remove of 1 | 106 ms | 33 |
| Rename | about 95 ms | 19 |

The plan records one Apple Event read at about 1.8 ms [V, §9.11].

On a 900-entry playlist, each event's facts and read-back read `id` and `persistent ID` of every entry (900-element lists), several times. I estimate 150–250 ms per event in the current pipeline [G]. Spike R0 measures it.

| For HOUSE, one song to the front | Events | Current pipeline [G] | Lean read-back (§3.5) [G] |
|---|---|---|---|
| `move … before` | 1 | about 0.2 s | about 0.1 s |
| `move … to end` | 899 | about 2.2–3.7 min | about 40–75 s |
| Remove and re-add | 1,798 | about 4.5–7.5 min | about 1.5–2.5 min |

**iCloud:** 899–1,798 playlist edits in a few minutes. Whether AMPLibraryAgent coalesces them into a few uploads is unknown. The binary has an `UpdatePlaylistTracks()` path, which hints that the whole track list is uploaded [G].

---

## 3. Responsiveness and the queue

### 3.1 The model: one retargetable reorder per playlist, not a queue of edits

**`ReorderRun { playlist, base, target, done }`:**
- **base:** the confirmed entry list `[(entry id, track pid)]` the first drag was made on;
- **target:** a permutation of base's entries;
- **done:** the per-event read-backs.

**The worker** is the existing serial Music worker (S11). It runs the plan as one long edit with progress and Stop, as long edits already do (§9.13 item 6).

**A drag while it runs** computes a new target from the order the list is showing (the current target). It *replaces* `target`. Several drags coalesce into one target, so only the final diff is ever sent.

**After every event,** the worker replans from the **latest read-back**: L, the live order it verified a moment ago, and the latest target, by the §2 rule. Coalescing needs no special case, and moves made under an older target are never wasted on purpose. Some may become unnecessary: it only ever sends what reaches the current target from the current state.

**Each event's precondition** is the previous event's read-back, exactly (continuity, §9.13 item 3). The first event is checked against the confirmed state the first drag saw, built from the confirmed view (b2): Music's read-back chain, not the lagging iTunesLibrary. Retargeting never changes the precondition. The precondition always describes *Music*, never the intent.

### 3.2 Stopping

**The first mismatch** stops the run, visibly, and never retries. Mismatches include:
- a count change;
- an entry set change;
- an order that is not the read-back's;
- Music relaunched;
- a firewall refusal;
- Pause.

**After a stop:**
- the intent is dropped;
- the list falls back to Music's last read-back order, which is confirmed;
- the bar says: "Stopped reordering HOUSE after 312 of 899: HOUSE changed in Music (an edit on another device?). It is in a mixed order now. Drag again to continue."

**Read-back failures** (a timeout, an unknown outcome, a hard-rule trip) are kind (c) as today: a hold and a suspension.

**For remove and re-add (1.3),** a stop *between* a remove and its re-add is always kind (c) with a named entry to put back. A stop is only ever taken after the pair completes.

### 3.3 What the window shows

**The open list:**
- shows `target` at once, the optimistic order;
- marks rows not yet in place: italic and dim, the existing waiting style;
- shows "Reordering HOUSE in Music: 312 of 899 · Stop" in the iTunes bar.

**Edits refused during the run:**
- Remove, Append, Rename and Move of HOUSE, with "Wait: rbxport is reordering HOUSE in Music". This matches the existing "refused at once" rule for waiting objects.
- Drags *within* HOUSE are the only edit accepted, and they retarget.

**The tree:** the count doesn't change; a small "reordering" badge.

**iTunesLibrary reads during the run** show intermediate orders about 8 s late. The list ignores the raw order of HOUSE while a run is active, or until a library read shows the final order. That is the `Awaited` rule with a new part, `order: (before hash, after hash)`.

**Lag after the run:** a raw read whose order is an *intermediate* state is lagging, not "Other". Keep the hashes of the run's read-back states, or simply wait until the read equals the final order or the 2-minute window ends. The shrink detector stays raw and sees a constant count.

### 3.4 Identity

**Target:** a permutation of *base entries*, indexed by their positions in base. Keep a map from base entry to current entry id, updated from each read-back. If a `move` gives the moved entry a new id (see §1, PIPID), the new last entry's id replaces it.

**Never key by track alone,** because duplicates exist. Never key by a view index.

**Entry keys** (`row_entry.rs`) already carry list, count, hash and position. A drag sends every row's key in the new order, as rekordbox reorder does (`reorderPlaylist`).

### 3.5 A lean read-back (optional, its own decision)

**Today** each event re-reads the whole entry list twice (facts and read-back).

**For a pure permutation primitive** (`move`), an event could instead check:
- `count` is unchanged;
- the last entry, or the entry at the insertion point, is the moved track;
- the library count is unchanged.

A full `id`/`persistent ID` read would then run every 20 events (the existing CHUNK) and at the end.

**What it gives up:** an iPhone *reorder* of the same count mid-chunk would be caught up to 19 events late. Because every event is a permutation, being late can only cost more permutation. It can never lose an entry.

**What it buys:** a 2–3× speed-up. It is **not** acceptable for remove and re-add.

### 3.6 Undo and Redo

**One history entry per run,** coalesced: `Recorded::Reordered { playlist, before: [(entry, track)], after: [(entry, track)] }`.

**Undo** is a new run to `before`'s track sequence, with the precondition that the live order equals `after` exactly. Its cost follows §2, and it can be large: undoing "to the front" costs n − p. Its confirmation shows that cost.

**⌘Z during a running reorder** retargets the run to `base`, which is the cheapest correct undo. One history entry results, or none if it ends where it began.

**Redo** retargets to `after`.

`settle` and `left_after` gain a Reordered case. A partial run records what was applied (the order it reached), so Undo goes back from there.

**Undo of a Remove (stage 1 request, 2026-11-15).** Today ⌘Z after Remove from Playlist adds the song again at the end, by design (stage 1 step 5.8). The user asked for it to come back where it was. Once a positional move passes the spikes (1.1 or 1.2), Undo of a Remove can append and then move the new entry to its old position, as one history entry, with the same precondition and firewall as a reorder. Plan it with the reorder feature, not before.

### 3.7 Quit or restart mid-run

**Nothing is kept across restarts. Nothing is resumed automatically.**

**On quit,** the worker finishes the event in flight (one event, at most about 0.25 s), journals it, and writes an end line `Stopped { reason: quit }`.

**At startup, a reorder begin without an end** (a crash):
- **With `move` (a permutation):** the playlist cannot be short. This could be softened from today's "hold and suspend" to a *note*: "rbxport stopped while reordering HOUSE. It is in a mixed order." The note offers only *Show in rbxport*. The user drags again if they want, which is a fresh, user-made intent against a fresh read. The journal still records it. Suspension is still right if the last event's outcome is unknown.
- **With remove and re-add:** hold and suspend, as today. The journal names the entry to put back (track pid). The banner offers *Put Back "Song"*, which appends it and is user-initiated.

### 3.8 How this relaxes S13, and the narrowest rule to approve

**S13 today:** "A Music edit happens now or fails visibly … Replaying stale intentions later is forbidden".

**The hazard it guards against:** acting on a stale *intent* after the world changed. For example, deleting a playlist that was refilled on the iPhone.

**This design never replays a stale intent against changed state:**
- every event is checked against the immediately preceding verified state;
- the intent is a *target order of the same entries*, so it cannot add, remove or delete anything.

The one real relaxation is that **an edit that is running may have its goal changed by a newer drag, and may keep running in the background while the window moves on.**

**Proposed S13a (narrowest form):**

> **S13a. Background reorder.** A reorder of one playlist may run in the background, and a newer drag of the same playlist may replace its target, only while all of these hold:
> 1. every event it sends is a reorder of that playlist's own entries (`move` within P), or a remove immediately followed by the re-add of the same track (only if 1.3 is used);
> 2. each event's precondition is the previous event's read-back, exactly, and the first event's is the confirmed state the first drag was made on;
> 3. it stops at the first mismatch, refusal or unknown outcome, never retries, and drops its target;
> 4. it is held in memory only: nothing is resumed after a stop, a Music relaunch, Pause or a restart;
> 5. there is at most one per playlist, and every other edit to that playlist is refused while it runs;
> 6. Stop is always shown, and the window says how far it got.
>
> Every other Music edit remains "now or fails visibly".

---

## 4. Safety

### 4.1 Firewall (only if 1.1 or 1.2 passes the spike)

**A new arm in `Gate::move`**, separate from `move_playlist`. The firewall accepts exactly this shape:

```
core/move
  ---- : track id E of (user playlist id P of <top>)     — not a list
  insh : Insertion { object: user playlist id P, position: END }
         or, if spike R3/R4 passes:
         Insertion { object: track id F of user playlist id P, position: BEFORE|AFTER }
```

**It requires:**
- P passes `writable_playlist` (ticked, `cUsP`, special kind none, not smart, not Genius);
- E is in `facts.playlists[P].entries`, and so is F;
- **the container of E and of the destination is the same P.**

**It refuses:**
- any track whose container is the library playlist, a source, the application, a folder, or another playlist (the Cocoa remove-then-insert risk from §1.1);
- `beginning` (reported to be ignored) until a spike shows otherwise;
- any `whose`, index or range form.

**It extends:**
- the refusal corpus;
- the pessimistic fake, so that a move with a library-playlist container *deletes from the library* in the fake. The firewall must refuse it before that matters.

**For remove and re-add:** no firewall change. The same `delete` entry and `duplicate` shapes pass.

### 4.2 The hard rule, per event

**For `move`:**
- the library track count must not decrease;
- the moved track must still resolve in the library if it did before (`in_library`). The existing `Baseline.removed` is reused, treating the moved entry as "removed";
- P's count must be unchanged;
- P's multiset of track pids must be unchanged;
- P's order must equal the planned one.

Any other outcome is kind (c).

**For remove and re-add:** today's checks per event, plus a **pair rule**: a remove that is not followed by its re-add's verified read-back is kind (c), with "HOUSE is missing 'Song': Put Back".

**Before the first event, refuse the whole reorder** if any entry that would move:
- is not a library track (an Apple Music entry not in the library);
- fails `may_add` (a final or pending iCloud status), so it could not be re-added.

Say which songs, and suggest moving them by hand in Music. This is required for 1.3 only.

### 4.3 What a half-applied reorder looks like, and recovery

**With `move`:** the same entries, in an order partway between base and target. Each step is journalled:
- Begin: base, target and expected;
- one line per event, with the read-back order hash;
- End.

Recovery is "drag again" or "Undo (to base)". Both are fresh, user-made runs.

**With remove and re-add:** at most one entry missing, named in the journal's last Sent line. Recovery is *Put Back* (an append, then the user reorders). The S7 backup taken before the edit holds the full order (`playlists.json`, `m3u8/`).

### 4.4 Cloud-only and Apple Music entries

**The window hides cloud-only entries** [V: `files_of` returns only tracks with a file; "Cloud-only entries are not rows, but they do count toward positions"]. A reorder must still place them.

**Option A: anchor.** Each hidden entry stays glued after the visible entry it followed, or at the top if it came before every visible one.
- It is simple and deterministic.
- It surprises the user: a song moved to the front drags its hidden followers with it.

**Option B: show them.** Show hidden entries as greyed, non-playable rows in an iTunes playlist's list, so the order is explicit. It is a UI change, and the more honest one.

**Option C: refuse.** Refuse to reorder a playlist with hidden entries, as an MVP.

This is the user's choice (§7).

**For `move`:** hidden and Apple Music entries move like any other entry. For 1.3, see §4.2.

### 4.5 Rollout limits

**Reorder gets its own switch,** off by default, layered on Send:
1. the canary playlist and the sandbox only (spikes, then the canary gains one Move step);
2. playlists the user opts into, one by one ("Allow reordering");
3. never automatically for all, even with *Send edits to every ticked playlist*.

**A cost gate:** a reorder of more than N events (say 50) asks first: "This moves 899 songs in Music, one at a time (about 2 minutes). Your iPhone will show HOUSE in a mixed order until it's done." It does this through the existing S8 confirmation path, with the count as moves, not removes.

**The version gate:** the canary gains a reorder step (move the dummy to the end and back), so a Music update that changes `move` takes reorder offline until it passes.

---

## 5. Alternatives if no safe Music mechanism exists

**1. A rbxport "DJ order" per Music playlist.**
- **How it works:** stored in the link store, keyed by (track pid, occurrence), and drawn in the iTunes list view.
  - New Music entries go at the end, and removed ones drop out.
  - Music keeps its own order.
  - rbxport uses the DJ order wherever it turns that playlist into rekordbox or USB content.
- **Value to a DJ:** high, *if* the iTunes playlists flow into rekordbox or USB exports. The opener matters on the decks, not in Music on the phone. Whether the live link feeds exports today is unclear: the XML import does; R9 adds tracks to the Collection.
- **Cost and risk:** instant, zero Music risk, no iCloud. It needs a clear "rbxport order ≠ Music order" marker.

**2. Sorting in the list view only.** Already there. Value is low for "this is my opener", since a sort can't express it.

**3. Reorder in rekordbox playlists only.** Already built (`reorder_entries_with_undo`, drag in `TrackTable`). Value is high for prep. The DJ must work in the rekordbox copy, not the Music one.

**4. A manual guide.** "Reveal HOUSE in Music" plus "drag it there", or the Copy to Play Order tip for sort-based orders. Low value, zero risk.

**5. Pin to top as metadata:** a per-playlist "opener" flag shown first in rbxport's view and exports. This is a narrow case of item 1, and the cheapest for the stated use case.

---

## 6. Recommendation: phased plan

### Phase R-S: spikes (the user runs them, in the sandbox, read-only first)

**Before any spike, as stage 1 does:**
1. Run only "rbxport local", or quit rbxport.
2. Close Music's edit windows.
3. Make no edits on the iPhone or the other Mac.
4. Run `caffeinate -dimsu` in a Terminal.
5. Take a before snapshot:
   ```sh
   cd ~/Programming/rbxport/src-tauri
   RBXPORT_MUSIC_BACKUP_TO=~/Backups/2026-11-reorder/before cargo test --lib real_music_backup -- --ignored --nocapture
   ```
   Note the path, and require `"outcome": "matched"`.
6. In Music, choose File › Library › Export Library… to `~/Backups/2026-11-reorder/Library.xml`.
7. In a second Terminal:
   ```sh
   log stream --predicate 'process == "AMPLibraryAgent"' --style compact | tee ~/Backups/2026-11-reorder/amp.log
   ```

**Set up:**
- In Music, inside the folder "rbxport sandbox", make the playlist **"reorder spike"**.
- Add dummies 01–06 in order, then 01 again: 7 entries, one of them a duplicate.
- Select the playlist and copy its persistent ID with R0.

**After all spikes:**
1. Take a second snapshot to `…/after`.
2. Run `node scripts/music-backup-diff.mjs "<before>" "<after>"`.
3. Expect only "reorder spike" to differ.

**Stop at the first surprise.**

**Ready-to-run scripts (2026-11-15):** `scripts/reorder-spikes/R0 read only.applescript` … `R7 reverse burst.applescript`, reviewed to a GREENLIGHT. They find "reorder spike" by name inside "rbxport sandbox" (not by persistent ID), refuse folders, smart playlists, more than 20 entries and any song not by "rbxport sandbox", read entry persistent IDs too, re-check the playlist just before every move (stopping if its or the library's count changed), and ask once before R7's burst. The user chose: R8 skipped for now; check the iPhone after the moves, noting if it never syncs.

**Script header** (the original sketch; the files above supersede it):

```applescript
property spikePID : "PASTE-PERSISTENT-ID"   -- from R0
on guardAndRead()
	tell application "Music"
		set P to (first user playlist whose persistent ID is spikePID)
		if smart of P then error "smart playlist: stop"
		set arts to artist of every track of P
		repeat with a in arts
			if (a as text) is not "rbxport sandbox" then error "not a sandbox-only playlist: stop"
		end repeat
		set libCount to count of tracks of library playlist 1
		set ids to id of every track of P
		set pids to persistent ID of every track of P
		set names to name of every track of P
		set added to date added of every track of P
		return {P, libCount, ids, pids, names, added}
	end tell
end guardAndRead
on show(label, r)
	set {P, libCount, ids, pids, names, added} to r
	set out to label & " — library " & libCount & ", entries " & (count of ids) & return
	repeat with i from 1 to count of ids
		set out to out & i & ". id " & (item i of ids) & "  " & (item i of names) & "  " & ((item i of added) as text) & return
	end repeat
	log out
	return out
end show
```

**R0 (read-only).**
- **Run:** `show("before", guardAndRead())`.
- **To find the persistent ID**, run once, after selecting the playlist in Music:
  ```applescript
  tell application "Music" to get persistent ID of view of front browser window
  ```
- **Also time HOUSE, read-only:**
  ```applescript
  set t0 to current date
  tell application "Music"
    set H to first user playlist whose name is "HOUSE"
    set n to count of tracks of H
    set a to id of every track of H
    set b to persistent ID of every track of H
  end tell
  ```
  A better clock: run each line under `time osascript -e …` in Terminal.
- **Observe:** the per-entry ids and dates added, and the read times for 900 entries. These feed §2's estimates.

**R1: move to the end.** One event.
```applescript
set r to guardAndRead()
show("before", r)
set {P, libCount, ids} to r
tell application "Music"
	set E to item 2 of ids
	display dialog "Send: move entry id " & E & " (position 2) of \"" & (name of P) & "\" to the end of it?" buttons {"Cancel", "Send"} default button "Cancel"
	move (track id E of P) to end of P
end tell
delay 1
show("after", guardAndRead())
```
- **Expect if it works:**
  - 7 entries;
  - the old 2nd is now last;
  - the library count is unchanged;
  - the duplicate is untouched.
- **Record:**
  - whether the moved entry's id is the same or new;
  - whether its date added is the same or now;
  - any error number;
  - `amp.log` lines in the next 2 minutes.
- **Check again at 30 s and 2 min.**
- **Look at the iPhone** after about 2 min: does it show the new order, and still 7?

**R2: `to beginning of P`.** As R1, with `move (track id E of P) to beginning of P`, using E = the last entry. Expect it to land at the end or be ignored, per the 2020 report. Record what happens.

**R3: `before`.** As R1, with E = the last entry and F = item 1 of ids:
```applescript
move (track id E of P) to before (track id F of P)
```
- **The key result:** does E land at position 1?

**R4: `after`.** As R3, with:
```applescript
move (track id E of P) to after (track id F of P)
```
Use F = item 3.

**R5: a duplicate copy.** Move the *second* copy of dummy 01 (find its id in the list) with the form that worked. Check that only that copy moved.

**R6: Music's own drag (the baseline).** The user drags entry 4 to the top, by hand, in Music (sorted by #). Then run `show("after drag", guardAndRead())`.
- **Tells:** whether Music's own reorder keeps entry ids and date added. That is what "good" looks like, and whether 1.1 or 1.2 matches it.
- **Watch** `amp.log`: how many uploads follow one drag.

**R7: a burst** (only if R1 or R3 passed). Reverse the 7 entries using the working form, one event per 5 s, with a dialog before each. Then:
- check for 7 entries at 30 s and 2 min;
- compare the iPhone;
- count the `amp.log` upload events.

**R8 (optional, the user decides): cloud-only.**
- **Setup:** in the sandbox, add to "reorder spike" one real cloud-only song the user doesn't mind (from a cloud-only album), and set the guard's artist check to allow that one song.
- **Run:** move it with the working form.
- **Skip** if the user doesn't want a real song in the sandbox.

**R9 (only as a comparison, no new event kinds): the date added after a remove and re-add.** Remove the last dummy entry in Music (Delete from Playlist, *not* Delete from Library), drag it back in, and read `date added`. This confirms §1.3's date reset without a script.

**Cleanup:** the user deletes "reorder spike" in Music by hand, with Delete Playlist (not Delete from Library).

**The decision after the spikes:**
- **R3 or R4 works and preserves entries:** build on positional `move`. Cheap; go to R-1.
- **Only R1 works:** build `move` to the end with the §2 plan, cost-gated. Go to R-1.
- **R1 fails or behaves like remove and re-add:** don't build a Music-side reorder by default. Build the DJ order (R-alt). Offer 1.3 only for the sandbox and explicitly opted-in playlists, only if the user accepts the date reset and the refusals.

### Phase R-1: minimum viable reorder (full review loop: it sends to Music, the firewall, the journal, undo)

1. `MusicEdit::Reorder { playlist, order: Vec<Entry> }`, with every visible row's key, and the hidden-entry rule chosen in §7.
2. The firewall's move arm (§4.1), with the corpus, the property tests and the pessimistic fake.
3. Pipeline steps from the §2 planner, with a pure function and property tests: the minimal moves, coalescing replans, duplicates and hidden anchors.
4. Per-event read-back as a permutation; the hard rule; continuity.
5. The journal: Begin carries base and target.
6. `Recorded::Reordered` and its inverse.
7. A cost gate over N events.
8. Sandbox and canary only, then playlist opt-in.
9. **No background retargeting yet.** It is one edit with progress and Stop, which keeps S13 intact.

### Phase R-2: responsive (full loop for the retargeting and S13a; one round for the list overlay)

1. Retargeting a running reorder from new drags, and ⌘Z retargeting (S13a).
2. The optimistic order in the open list, and the `Awaited` `order` part.
3. Optionally, the lean read-back (§3.5), as its own review item.
4. The startup note for an interrupted `move` run.

### Phase R-alt: DJ order (one review round: rbxport-local data and UI)

**Ship it anyway if the user's real need is rekordbox and USB order.** It is independent of the spikes.

**Its own interview:** where it is used (exports), and how it is marked.

---

## 6a. Spike results (2026-11-15, Music 1.5.6, macOS 24G517)

Run in the sandbox playlist "reorder spike" (7 entries: dummies 01–06, then 01 again), each move confirmed by the user. Backups before and after: `~/Backups/2026-11-reorder/before/music-20261115-1628` and `…/after/music-20261115-1637`; `music-backup-diff.mjs` exit 0, no change anywhere. The library count stayed 37065 throughout.

| Spike | Result |
|---|---|
| R0 | Entry `persistent ID` is the **track's** (both copies of 01 show the same). Only the entry `id` tells copies apart. `date added` is the track's library date, not per playlist: a per-entry date can't be seen by Apple Events, so a date reset can't be measured (R9 skipped). HOUSE (905): ids and persistent IDs read in under 1 s. |
| R1 `move … to end of P` | **Works.** The moved entry gets a **new entry id**, and Music answers it (`file track id N of user playlist id P`). Others keep their ids. |
| R2 `to beginning of P` | **Ignored:** lands at the end, with a new id, and is answered as if done. |
| R3 `to before track id F` | **Ignored:** lands at the end. |
| R4 `to after track id F` | **Ignored:** lands at the end. |
| R5 second copy of a duplicate | Only that copy moves (to the end). |
| R6 the user's drag in Music | Keeps the moved entry's id. **The two copies of 01 swapped ids**, though only another song moved. |
| R7 reverse by 6 moves to the end, 5 s apart | Exactly reversed, 7 entries. The 01 copies swapped ids again. The iPhone showed the final order. |
| R8 | Skipped (the user's choice). |

**Also seen:** between R1 and R2 an entry's id changed with no edit (330253 → 330257). Music renumbers entries by itself; an entry id is good only until the next read.

**Consequences for the design:**
1. Only §1.1 (to the end) exists. §1.2 is out: every positional form is silently treated as `end`, so the read-back must check the **position**, never trust the answer.
2. Cost is §2's: n − k moves; to the front of HOUSE is 904.
3. Entries can't be identified across reads by entry id: not for duplicates (ids swap), and not over time (renumbering). Within one fresh read, (position, track) is the identity, as rbxport's entry keys already are. A run must re-read before each move and plan from what it reads.
4. A move is a permutation: count, multiset of tracks and library count never changed.

## 6b. Range-move spikes (2026-11-15, after the options review in `reorder-options.md`)

Fresh "reorder spike" (01–06, then 01). Each move confirmed by the user; run by Claude with `osascript`. Backups: `…/before/music-20261115-1628` and `…/after2/music-20261115-1652`; diff exit 0, no change anywhere. Library 37065 throughout; the iPhone showed each final order.

| Spike | Result |
|---|---|
| R10 `move (tracks 2 thru 3 of P) to end of P` | **Works in one event.** [x1..x7] → [x1,x4,x5,x6,x7,x2,x3]: the range keeps its order; the moved entries get new ids; counts unchanged. `track i of P` is the i-th entry in play order (R10a, checked before each move). |
| R11 `move {track id a of P, track id b of P} to end of P` | **Refused**, -1708 ("doesn't understand the move message"). Nothing changed. |
| R12 5th entry to the top in two range moves (1 thru 4 to the end, then 2 thru 3) | **Works.** [x5,x1,x2,x3,x4,x6,x7], exactly. |

**Consequence:** with range moves, any single drag (one row or one contiguous block, to any place) costs **at most 2 events**: moving rows p..p+r−1 up to q is "q..p−1 to the end", then "the rows after the block to the end"; moving down is the mirror. Option A in `reorder-options.md` is proven; the cost gate and S13a become largely moot.

## 7. Open questions for the user

1. **What is "up front" for?** Is the order needed *in Music* (phone listening, other devices), or on the decks (rekordbox, USB)? If the decks, the DJ order (§5) may be the whole answer.
2. **Will you run the R-series spikes in the sandbox?** Including R6, a drag by hand in Music, and optionally R8 with one real cloud-only song?
3. **Is the date reset acceptable?** If only remove and re-add works, every moved entry's "date added to playlist" resets, and HOUSE on the iPhone sorted by Recently Added changes. Is that acceptable for opted-in playlists, or a reason not to build it?
4. **The cost gate:** above how many events (moves) should rbxport ask first? Is a 2–4 minute background reorder of HOUSE acceptable at all?
5. **Hidden (cloud-only) entries in a reorder:** anchor (A), show them as rows (B), or refuse (C) (§4.4)?
6. **Approve S13a** (§3.8) as written, or keep reorder as a foreground edit with progress and Stop only (R-1 without R-2)?
7. **The lean read-back** (§3.5): a full order check every 20 moves instead of every move, for a 2–3× speed-up on permutation moves. Accept, or keep the full check?
8. **After a crash mid-reorder** with `move`: a note only (no hold), as proposed, or hold and suspend as for other edits?
9. **Undo of a big reorder** can itself be hundreds of moves. Confirm it like the original, or limit Undo to reorders below N moves?

## 8. Safeguards whose cost may exceed their benefit (for the reviewer)

- **A full entry-list read after every permutation-only move.** It cannot catch a loss, because a permutation can't lose an entry. It only catches a concurrent reorder slightly sooner (§3.5).
- **Holding and suspending after an interrupted pure-permutation run.** Nothing can be short, so a note is enough unless the last outcome is unknown.
- **(Keep.)** The pair rule and holds for remove and re-add. They cost little and guard a real loss.

## Sources

- Music 1.5.6 sdef: `/System/Applications/Music.app/Contents/Resources/com.apple.Music.sdef`. Covers `move` ("Move playlist(s)…", direct parameter `playlist`); `index` (r, "internal application order"); `date added` (r, "the date the track was added to the playlist"); `duplicate … to location specifier`.
- Music binary strings: `doReorderItemsWithIdentifiers:beforeItem:`, `eMovePlaylistItem`, `OnPlaylistItemMovedEdit`, `MovePlaylistItemSocialInfoFromPIPIDToPIPID`, `kCopyToPlayOrderCommand`, `UpdatePlaylistTracks()`, `34ITChangePlaylistContentsUndoAction`.
- MacScripter, "iTunes: Add track to beginning/top of specified playlist?", 2018–2020: https://www.macscripter.net/t/itunes-add-track-to-beginning-top-of-specified-playlist/71386
- MacScripter, "Replacing one song with another in all playlists", March 2026: https://www.macscripter.net/t/replacing-one-song-with-another-in-all-playlists/77774
- 256stuff, "Applescript iTunes Commands" (OS X 10.10.5, 2016): https://256stuff.com/gray/docs/misc/itunes_applescript_commands/
- applescript-users, March 2006: https://lists.apple.com/archives/applescript-users/2006/Mar/msg00216.html (the page was unreachable when checked; cited by search summary)
- Apple developer forums 707609 (no destructive web API; MusicKit edit only for your own playlists): https://developer.apple.com/forums/thread/707609
- Apple developer forums 107807 (DELETE and PUT removed, 403, 2018): https://developer.apple.com/forums/thread/107807
- Apple developer forums 697302 (no public reorder): https://developer.apple.com/forums/thread/697302
- music-assistant backlog #221 (PUT 401, 2026-11-12; private web API declined): https://github.com/music-assistant/backlog/issues/221
- MacRumors, "iTunes: how to automate Copy to Play Order": https://forums.macrumors.com/threads/itunes-how-to-automate-copy-to-play-order.795106
- Apple Community 253566689 (order and metadata reverting through iCloud, 2022): https://discussions.apple.com/thread/253566689
- Apple Community 251454265 (playlist order not syncing to iPhone, 2020): https://discussions.apple.com/thread/251454265
- AppMusicLibParser (read-only `Library.musicdb` parser, encrypted format): https://www.nuget.org/packages/appmusiclibparser
- rbxport journal timings (sent Append 101 ms/36 reads, Remove 106 ms/33 reads); plan §9.11 (1.8 ms per Apple Event read); plan §8c item 5 (per-entry ids; one entry per event).
