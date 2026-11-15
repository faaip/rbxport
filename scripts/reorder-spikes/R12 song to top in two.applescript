-- Reorder spike R12: see docs/plans/reorder-research.md §6.
-- Acts only on the playlist "reorder spike" inside the folder "rbxport sandbox"
-- (found by name and folder, not by persistent ID), holding only songs by the
-- artist "rbxport sandbox", at most 20 entries. Every move re-checks this just
-- before it is sent, and stops if the playlist's or the library's count changed.
-- Run it in Script Editor; the result shows in the Log (View › Log).

on guardAndRead()
	tell application "Music"
		set found to (every user playlist whose name is "reorder spike")
		if (count of found) is not 1 then error "There must be exactly one playlist named \"reorder spike\": stop."
		set P to item 1 of found
		if special kind of P is not none then error "\"reorder spike\" is a folder or special playlist: stop."
		if smart of P then error "\"reorder spike\" is a smart playlist: stop."
		try
			set parentName to name of parent of P
		on error
			error "\"reorder spike\" is not inside a folder: stop."
		end try
		if parentName is not "rbxport sandbox" then error "\"reorder spike\" is not inside \"rbxport sandbox\": stop."
		set ids to id of every track of P
		if (count of ids) > 20 then error "\"reorder spike\" has more than 20 entries: stop."
		set arts to artist of every track of P
		repeat with a in arts
			if (a as text) is not "rbxport sandbox" then error "\"reorder spike\" holds a song not by \"rbxport sandbox\": stop."
		end repeat
		set libCount to count of tracks of library playlist 1
		set pids to persistent ID of every track of P
		set songNames to name of every track of P
		set addedDates to date added of every track of P
		return {P, libCount, ids, pids, songNames, addedDates}
	end tell
end guardAndRead

on show(label, r)
	set {P, libCount, ids, pids, songNames, addedDates} to r
	set out to label & " - library " & libCount & " songs, \"reorder spike\" " & (count of ids) & " entries" & return
	repeat with i from 1 to count of ids
		set out to out & i & ". entry id " & (item i of ids) & "   pid " & (item i of pids) & "   " & (item i of songNames) & "   added " & ((item i of addedDates) as text) & return
	end repeat
	log out
	return out
end show

-- Re-checks the playlist just before a send: stops if its entry count or
-- the library's count is not what the first read showed.
on recheck(first_r)
	set r to guardAndRead()
	if (count of item 3 of r) is not (count of item 3 of first_r) then error "\"reorder spike\" changed its number of entries: stop."
	if (item 2 of r) is not (item 2 of first_r) then error "The library's number of songs changed: stop."
	return r
end recheck

on confirmSend(what)
	display dialog "Send to Music: " & what & "?" buttons {"Cancel", "Send"} default button "Cancel" cancel button "Cancel"
end confirmSend

-- Reads and shows the result, and alerts if a count changed.
on finish(first_r)
	delay 1
	set r to guardAndRead()
	show("after", r)
	if (item 2 of r) is not (item 2 of first_r) then display alert "The library's number of songs changed. Stop the spikes and tell Claude."
	if (count of item 3 of r) is not (count of item 3 of first_r) then display alert "\"reorder spike\" changed its number of entries. Stop the spikes and tell Claude."
end finish

-- Checks that "track i of P" is the i-th entry in play order (R10a): a range
-- of positions must name exactly the entries the read showed there.
on checkIndexes(r)
	set {P, libCount, ids} to r
	tell application "Music"
		repeat with i from 1 to count of ids
			if (id of track i of P) is not (item i of ids) then error "\"track " & i & "\" of the playlist is not entry " & i & " in play order: stop."
		end repeat
	end tell
end checkIndexes

-- Moves positions i thru j of the playlist to its end, in one event, after
-- re-checking the playlist and that the positions name what the read showed.
on moveRange(i, j, first_r)
	set r to recheck(first_r)
	checkIndexes(r)
	set P to item 1 of r
	if i < 1 or j < i or j > (count of item 3 of r) then error "Positions " & i & " thru " & j & " are not inside the playlist: stop."
	tell application "Music" to set answer to move (tracks i thru j of P) to end of P
	try
		log "Music answered:"
		log answer
	end try
end moveRange

-- R12: move the 5th entry to the top in TWO range events:
-- positions 1 thru 4 to the end, then positions 2 thru 3 (the old 6th and 7th) to the end.
-- Expect from [x1 .. x7]: [x5, x1, x2, x3, x4, x6, x7].
set r0 to guardAndRead()
show("before", r0)
if (count of item 3 of r0) is not 7 then error "R12 needs exactly 7 entries."
checkIndexes(r0)
confirmSend("move the 5th entry to the top: positions 1 thru 4 to the end, then positions 2 thru 3 to the end (two events)")
moveRange(1, 4, r0)
set r1 to guardAndRead()
show("between", r1)
-- Go on only if the first move gave [x5, x6, x7, x1, x2, x3, x4], by song.
set p0 to item 4 of r0
set p1 to item 4 of r1
set want to {item 5 of p0, item 6 of p0, item 7 of p0, item 1 of p0, item 2 of p0, item 3 of p0, item 4 of p0}
if p1 is not want then error "The first move did not give the expected order: stop before the second."
moveRange(2, 3, r0)
finish(r0)
