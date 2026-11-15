-- Reorder spike R7: see docs/plans/reorder-research.md §6.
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

-- R7: reverse the playlist with the form that worked: one question first, then
-- one move every 5 s, each re-checked just before it is sent.
-- Set the form: "end" or "before".
property form : "end"
if form is not in {"end", "before"} then error "form must be \"end\" or \"before\"."
set r0 to guardAndRead()
show("before", r0)
set ids to item 3 of r0
set n to count of ids
confirmSend("reverse \"reorder spike\" with " & (n - 1) & " moves, form " & form & ", one every 5 s")
if form is "end" then
	-- Moving entries n-1 .. 1 to the end, in that order, reverses the list.
	repeat with i from n - 1 to 1 by -1
		set E to item i of ids
		set r to recheck(r0)
		set P to item 1 of r
		tell application "Music" to move (track id E of P) to end of P
		log "moved " & (n - i) & " of " & (n - 1)
		delay 5
	end repeat
else
	-- Moving each original entry before the current first reverses the list.
	repeat with i from 2 to n
		set E to item i of ids
		set r to recheck(r0)
		set P to item 1 of r
		set first_ to item 1 of (item 3 of r)
		tell application "Music" to move (track id E of P) to before (track id first_ of P)
		log "moved " & (i - 1) & " of " & (n - 1)
		delay 5
	end repeat
end if
finish(r0)
