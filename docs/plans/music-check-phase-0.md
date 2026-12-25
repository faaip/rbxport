# Music check, for you to run (Phase 0)

It shows whether rbxport can still edit Music safely on Music 1.7.2 and macOS 27.2.1 (26B131). Use the installed "rbxport local".

**What it changes:** only a playlist called "rbxport canary" in the folder "rbxport sandbox". It makes the playlist, adds two test tones, reorders them, removes them, then renames the playlist and back. Setting it up can also add two test tones to your Music library (step 3), and it ticks "rbxport sandbox" under iTunes in rbxport.

**What a pass changes:** edits you make under iTunes are sent to Music for real, on all your ticked playlists. The edits from 30 November and 5 December are **not** sent afterwards. Redo any you still want.

**Stop at the first thing that doesn't match "Expect"**, and don't click "I've Checked It in Music" before we have looked.

## 1. Prepare rbxport
1. In "rbxport local", open Settings › iTunes. Turn **off** "Delete playlists and folders", and turn **off** "Add songs to the Collection" (it is on now, and would put the test tones in your rekordbox Collection during the check). Leave "Send edits to Music" **on**: the check isn't in the menu without it.
2. Quit "rbxport local" and any other copy of rbxport.
3. In Terminal, run `pgrep -fl rbxport`. **Expect:** no line ending in `/rbxport`.

## 2. Copy the Music library file
rbxport's own Music backups have not included this file since 4 December (macOS refuses the copy), so make one by hand.
1. Quit Music.
2. In Finder, open `Music › Music` in your home folder. Make a folder "Backup 2026-12-25 before check".
3. Hold ⌥ and drag "Music Library (original)" into it. **Expect:** the original is still in place and the copy is about the same size.
4. Open Music again. Leave it open, and don't edit playlists on any device until step 6.

## 3. Prepare the sandbox in Music
1. In the sidebar, **expect** exactly one playlist folder "rbxport sandbox" (it was there in today's backup). If it's missing, make it with File › New › Playlist Folder, at the top level.
2. In Songs, search for `rbxport sandbox`. You need at least two tracks whose **Artist** is exactly `rbxport sandbox`.
3. If they aren't there, choose File › Import… and pick `rbxport sandbox 01.aiff` and `rbxport sandbox 02.aiff` from `Music/rbxport sandbox tones` in your home folder. Both may be missing.
4. Wait until neither track shows as waiting or uploading in the Cloud Status column.

## 4. Take the "before" backup
1. Open "rbxport local" once. In Settings › iTunes, **expect** "Delete playlists and folders" and "Add songs to the Collection" both still off. Then open the iTunes section, and wait two minutes for its backup.
2. In Terminal: `ls -t ~/Library/Application\ Support/rbxport/backups/Music\ backups | head -1`. **Expect** a name with today's date and the time you just opened rbxport, and note it. If it's older, wait another two minutes and look again. Still older: stop and tell me.

## 5. Run the check
1. Clear the search field above the tree. Right-click the **empty space below the lists** in the iTunes section. It is always there: scroll to the bottom.
2. Choose **Check Sending to Music…**.
3. **Expect** a question naming the folder "rbxport sandbox" and two tracks whose titles start with "rbxport sandbox". Click **Use Them**. If it names anything else, click Cancel.
4. If macOS asks whether rbxport may control Music, allow it. It may already ask in step 4.
5. Wait without touching Music. It usually takes a minute or two, but can take over 10. **Don't quit rbxport or Music meanwhile.** If nothing has appeared after 15 minutes, tell me before doing anything.

**Expect if it passes:** "Music 1.7.2 on macOS 26B131 passed the check. Edits are sent to Music again." In Music, "rbxport canary" is in the sandbox folder and empty.

**If it fails:** you see "The check did not pass: …", perhaps with a bar saying "Nothing is sent to Music until you check it there." Leave everything as it is, copy the text and send it to me. If it says it can't see something *yet* and to run the check again in a minute, do that once.

## 6. Afterwards
1. Quit "rbxport local", open it again, open the iTunes section and wait two minutes. That takes the "after" backup.
2. In Music, check that "rbxport canary" is empty. Then you can turn "Add songs to the Collection" back on.
3. I suggest turning **off** "Send edits to Music" until the Music part of the hands-on checklist (Phase 4). The playlists under iTunes are then read-only in rbxport; edit them in Music meanwhile.
4. Tell me it's done, with the message you got and the name from step 4. I compare the two backups and read the edit log. Nothing outside the sandbox should have changed.
