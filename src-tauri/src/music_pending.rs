//! Edits Music confirmed that its library hasn't shown yet
//! (docs/plans/responsive-itunes-tree.md).
//!
//! The tree is drawn from iTunesLibrary, which shows an edit some 8 s after
//! Music made it. Each edit that Music read back as meant is kept here, as
//! the parts of the before and after state the window may draw as waiting,
//! until a read of the library no longer shows the before state (it shows
//! the edit, or something else, and the read wins) or [`WAIT_FOR`] passes.
//!
//! Display only: nothing here is a precondition for an edit, and nothing is
//! kept across a restart. It does refuse a second edit, or an Undo or Redo,
//! on what is still waiting, rather than letting it be refused later
//! against a read that lags.

use std::time::{Duration, Instant};

use crate::itunes_link::MusicSnapshot;
use crate::music_link::{same_name, MusicEdit, Recorded};

/// How long an edit may wait for the library before it is let go, with a
/// line in the log: the shrink detector's window.
pub const WAIT_FOR: Duration = crate::music_link::EXPECT_FOR;

/// One confirmed edit, by the object it changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Awaited {
    pub object: u64,
    /// What the window calls it, as in Edit › Undo.
    pub label: String,
    /// When Music confirmed it.
    pub at: Instant,
    pub parts: Parts,
}

/// What changed, each part as (before, after) where it has a before.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parts {
    /// Made: not in the library before.
    pub listed: Option<Listed>,
    /// Renamed: (from, to).
    pub named: Option<(String, String)>,
    /// Moved between folders: (from, to).
    pub parent: Option<(u64, u64)>,
    /// Entries added or removed: (before, after).
    pub count: Option<(u64, u64)>,
    /// Deleted (the undo of rbxport's own Create).
    pub gone: Option<Gone>,
}

/// Where a deleted playlist was: its folder, None for the top level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gone {
    pub parent: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub parent: Option<u64>,
    pub name: String,
    pub folder: bool,
}

impl Parts {
    /// What a sent edit that Music read back as meant changed, and the
    /// object it changed.
    fn of(recorded: &Recorded) -> (u64, Self) {
        let none = Self::default();
        match recorded {
            Recorded::Added { playlist, added, entries } => {
                let after = entries.len() as u64;
                (*playlist, Self { count: Some((after.saturating_sub(added.len() as u64), after)), ..none })
            }
            Recorded::Removed { playlist, removed, entries } => {
                let after = entries.len() as u64;
                (*playlist, Self { count: Some((after + removed.len() as u64, after)), ..none })
            }
            Recorded::Renamed { id, from, to } => (*id, Self { named: Some((from.clone(), to.clone())), ..none }),
            Recorded::Moved { id, from, to } => (*id, Self { parent: Some((*from, *to)), ..none }),
            Recorded::Created { id, parent, name, folder } => {
                (*id, Self { listed: Some(Listed { parent: *parent, name: name.clone(), folder: *folder }), ..none })
            }
            Recorded::Deleted { id, parent, .. } => (*id, Self { gone: Some(Gone { parent: *parent }), ..none }),
        }
    }

    /// The folders whose child lists it changes, None for the top level.
    fn parents(&self) -> Vec<Option<u64>> {
        let mut out: Vec<Option<u64>> = self.listed.iter().map(|l| l.parent).chain(self.gone.map(|g| g.parent)).collect();
        out.extend(self.parent.iter().flat_map(|(from, to)| [Some(*from), Some(*to)]));
        out
    }
}

impl Awaited {
    /// What a sent edit that Music read back as meant leaves waiting.
    #[must_use]
    pub fn of(recorded: &Recorded, label: String, at: Instant) -> Self {
        let (object, parts) = Parts::of(recorded);
        Self { object, label, at, parts }
    }

    /// Still within [`WAIT_FOR`].
    fn live(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.at) < WAIT_FOR
    }

    /// Whether the library still shows the state before it, in any part.
    fn waiting_in(&self, read: &MusicSnapshot) -> bool {
        let node = read.playlists.iter().find(|p| p.id == self.object);
        let p = &self.parts;
        (p.listed.is_some() && node.is_none())
            || (p.gone.is_some() && node.is_some())
            || p.named.as_ref().is_some_and(|(from, _)| node.is_some_and(|n| same_name(&n.name, from)))
            || p.parent.is_some_and(|(from, _)| node.is_some_and(|n| n.parent == Some(from)))
            // Music's entry count against iTunesLibrary's: where they differ
            // (entries iTunesLibrary leaves out), it settles at once.
            || p.count.is_some_and(|(before, _)| node.is_some_and(|n| n.items.len() as u64 == before))
    }

    /// Whether an edit or step on `ids` (and, with `top`, on the top
    /// level's child list) would act on what this hasn't shown yet.
    fn blocks(&self, ids: &[u64], top: bool) -> bool {
        ids.contains(&self.object) || self.parts.parents().iter().any(|p| p.map_or(top, |p| ids.contains(&p)))
    }
}

/// Keeps a newly confirmed edit, in place of an older one on that object.
pub fn add(pending: &mut Vec<Awaited>, awaited: Awaited) {
    pending.retain(|a| a.object != awaited.object);
    pending.push(awaited);
}

/// Lets go of what a read no longer shows waiting, and of what has waited
/// past [`WAIT_FOR`] (logged).
pub fn settle(pending: &mut Vec<Awaited>, read: Option<&MusicSnapshot>, now: Instant) {
    pending.retain(|a| {
        if !a.live(now) {
            tracing::warn!(target: "music_link", edit = %a.label, "Music's library still doesn't show an edit Music confirmed");
            return false;
        }
        read.is_none_or(|read| a.waiting_in(read))
    });
}

/// Why an edit must wait, if it acts on something still waiting.
#[must_use]
pub fn refusal_for_edit(pending: &[Awaited], edit: &MusicEdit, now: Instant) -> Option<String> {
    match edit {
        // A Create only adds to its folder, so siblings still waiting don't
        // stop it; the folder itself still waiting (made, renamed or moved
        // a moment ago) does, as its state isn't what the window shows.
        MusicEdit::CreatePlaylist { parent, .. } | MusicEdit::CreateFolder { parent, .. } => {
            parent.and_then(|folder| pending.iter().find(|a| a.object == folder && a.live(now)).map(wait_message))
        }
        _ => refusal(pending, &edit.touched(), false, now),
    }
}

fn wait_message(a: &Awaited) -> String {
    format!("Wait a moment: Music's library hasn't shown “{}” yet.", a.label)
}

/// Why an Undo or Redo of `recorded` must wait, if it acts on something
/// still waiting.
#[must_use]
pub fn refusal_for_step(pending: &[Awaited], recorded: &Recorded, now: Instant) -> Option<String> {
    let (object, parts) = Parts::of(recorded);
    let parents = parts.parents();
    let top = parents.contains(&None);
    let mut ids: Vec<u64> = parents.into_iter().flatten().collect();
    ids.push(object);
    refusal(pending, &ids, top, now)
}

/// Never past [`WAIT_FOR`], whether or not anything has settled it since.
fn refusal(pending: &[Awaited], ids: &[u64], top: bool, now: Instant) -> Option<String> {
    pending
        .iter()
        .find(|a| a.live(now) && a.blocks(ids, top))
        .map(wait_message)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::itunes_link::{MusicPlaylist, MusicPlaylistKind};

    const DJ: u64 = 0xD1;
    const HOUSE: u64 = 0xB0;
    const NEW: u64 = 0xEE;

    fn read(lists: &[(u64, Option<u64>, &str, usize)]) -> MusicSnapshot {
        MusicSnapshot {
            playlists: lists
                .iter()
                .map(|(id, parent, name, n)| MusicPlaylist { id: *id, parent: *parent, name: (*name).into(), kind: MusicPlaylistKind::Playlist, items: vec![1; *n] })
                .collect(),
            files: std::collections::HashMap::new(),
        }
    }

    fn created(parent: Option<u64>) -> Recorded {
        Recorded::Created { id: NEW, parent, name: "stage1 A".into(), folder: false }
    }

    #[test]
    fn each_edit_waits_while_the_library_shows_the_state_before_it() {
        let now = Instant::now();
        let mut pending = Vec::new();
        add(&mut pending, Awaited::of(&created(Some(DJ)), "New Playlist".into(), now));
        add(&mut pending, Awaited::of(&Recorded::Added { playlist: HOUSE, added: vec![7, 8], entries: vec![(1, 1), (7, 2), (8, 3)] }, "Add".into(), now));
        let before = read(&[(DJ, None, "DJ", 0), (HOUSE, Some(DJ), "HOUSE", 1)]);
        settle(&mut pending, Some(&before), now);
        assert_eq!(pending.len(), 2, "still the state before");
        // HOUSE shows the edit; the new playlist not yet.
        settle(&mut pending, Some(&read(&[(DJ, None, "DJ", 0), (HOUSE, Some(DJ), "HOUSE", 3)])), now);
        assert_eq!(pending.iter().map(|a| a.object).collect::<Vec<_>>(), [NEW]);
        settle(&mut pending, Some(&read(&[(DJ, None, "DJ", 0), (NEW, Some(DJ), "stage1 A", 0)])), now);
        assert_eq!(pending, []);
    }

    #[test]
    fn something_else_in_the_library_wins_and_a_long_wait_lets_go() {
        let now = Instant::now();
        let mut pending = vec![Awaited::of(&Recorded::Renamed { id: HOUSE, from: "A".into(), to: "B".into() }, "Rename".into(), now)];
        // Renamed again on the phone: neither before nor after; let go.
        settle(&mut pending, Some(&read(&[(HOUSE, None, "C", 0)])), now);
        assert_eq!(pending, []);
        let mut pending = vec![Awaited::of(&Recorded::Moved { id: HOUSE, from: DJ, to: NEW }, "Move".into(), now)];
        settle(&mut pending, None, now + WAIT_FOR);
        assert_eq!(pending, []);
        let mut pending = vec![Awaited::of(&Recorded::Deleted { id: NEW, parent: Some(DJ), name: "x".into(), folder: false }, "Undo".into(), now)];
        settle(&mut pending, Some(&read(&[(NEW, Some(DJ), "x", 0)])), now);
        assert_eq!(pending.len(), 1, "still listed: waiting");
        settle(&mut pending, Some(&read(&[])), now);
        assert_eq!(pending, []);
    }

    fn refusal_for_edit_now(pending: &[Awaited], edit: &MusicEdit) -> Option<String> {
        refusal_for_edit(pending, edit, Instant::now())
    }

    fn refusal_for_step_now(pending: &[Awaited], recorded: &Recorded) -> Option<String> {
        refusal_for_step(pending, recorded, Instant::now())
    }

    #[test]
    fn a_refusal_never_outlasts_the_wait_and_a_move_blocks_both_folders() {
        let now = Instant::now();
        let pending = vec![Awaited::of(&Recorded::Moved { id: HOUSE, from: DJ, to: 0x77 }, "Move".into(), now)];
        for folder in [DJ, 0x77] {
            assert!(refusal_for_edit(&pending, &MusicEdit::Move { id: 0x88, into: folder }, now).is_some());
        }
        assert!(refusal_for_edit(&pending, &MusicEdit::Rename { id: HOUSE, name: "x".into() }, now + WAIT_FOR).is_none());
        // A newer edit on the same object takes the older one's place.
        let mut pending = pending;
        add(&mut pending, Awaited::of(&Recorded::Renamed { id: HOUSE, from: "a".into(), to: "b".into() }, "Rename".into(), now));
        assert_eq!(pending.len(), 1);
        assert!(pending[0].parts.named.is_some() && pending[0].parts.parent.is_none());
        // Redo of an undone Create makes a new playlist: that one waits.
        let redone = vec![Awaited::of(&Recorded::Created { id: 0x55, parent: Some(DJ), name: "A".into(), folder: false }, "New".into(), now)];
        assert!(refusal_for_step(&redone, &Recorded::Created { id: 0x55, parent: Some(DJ), name: "A".into(), folder: false }, now).is_some());
    }

    #[test]
    fn an_edit_or_step_on_what_waits_or_its_folder_is_refused() {
        let now = Instant::now();
        let pending = vec![Awaited::of(&created(Some(DJ)), "New Playlist stage1 A".into(), now)];
        let rename = MusicEdit::Rename { id: NEW, name: "x".into() };
        assert_eq!(refusal_for_edit_now(&pending, &rename).unwrap(), "Wait a moment: Music's library hasn't shown “New Playlist stage1 A” yet.");
        // Another Create in the same folder goes ahead: it only adds.
        assert!(refusal_for_edit_now(&pending, &MusicEdit::CreatePlaylist { parent: Some(DJ), name: "B".into() }).is_none());
        // One inside the folder still waiting does not.
        let folder = vec![Awaited::of(&Recorded::Created { id: 0x66, parent: Some(DJ), name: "F".into(), folder: true }, "New Folder F".into(), now)];
        assert!(refusal_for_edit_now(&folder, &MusicEdit::CreatePlaylist { parent: Some(0x66), name: "B".into() }).is_some());
        assert!(refusal_for_edit_now(&pending, &MusicEdit::CreatePlaylist { parent: None, name: "B".into() }).is_none());
        assert!(refusal_for_edit_now(&pending, &MusicEdit::Append { playlist: HOUSE, tracks: vec![1] }).is_none());
        // Undo of that Create waits; an undo elsewhere doesn't.
        assert!(refusal_for_step_now(&pending, &created(Some(DJ))).is_some());
        assert!(refusal_for_step_now(&pending, &Recorded::Renamed { id: HOUSE, from: "a".into(), to: "b".into() }).is_none());
        // At the top level, the top's child list is what waits.
        let top = vec![Awaited::of(&created(None), "New".into(), now)];
        assert!(refusal_for_edit_now(&top, &MusicEdit::CreateFolder { parent: None, name: "F".into() }).is_none());
        assert!(refusal_for_step_now(&top, &Recorded::Created { id: 0x99, parent: None, name: "y".into(), folder: true }).is_some());
    }

    #[test]
    fn counts_come_from_what_music_read_back() {
        let now = Instant::now();
        let removed = Awaited::of(&Recorded::Removed { playlist: HOUSE, removed: vec![(4, 1), (5, 2)], entries: vec![(1, 3)] }, "Remove".into(), now);
        assert_eq!(removed.parts.count, Some((3, 1)));
        let added = Awaited::of(&Recorded::Added { playlist: HOUSE, added: vec![9], entries: vec![(1, 3), (9, 4)] }, "Add".into(), now);
        assert_eq!(added.parts.count, Some((1, 2)));
    }
}
