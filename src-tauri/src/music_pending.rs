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
//! Display only, for now (b1): nothing here is a precondition for an edit;
//! every `expected` comes from the raw read, and nothing is kept across a
//! restart. It does refuse a second edit, or an Undo or Redo, on what is
//! still waiting, rather than letting it be refused later against a read
//! that lags.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::itunes_link::{MusicPlaylist, MusicPlaylistKind, MusicSnapshot};
use crate::music_link::{order_hash, same_name, Expected, MusicEdit, Recorded};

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

    /// Goes on from the last state when `before` is it; otherwise starts again.
    fn then(&mut self, before: T, after: T, same: impl Fn(&T, &T) -> bool) {
        if same(self.last(), &before) {
            self.states.push(after);
        } else {
            *self = Self::new(before, after);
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
    pub parts: Parts,
}

impl Parts {
    /// What a sent edit Music read back as meant changed, and its object.
    /// `before` is the playlist's state the edit was checked against (S5),
    /// which a Remove's read-back can't give: its removed entries' places.
    fn of(recorded: &Recorded, before: Option<&Expected>) -> (u64, Self) {
        let none = Self::default();
        let shape_before = |count_now: usize, more: usize| match before {
            Some(Expected::Playlist { count, order, .. }) if *count == (count_now + more) as u64 => Some(Shape { count: *count, order: order.clone() }),
            _ => None,
        };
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
            Recorded::Removed { playlist, removed, entries } => entries_part(*playlist, entries, shape_before(entries.len(), removed.len())),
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
        fn join<T>(old: &mut Option<Chain<T>>, new: Option<Chain<T>>, same: impl Fn(&T, &T) -> bool) {
            let Some(new) = new else { return };
            let mut states = new.states.into_iter();
            let (Some(before), Some(after)) = (states.next(), states.next()) else { return };
            match old {
                Some(chain) => chain.then(before, after, same),
                None => *old = Some(Chain::new(before, after)),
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
    /// What a sent edit that Music read back as meant leaves waiting, given
    /// the state it was checked against (S5).
    #[must_use]
    pub fn of(recorded: &Recorded, before: Option<&Expected>, label: String, at: Instant) -> Self {
        let (object, parts) = Parts::of(recorded, before);
        Self { object, label, at, parts }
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
    fn live(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.at) < WAIT_FOR
    }

    /// Whether an edit or step on `ids` (and, with `top`, on the top
    /// level's child list) would act on what this hasn't shown yet.
    fn blocks(&self, ids: &[u64], top: bool) -> bool {
        ids.contains(&self.object) || self.parts.parents().iter().any(|p| p.map_or(top, |p| ids.contains(&p)))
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
            held.parts.then(awaited.parts);
        }
        None => pending.push(awaited),
    }
}

/// Lets go of what a read no longer shows waiting, of what the read shows
/// something else for, and of what has waited past [`WAIT_FOR`] (logged).
pub fn settle(pending: &mut Vec<Awaited>, read: Option<&MusicSnapshot>, now: Instant) {
    pending.retain_mut(|a| {
        if !a.live(now) {
            tracing::warn!(target: "music_link", edit = %a.label, "Music's library still doesn't show an edit Music confirmed");
            return false;
        }
        let Some(read) = read else { return true };
        if !a.judge(read) {
            tracing::info!(target: "music_link", edit = %a.label, "Music's library shows something else; its confirmed state is let go");
            return false;
        }
        !a.parts.is_empty()
    });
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

    /// The library as drawn. Never an edit's precondition in b1.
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

/// Why an edit must wait, if it acts on something still waiting.
#[must_use]
pub fn refusal_for_edit(pending: &[Awaited], edit: &MusicEdit, now: Instant) -> Option<String> {
    match edit {
        // A Create only adds to its folder, so siblings still waiting don't
        // stop it; the folder itself still waiting does.
        MusicEdit::CreatePlaylist { parent, .. } | MusicEdit::CreateFolder { parent, .. } => itself_waiting(pending, parent.as_slice(), now),
        // A Move or a Rename reads its playlist or folder, and a Move its
        // destination, by identity only (`Reads::Identity`): what waits
        // inside them doesn't stop it.
        MusicEdit::Move { id, into } => itself_waiting(pending, &[*id, *into], now),
        MusicEdit::Rename { id, .. } => itself_waiting(pending, &[*id], now),
        // An Append or Remove reads the playlist's entries; a delete counts
        // what it holds.
        _ => refusal(pending, &edit.touched(), false, now),
    }
}

/// Why an Undo or Redo of `recorded` must wait, if it acts on something
/// still waiting. The same rules as [`refusal_for_edit`], for the edit the
/// step sends.
#[must_use]
pub fn refusal_for_step(pending: &[Awaited], recorded: &Recorded, now: Instant) -> Option<String> {
    match recorded {
        // Undoing a playlist's Create deletes that one empty playlist, and
        // redoing any Create (a `Deleted`, folder or not) makes one again:
        // neither reads what its folder holds, so siblings still waiting
        // don't stop it. The object itself, or its folder itself, does.
        Recorded::Created { id, parent, folder: false, .. } | Recorded::Deleted { id, parent, .. } => {
            itself_waiting(pending, &[Some(*id), *parent].into_iter().flatten().collect::<Vec<_>>(), now)
        }
        // A Rename or Move back reads by identity only.
        Recorded::Renamed { id, .. } => itself_waiting(pending, &[*id], now),
        Recorded::Moved { id, from, to } => itself_waiting(pending, &[*id, *from, *to], now),
        // Undoing a folder's Create counts what it holds, so anything still
        // waiting in it, or beside it, stops it.
        Recorded::Created { id, parent, folder: true, .. } => {
            refusal(pending, &[Some(*id), *parent].into_iter().flatten().collect::<Vec<_>>(), parent.is_none(), now)
        }
        // An Append's or Remove's undo reads the playlist's entries.
        Recorded::Added { playlist, .. } | Recorded::Removed { playlist, .. } => refusal(pending, &[*playlist], false, now),
    }
}

/// Something in `objects` itself still waiting (made, renamed or moved a
/// moment ago, so not in the state the window shows), not counting what
/// waits inside it.
fn itself_waiting(pending: &[Awaited], objects: &[u64], now: Instant) -> Option<String> {
    first_waiting(pending, now, |a| objects.contains(&a.object))
}

/// Something waiting on `ids` or inside them (with `top`, in the top
/// level's child list).
fn refusal(pending: &[Awaited], ids: &[u64], top: bool, now: Instant) -> Option<String> {
    first_waiting(pending, now, |a| a.blocks(ids, top))
}

/// Never past [`WAIT_FOR`], whether or not anything has settled it since.
fn first_waiting(pending: &[Awaited], now: Instant, blocks: impl Fn(&Awaited) -> bool) -> Option<String> {
    pending
        .iter()
        .find(|a| a.live(now) && blocks(a))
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
        add(&mut pending, Awaited::of(&created(Some(DJ)), None, "New Playlist".into(), now));
        add(&mut pending, Awaited::of(&Recorded::Added { playlist: HOUSE, added: vec![7, 8], entries: vec![(1, 1), (7, 2), (8, 3)] }, None, "Add".into(), now));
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
        let mut pending = vec![Awaited::of(&Recorded::Renamed { id: HOUSE, from: "A".into(), to: "B".into() }, None, "Rename".into(), now)];
        // Renamed again on the phone: neither before nor after; let go.
        settle(&mut pending, Some(&read(&[(HOUSE, None, "C", 0)])), now);
        assert_eq!(pending, []);
        let mut pending = vec![Awaited::of(&Recorded::Moved { id: HOUSE, from: DJ, to: NEW }, None, "Move".into(), now)];
        settle(&mut pending, None, now + WAIT_FOR);
        assert_eq!(pending, []);
        let mut pending = vec![Awaited::of(&Recorded::Deleted { id: NEW, parent: Some(DJ), name: "x".into(), folder: false }, None, "Undo".into(), now)];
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
    fn a_refusal_never_outlasts_the_wait_and_a_move_reads_its_folders_by_identity() {
        let now = Instant::now();
        let pending = vec![Awaited::of(&Recorded::Moved { id: HOUSE, from: DJ, to: 0x77 }, None, "Move".into(), now)];
        // Another playlist moved into either folder: HOUSE waiting there doesn't stop it.
        for folder in [DJ, 0x77] {
            assert!(refusal_for_edit(&pending, &MusicEdit::Move { id: 0x88, into: folder }, now).is_none());
            assert!(refusal_for_edit(&pending, &MusicEdit::Rename { id: folder, name: "x".into() }, now).is_none());
        }
        // HOUSE itself, or a folder itself waiting, does.
        assert!(refusal_for_edit(&pending, &MusicEdit::Move { id: HOUSE, into: 0x99 }, now).is_some());
        assert!(refusal_for_step(&pending, &Recorded::Renamed { id: HOUSE, from: "a".into(), to: "b".into() }, now).is_some());
        let renamed = vec![Awaited::of(&Recorded::Renamed { id: 0x77, from: "a".into(), to: "b".into() }, None, "Rename".into(), now)];
        assert!(refusal_for_edit(&renamed, &MusicEdit::Move { id: 0x88, into: 0x77 }, now).is_some());
        assert!(refusal_for_step(&renamed, &Recorded::Moved { id: 0x88, from: 0x77, to: DJ }, now).is_some());
        // A delete of a folder still counts what waits in it.
        assert!(refusal_for_edit(&pending, &MusicEdit::DeleteFolder { id: DJ }, now).is_some());
        assert!(refusal_for_edit(&pending, &MusicEdit::Rename { id: HOUSE, name: "x".into() }, now + WAIT_FOR).is_none());
        // A newer edit on the same object joins the older one's parts.
        let mut pending = pending;
        add(&mut pending, Awaited::of(&Recorded::Renamed { id: HOUSE, from: "a".into(), to: "b".into() }, None, "Rename".into(), now));
        assert_eq!(pending.len(), 1);
        assert!(pending[0].parts.named.is_some() && pending[0].parts.parent.is_some());
        // Redo of an undone Create makes a new playlist: that one waits.
        let redone = vec![Awaited::of(&Recorded::Created { id: 0x55, parent: Some(DJ), name: "A".into(), folder: false }, None, "New".into(), now)];
        assert!(refusal_for_step(&redone, &Recorded::Created { id: 0x55, parent: Some(DJ), name: "A".into(), folder: false }, now).is_some());
    }

    #[test]
    fn an_edit_or_step_on_what_waits_or_its_folder_is_refused() {
        let now = Instant::now();
        let pending = vec![Awaited::of(&created(Some(DJ)), None, "New Playlist stage1 A".into(), now)];
        let rename = MusicEdit::Rename { id: NEW, name: "x".into() };
        assert_eq!(refusal_for_edit_now(&pending, &rename).unwrap(), "Wait a moment: Music's library hasn't shown “New Playlist stage1 A” yet.");
        // Another Create in the same folder goes ahead: it only adds.
        assert!(refusal_for_edit_now(&pending, &MusicEdit::CreatePlaylist { parent: Some(DJ), name: "B".into() }).is_none());
        // One inside the folder still waiting does not.
        let folder = vec![Awaited::of(&Recorded::Created { id: 0x66, parent: Some(DJ), name: "F".into(), folder: true }, None, "New Folder F".into(), now)];
        assert!(refusal_for_edit_now(&folder, &MusicEdit::CreatePlaylist { parent: Some(0x66), name: "B".into() }).is_some());
        assert!(refusal_for_edit_now(&pending, &MusicEdit::CreatePlaylist { parent: None, name: "B".into() }).is_none());
        assert!(refusal_for_edit_now(&pending, &MusicEdit::Append { playlist: HOUSE, tracks: vec![1] }).is_none());
        // Undo of that Create waits; an undo elsewhere doesn't.
        assert!(refusal_for_step_now(&pending, &created(Some(DJ))).is_some());
        assert!(refusal_for_step_now(&pending, &Recorded::Renamed { id: HOUSE, from: "a".into(), to: "b".into() }).is_none());
        // At the top level, the top's child list is what waits.
        let top = vec![Awaited::of(&created(None), None, "New".into(), now)];
        assert!(refusal_for_edit_now(&top, &MusicEdit::CreateFolder { parent: None, name: "F".into() }).is_none());
        assert!(refusal_for_step_now(&top, &Recorded::Created { id: 0x99, parent: None, name: "y".into(), folder: true }).is_some());
    }

    #[test]
    fn a_playlists_create_or_its_undo_waits_only_for_itself_or_its_folder_itself() {
        let now = Instant::now();
        let step = |pending: &[Awaited], record: Recorded| refusal_for_step(pending, &record, now);
        let a = |parent| Recorded::Created { id: 0xA, parent, name: "A".into(), folder: false };
        // Two Creates in DJ, then ⌘Z twice: B's undo still waiting doesn't stop A's.
        let b_undone = vec![Awaited::of(&Recorded::Deleted { id: 0xB, parent: Some(DJ), name: "B".into(), folder: false }, None, "Undo B".into(), now)];
        assert!(step(&b_undone, a(Some(DJ))).is_none());
        // Nor its Redo, which makes B again beside A.
        assert!(step(&b_undone, Recorded::Deleted { id: 0xA, parent: Some(DJ), name: "A".into(), folder: false }).is_none());
        // A playlist's own Append still waiting stops its Rename: S5 would
        // refuse it on the count.
        let appended = vec![Awaited::of(&Recorded::Added { playlist: HOUSE, added: vec![9], entries: vec![(9, 1)] }, None, "Add".into(), now)];
        assert!(refusal_for_edit(&appended, &MusicEdit::Rename { id: HOUSE, name: "x".into() }, now).is_some());
        // A folder's Redo only adds too.
        assert!(step(&b_undone, Recorded::Deleted { id: 0xA, parent: Some(DJ), name: "A".into(), folder: true }).is_none());
        // At the top level too: the top's child list isn't what it reads.
        let top = vec![Awaited::of(&created(None), None, "New".into(), now)];
        assert!(step(&top, a(None)).is_none());
        // A itself waiting, or DJ itself (renamed a moment ago), does stop it.
        assert!(step(&[Awaited::of(&a(Some(DJ)), None, "New A".into(), now)], a(Some(DJ))).is_some());
        let dj_renamed = vec![Awaited::of(&Recorded::Renamed { id: DJ, from: "DJ".into(), to: "DJs".into() }, None, "Rename".into(), now)];
        assert!(step(&dj_renamed, a(Some(DJ))).is_some());
        assert!(step(&dj_renamed, Recorded::Deleted { id: 0xA, parent: Some(DJ), name: "A".into(), folder: true }).is_some());
        // Undoing a folder's Create still waits for what is waiting in it.
        let inside = vec![Awaited::of(&Recorded::Created { id: 0xC, parent: Some(0x66), name: "C".into(), folder: false }, None, "New C".into(), now)];
        assert!(step(&inside, Recorded::Created { id: 0x66, parent: Some(DJ), name: "F".into(), folder: true }).is_some());
        // Past the wait, nothing stops it.
        assert!(refusal_for_step(&dj_renamed, &a(Some(DJ)), now + WAIT_FOR).is_none());
    }

    #[test]
    fn states_come_from_what_music_read_back_and_what_s5_checked() {
        let now = Instant::now();
        let shape = |tracks: &[u64]| Shape::of(tracks.iter());
        // A Remove's state before is what S5 checked; one of another count is not trusted.
        let was = Expected::Playlist { id: HOUSE, name: "HOUSE".into(), parent: None, count: 3, order: order_hash([1, 2, 3]) };
        let removed = Recorded::Removed { playlist: HOUSE, removed: vec![(4, 1), (5, 2)], entries: vec![(6, 3)] };
        let chain = Awaited::of(&removed, Some(&was), "Remove".into(), now).parts.entries.unwrap();
        assert_eq!(chain.states, vec![shape(&[1, 2, 3]), shape(&[3])]);
        let other = Expected::Playlist { id: HOUSE, name: "HOUSE".into(), parent: None, count: 9, order: "x".into() };
        assert!(Awaited::of(&removed, Some(&other), "Remove".into(), now).parts.entries.is_none());
        // An Append's is what it holds without the entries just added.
        let added = Awaited::of(&Recorded::Added { playlist: HOUSE, added: vec![9], entries: vec![(1, 3), (9, 4)] }, None, "Add".into(), now);
        assert_eq!(added.parts.entries.unwrap().states, vec![shape(&[3]), shape(&[3, 4])]);
        assert_eq!(added.parts.rows.unwrap().entries, vec![(1, 3), (9, 4)]);
    }

    #[test]
    fn a_chain_waits_at_any_earlier_state_and_a_read_going_backwards_is_something_else() {
        let mut chain = Chain::new("A".to_owned(), "B".to_owned());
        chain.then("B".into(), "C".into(), same_str);
        assert_eq!(chain.judge(&"A".into(), same_str), Judged::Waiting(0));
        assert_eq!(chain.judge(&"B".into(), same_str), Judged::Waiting(1));
        assert_eq!(chain.judge(&"C".into(), same_str), Judged::Shown);
        assert_eq!(chain.judge(&"X".into(), same_str), Judged::Other);
        chain.seen = 1;
        assert_eq!(chain.judge(&"A".into(), same_str), Judged::Other, "the library went backwards");
        // Not from where it stands: it starts again.
        chain.then("Q".into(), "R".into(), same_str);
        assert_eq!(chain.states, vec!["Q".to_owned(), "R".to_owned()]);
        // A round trip waiting at its start applies nothing.
        let mut back = Chain::new("A".to_owned(), "B".to_owned());
        back.then("B".into(), "A".into(), same_str);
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
        add(&mut pending, Awaited::of(&Recorded::Created { id: 0xF2, parent: Some(DJ), name: "Sets".into(), folder: true }, None, "New Folder".into(), now));
        add(&mut pending, Awaited::of(&Recorded::Created { id: NEW, parent: Some(0xF2), name: "Opener".into(), folder: false }, None, "New Playlist".into(), now));
        // Songs added to HOUSE, one Music has a file for only through the drop.
        let appended = Awaited::of(&Recorded::Added { playlist: HOUSE, added: vec![30], entries: vec![(10, 1), (20, 2), (30, 7)] }, None, "Add".into(), now)
            .with_files(vec![(7, PathBuf::from("/m/7.mp3"))]);
        assert_eq!(appended.tracks_without_files(Some(&raw)), vec![7]);
        add(&mut pending, appended);
        add(&mut pending, Awaited::of(&Recorded::Renamed { id: DJ, from: "DJ".into(), to: "DJs".into() }, None, "Rename".into(), now));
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
        let mut pending = vec![Awaited::of(&Recorded::Added { playlist: HOUSE, added: vec![30], entries: vec![(10, 5), (30, 7)] }, None, "Add".into(), now)];
        // A playlist made in a folder the raw read doesn't list.
        add(&mut pending, Awaited::of(&Recorded::Created { id: NEW, parent: Some(0x99), name: "Lost".into(), folder: false }, None, "New".into(), now));
        let confirmed = Confirmed::of(&raw, &pending, now);
        assert!(Arc::ptr_eq(confirmed.view(), &raw));
        assert!(confirmed.marks().is_empty());
        // Past the wait, nothing is drawn either.
        let late = vec![Awaited::of(&Recorded::Renamed { id: HOUSE, from: "HOUSE".into(), to: "x".into() }, None, "Rename".into(), now)];
        assert!(Confirmed::of(&raw, &late, now + WAIT_FOR).marks().is_empty());
        // An undone Create still listed is drawn as deleted, where it is.
        let undone = vec![Awaited::of(&Recorded::Deleted { id: HOUSE, parent: Some(DJ), name: "HOUSE".into(), folder: false }, None, "Undo".into(), now)];
        assert_eq!(Confirmed::of(&raw, &undone, now).marks()[&HOUSE].badge, Badge::Deleted);
        // Made then undone, never listed: nothing drawn.
        let mut both = vec![Awaited::of(&Recorded::Created { id: NEW, parent: Some(DJ), name: "x".into(), folder: false }, None, "New".into(), now)];
        add(&mut both, Awaited::of(&Recorded::Deleted { id: NEW, parent: Some(DJ), name: "x".into(), folder: false }, None, "Undo".into(), now));
        assert!(Confirmed::of(&raw, &both, now).marks().is_empty());
    }

    #[test]
    fn an_undone_create_shown_goes_quietly_and_a_playlist_that_vanished_is_something_else() {
        let now = Instant::now();
        let mut undone = Awaited::of(&Recorded::Deleted { id: NEW, parent: Some(DJ), name: "x".into(), folder: false }, None, "Undo".into(), now);
        assert!(undone.judge(&read(&[])), "shown as meant");
        assert!(undone.parts.is_empty());
        let mut renamed = Awaited::of(&Recorded::Renamed { id: HOUSE, from: "A".into(), to: "B".into() }, None, "Rename".into(), now);
        assert!(!renamed.judge(&read(&[])), "gone from Music: something else");
        // The rest of what Music read back, each as its part.
        let moved = Awaited::of(&Recorded::Moved { id: HOUSE, from: DJ, to: NEW }, None, "Move".into(), now);
        assert_eq!(moved.parts.parent.unwrap().states, vec![Some(DJ), Some(NEW)]);
        let made = Awaited::of(&Recorded::Created { id: NEW, parent: None, name: "F".into(), folder: true }, None, "New".into(), now);
        assert_eq!(made.parts.exists.unwrap().states, vec![false, true]);
        assert_eq!(made.parts.made, Some(Made { parent: None, name: "F".into(), folder: true }));
    }

    /// The view is drawn only: no `Deref` makes it pass for a library read,
    /// and only the drawing code reaches its snapshot.
    #[test]
    fn only_the_drawing_code_reads_the_confirmed_view() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let here = std::fs::read_to_string(dir.join("music_pending.rs")).unwrap();
        assert!(!here.contains(&["impl Deref for", " Confirmed"].concat()) && !here.contains(&["impl std::ops::Deref for", " Confirmed"].concat()));
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.extension().is_none_or(|e| e != "rs") || ["music_pending.rs", "itunes_link.rs"].contains(&name.as_str()) {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            assert!(!source.contains("Confirmed::of") && !source.contains("itunes_link::confirmed("), "{name} reads the confirmed view");
        }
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
