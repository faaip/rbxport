# Music playlists to USB sticks: decisions (interview, 2026-11-15)

The user's request: Music playlists, read live through the iTunes link, are
part of sync and can go on USB sticks, as iTunes integration normally works;
and the Sync manager's second, XML-based iTunes route goes, since two ways in
are confusing. Three Opus UX reviews and one Opus research pass informed the
questions below. The plan is written from these.

## Shape (from the UX reviews, accepted with the questions)

- Music playlists are **sync sources** in the Sync manager, beside the
  rekordbox playlists, in their own group. Each stick remembers which it gets,
  and every sync reads them fresh from Music. They are not imported into
  rekordbox as playlists first.
- The group offers only what **Choose Playlists** ticks: one list decides what
  rbxport shows. Which stick gets which is stored with the stick. The Send
  edits switches never appear in the Sync manager, and a sync never sends an
  Apple Event that writes.
- On the stick they go in an **"iTunes"** folder, so they never collide with a
  rekordbox playlist of the same name.
- Labels: the two "SYNC →" buttons become "Import to Collection" and
  "Sync to USB"; the middle column "rekordbox". Sync screens say "Reads from
  Music. Only this stick and your Collection change. Nothing in Music is
  changed."

## The user's answers

1. **Songs not in the Collection:** added and analysed on export, and the
   sync screen says how many first. Music is never changed.
2. **A playlist that changed a lot since the stick's last sync** (more than
   max(20, 10 %) fewer songs, or one rbxport holds after a shrink): the sync
   **gives an option** for that playlist, e.g. "HOUSE: Music shows 3 of 64
   songs." with *Sync Anyway* / *Keep the Stick's Version*. Other playlists
   sync normally. Evidence it happens: iCloud lost HOUSE and Disco in
   September 2026; Apple forum reports of 15 → 3 and 127 → 9.
3. **A Music playlist unticked or gone from Music:** like rekordbox's Sync
   Manager, it comes off the stick on the next sync. Its audio stays unless
   "Delete music not in any playlist" is on (rbxport's stick sync already does
   this for rekordbox playlists: `keep_unlisted = false`).
4. **The XML route on the Mac** leaves the Sync manager and becomes a one-off
   File › Import › iTunes Library XML…. On Windows the XML column stays: the
   live link is Mac-only.

## Settled after the interview

- A playlist that **grew** a lot syncs without a question: only a drop asks.
- **Songs not downloaded, or cloud-only,** are listed and left out. rbxport
  never starts a download.
- **More than one synced Music playlist gone in one read** (the user,
  2026-11-15, after plan review round 2): the sync asks first, *Remove Them* /
  *Keep Them on the Stick* (default). One gone still comes off, as decision 3.
