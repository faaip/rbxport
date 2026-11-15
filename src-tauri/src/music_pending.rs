//! Edits Music confirmed that its library hasn't shown yet, and the view
//! they make (docs/plans/confirmed-view.md).
//!
//! The tree is drawn from iTunesLibrary, which shows an edit some 8 s after
//! Music made it. Each edit Music read back as meant is kept here as chains
//! of confirmed states, one per part (made, name, folder, entries), oldest
//! first. [`Confirmed::of`] lays them on a raw read of the library: a part
//! applies only while the raw read still shows an earlier state of its
//! chain, so the library wins in either order of arrival and nothing is
//! drawn twice. A raw read showing something else lets the whole object go.
//!
//! The view is what edits are checked against too (b2; this reverses the
//! first rule, "display only, never a precondition", by the user's choice):
//! its names, folders, entries and ticks build `expected`, the target check,
//! the send decision and Undo's inverse. That is safe because S5 reads
//! every part of `expected` live, with exact equality, before anything is
//! sent: a wrong view only refuses an edit. The second witnesses stay on
//! the raw read: the emptiness checks before a delete, the shrink detector,
//! the baselines and the re-reads. Nothing here is kept across a restart,
//! and an object's confirmed state is let go on a refusal for staleness, a
//! hold, a suspension, a Music relaunch, a read showing something else,
//! and after [`WAIT_FOR`].

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::itunes_link::{MusicPlaylist, MusicPlaylistKind, MusicSnapshot};
use crate::music_firewall::MusicProcess;
use crate::music_link::{order_hash, same_name, MusicEdit, Recorded};

/// How long an edit may wait for the library before it is let go, with a
/// line in the log: the shrink detector's window.
pub const WAIT_FOR: Duration = crate::music_link::EXPECT_FOR;

/// One part's states, oldest first: `states[0]` the state before the first
/// edit, the last what Music confirmed last. Never fewer than two.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chain<T> {
    states: Vec<T>,
    /// The newest state a raw read has shown: one before it is the library
    /// going backwards.
    seen: usize,
}

/// A part against a raw read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Judged {
    /// The read shows this earlier state: Music's library hasn't caught up.
    Waiting(usize),
    /// The read shows the last state.
    Shown,
    /// The read shows a state this chain never had: the read wins.
    Other,
}

impl<T> Chain<T> {
    fn new(before: T, after: T) -> Self {
        Self { states: vec![before, after], seen: 0 }
    }

    /// Through every one of `states`, oldest first: None for fewer than two.
    fn through(states: Vec<T>) -> Option<Self> {
        (states.len() >= 2).then_some(Self { states, seen: 0 })
    }

    fn last(&self) -> &T {
        &self.states[self.states.len() - 1]
    }

    fn judge(&self, raw: &T, same: impl Fn(&T, &T) -> bool) -> Judged {
        match (self.seen..self.states.len()).find(|j| same(&self.states[*j], raw)) {
            Some(j) if j + 1 == self.states.len() => Judged::Shown,
            Some(j) => Judged::Waiting(j),
            None => Judged::Other,
        }
    }

    /// Waiting, and what it would show is what the read shows already (a
    /// round trip, A then B then A): it applies nothing and blocks nothing.
    fn applies(&self, raw: &T, same: impl Fn(&T, &T) -> bool + Copy) -> bool {
        matches!(self.judge(raw, same), Judged::Waiting(_)) && !same(self.last(), raw)
    }

    /// Goes on through a newer chain's states from the last state when the
    /// newer one starts there; otherwise starts again with them.
    fn then(&mut self, newer: Self, same: impl Fn(&T, &T) -> bool) {
        if same(self.last(), &newer.states[0]) {
            self.states.extend(newer.states.into_iter().skip(1));
        } else {
            *self = newer;
        }
    }
}

fn eq<T: PartialEq>(a: &T, b: &T) -> bool {
    a == b
}

#[allow(clippy::ptr_arg, reason = "a Chain<String>'s comparison takes its states as they are")]
fn same_str(a: &String, b: &String) -> bool {
    same_name(a, b)
}

/// What S5 compares of a playlist's entries: their count and order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shape {
    pub count: u64,
    pub order: String,
}

impl Shape {
    fn of<'a>(tracks: impl IntoIterator<Item = &'a u64> + Clone) -> Self {
        Self { count: tracks.clone().into_iter().count() as u64, order: order_hash(tracks.into_iter().copied()) }
    }
}

/// The entries Music read back last, (entry id, track), and the files of
/// those tracks the raw read had none for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rows {
    pub entries: Vec<(i64, u64)>,
    pub files: Vec<(u64, PathBuf)>,
}

/// What rbxport made (or, for an undone Create, deleted): enough to draw it
/// where the library doesn't list it yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    pub parent: Option<u64>,
    pub name: String,
    pub folder: bool,
}

/// What changed, each as a chain of confirmed states.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parts {
    pub made: Option<Made>,
    /// Made (false, true); an undone Create (true, false).
    pub exists: Option<Chain<bool>>,
    pub named: Option<Chain<String>>,
    pub parent: Option<Chain<Option<u64>>>,
    pub entries: Option<Chain<Shape>>,
    /// The entries' last state, as Music read it back.
    pub rows: Option<Rows>,
}

/// One object's confirmed edits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Awaited {
    pub object: u64,
    /// What the window calls the newest edit, as in Edit › Undo.
    pub label: String,
    /// When Music confirmed the newest.
    pub at: Instant,
    /// The Music that confirmed it: another one (a relaunch) may not hold it.
    pub process: Option<MusicProcess>,
    pub parts: Parts,
}

impl Parts {
    /// What a sent edit Music read back as meant changed, and its object.
    fn of(recorded: &Recorded) -> (u64, Self) {
        let none = Self::default();
        let entries_part = |playlist: u64, entries: &[(i64, u64)], before: Option<Shape>| {
            let after = Shape::of(entries.iter().map(|(_, t)| t));
            let rows = Some(Rows { entries: entries.to_vec(), files: Vec::new() });
            let Some(before) = before else {
                // The state before can't be told: nothing is drawn for it.
                tracing::info!(target: "music_link", "an edit's state before could not be told; it is not drawn as waiting");
                return (playlist, Self::default());
            };
            (playlist, Self { entries: Some(Chain::new(before, after)), rows, ..Self::default() })
        };
        match recorded {
            Recorded::Added { playlist, added, entries } => {
                // What it held before is what it holds now without the
                // entries just added, which are its last.
                let kept: Vec<u64> = entries.iter().filter(|(e, _)| !added.contains(e)).map(|(_, t)| *t).collect();
                let before = (kept.len() + added.len() == entries.len()).then(|| Shape::of(kept.iter()));
                entries_part(*playlist, entries, before)
            }
            Recorded::Removed { playlist, before, entries, .. } => entries_part(*playlist, entries, Some(Shape::of(before.iter()))),
            // Through every state Music read back (§9): one halfway is no
            // other state.
            Recorded::Reordered { playlist, states, entries, .. } | Recorded::Restored { playlist, states, entries, .. } => {
                let shapes = states.iter().map(|(count, order)| Shape { count: *count, order: order.clone() }).collect();
                let rows = Some(Rows { entries: entries.clone(), files: Vec::new() });
                (*playlist, Self { entries: Chain::through(shapes), rows, ..none })
            }
            Recorded::Renamed { id, from, to } => (*id, Self { named: Some(Chain::new(from.clone(), to.clone())), ..none }),
            Recorded::Moved { id, from, to } => (*id, Self { parent: Some(Chain::new(Some(*from), Some(*to))), ..none }),
            Recorded::Created { id, parent, name, folder } | Recorded::Deleted { id, parent, name, folder } => {
                let made = matches!(recorded, Recorded::Created { .. });
                (*id, Self { made: Some(Made { parent: *parent, name: name.clone(), folder: *folder }), exists: Some(Chain::new(!made, made)), ..none })
            }
        }
    }

    /// The folders whose child lists it changes, None for the top level.
    fn parents(&self) -> Vec<Option<u64>> {
        let mut out: Vec<Option<u64>> = self.made.iter().map(|m| m.parent).collect();
        out.extend(self.parent.iter().flat_map(|c| c.states.iter().copied().flatten().map(Some)));
        out
    }

    /// Takes a newer edit's parts on the same object.
    fn then(&mut self, newer: Self) {
        // Every state of the newer chain is kept: a reorder's middle states
        // are ones a lagging library read may show.
        fn join<T>(old: &mut Option<Chain<T>>, new: Option<Chain<T>>, same: impl Fn(&T, &T) -> bool) {
            let Some(new) = new else { return };
            match old {
                Some(chain) => chain.then(new, same),
                None => *old = Some(new),
            }
        }
        join(&mut self.exists, newer.exists, eq);
        join(&mut self.named, newer.named, same_str);
        join(&mut self.parent, newer.parent, eq);
        join(&mut self.entries, newer.entries, eq);
        if newer.made.is_some() {
            self.made = newer.made;
        }
        if newer.rows.is_some() {
            self.rows = newer.rows;
        }
        // Gone: nothing else of it is drawn.
        if self.exists.as_ref().is_some_and(|c| !*c.last()) {
            self.named = None;
            self.parent = None;
            self.entries = None;
            self.rows = None;
        }
    }

    /// Nothing left to wait for.
    fn is_empty(&self) -> bool {
        self.exists.is_none() && self.named.is_none() && self.parent.is_none() && self.entries.is_none()
    }
}

impl Awaited {
    /// What a sent edit that Music read back as meant leaves waiting.
    #[must_use]
    pub fn of(recorded: &Recorded, label: String, at: Instant) -> Self {
        let (object, parts) = Parts::of(recorded);
        Self { object, label, at, process: None, parts }
    }

    #[must_use]
    pub fn in_process(mut self, process: Option<MusicProcess>) -> Self {
        self.process = process;
        self
    }

    /// Applies nothing on `raw`: every part it has shows there already as
    /// its last state, or is gone (a round trip, an Append then its Undo).
    fn inert(&self, raw: &MusicSnapshot) -> bool {
        let node = raw.playlists.iter().find(|p| p.id == self.object);
        let p = &self.parts;
        let at_last = |part: Option<bool>| part.is_none_or(|same| same);
        at_last(p.exists.as_ref().map(|c| *c.last() == node.is_some()))
            && node.is_none_or(|n| {
                at_last(p.named.as_ref().map(|c| same_name(c.last(), &n.name)))
                    && at_last(p.parent.as_ref().map(|c| *c.last() == n.parent))
                    && at_last(p.entries.as_ref().map(|c| *c.last() == Shape::of(n.items.iter())))
            })
    }

    /// Tracks of its rows the raw read has no file for, so the caller can
    /// find theirs ([`Awaited::with_files`]).
    #[must_use]
    pub fn tracks_without_files(&self, raw: Option<&MusicSnapshot>) -> Vec<u64> {
        let Some(rows) = &self.parts.rows else { return Vec::new() };
        rows.entries.iter().map(|(_, t)| *t).filter(|t| !raw.is_some_and(|r| r.files.contains_key(t))).collect()
    }

    #[must_use]
    pub fn with_files(mut self, files: Vec<(u64, PathBuf)>) -> Self {
        if let Some(rows) = &mut self.parts.rows {
            rows.files = files;
        }
        self
    }

    /// Still within [`WAIT_FOR`].
    pub(crate) fn live(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.at) < WAIT_FOR
    }

    /// Whether an edit or step on `ids` would act on what this hasn't shown
    /// yet: one of them, or something in one of them.
    fn blocks(&self, ids: &[u64]) -> bool {
        ids.contains(&self.object) || self.parts.parents().iter().flatten().any(|p| ids.contains(p))
    }

    /// Judges every part against the raw read: the parts shown go, the
    /// others remember how far the read has come. False when the read shows
    /// something else, and the whole object goes.
    fn judge(&mut self, raw: &MusicSnapshot) -> bool {
        let node = raw.playlists.iter().find(|p| p.id == self.object);
        let p = &mut self.parts;
        let made_or_undone = p.exists.is_some();
        if !step(&mut p.exists, &node.is_some(), eq) {
            return false;
        }
        if p.exists.is_none() {
            p.made = None;
        }
        // Not listed: an undone Create just shown, or a placeholder still
        // waiting, is as meant; anything else that vanished is not.
        let Some(node) = node else { return made_or_undone };
        let shape = Shape::of(node.items.iter());
        let kept = step(&mut p.named, &node.name, same_str) && step(&mut p.parent, &node.parent, eq) && step(&mut p.entries, &shape, eq);
        if p.entries.is_none() {
            p.rows = None;
        }
        kept
    }
}

/// Judges one part: shown, it goes; waiting, it remembers how far the read
/// has come. False when the read shows something else.
fn step<T>(part: &mut Option<Chain<T>>, raw: &T, same: impl Fn(&T, &T) -> bool) -> bool {
    let Some(chain) = part else { return true };
    match chain.judge(raw, same) {
        Judged::Shown => *part = None,
        Judged::Waiting(j) => chain.seen = j,
        Judged::Other => return false,
    }
    true
}

/// Keeps a newly confirmed edit: on an object already waiting, its parts
/// go on from that object's.
pub fn add(pending: &mut Vec<Awaited>, awaited: Awaited) {
    match pending.iter_mut().find(|a| a.object == awaited.object) {
        Some(held) => {
            held.label = awaited.label;
            held.at = awaited.at;
            held.process = awaited.process;
            held.parts.then(awaited.parts);
        }
        None => pending.push(awaited),
    }
}

/// Lets go of what a read no longer shows waiting, of what the read shows
/// something else for, and of what has waited past [`WAIT_FOR`] (logged).
/// What waited past it and still applied something: the late edits, by
/// label, for the window's warning.
pub fn settle(pending: &mut Vec<Awaited>, read: Option<&MusicSnapshot>, now: Instant) -> Vec<String> {
    let mut late = Vec::new();
    pending.retain_mut(|a| {
        if !a.live(now) {
            if read.is_some_and(|r| a.inert(r)) {
                tracing::info!(target: "music_link", edit = %a.label, "an edit and its undo both waited for Music's library; let go");
            } else {
                tracing::warn!(target: "music_link", edit = %a.label, "Music's library still doesn't show an edit Music confirmed");
                late.push(a.label.clone());
            }
            return false;
        }
        let Some(read) = read else { return true };
        if !a.judge(read) {
            tracing::info!(target: "music_link", edit = %a.label, "Music's library shows something else; its confirmed state is let go");
            return false;
        }
        !a.parts.is_empty()
    });
    late
}

/// The object an edit's record is about.
#[must_use]
pub fn object_of(recorded: &Recorded) -> u64 {
    match recorded {
        Recorded::Added { playlist, .. } | Recorded::Removed { playlist, .. } | Recorded::Reordered { playlist, .. } | Recorded::Restored { playlist, .. } => *playlist,
        Recorded::Renamed { id, .. } | Recorded::Moved { id, .. } | Recorded::Created { id, .. } | Recorded::Deleted { id, .. } => *id,
    }
}

/// Lets go of the confirmed state of `objects`.
pub fn forget(pending: &mut Vec<Awaited>, objects: &[u64]) {
    pending.retain(|a| !objects.contains(&a.object));
}

/// Lets go of what a hold or a suspension now stands against, and of what
/// another Music confirmed (Music was relaunched, or closed).
pub fn prune(pending: &mut Vec<Awaited>, held: &dyn Fn(u64) -> bool, suspended: bool, music: Option<MusicProcess>) {
    if suspended {
        pending.clear();
        return;
    }
    // A record no Music was seen to confirm is let go with the rest.
    pending.retain(|a| !held(a.object) && a.process.is_some() && a.process == music);
}

/// How the window draws a node with something still waiting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Badge {
    New,
    Renamed,
    Moved,
    Changed,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub badge: Badge,
    /// Placed by Music's own sort among its siblings (new, renamed, moved),
    /// which the window does: Rust has no collator like Music's.
    pub resort: bool,
    /// A rename's name before, for the tip.
    pub renamed_from: Option<String>,
    /// What Edit › Undo calls the edit.
    pub label: String,
}

impl Mark {
    /// Waiting to be deleted: nothing is edited on its way out.
    #[must_use]
    pub fn leaving(&self) -> bool {
        self.badge == Badge::Deleted
    }
}

/// Music's library as the raw read shows it, with what Music confirmed laid
/// on it. For drawing only (b1): what an edit must find (`expected`) comes
/// from the raw read, never from here.
#[derive(Debug)]
pub struct Confirmed {
    view: Arc<MusicSnapshot>,
    marks: BTreeMap<u64, Mark>,
}

impl Confirmed {
    /// Lays `pending` on `raw`, oldest first, so a folder made comes before
    /// what is made in it. Each part only while `raw` shows an earlier
    /// state of its chain; an object `raw` shows something else for, or
    /// whose folder isn't in the view, is left as `raw` has it.
    #[must_use]
    pub fn of(raw: &Arc<MusicSnapshot>, pending: &[Awaited], now: Instant) -> Self {
        let mut view: Option<MusicSnapshot> = None;
        let mut marks = BTreeMap::new();
        for a in pending.iter().filter(|a| a.live(now)) {
            let current = view.as_ref().unwrap_or(raw);
            let at = current.playlists.iter().position(|p| p.id == a.object);
            let p = &a.parts;
            let mark = |badge, resort| Mark { badge, resort, renamed_from: None, label: a.label.clone() };
            match (at, &p.exists, &p.made) {
                // Made, and not listed yet: a placeholder.
                (None, Some(exists), Some(made)) if exists.applies(&false, eq) => {
                    let parent = p.parent.as_ref().map_or(made.parent, |c| *c.last());
                    if parent.is_some_and(|f| !current.playlists.iter().any(|q| q.id == f)) {
                        continue;
                    }
                    let mut next = view.take().unwrap_or_else(|| (**raw).clone());
                    let items = p.rows.as_ref().map(|r| r.entries.iter().map(|(_, t)| *t).collect()).unwrap_or_default();
                    next.playlists.push(MusicPlaylist {
                        id: a.object,
                        parent,
                        name: p.named.as_ref().map_or_else(|| made.name.clone(), |c| c.last().clone()),
                        kind: if made.folder { MusicPlaylistKind::Folder } else { MusicPlaylistKind::Playlist },
                        items,
                    });
                    add_files(&mut next, p.rows.as_ref());
                    view = Some(next);
                    marks.insert(a.object, mark(Badge::New, true));
                }
                (None, _, _) => {}
                // Deleted, and still listed: drawn struck through (b2 takes
                // it out of what an edit is checked against).
                (Some(_), Some(exists), _) if exists.applies(&true, eq) => {
                    marks.insert(a.object, mark(Badge::Deleted, false));
                }
                (Some(at), exists, _) => {
                    if exists.as_ref().is_some_and(|c| c.judge(&true, eq) == Judged::Other) {
                        continue;
                    }
                    let node = &current.playlists[at];
                    let shape = Shape::of(node.items.iter());
                    let other = |judged: Option<Judged>| judged == Some(Judged::Other);
                    if other(p.named.as_ref().map(|c| c.judge(&node.name, same_str)))
                        || other(p.parent.as_ref().map(|c| c.judge(&node.parent, eq)))
                        || other(p.entries.as_ref().map(|c| c.judge(&shape, eq)))
                    {
                        continue;
                    }
                    let rename = p.named.as_ref().filter(|c| c.applies(&node.name, same_str)).map(|c| c.last().clone());
                    let moved = p.parent.as_ref().filter(|c| c.applies(&node.parent, eq)).map(|c| *c.last());
                    let moved = moved.filter(|to| to.is_none_or(|f| current.playlists.iter().any(|q| q.id == f)));
                    let rows = p.entries.as_ref().filter(|c| c.applies(&shape, eq)).and(p.rows.as_ref());
                    if rename.is_none() && moved.is_none() && rows.is_none() {
                        continue;
                    }
                    let from = node.name.clone();
                    let mut next = view.take().unwrap_or_else(|| (**raw).clone());
                    let node = &mut next.playlists[at];
                    let mut badge = None;
                    if let Some(name) = rename {
                        node.name = name;
                        badge = Some(Badge::Renamed);
                    }
                    if let Some(to) = moved {
                        node.parent = to;
                        badge = Some(Badge::Moved);
                    }
                    if let Some(rows) = rows {
                        node.items = rows.entries.iter().map(|(_, t)| *t).collect();
                        badge = badge.or(Some(Badge::Changed));
                    }
                    add_files(&mut next, rows);
                    view = Some(next);
                    if let Some(badge) = badge {
                        let resort = badge != Badge::Changed;
                        marks.insert(a.object, Mark { renamed_from: rename_from(badge, &from), ..mark(badge, resort) });
                    }
                }
            }
        }
        Self { view: view.map_or_else(|| Arc::clone(raw), Arc::new), marks }
    }

    /// The library as drawn, and as an edit is checked against (b2).
    pub(crate) fn view(&self) -> &Arc<MusicSnapshot> {
        &self.view
    }

    pub(crate) fn marks(&self) -> &BTreeMap<u64, Mark> {
        &self.marks
    }
}

fn rename_from(badge: Badge, from: &str) -> Option<String> {
    (badge == Badge::Renamed).then(|| from.to_owned())
}

/// The files of rows' tracks the view has none for.
fn add_files(view: &mut MusicSnapshot, rows: Option<&Rows>) {
    for (track, path) in rows.map(|r| r.files.as_slice()).unwrap_or_default() {
        view.files.entry(*track).or_insert_with(|| Some(path.clone()));
    }
}

/// The files `tracks` have in `index` (file → tracks), for rows of tracks
/// the raw read doesn't have.
#[must_use]
pub fn files_in(index: &HashMap<PathBuf, Vec<u64>>, tracks: &[u64]) -> Vec<(u64, PathBuf)> {
    if tracks.is_empty() {
        return Vec::new();
    }
    let wanted: std::collections::HashSet<u64> = tracks.iter().copied().collect();
    index.iter().flat_map(|(path, ids)| ids.iter().filter(|t| wanted.contains(t)).map(move |t| (*t, path.clone()))).collect()
}

/// Why an edit must wait, if it acts on something still waiting. Only a
/// delete does (b2): it counts what it deletes against the raw read, a
/// second witness that must have caught up. Every other edit is checked
/// against the confirmed view, which S5 checks live.
#[must_use]
pub fn refusal_for_edit(pending: &[Awaited], edit: &MusicEdit, now: Instant) -> Option<String> {
    match edit {
        MusicEdit::DeletePlaylist { .. } | MusicEdit::DeleteFolder { .. } => refusal(pending, &edit.touched(), now),
        _ => None,
    }
}

/// Why an Undo or Redo of `recorded` must wait, if it acts on something
/// still waiting. Only undoing a Create does (b2), as it deletes:
/// - a folder, which the raw read (`raw`) must list, with what is in it
///   counted by two reads: it waits for the folder itself and for anything
///   waiting in it, not beside it (the user's choice);
/// - a playlist goes ahead on Music's own live empty count, read twice, and
///   the firewall's empty-only rule (the user's choice), unless the raw read
///   still lists entries in it that Music has since removed: then the two
///   reads would disagree, and it waits for the library to catch up.
#[must_use]
pub fn refusal_for_step(pending: &[Awaited], recorded: &Recorded, raw: Option<&MusicSnapshot>, now: Instant) -> Option<String> {
    match recorded {
        Recorded::Created { id, folder: true, .. } => refusal(pending, &[*id], now),
        Recorded::Created { id, folder: false, .. } => {
            let stale = raw.is_some_and(|r| r.playlists.iter().any(|p| p.id == *id && !p.items.is_empty()));
            if stale { refusal(pending, &[*id], now) } else { None }
        }
        _ => None,
    }
}

/// Something waiting on `ids` or inside them, never past [`WAIT_FOR`],
/// whether or not anything has settled it since.
fn refusal(pending: &[Awaited], ids: &[u64], now: Instant) -> Option<String> {
    pending
        .iter()
        .find(|a| a.live(now) && a.blocks(ids))
        .map(|a| format!("Wait a moment: Music's library hasn't shown “{}” yet.", a.label))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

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

    #[test]
    fn only_a_delete_or_a_folders_undo_waits_for_the_library() {
        let now = Instant::now();
        let made = vec![Awaited::of(&created(Some(DJ)), "New Playlist stage1 A".into(), now)];
        let appended = vec![Awaited::of(&Recorded::Added { playlist: HOUSE, added: vec![9], entries: vec![(9, 1)] }, "Add".into(), now)];
        let moved = vec![Awaited::of(&Recorded::Moved { id: HOUSE, from: DJ, to: 0x77 }, "Move".into(), now)];
        // Checked against the confirmed view, which S5 reads live: no wait.
        for (pending, edit) in [
            (&made, MusicEdit::Rename { id: NEW, name: "x".into() }),
            (&made, MusicEdit::Append { playlist: NEW, tracks: vec![1] }),
            (&appended, MusicEdit::Append { playlist: HOUSE, tracks: vec![2] }),
            (&appended, MusicEdit::Rename { id: HOUSE, name: "x".into() }),
            (&moved, MusicEdit::Move { id: HOUSE, into: DJ }),
            (&moved, MusicEdit::CreatePlaylist { parent: Some(0x77), name: "B".into() }),
        ] {
            assert!(refusal_for_edit(pending, &edit, now).is_none(), "{edit:?}");
        }
        for step in [created(Some(DJ)), Recorded::Added { playlist: HOUSE, added: vec![9], entries: vec![] }, Recorded::Renamed { id: HOUSE, from: "a".into(), to: "b".into() }] {
            assert!(refusal_for_step(&made, &step, None, now).is_none());
            assert!(refusal_for_step(&appended, &step, None, now).is_none());
        }
        // A delete counts what it deletes against Music's library: it waits.
        assert_eq!(
            refusal_for_edit(&made, &MusicEdit::DeletePlaylist { id: NEW }, now).unwrap(),
            "Wait a moment: Music's library hasn't shown “New Playlist stage1 A” yet."
        );
        assert!(refusal_for_edit(&made, &MusicEdit::DeleteFolder { id: DJ }, now).is_some(), "something waits in it");
        // A folder's undo waits for the folder and what waits in it, not beside it.
        let folder = Recorded::Created { id: 0x66, parent: Some(DJ), name: "F".into(), folder: true };
        assert!(refusal_for_step(&[Awaited::of(&folder, "New Folder".into(), now)], &folder, None, now).is_some());
        let inside = vec![Awaited::of(&Recorded::Created { id: 0xC, parent: Some(0x66), name: "C".into(), folder: false }, "New C".into(), now)];
        assert!(refusal_for_step(&inside, &folder, None, now).is_some());
        let beside = vec![Awaited::of(&Recorded::Created { id: 0xB, parent: Some(DJ), name: "B".into(), folder: true }, "New B".into(), now)];
        assert!(refusal_for_step(&beside, &folder, None, now).is_none());
        // A just-made playlist the library lists with entries Music has
        // since removed: its undo waits, as the two reads would disagree.
        let made_one = vec![Awaited::of(&created(Some(DJ)), "New".into(), now)];
        let stale = read(&[(NEW, Some(DJ), "stage1 A", 2)]);
        assert!(refusal_for_step(&made_one, &created(Some(DJ)), Some(&stale), now).is_some());
        assert!(refusal_for_step(&made_one, &created(Some(DJ)), Some(&read(&[(NEW, Some(DJ), "stage1 A", 0)])), now).is_none());
        // Never past the wait.
        assert!(refusal_for_step(&inside, &folder, None, now + WAIT_FOR).is_none());
    }

    #[test]
    fn a_hold_a_suspension_or_another_music_lets_go_of_what_was_confirmed() {
        let now = Instant::now();
        let one = MusicProcess { pid: 7, launched_ms: 1 };
        let again = MusicProcess { pid: 7, launched_ms: 2 };
        let mut pending = vec![
            Awaited::of(&created(Some(DJ)), "New".into(), now).in_process(Some(one)),
            Awaited::of(&Recorded::Renamed { id: HOUSE, from: "a".into(), to: "b".into() }, "Rename".into(), now).in_process(Some(one)),
        ];
        prune(&mut pending, &|id| id == HOUSE, false, Some(one));
        assert_eq!(pending.iter().map(|a| a.object).collect::<Vec<_>>(), [NEW]);
        prune(&mut pending, &|_| false, false, Some(again));
        assert_eq!(pending, [], "Music was relaunched");
        let mut pending = vec![Awaited::of(&created(Some(DJ)), "New".into(), now)];
        prune(&mut pending, &|_| false, true, None);
        assert_eq!(pending, [], "suspended");
        let mut pending = vec![Awaited::of(&created(Some(DJ)), "New".into(), now)];
        forget(&mut pending, &[NEW]);
        assert_eq!(pending, []);
    }

    #[test]
    fn what_still_waits_after_the_wait_is_late_unless_it_applies_nothing() {
        let now = Instant::now();
        let raw = read(&[(HOUSE, None, "a", 0)]);
        let mut pending = vec![Awaited::of(&Recorded::Renamed { id: HOUSE, from: "a".into(), to: "b".into() }, "Rename “a”".into(), now)];
        assert_eq!(settle(&mut pending, Some(&raw), now + WAIT_FOR), vec!["Rename “a”".to_owned()]);
        // Renamed and renamed back, the library still at the start: nothing late.
        let mut round = vec![Awaited::of(&Recorded::Renamed { id: HOUSE, from: "a".into(), to: "b".into() }, "Rename".into(), now)];
        add(&mut round, Awaited::of(&Recorded::Renamed { id: HOUSE, from: "b".into(), to: "a".into() }, "Rename back".into(), now));
        assert_eq!(settle(&mut round, Some(&raw), now + WAIT_FOR), Vec::<String>::new());
        assert_eq!(round, []);
    }

    #[test]
    fn states_come_from_what_music_read_back_and_what_s5_checked() {
        let now = Instant::now();
        let shape = |tracks: &[u64]| Shape::of(tracks.iter());
        // A Remove's state before is the sequence it recorded.
        let removal = |entry, position, track| crate::music_link::Removal { entry, position, track };
        let removed = Recorded::Removed { playlist: HOUSE, before: vec![1, 2, 3], removed: vec![removal(4, 0, 1), removal(5, 1, 2)], entries: vec![(6, 3)] };
        let chain = Awaited::of(&removed, "Remove".into(), now).parts.entries.unwrap();
        assert_eq!(chain.states, vec![shape(&[1, 2, 3]), shape(&[3])]);
        // An Append's is what it holds without the entries just added.
        let added = Awaited::of(&Recorded::Added { playlist: HOUSE, added: vec![9], entries: vec![(1, 3), (9, 4)] }, "Add".into(), now);
        assert_eq!(added.parts.entries.unwrap().states, vec![shape(&[3]), shape(&[3, 4])]);
        assert_eq!(added.parts.rows.unwrap().entries, vec![(1, 3), (9, 4)]);
    }

    #[test]
    fn a_reorder_chained_onto_an_earlier_edit_keeps_its_middle_states() {
        let now = Instant::now();
        let shape = |tracks: &[u64]| Shape::of(tracks.iter());
        let state = |tracks: &[u64]| (tracks.len() as u64, order_hash(tracks.iter().copied()));
        let mut pending = Vec::new();
        add(&mut pending, Awaited::of(&Recorded::Added { playlist: HOUSE, added: vec![9], entries: vec![(1, 1), (2, 2), (9, 3)] }, "Add".into(), now));
        let reordered = Recorded::Reordered {
            playlist: HOUSE,
            before: vec![1, 2, 3],
            entries: vec![(4, 3), (5, 1), (6, 2)],
            states: vec![state(&[1, 2, 3]), state(&[2, 3, 1]), state(&[3, 1, 2])],
        };
        add(&mut pending, Awaited::of(&reordered, "Reorder".into(), now));
        let chain = pending[0].parts.entries.clone().unwrap();
        assert_eq!(chain.states, vec![shape(&[1, 2]), shape(&[1, 2, 3]), shape(&[2, 3, 1]), shape(&[3, 1, 2])]);
        // A read halfway through the reorder is waiting, not something else.
        assert_eq!(chain.judge(&shape(&[2, 3, 1]), eq), Judged::Waiting(2));
        assert_eq!(chain.judge(&shape(&[1, 2]), eq), Judged::Waiting(0));
        assert_eq!(chain.judge(&shape(&[3, 2, 1]), eq), Judged::Other, "an order it never passed through");
    }

    #[test]
    fn a_chain_waits_at_any_earlier_state_and_a_read_going_backwards_is_something_else() {
        let mut chain = Chain::new("A".to_owned(), "B".to_owned());
        chain.then(Chain::new("B".into(), "C".into()), same_str);
        assert_eq!(chain.judge(&"A".into(), same_str), Judged::Waiting(0));
        assert_eq!(chain.judge(&"B".into(), same_str), Judged::Waiting(1));
        assert_eq!(chain.judge(&"C".into(), same_str), Judged::Shown);
        assert_eq!(chain.judge(&"X".into(), same_str), Judged::Other);
        chain.seen = 1;
        assert_eq!(chain.judge(&"A".into(), same_str), Judged::Other, "the library went backwards");
        // Not from where it stands: it starts again.
        chain.then(Chain::new("Q".into(), "R".into()), same_str);
        assert_eq!(chain.states, vec!["Q".to_owned(), "R".to_owned()]);
        // A round trip waiting at its start applies nothing.
        let mut back = Chain::new("A".to_owned(), "B".to_owned());
        back.then(Chain::new("B".into(), "A".into()), same_str);
        assert!(!back.applies(&"A".into(), same_str));
        assert!(back.applies(&"B".into(), same_str) || back.judge(&"B".into(), same_str) == Judged::Waiting(1));
    }

    fn playlist(id: u64, parent: Option<u64>, name: &str, kind: MusicPlaylistKind, items: Vec<u64>) -> MusicPlaylist {
        MusicPlaylist { id, parent, name: name.into(), kind, items }
    }

    fn library() -> Arc<MusicSnapshot> {
        let mut files = HashMap::new();
        files.insert(1, Some(PathBuf::from("/m/1.mp3")));
        files.insert(2, None);
        Arc::new(MusicSnapshot {
            playlists: vec![
                playlist(DJ, None, "DJ", MusicPlaylistKind::Folder, vec![]),
                playlist(HOUSE, Some(DJ), "HOUSE", MusicPlaylistKind::Playlist, vec![1, 2]),
            ],
            files,
        })
    }

    #[test]
    fn the_view_draws_what_music_confirmed_only_while_the_raw_read_lags() {
        let now = Instant::now();
        let raw = library();
        // Nothing waiting: the raw read itself, not a copy.
        assert!(Arc::ptr_eq(Confirmed::of(&raw, &[], now).view(), &raw));
        let mut pending = Vec::new();
        // A folder made in DJ, and a playlist made in it: drawn in order.
        add(&mut pending, Awaited::of(&Recorded::Created { id: 0xF2, parent: Some(DJ), name: "Sets".into(), folder: true }, "New Folder".into(), now));
        add(&mut pending, Awaited::of(&Recorded::Created { id: NEW, parent: Some(0xF2), name: "Opener".into(), folder: false }, "New Playlist".into(), now));
        // Songs added to HOUSE, one Music has a file for only through the drop.
        let appended = Awaited::of(&Recorded::Added { playlist: HOUSE, added: vec![30], entries: vec![(10, 1), (20, 2), (30, 7)] }, "Add".into(), now)
            .with_files(vec![(7, PathBuf::from("/m/7.mp3"))]);
        assert_eq!(appended.tracks_without_files(Some(&raw)), vec![7]);
        add(&mut pending, appended);
        add(&mut pending, Awaited::of(&Recorded::Renamed { id: DJ, from: "DJ".into(), to: "DJs".into() }, "Rename".into(), now));
        let confirmed = Confirmed::of(&raw, &pending, now);
        let view = confirmed.view();
        let find = |id| view.playlists.iter().find(|p| p.id == id).unwrap();
        assert_eq!(find(0xF2).parent, Some(DJ));
        assert_eq!(find(NEW).parent, Some(0xF2));
        assert_eq!(find(NEW).kind, MusicPlaylistKind::Playlist);
        assert_eq!(find(HOUSE).items, vec![1, 2, 7]);
        assert_eq!(view.files.get(&7), Some(&Some(PathBuf::from("/m/7.mp3"))));
        assert_eq!(view.files.get(&2), Some(&None), "a file the raw read lacks stays lacking");
        assert_eq!(find(DJ).name, "DJs");
        let marks = confirmed.marks();
        assert_eq!(marks[&NEW].badge, Badge::New);
        assert!(marks[&NEW].resort);
        assert_eq!(marks[&HOUSE].badge, Badge::Changed);
        assert!(!marks[&HOUSE].resort);
        assert_eq!(marks[&DJ].renamed_from.as_deref(), Some("DJ"));
        // The raw read showing the edits: drawn as it shows them, nothing marked.
        let shown = Arc::new(MusicSnapshot {
            playlists: vec![
                playlist(DJ, None, "DJs", MusicPlaylistKind::Folder, vec![]),
                playlist(HOUSE, Some(DJ), "HOUSE", MusicPlaylistKind::Playlist, vec![1, 2, 7]),
                playlist(0xF2, Some(DJ), "Sets", MusicPlaylistKind::Folder, vec![]),
                playlist(NEW, Some(0xF2), "Opener", MusicPlaylistKind::Playlist, vec![]),
            ],
            files: HashMap::new(),
        });
        assert!(Confirmed::of(&shown, &pending, now).marks().is_empty());
        settle(&mut pending, Some(&shown), now);
        assert_eq!(pending, []);
    }

    #[test]
    fn something_else_in_the_raw_read_or_a_missing_folder_draws_the_raw_read() {
        let now = Instant::now();
        let raw = library();
        // HOUSE changed on the phone meanwhile: neither before nor after.
        let mut pending = vec![Awaited::of(&Recorded::Added { playlist: HOUSE, added: vec![30], entries: vec![(10, 5), (30, 7)] }, "Add".into(), now)];
        // A playlist made in a folder the raw read doesn't list.
        add(&mut pending, Awaited::of(&Recorded::Created { id: NEW, parent: Some(0x99), name: "Lost".into(), folder: false }, "New".into(), now));
        let confirmed = Confirmed::of(&raw, &pending, now);
        assert!(Arc::ptr_eq(confirmed.view(), &raw));
        assert!(confirmed.marks().is_empty());
        // Past the wait, nothing is drawn either.
        let late = vec![Awaited::of(&Recorded::Renamed { id: HOUSE, from: "HOUSE".into(), to: "x".into() }, "Rename".into(), now)];
        assert!(Confirmed::of(&raw, &late, now + WAIT_FOR).marks().is_empty());
        // An undone Create still listed is drawn as deleted, where it is.
        let undone = vec![Awaited::of(&Recorded::Deleted { id: HOUSE, parent: Some(DJ), name: "HOUSE".into(), folder: false }, "Undo".into(), now)];
        assert_eq!(Confirmed::of(&raw, &undone, now).marks()[&HOUSE].badge, Badge::Deleted);
        // Made then undone, never listed: nothing drawn.
        let mut both = vec![Awaited::of(&Recorded::Created { id: NEW, parent: Some(DJ), name: "x".into(), folder: false }, "New".into(), now)];
        add(&mut both, Awaited::of(&Recorded::Deleted { id: NEW, parent: Some(DJ), name: "x".into(), folder: false }, "Undo".into(), now));
        assert!(Confirmed::of(&raw, &both, now).marks().is_empty());
    }

    #[test]
    fn an_undone_create_shown_goes_quietly_and_a_playlist_that_vanished_is_something_else() {
        let now = Instant::now();
        let mut undone = Awaited::of(&Recorded::Deleted { id: NEW, parent: Some(DJ), name: "x".into(), folder: false }, "Undo".into(), now);
        assert!(undone.judge(&read(&[])), "shown as meant");
        assert!(undone.parts.is_empty());
        let mut renamed = Awaited::of(&Recorded::Renamed { id: HOUSE, from: "A".into(), to: "B".into() }, "Rename".into(), now);
        assert!(!renamed.judge(&read(&[])), "gone from Music: something else");
        // The rest of what Music read back, each as its part.
        let moved = Awaited::of(&Recorded::Moved { id: HOUSE, from: DJ, to: NEW }, "Move".into(), now);
        assert_eq!(moved.parts.parent.unwrap().states, vec![Some(DJ), Some(NEW)]);
        let made = Awaited::of(&Recorded::Created { id: NEW, parent: None, name: "F".into(), folder: true }, "New".into(), now);
        assert_eq!(made.parts.exists.unwrap().states, vec![false, true]);
        assert_eq!(made.parts.made, Some(Made { parent: None, name: "F".into(), folder: true }));
    }

    /// No `Deref` makes the view pass for a library read, and only the
    /// drawing code and the edit pipeline (`music_link`) reach it, never a
    /// witness module; in `run`, the raw read is what `known_for` gets.
    #[test]
    fn only_the_drawing_code_and_the_pipeline_read_the_confirmed_view() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let here = std::fs::read_to_string(dir.join("music_pending.rs")).unwrap();
        assert!(!here.contains(&["impl Deref for", " Confirmed"].concat()) && !here.contains(&["impl std::ops::Deref for", " Confirmed"].concat()));
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.extension().is_none_or(|e| e != "rs") || name.ends_with("_tests.rs") || ["music_pending.rs", "itunes_link.rs", "music_link.rs"].contains(&name.as_str()) {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            assert!(!source.contains("Confirmed::of") && !source.contains("itunes_link::confirmed("), "{name} reads the confirmed view");
        }
        let pipeline = std::fs::read_to_string(dir.join("music_link.rs")).unwrap();
        assert!(pipeline.contains("let known = known_for(edit, &raw, ticked);"));
    }

    #[test]
    fn files_are_found_in_the_drop_index_by_track() {
        let index: HashMap<PathBuf, Vec<u64>> = [(PathBuf::from("/m/a.mp3"), vec![7]), (PathBuf::from("/m/b.mp3"), vec![8, 9])].into_iter().collect();
        let mut found = files_in(&index, &[9, 7, 4]);
        found.sort();
        assert_eq!(found, vec![(7, PathBuf::from("/m/a.mp3")), (9, PathBuf::from("/m/b.mp3"))]);
        assert_eq!(files_in(&index, &[]), vec![]);
    }
}
