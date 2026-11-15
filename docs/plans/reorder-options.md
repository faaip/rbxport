# Reorder options after the spikes (HOUSE, n = 905)

Sources: reorder-research.md §0–§8 and §6a; live-link plan §9.1, §9.2, §9.13, §9.13a; confirmed-view.md; music_firewall.rs; rollout-stage-1 Result. I read the Music 1.5.6 sdef and ran `strings` on the Music binary. Nothing was sent to Music.

## 1. The key fact: entry churn is fixed, event count is not

With any "put at the end" primitive, the entries that must move are always n − k, where k is the longest prefix of the target that is already in order (§2). Moving one song to the top moves 904 entries, and each gets a new id, whatever the mechanism. **What can shrink is the number of events.** Events are what cost time, mixed orders on the phone and iCloud uploads.

**New evidence that a multi-entry move might work** (strings, [V] that the symbols exist):
- `MoveMarkedPlaylistItems(Playlist*, PlaylistItemPosition const*)`: Music moves a *set* of marked items to one position.
- `doReorderItemsWithIdentifiers:beforeItem:` takes a plural "identifiers".
- The sdef says "Move playlist(s)": the handler is written for several objects.

**Evidence against a list:** `delete` and `duplicate` refuse an AEList with -1708 / -10006 (spikes 2 and 11).

**Evidence for a range:** `delete every track of P` works (MacScripter 2026). So Music's object resolver hands a multi-item *specifier* to a handler, while an explicit *list* is refused. My guess [G]: a range `tracks i thru j of P` is the best bet, and a list is a long shot.

**If a contiguous range can be moved to the end in one event,** any single drag needs at most 2 events. For a song moving from row p to row q (q < p): move rows q..p−1 to the end, then move rows p+1..n to the end. If any set can be moved (a list), 1 event is enough: move every entry after the in-place prefix.

## 2. Costs for HOUSE

Assumptions:
- The song or block starts at row 451.
- Single moves take 60–100 ms each in the checked pipeline. With 905-entry read-backs it may be nearer 150 ms.
- A range event's time inside Music is unknown; the spike measures it.

| Drag | Entries re-id'd | Move-to-end, one entry per event | Range move (if R10 passes) |
|---|---|---|---|
| One song to the top | 904 | 904 ev, 54–90 s | 2 ev, <0.5 s |
| One song up 5 (451 → 446) | 459 | 459 ev, 28–46 s | 2 ev |
| One song to the end | 1 | 1 ev, 0.1 s | 1 ev |
| Block of 10 to the top | 895 | 895 ev, 54–90 s | 2 ev |
| Undo of "to the top" | 455 | 455 ev, 27–46 s | 2 ev |
| Undo of "up 5" | 455 | 455 ev | 2 ev |
| Undo of "to the end" | 455 | **455 ev for undoing a 1-event move** | 1 ev |
| Undo of the block | 455 | 455 ev | 2 ev |

**iCloud churn:** the binary has `UpdatePlaylistTracks()`, which suggests whole-list uploads [G]. If so, uploads scale with events and the time spent, not with entries. A 900-event run is 60–90 s of mixed order on the phone. Any iPhone edit to HOUSE in that window risks an iCloud merge over a whole-list upload. The user has lost playlists to iCloud this way before. Two events shrink that window to well under a second.

## 3. The approaches, judged

1. **Range move in one event (new spike R10). Most promising.**
   - Shape: `move (tracks i thru j of user playlist id P) to end of P`.
   - Risks:
     - It may be refused (-1708).
     - It may reverse or scramble the block's order.
     - It may apply partly (still a permutation).
     - The catastrophic one: a range whose container is not P. Under Cocoa semantics, a range of library-playlist tracks could be "removed from the source". The firewall must require `from` = `user playlist id P` (cUsP of top), index bounds 1 ≤ i ≤ j ≤ the count from the fresh read, and an insertion at END of the same P. It must still refuse lists, `every` and `whose`.
   - Index bounds are safer than id bounds, because ids renumber.
   - The spike must confirm that `track i of P` is play-order position i.
2. **List direct object** `{track id a of P, …}`.
   - 1 event for any drag, but likely -1708.
   - If it is accepted, the order of the result (list order or playlist order) is unknown, and a firewall that checks 900 elements is a large new shape.
   - Worth one spike line (R11). Over ranges it saves only one event.
3. **`every track of P whose …`.**
   - Entries have no stable key to filter on: ids change on a move and renumber, and `index` in a `whose` is unproven.
   - Music's `whose` is unreliable (no working `whose parent`).
   - Skip.
4. **Move to the end, one entry per event, cost-gated.** Proven, but 30–90 s for most drags in HOUSE. It works, but it is not responsive.
5. **Smarter planning with single moves.**
   - The §2 minimum is already optimal. A block drag costs no less than a song drag.
   - "Only the first N matter" doesn't help: the top is the worst case.
   - The only freedom is which copy of a duplicate goes where. Plan on the sequence of track pids, which helps a little.
6. **DJ order in rbxport, plus an explicit "Send order to Music."**
   - Drags are instant and local; Undo is local and free.
   - One foreground push sends only the final diff, so a prep session of 10 drags costs one run (at most 904 events, or 2 with ranges) instead of ten.
   - It plans from a fresh read when pressed, so S13 is unchanged.
   - Cost: two orders to explain. The phone lags until the push.
   - The best fallback if R10 fails.
7. **DJ order only.** Zero risk, but the order isn't on the phone, which fails the user's requirement.
8. **Build a new playlist and swap it in (1.4). Not viable.**
   - It needs deleting a non-empty playlist, which is against the hard rule's spirit and the firewall's empty-only rule.
   - The persistent ID changes.
   - iCloud sees a delete plus a create, the exact failure the user suffered before.
   - Apple Music entries not in the library are lost.
   - About 905 events: no cheaper than option 4.
   - A non-destructive "Make an ordered copy" (the old playlist kept) is safe but clutters the library and breaks ticks. Low value.
9. **UI-scripted drag in Music.**
   - It is the only path that keeps entry ids (R6).
   - But it takes over the screen and mouse, needs the Accessibility permission, can't be checked by the firewall, and can drop on the sidebar.
   - Rejected.
10. **Copy to Play Order.** Column sorts only, UI-only. Keep it as a tip.
11. **Remove and re-add.** Rejected (loss of non-library entries, date reset).

## 4. Pros and cons (plain English)

| Option | Good | Bad |
|---|---|---|
| A. Range move (needs R10) | Any drag is 1–2 steps, under a second. Feels like Music. The phone sees one change. | Not proven. Needs a new firewall shape, guarded hard. |
| B. Move one at a time, ask first | Proven today. Never shortens a playlist. | Most drags in HOUSE take 30–90 s. Undo is as slow. The phone shows a mixed order meanwhile. |
| C. Order in rbxport, "Send to Music" button | Drags are instant. Many drags cost one send. No rule change. | Two orders to understand. The phone updates only when you send. |
| D. B in the background (S13a) | The window doesn't wait. | The same 30–90 s of mixed order on the phone. A relaxed safety rule. HOUSE is locked meanwhile. |
| E. Order in rbxport only | Instant, zero risk. | Not on the phone. |

**Recommendation:**
1. Run R10 (and R11) next.
2. If R10 passes, build A as a foreground edit, without S13a.
3. If it fails, build C on top of B.
4. Skip D for now.

**Spikes,** with the existing guards: find "reorder spike" by name in the sandbox, at most 20 entries, sandbox artist only, recount the playlist and the library just before the move, confirm first.
- **R10a (read-only):** check that `id of track 3 of P` = item 3 of `id of every track of P`.
- **R10:** `move (tracks 2 thru 3 of P) to end of P`. On [x1…x7], expect [x1,x4,x5,x6,x7,x2,x3].
  - Record: any error, the order of the pair, the new ids, the answer, the counts (7 and 37065), `amp.log` lines.
  - Check the iPhone at 2 min.
- **R11:** `move {track id (item 5) of P, track id (item 2) of P} to end of P`, in reverse list order. Expect -1708. If it is accepted, record which order results.
- **R12 (if R10 passes):** a full "song to the top" in 2 range events: x5 to the top.
- **Optional R13:** time and `amp.log` for a large range on a 300-entry sandbox playlist built from dummy copies. The guard limit has to be raised for this one only.

Never form a range or list of `library playlist` tracks, in a script or in rbxport.

## 5. When to ask first

**Ask above 50 events** (about 3–5 s, p95 ≤ ~7 s).
- Progress and Stop already show above 5 events.
- Asking for 6–50 would be noise.
- Above 50, a drag becomes a job: the phone shows a mixed order and HOUSE is locked for seconds.
- Count events, not entries: events drive time and uploads. If the iPhone shows that moved songs lose their "added to playlist" date, switch to counting entries.
- Apply the same gate to Undo, since its cost is unrelated to the original's (455 events to undo a 1-event move).
- With A, the gate almost never fires. With B, it fires on nearly every HOUSE drag. That is honest.

## 6. Foreground or background

**Foreground for the first version** (one edit, progress and Stop, S13 unchanged):
- With A, a run is under 0.5 s, so the background buys nothing.
- With B, the background hides the wait in the window, but not on the phone. Every other HOUSE edit is refused meanwhile, so the responsiveness is partly illusory.
- Retargeting must map targets across reads, and the spikes showed ids renumber and swap. Build that only if needed.
- S13a is a safety-rule change with a full review loop. Defer it until B is the only path and the user still wants it; C is the cheaper answer.

## 7. Safeguards and new risks

**Cost greater than benefit, for a pure permutation:**
- **A full entry-list read-back after every single move** (B). Use a lean check instead (the count, the moved track now last, the library count), with a full check every 20 events and at the end. With A, keep the full read-back: there are only 2 events.
- **Probing each of up to 904 entry references.** They come from a read milliseconds old; probe the playlist container instead.
- **A hold and suspension on an order-only mismatch.** Use a clean stop with a "mixed order" note. Keep the hold for a count, multiset or library-count change, or an unknown outcome.
- **Keep:** the library count before and after each event (one cheap read, guarding the only catastrophic path), the same-P container rule, and the S7 backup.

**New risks the spikes expose:**
1. **Continuity and preconditions by entry id will stop runs falsely.** Ids renumber with no edit, and copies swap ids even when another song moves. Compare (position, track pid) sequences. Use the entry id only from the same fresh read, for the next event. Plan each event from the last read-back, never from a precomputed id list.
2. **The shipped Remove addresses entries by id.** An id that renumbers between the read and the send could remove another entry, or the other copy of a duplicate. The read-back catches it as kind (c), but check that it compares (position, track), and accept a copy swap as the same result.
3. **Positional moves are answered as success** but land at the end. The firewall must keep refusing `bgng`/`befo`/`afte`, and the read-back must check position, never the answer.
4. **The confirmed view's `rows.entries` carry entry ids.** Make sure renumbering alone can't make an overlay judge "Other" or a send refuse needlessly. `Shape` uses track pids, which is right.
5. **Moved entries get new internal PIDs.** Any per-entry data (a playlist date added, collaborative info) may reset. This is the same for every scripted plan; only a hand drag keeps ids.


## 8. The user's research, judged

Each idea against the spike results, the never-delete rule, iCloud, S13 and the firewall. Costs are for HOUSE (905). A "single osascript run" still sends one Apple Event per command (about 15 ms each); only rbxport's checks (about 47 ms) are skipped.

**1. Copy to Play Order with a sort key in a spare tag, run through System Events.**
- **Works?** Probably. Copy to Play Order exists (`kCopyToPlayOrderCommand`) and keeps the playlist's ID. It is not scriptable in Music, only through System Events and Accessibility.
- **Cost:** 905 tag writes, 905 restores, and some menu and sort clicks: about 1,810 events, 30–90 s, plus a GUI step that can break.
- **iCloud and tags:** Comments, Grouping and sort name are library-wide fields. They sync to every device and may be written into the files, so each reorder means about 1,810 metadata uploads. rekordbox imports Comments and Grouping, and so does rbxport.
- **If it stops halfway:** a crash or a Music quit between the write and the restore leaves hundreds of tracks tagged wrong everywhere.
- **Bulk `set comment of (every track of P) to …`:** gives every track the *same* value, so it can't hold a per-track key. There's no evidence Music accepts a list of values.
- **Firewall:** setting a track field is allowed today only in narrow cases, and this would widen it to every track. The menu command is not an Apple Event to Music, so the firewall can't see it.
- **Verdict:** reject for arbitrary orders. The one part worth keeping is Copy to Play Order for orders that already *are* a column sort (BPM, key, artist), with no tag writes.
- **Spike R6b, by hand:** in the sandbox, sort by a column, choose Copy to Play Order, then run R0. Record whether entry ids survive (as with R6's drag), the counts, `amp.log`, and the iPhone. If it is clean, rbxport can offer "Sort HOUSE by BPM in Music" as a guided manual step, never automated.

**2. Rebuild in one osascript run.**
- **New playlist, then delete the old one:** this is research §1.4.
  - It costs 905 `duplicate` events (a list is refused, -10006), about 15 s raw, or about 60 s checked.
  - It needs deleting a non-empty playlist, which the firewall forbids.
  - The persistent ID changes, breaking ticks, Send switches, history, smart playlists ("Playlist is HOUSE") and shared links.
  - iCloud sees a delete plus a create.
  - Apple Music entries that aren't in the library, and greyed-out ones, are lost.
  - Reject.
- **"Clear and re-add to keep the same ID":** the worst option.
  - HOUSE goes to 0 entries, then refills over about 30–60 s: the exact state in which the user lost playlists to iCloud before. If an upload or a crash lands in that window, every device gets an empty or short HOUSE.
  - It needs `delete every track of P` (refused) or 905 Removes, so 1,810 events in all.
  - It loses non-library entries and ones with a final iCloud status.
  - It resets each entry's date added to the playlist.
  - Reject. **No spike**, including the user's test (d): one sandbox run can't show a failure that depends on timing.
- **Test (a), timing:** not needed. The journal already gives Music's answer time (p50 15 ms).

**3. M3U import (File › Import Playlist, or `add POSIX file "…m3u"`).**
- It makes a **new** playlist (a new ID), the same problems as option 2.
- Cloud-only and Apple Music songs have no path.
- A path that doesn't match exactly may **add a second copy of the file to the library**: a library change rbxport never makes.
- The firewall refuses `add` of playlist files (`NOT_ADDABLE`).
- Reject, no spike.

**4. iTunes COM on Windows:** not applicable, and it has no reorder either.

**5. iTunesLibrary, the Library XML, MusicKit, the Apple Music API:** these agree with research §1.9. iTunesLibrary is verified read-only; MusicKit writes are unavailable on macOS; the public API is append-only.

**dougscripts:** his order tools rebuild playlists (option 2) or sort and Copy to Play Order. They give no new mechanism.

**What the research does change:**
- It supports "work out the order once, send it in as few calls as possible". That is exactly the R10 range move, or a single push from rbxport's own order (option C).
- It corrects my speed estimate. Music's own time is about 15 ms per move, so a lean per-move check (§7) brings one song to the top of HOUSE down to about 25–35 s, not 54–90 s. Option B gets better but is still not responsive.

**The recommendation stands:**
1. R10 (a range move), then R11 (a list).
2. R6b by hand, to learn what Copy to Play Order does to entry ids and to the iPhone.
3. If R10 passes, build A in the foreground. If it fails, build C on top of B, with the lean check.

Don't run the user's tests a–d: (a) is already known, (b) is useless and writes to every device, (c) leads only to GUI scripting, which stays manual, and (d) is the dangerous variant.
