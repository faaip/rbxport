//! The iTunes section: Music.app's own playlists, read live, beside the
//! Collection the way rekordbox shows its iTunes tree.
//!
//! Off unless View › Layout › Media Browser › iTunes is on. Until the window
//! asks, nothing here loads iTunesLibrary.framework, observes a notification
//! or causes a privacy prompt: the framework is `dlopen`ed on the first
//! [`itunes_library`] call, so the binary does not even link it.
//!
//! Read-only. Nothing in this module writes to Music; a playlist opens as the
//! Explorer opens a folder — its files matched against the Collection, the
//! rest as loose `file:` rows — so a track joins the Collection only when it
//! is used (dragged, loaded, exported), as rekordbox's iTunes node does.
//! Entries with no local file (an Apple Music catalog song, or one not
//! downloaded) are left out of the view and counted instead.
//!
//! Music is the only source of truth: the snapshot here is replaced whole by
//! each read and never edited. A change in Music is heard through
//! `ITLibraryDidChangeNotification` (macOS 13+), and the window also asks
//! again when it comes to the front, which covers 11 and 12 without polling.
//! See docs/plans/music-app-live-link.md.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::State;

use crate::commands::blocking;
use crate::dto::{ViewHandleDto, ViewSpecDto};
use crate::error::{AppError, AppResult, ErrorKind};
use crate::state::AppState;

/// One Music playlist or folder, as read. Persistent IDs are written as 16
/// hex digits, as Music shows them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicPlaylist {
    #[serde(rename = "persistentId", with = "hex_id")]
    pub id: u64,
    #[serde(rename = "parentId", with = "hex_option")]
    pub parent: Option<u64>,
    pub name: String,
    pub kind: MusicPlaylistKind,
    /// Entries in Music's play order, by track persistent ID, hidden ones
    /// too. A folder's own list is Music's union of its children and is not
    /// read: it is empty.
    #[serde(with = "hex_list")]
    pub items: Vec<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MusicPlaylistKind {
    Folder,
    Playlist,
    /// A smart playlist: shown, never editable.
    Smart,
}

/// Music's library at one moment. Replaced whole by every read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MusicSnapshot {
    /// User playlists and folders in Music's own order. Built-in lists
    /// (Music, Recently Added, Genius…) are left out, as rekordbox leaves them.
    pub playlists: Vec<MusicPlaylist>,
    /// Each track that appears in one of them, and its local file if it has
    /// one. `None` is an entry with no file on this Mac.
    pub files: HashMap<u64, Option<PathBuf>>,
}

/// A persistent ID as Music writes it: 16 hex digits.
#[must_use]
pub fn hex(persistent_id: u64) -> String {
    format!("{persistent_id:016X}")
}

/// A persistent ID from its hex form, as a number: IDs are compared as
/// `u64`, never as text, since padding and case are not Music's promise.
#[must_use]
pub fn parse_hex(text: &str) -> Option<u64> {
    u64::from_str_radix(text, 16).ok()
}

/// The node id a Music playlist has in the tree and on the wire.
#[must_use]
pub fn node_id(persistent_id: u64) -> String {
    format!("music:{}", hex(persistent_id))
}

/// The persistent ID behind a node id.
#[must_use]
pub fn parse_node_id(id: &str) -> Option<u64> {
    parse_hex(id.strip_prefix("music:")?)
}

fn bad_hex<E: serde::de::Error>(text: &str) -> E {
    E::custom(format!("not a persistent ID: {text}"))
}

pub(crate) mod hex_id {
    use serde::{Deserialize, Deserializer, Serializer};

    #[allow(clippy::trivially_copy_pass_by_ref, reason = "serde's `with` passes a reference to the field")]
    pub fn serialize<S: Serializer>(id: &u64, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&super::hex(*id))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
        let text = String::deserialize(d)?;
        super::parse_hex(&text).ok_or_else(|| super::bad_hex(&text))
    }
}

pub(crate) mod hex_option {
    use serde::{Deserialize, Deserializer, Serializer};

    #[allow(clippy::ref_option, reason = "serde's `with` passes a reference to the field")]
    pub fn serialize<S: Serializer>(id: &Option<u64>, s: S) -> Result<S::Ok, S::Error> {
        match id {
            Some(id) => s.serialize_some(&super::hex(*id)),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
        Option::<String>::deserialize(d)?.map(|text| super::parse_hex(&text).ok_or_else(|| super::bad_hex(&text))).transpose()
    }
}

pub(crate) mod hex_list {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(ids: &[u64], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(ids.iter().map(|id| super::hex(*id)))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u64>, D::Error> {
        Vec::<String>::deserialize(d)?.iter().map(|text| super::parse_hex(text).ok_or_else(|| super::bad_hex(text))).collect()
    }
}

pub(crate) mod hex_map {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer, V: Serialize>(map: &BTreeMap<u64, V>, s: S) -> Result<S::Ok, S::Error> {
        s.collect_map(map.iter().map(|(id, value)| (super::hex(*id), value)))
    }

    pub fn deserialize<'de, D: Deserializer<'de>, V: Deserialize<'de>>(d: D) -> Result<BTreeMap<u64, V>, D::Error> {
        BTreeMap::<String, V>::deserialize(d)?
            .into_iter()
            .map(|(text, value)| super::parse_hex(&text).map(|id| (id, value)).ok_or_else(|| super::bad_hex(&text)))
            .collect()
    }
}

/// A track's details as Music holds them, for a backup.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportTrack {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub genre: String,
    pub year: u64,
    pub disc_number: u64,
    pub track_number: u64,
    pub duration_ms: u64,
    /// 0–100, as Music stores it.
    pub rating: i64,
    /// Inherited from an album rating, not set on the track (§8a item 9).
    pub rating_computed: bool,
    pub comment: String,
    pub bpm: u64,
    pub play_count: u64,
    /// The file on this Mac; `None` for an entry with no local file.
    pub path: Option<PathBuf>,
}

/// Music's library at one read, for a backup: every playlist and folder the
/// user sees (smart ones too), and every track in them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryExport {
    /// The persistent ID iTunesLibrary gives the library playlist. Not a
    /// library identity: it read 0000000000000005 on a real library and looks
    /// fixed, so §8a item 1 must use another (see the plan, §8c item 5).
    #[serde(with = "hex_id")]
    pub library_id: u64,
    pub exported_at: String,
    pub playlists: Vec<MusicPlaylist>,
    /// By persistent ID. Empty in a [`Detail::Entries`] read.
    #[serde(with = "hex_map")]
    pub tracks: BTreeMap<u64, ExportTrack>,
}

/// How much a backup read takes from each track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    /// Every track's details: what a backup writes.
    Tracks,
    /// Playlists and their entries only: enough to check a backup against.
    Entries,
}

/// The newest read and its generation, which only a read that differs bumps.
/// Cleared when the section is turned off, so its paths are not kept.
static SNAPSHOT: Mutex<Option<(u64, Arc<MusicSnapshot>)>> = Mutex::new(None);
/// Held from keeping a read to judging it, so reads are judged in order.
static JUDGING: Mutex<()> = Mutex::new(());
/// Never reset, so turning the section off and on still reads as a change.
static GENERATIONS: AtomicU64 = AtomicU64::new(0);

fn current() -> Option<(u64, Arc<MusicSnapshot>)> {
    SNAPSHOT.lock().ok().and_then(|held| held.clone())
}

/// The newest read, reading Music first if there is none.
pub(crate) fn snapshot() -> AppResult<Arc<MusicSnapshot>> {
    if current().is_none() {
        refresh()?;
    }
    current().map(|(_, snapshot)| snapshot).ok_or_else(|| AppError::new(ErrorKind::NotFound, "Music's library has not been read."))
}

/// One whole-library read at a time: overlapping reads (an edit's and the
/// one Music's notice started, say) each took twice as long.
static READING: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
/// Tickets of reads begun, counted under `READING`; only ever up.
static STARTED: AtomicU64 = AtomicU64::new(0);
/// The ticket of the newest read that ended well. A read that failed or
/// panicked never sets it, so nobody takes it for theirs.
static ENDED: AtomicU64 = AtomicU64::new(0);

/// Whether a read that ended well began after the caller asked (`asked`:
/// `STARTED` then), standing in for the caller's own: it shows everything
/// Music held when the caller asked.
fn joined(asked: u64, ended: u64) -> bool {
    ended > asked
}

/// Reads Music's library and keeps it. The new generation when it differs
/// from the last read, which is what the window is told about; a new
/// generation also starts the background drop index build ([`prebuild`]).
/// With `unless`, it reads only if that is still false once it is this
/// read's turn (an Undo that a read just ended may no longer need).
fn refresh_unless(unless: Option<fn() -> bool>) -> AppResult<Option<u64>> {
    let asked = STARTED.load(Ordering::SeqCst);
    let _one = READING.lock();
    if joined(asked, ENDED.load(Ordering::SeqCst)) || unless.is_some_and(|done| done()) {
        // That read was judged and told to the window already.
        return Ok(None);
    }
    let ticket = STARTED.fetch_add(1, Ordering::SeqCst) + 1;
    let read = read_and_keep();
    if read.is_ok() {
        ENDED.store(ticket, Ordering::SeqCst);
    }
    read
}

fn refresh() -> AppResult<Option<u64>> {
    refresh_unless(None)
}

/// One read of Music's library, kept if it is the newest and judged.
fn read_and_keep() -> AppResult<Option<u64>> {
    let began = std::time::Instant::now();
    let heard_then = HEARD.load(Ordering::SeqCst);
    let fresh = native::read()?;
    let read_ms = rbl_core::time::millis(began.elapsed());
    let mut held =
        SNAPSHOT.lock().map_err(|_| AppError::new(ErrorKind::Internal, "The Music library state was poisoned."))?;
    // `refresh` reads no longer overlap; kept as a guard: a read begun
    // before the read kept knows less, and must not take its place.
    if !keeps(heard_then, COVERED.load(Ordering::SeqCst)) {
        tracing::info!(target: "music_speed", read_ms, "Music read left: a newer one is kept");
        return Ok(None);
    }
    COVERED.store(heard_then, Ordering::SeqCst);
    let changed = !held.as_ref().is_some_and(|(_, last)| **last == fresh);
    tracing::info!(target: "music_speed", read_ms, changed, "Music read");
    if !changed {
        return Ok(None);
    }
    let generation = GENERATIONS.fetch_add(1, Ordering::SeqCst) + 1;
    let last = held.as_ref().map(|(_, last)| Arc::clone(last));
    let fresh = Arc::new(fresh);
    *held = Some((generation, Arc::clone(&fresh)));
    // Judged outside the read's lock, as it may save the link store, but
    // in the order the reads were kept. Lock order: SNAPSHOT, then JUDGING,
    // then `music_link`'s LINK; JUDGING is let go before anything takes
    // SNAPSHOT again (`prebuild` does).
    let in_order = JUDGING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    drop(held);
    crate::music_link::app::observe(last.as_deref(), &fresh);
    drop(in_order);
    prebuild();
    Ok(Some(generation))
}

/// The newest read, if there is one, without reading Music.
pub(crate) fn latest() -> Option<Arc<MusicSnapshot>> {
    current().map(|(_, snapshot)| snapshot)
}

/// [`latest`] for a sync's estimate: `None` while the iTunes section is
/// off, as [`read_for_export`] answers.
pub(crate) fn latest_for_export() -> Option<Arc<MusicSnapshot>> {
    ACTIVE.load(Ordering::SeqCst).then(latest).flatten()
}

/// Judges the newest read, if any, against the link store's saved counts:
/// when the store opens after a read was taken. In order with `refresh`'s
/// judging (JUDGING), with SNAPSHOT let go first.
pub(crate) fn judge_latest() {
    let read = latest();
    let _in_order = JUDGING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(read) = read {
        crate::music_link::app::observe(None, &read);
    }
}

/// Reads Music's library now, as a change heard from it would, and tells
/// the window if it differs: after a sent edit, so the shrink detector
/// judges Music's own state rather than waiting for its notice (§9.13 P4b-2).
pub(crate) fn refresh_now<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> AppResult<()> {
    if !ACTIVE.load(Ordering::SeqCst) {
        return Ok(());
    }
    if let Some(generation) = refresh()? {
        let _ = tauri::Emitter::emit(app, "itunes:changed", generation);
    }
    Ok(())
}

/// Music's library read afresh for a USB sync (`music-to-usb.md` §3), or
/// `None` when it can't be read now: the iTunes section is off, or the read
/// failed. A sync then keeps the stick's Music playlists as they are.
#[allow(dead_code, reason = "the sync takes it up in U2")]
pub(crate) fn read_for_export<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Option<Arc<MusicSnapshot>> {
    if !ACTIVE.load(Ordering::SeqCst) {
        return None;
    }
    if let Err(e) = refresh_now(app) {
        tracing::warn!(target: "music_link", "Music could not be read for a sync: {}", e.full_message());
        return None;
    }
    let read = latest();
    // Turned off meanwhile: `refresh_now` read nothing, and the read held
    // may be the one before.
    ACTIVE.load(Ordering::SeqCst).then_some(read).flatten()
}

/// [`refresh_now`] for an Undo: once it is its turn, no read if the last
/// one already shows every change Music has announced.
pub(crate) fn refresh_now_unless_current<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> AppResult<()> {
    if !ACTIVE.load(Ordering::SeqCst) {
        return Ok(());
    }
    if let Some(generation) = refresh_unless(Some(read_is_current))? {
        let _ = tauri::Emitter::emit(app, "itunes:changed", generation);
    }
    Ok(())
}

fn forget() {
    // Music goes unread until the section is back on: the first read then
    // is judged against the saved counts. First, so a read kept just after
    // the one let go here is judged too.
    crate::music_link::app::rebaseline();
    if let Ok(mut held) = SNAPSHOT.lock() {
        *held = None;
    }
    // The paths the edits held go with the read.
    FILES.clear();
    crate::music_link::app::forget_pending();
    *CONFIRMED.lock() = None;
    RECENT_FILES.lock().clear();
    VIEWS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
}

/// Every playlist and folder, and with [`Detail::Tracks`] each track's
/// details, for a Music backup (`music_backup.rs`). A read like
/// [`refresh`]'s, and only that.
pub(crate) fn read_export(detail: Detail) -> AppResult<LibraryExport> {
    native::read_export(detail)
}

/// Where Music keeps its library bundle: Music's own `library-url`
/// preference, never a guess.
pub(crate) fn library_bundle() -> Option<PathBuf> {
    native::library_bundle()
}

/// A playlist or folder as the window draws it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicNodeDto {
    pub id: String,
    /// Empty for the top level.
    pub parent_id: String,
    pub name: String,
    pub kind: MusicPlaylistKind,
    /// 0 for the top level.
    pub depth: u32,
    /// Entries with a file on this Mac: what the view lists.
    pub count: u32,
    /// Entries without one, which the view leaves out; Choose Playlists says
    /// how many.
    pub not_downloaded: u32,
    /// What an edit of this node must find in Music (§9.2). None while
    /// it is drawn as waiting: Music has the edit, its library not yet.
    pub expected: Option<crate::music_link::Expected>,
    /// Drawn as Music confirmed it, before its library shows it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting: Option<WaitingDto>,
    /// To be placed by Music's sort among its siblings (new, renamed or
    /// moved): the window sorts it, as Rust has no collator like Music's.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub resort: bool,
}

/// What is waiting on a node, for its badge and tip.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitingDto {
    pub badge: crate::music_pending::Badge,
    /// What Edit › Undo calls the edit.
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub renamed_from: Option<String>,
}

fn waiting_dto(mark: &crate::music_pending::Mark) -> WaitingDto {
    WaitingDto { badge: mark.badge, label: mark.label.clone(), renamed_from: mark.renamed_from.clone() }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicLibraryDto {
    /// Bumped when what Music holds has changed since the last answer.
    pub generation: u64,
    /// Depth first, in Music's order.
    pub nodes: Vec<MusicNodeDto>,
    /// What an edit at the top level must find in Music.
    pub top: Option<crate::music_link::Expected>,
}

/// Each playlist's parent if it is a folder we hold, and the playlists under
/// each parent in Music's order. A parent we do not hold (a built-in, or
/// gone) puts the playlist at the top rather than nowhere.
fn children_of(snapshot: &MusicSnapshot) -> HashMap<Option<u64>, Vec<&MusicPlaylist>> {
    let known: HashSet<u64> = snapshot.playlists.iter().map(|p| p.id).collect();
    let mut children: HashMap<Option<u64>, Vec<&MusicPlaylist>> = HashMap::new();
    for playlist in &snapshot.playlists {
        children.entry(playlist.parent.filter(|p| known.contains(p))).or_default().push(playlist);
    }
    children
}

/// The tree as drawn and as edits are checked against: `confirmed`'s view
/// (b2; S5 reads every `expected` live). A node waiting to be deleted has
/// no `expected`: nothing is edited on its way out.
fn library_dto(confirmed: &crate::music_pending::Confirmed, generation: u64) -> MusicLibraryDto {
    let snapshot = &**confirmed.view();
    let marks = confirmed.marks();
    let children = children_of(snapshot);
    let mut expected = crate::music_link::Expected::all(snapshot);
    let mut nodes = Vec::with_capacity(snapshot.playlists.len());
    let mut stack: Vec<(&MusicPlaylist, Option<u64>, u32)> =
        children.get(&None).map(|top| top.iter().rev().map(|p| (*p, None, 0)).collect()).unwrap_or_default();
    // The parents are Music's data, not ours: a loop among them must not
    // loop here.
    let mut placed = HashSet::new();
    while let Some((playlist, parent, depth)) = stack.pop() {
        if !placed.insert(playlist.id) {
            continue;
        }
        let local = playlist.items.iter().filter(|t| matches!(snapshot.files.get(t), Some(Some(_)))).count();
        let mark = marks.get(&playlist.id);
        nodes.push(MusicNodeDto {
            id: node_id(playlist.id),
            parent_id: parent.map(node_id).unwrap_or_default(),
            name: playlist.name.clone(),
            kind: playlist.kind,
            depth,
            count: u32::try_from(local).unwrap_or(u32::MAX),
            not_downloaded: u32::try_from(playlist.items.len() - local).unwrap_or(u32::MAX),
            expected: expected.remove(&playlist.id).filter(|_| !mark.is_some_and(crate::music_pending::Mark::leaving)),
            waiting: mark.map(waiting_dto),
            resort: mark.is_some_and(|m| m.resort),
        });
        if let Some(below) = children.get(&Some(playlist.id)) {
            stack.extend(below.iter().rev().map(|child| (*child, Some(playlist.id), depth + 1)));
        }
    }
    MusicLibraryDto { generation, nodes, top: crate::music_link::Expected::of(snapshot, None) }
}

/// The view drawn for the newest read: made again only when the read or
/// what is waiting changed. Keyed by (raw generation, epoch); its own
/// generation, which the window compares, is new each time it is made.
/// A leaf lock.
#[allow(clippy::type_complexity)]
static CONFIRMED: parking_lot::Mutex<Option<((u64, u64), u64, Arc<crate::music_pending::Confirmed>)>> = parking_lot::Mutex::new(None);

/// The newest read with what Music confirmed laid on it, its generation,
/// and the raw read. Never called holding a lock of this module's or
/// `music_link`'s.
pub(crate) fn confirmed() -> Option<(u64, Arc<crate::music_pending::Confirmed>, Arc<MusicSnapshot>)> {
    let (raw_generation, raw) = current()?;
    let (epoch, pending) = crate::music_link::app::overlay(Some(&raw));
    let key = (raw_generation, epoch);
    let mut held = CONFIRMED.lock();
    if let Some((_, generation, view)) = held.as_ref().filter(|(at, _, _)| *at == key) {
        return Some((*generation, Arc::clone(view), raw));
    }
    let view = Arc::new(crate::music_pending::Confirmed::of(&raw, &pending, std::time::Instant::now()));
    let generation = if pending.is_empty() { raw_generation } else { GENERATIONS.fetch_add(1, Ordering::SeqCst) + 1 };
    *held = Some((key, generation, Arc::clone(&view)));
    Some((generation, view, raw))
}

/// What is drawn as waiting changed: the window reads the tree again.
pub(crate) fn view_changed<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    if let Some((generation, _, _)) = confirmed() {
        let _ = tauri::Emitter::emit(app, "itunes:changed", generation);
    }
}

/// Tracks a drop matched lately, with the file each was matched by: where a
/// track just added to a playlist finds its file before Music's library
/// lists it there. Bounded, newest last, and let go with the section.
static RECENT_FILES: parking_lot::Mutex<std::collections::VecDeque<(u64, PathBuf)>> = parking_lot::Mutex::new(std::collections::VecDeque::new());
const RECENT_KEPT: usize = 4096;

fn remember_files(found: impl IntoIterator<Item = (u64, PathBuf)>) {
    // Not once the section is off: `forget` let go of what it held.
    if !ACTIVE.load(Ordering::SeqCst) {
        return;
    }
    let found: Vec<(u64, PathBuf)> = found.into_iter().collect();
    let tracks: HashSet<u64> = found.iter().map(|(t, _)| *t).collect();
    let mut recent = RECENT_FILES.lock();
    recent.retain(|(t, _)| !tracks.contains(t));
    recent.extend(found);
    while recent.len() > RECENT_KEPT {
        recent.pop_front();
    }
}

/// The files of `tracks`, which the library read doesn't list: from the
/// drops matched lately, then from the drop index if one is held (it is
/// never built for this).
pub(crate) fn files_for(tracks: &[u64]) -> Vec<(u64, PathBuf)> {
    if tracks.is_empty() {
        return Vec::new();
    }
    let recent = RECENT_FILES.lock();
    let mut found: Vec<(u64, PathBuf)> = recent.iter().filter(|(t, _)| tracks.contains(t)).cloned().collect();
    drop(recent);
    let rest: Vec<u64> = tracks.iter().copied().filter(|t| !found.iter().any(|(f, _)| f == t)).collect();
    if let Some(index) = FILES.peek() {
        found.extend(crate::music_pending::files_in(&index, &rest));
    }
    if found.len() < tracks.len() {
        tracing::info!(target: "music_link", missing = tracks.len() - found.len(), "tracks just added have no known file yet; counted as not downloaded until Music's library lists them");
    }
    found
}

/// The local files of a playlist, in Music's order; of a folder, every
/// playlist under it in tree order, each file once. Entries with no file are
/// left out.
fn files_of(snapshot: &MusicSnapshot, id: u64) -> Vec<(String, PathBuf)> {
    let Some(root) = snapshot.playlists.iter().find(|p| p.id == id) else { return Vec::new() };
    let children = children_of(snapshot);
    let mut lists = Vec::new();
    let mut stack = vec![root];
    let mut visited = HashSet::new();
    while let Some(at) = stack.pop() {
        if !visited.insert(at.id) {
            continue;
        }
        if at.kind == MusicPlaylistKind::Folder {
            stack.extend(children.get(&Some(at.id)).into_iter().flatten().rev().copied());
        } else {
            lists.push(at);
        }
    }
    // A playlist can hold one track twice; only a folder's union drops the
    // repeat, as Music's own folder view does.
    let folder = root.kind == MusicPlaylistKind::Folder;
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for track in lists.into_iter().flat_map(|p| &p.items) {
        if folder && !seen.insert(*track) {
            continue;
        }
        if let Some(Some(path)) = snapshot.files.get(track) {
            out.push((file_name(path), path.clone()));
        }
    }
    out
}

/// Music's playlists and folders. Reads the library the first time, or again
/// when `reload` is set (Reload was chosen, or the window came to the front
/// where no change notification exists).
///
/// The first read is what asks for Media & Apple Music access, so it is only
/// ever made because someone turned the iTunes section on.
#[tauri::command]
pub async fn itunes_library(reload: bool) -> AppResult<MusicLibraryDto> {
    blocking("itunes_library", move || {
        if reload || current().is_none() {
            refresh()?;
        }
        Ok(confirmed().map_or_else(
            || MusicLibraryDto { generation: 0, nodes: Vec::new(), top: None },
            |(generation, view, _)| library_dto(&view, generation),
        ))
    })
    .await
}

/// The library as the iTunes section last read it, without reading Music:
/// `None` while the section is off or nothing has been read. The Sync
/// manager's window asks this, so it never starts a read of Music itself.
#[tauri::command]
pub fn itunes_library_shown() -> Option<MusicLibraryDto> {
    if !ACTIVE.load(Ordering::SeqCst) {
        return None;
    }
    confirmed().map(|(generation, view, _)| library_dto(&view, generation))
}

/// Changes heard, whether a read is already waiting for them to settle, and
/// whether the section is on at all — a change heard just before it was
/// turned off must not read Music after.
static HEARD: AtomicU64 = AtomicU64::new(0);
static SETTLING: AtomicBool = AtomicBool::new(false);
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// `HEARD` when the read kept began, set under the `SNAPSHOT` lock: no
/// change heard since means that read shows every change Music has
/// announced.
static COVERED: AtomicU64 = AtomicU64::new(0);

/// Whether a read begun when `heard_then` changes had been heard may stand
/// in for the read kept, begun at `kept`.
fn keeps(heard_then: u64, kept: u64) -> bool {
    heard_then >= kept
}
/// Music's change notification is being heard (macOS 13 and later).
static NOTIFYING: AtomicBool = AtomicBool::new(false);

/// Whether the newest read already shows every change Music has announced,
/// so an Undo needs no read of its own first: the section is on, Music's
/// notification is heard, a read was taken, and nothing has been heard
/// since it began or is waiting to be read.
pub(crate) fn read_is_current() -> bool {
    current_by(
        ACTIVE.load(Ordering::SeqCst) && NOTIFYING.load(Ordering::SeqCst) && current().is_some(),
        SETTLING.load(Ordering::SeqCst),
        HEARD.load(Ordering::SeqCst),
        COVERED.load(Ordering::SeqCst),
    )
}

/// Whether Music's change notification is being heard (macOS 13 and later).
pub(crate) fn notifying() -> bool {
    NOTIFYING.load(Ordering::SeqCst)
}

fn current_by(watched: bool, settling: bool, heard: u64, covered: u64) -> bool {
    watched && !settling && heard <= covered
}

/// Whether the iTunes section is on and listening to Music.
pub(crate) fn watching() -> bool {
    ACTIVE.load(Ordering::SeqCst)
}

/// Held around each whole-library load made in the background (a backup's
/// export, the drop file index), so they go one at a time. Never taken on an
/// edit's own path or by a drop. The drop index build takes the index's own
/// locks under it; nothing holding those takes it (§9.11).
pub(crate) static BACKGROUND_READ: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
/// How long a burst may keep the read waiting: a steady stream of changes
/// (an iCloud sync, say) still shows within this.
const SETTLE: std::time::Duration = std::time::Duration::from_millis(700);
const SETTLE_AT_MOST: std::time::Duration = std::time::Duration::from_secs(5);
/// How long after a send of rbxport's own Music takes to write its library,
/// which iTunesLibrary reads: a read sooner finds nothing new, and a read of
/// the whole library takes about 6 s, which the read that does show the
/// edit then waited behind.
const WRITTEN_AFTER: std::time::Duration = std::time::Duration::from_secs(3);
/// Until when a change heard waits for Music to write its library, after
/// an event rbxport sent.
static WRITING_UNTIL: parking_lot::Mutex<Option<std::time::Instant>> = parking_lot::Mutex::new(None);

/// An event rbxport sent was read back as meant: the read Music's notice
/// starts waits until Music has written it to its library.
pub(crate) fn sent_just_now() {
    *WRITING_UNTIL.lock() = Some(std::time::Instant::now() + WRITTEN_AFTER);
}

/// How much longer a read must wait for Music's write, at `now`.
fn still_writing(until: Option<std::time::Instant>, now: std::time::Instant) -> std::time::Duration {
    until.map_or(std::time::Duration::ZERO, |until| until.saturating_duration_since(now))
}

/// A change heard from Music. Music posts several for one edit, so one
/// thread waits until they stop for 700 ms (5 s at most), then reads once;
/// only a read that differs is sent on, as `itunes:changed` with the new
/// generation.
fn heard<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    HEARD.fetch_add(1, Ordering::SeqCst);
    if SETTLING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        loop {
            let seen = HEARD.load(Ordering::SeqCst);
            std::thread::sleep(SETTLE);
            if HEARD.load(Ordering::SeqCst) == seen || started.elapsed() >= SETTLE_AT_MOST {
                break;
            }
        }
        // Just after a send of rbxport's own, the notice comes before Music
        // has written its library: one read once it has, not one too soon
        // and another queued behind it. A few seconds at most.
        let writing = still_writing(*WRITING_UNTIL.lock(), std::time::Instant::now());
        if !writing.is_zero() {
            tracing::info!(target: "music_speed", wait_ms = rbl_core::time::millis(writing), "Music read waits for Music to write an edit rbxport sent");
            std::thread::sleep(writing);
        }
        // Cleared before the read, so a change made during it starts another.
        SETTLING.store(false, Ordering::SeqCst);
        if let Err(e) = refresh_now(&app) {
            tracing::warn!("The Music library could not be read after a change: {}", e.message);
        }
    });
}

/// Starts or stops listening for changes in Music. Resolves to whether
/// Music's change notification is being heard: `false` on macOS 11 and 12,
/// where the window reads again when it comes to the front instead.
/// Stopping also lets go of the last read.
#[tauri::command]
pub async fn itunes_watch<R: tauri::Runtime>(app: tauri::AppHandle<R>, on: bool) -> AppResult<bool> {
    ACTIVE.store(on, Ordering::SeqCst);
    if !on {
        forget();
    }
    let on_change: Option<native::OnChange> = on.then(|| {
        let app = app.clone();
        Arc::new(move || heard(&app)) as native::OnChange
    });
    let fail = || AppError::new(ErrorKind::Internal, "The Music change listener did not start.");
    let (tx, mut rx) = tauri::async_runtime::channel(1);
    // AppKit delivers distributed notifications on the main thread, so the
    // observer is registered there.
    app.run_on_main_thread(move || {
        let _ = tx.blocking_send(native::watch(on_change));
    })
    .map_err(|e| fail().with_detail(e.to_string()))?;
    let notifying = rx.recv().await.ok_or_else(fail)??;
    NOTIFYING.store(on && notifying, Ordering::SeqCst);
    Ok(notifying)
}

/// Opens a Music playlist, or every playlist of a folder, as a view: its
/// local files in Music's order, matched against the Collection.
pub async fn open_view(state: &State<'_, Arc<AppState>>, playlist: String, spec: &ViewSpecDto) -> AppResult<ViewHandleDto> {
    // As Music confirmed it, which is also what a Remove is checked against
    // (b2); a list waiting to be deleted takes none.
    let confirmed = confirmed();
    let snapshot = confirmed.as_ref().map(|(_, view, _)| Arc::clone(view.view()));
    let id = parse_node_id(&playlist);
    // A single playlist's rows remember their entries, for Remove: the
    // view is built from these very entries, so a row's origin is its entry.
    let single = match (id, &snapshot, &confirmed) {
        (Some(id), Some(snapshot), Some((_, view, _))) => snapshot
            .playlists
            .iter()
            .find(|p| p.id == id && p.kind == MusicPlaylistKind::Playlist)
            .map(|p| {
                let deleted = view.marks().get(&id).filter(|m| m.leaving());
                ItunesView {
                    expected: crate::music_link::Expected::of(snapshot, Some(id)).filter(|_| deleted.is_none()),
                    waiting: deleted.map(|m| m.label.clone()),
                    entries: entries_of(snapshot, p),
                }
            }),
        _ => None,
    };
    let files = match (&single, id, snapshot) {
        (Some(view), _, _) => view.entries.iter().map(|e| (file_name(&e.path), e.path.clone())).collect(),
        (None, Some(id), Some(snapshot)) => files_of(&snapshot, id),
        _ => Vec::new(),
    };
    let handle = crate::explorer::open_files(state, spec, move || (files, false)).await?;
    let mut views = VIEWS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    views.retain(|(open, _)| *open != handle.view_id);
    if let Some(view) = single {
        views.push((handle.view_id, Arc::new(view)));
        while views.len() > KEPT_VIEWS {
            views.remove(0);
        }
    }
    Ok(handle)
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// An open view of one playlist: the state it was drawn from, and the
/// entries it was built from, in Music's order.
struct ItunesView {
    /// None while it waits to be deleted.
    expected: Option<crate::music_link::Expected>,
    /// The Undo label of the delete it waits for.
    waiting: Option<String>,
    entries: Vec<SourceEntry>,
}

/// One entry with a file here: its place among all the playlist's entries
/// (those without a file count), its track, and its file.
struct SourceEntry {
    position: u32,
    track: u64,
    path: PathBuf,
}

/// Views of single playlists, by view id. A view the app has let go of is
/// found missing in its own registry first.
static VIEWS: Mutex<Vec<(u32, Arc<ItunesView>)>> = Mutex::new(Vec::new());
const KEPT_VIEWS: usize = 16;

fn entries_of(snapshot: &MusicSnapshot, playlist: &MusicPlaylist) -> Vec<SourceEntry> {
    playlist
        .items
        .iter()
        .enumerate()
        .filter_map(|(at, track)| match snapshot.files.get(track) {
            Some(Some(path)) => Some(SourceEntry { position: u32::try_from(at).ok()?, track: *track, path: path.clone() }),
            _ => None,
        })
        .collect()
}

/// The entries some rows of an open playlist view show, and the state the
/// view was drawn from: what Remove from Playlist sends.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewEntriesDto {
    pub expected: crate::music_link::Expected,
    pub entries: Vec<crate::music_link::Entry>,
}

fn view_of(view_id: u32) -> Option<Arc<ItunesView>> {
    VIEWS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|(id, _)| *id == view_id)
        .map(|(_, v)| Arc::clone(v))
}

/// What every entry key of the view shares: its playlist, and that
/// playlist's count and order hash as the view was built.
fn key_base(view: &ItunesView) -> Option<(String, u64, &str)> {
    match view.expected.as_ref()? {
        crate::music_link::Expected::Playlist { id, count, order, .. } => Some((hex(*id), *count, order.as_str())),
        _ => None,
    }
}

/// The view's row `at`: its place in Music's order, its id, and its entry.
fn row_entry(view: &ItunesView, library: &rbl_index::Library, folder: &rbl_index::folder::FolderView, at: usize) -> Option<(u32, String, crate::music_link::Entry)> {
    let source = view.entries.get(*folder.origin.get(at)?)?;
    let id = crate::explorer::row_id(library, folder, folder.entries.get(at)?)?;
    Some((source.position, id, crate::music_link::Entry { position: source.position, track: source.track }))
}

/// What selecting rows `from..=to` of an open single-playlist view selects:
/// each row's entry key, or its id where its entry cannot be named, so the
/// list's positions stay whole. None for any other view.
pub(crate) fn selection_keys(view_id: u32, library: &rbl_index::Library, folder: &rbl_index::folder::FolderView, from: usize, to: usize) -> Option<Vec<String>> {
    let keys = entry_keys(view_id, library, folder, from, to)?;
    let lo = from.min(to);
    Some(
        keys.into_iter()
            .enumerate()
            .filter_map(|(at, key)| key.or_else(|| crate::explorer::row_id(library, folder, folder.entries.get(lo + at)?)))
            .collect(),
    )
}

/// The entry keys ([`crate::row_entry`]) of rows `from..=to` (either way
/// round) of an open single-playlist view (plan §9.9), or None when the view
/// is not one: its rows are then selected by id.
pub(crate) fn entry_keys(view_id: u32, library: &rbl_index::Library, folder: &rbl_index::folder::FolderView, from: usize, to: usize) -> Option<Vec<Option<String>>> {
    keys_of(&*view_of(view_id)?, library, folder, from, to)
}

fn keys_of(view: &ItunesView, library: &rbl_index::Library, folder: &rbl_index::folder::FolderView, from: usize, to: usize) -> Option<Vec<Option<String>>> {
    let (list, count, hash) = key_base(view)?;
    let (lo, hi) = if from <= to { (from, to) } else { (to, from) };
    let hi = hi.min(folder.len().checked_sub(1)?);
    Some(
        (lo..=hi)
            .map(|at| {
                let (position, id, _) = row_entry(view, library, folder, at)?;
                Some(crate::row_entry::EntryKey { list: list.clone(), count, hash: hash.to_owned(), position, id }.format())
            })
            .collect(),
    )
}

/// The entries `keys` name in an open single-playlist view, each through a
/// row the view lists. One key that is stale (the playlist changed since
/// the view was built), malformed, repeated, of another playlist or not
/// listed (hidden by a search) refuses the whole request: a Remove acts on
/// exactly the rows that were selected, or on none.
fn chosen_entries(
    view: &ItunesView,
    library: &rbl_index::Library,
    folder: &rbl_index::folder::FolderView,
    keys: &[String],
) -> Result<Vec<crate::music_link::Entry>, String> {
    let again = || "The playlist changed. Select the tracks again.".to_owned();
    let (list, count, hash) = key_base(view).ok_or_else(again)?;
    let wanted = keys
        .iter()
        .map(|key| crate::row_entry::EntryKey::parse(key).filter(|k| k.list == list && k.count == count && k.hash == hash).ok_or_else(again))
        .collect::<Result<Vec<_>, _>>()?;
    let listed: HashMap<(u32, String), crate::music_link::Entry> =
        (0..folder.len()).filter_map(|at| row_entry(view, library, folder, at)).map(|(position, id, entry)| ((position, id), entry)).collect();
    let mut seen = HashSet::new();
    wanted
        .into_iter()
        .map(|key| {
            let at = (key.position, key.id);
            let entry = *listed.get(&at).ok_or_else(again)?;
            seen.insert(at).then_some(entry).ok_or_else(again)
        })
        .collect()
}

/// Every entry of an open single-playlist view, in the order of `keys`: the
/// rows after a drag within it (`reorder-in-music.md` §2). Refused unless the
/// keys name each of the playlist's entries exactly once, so no search hid
/// a row and no entry is one rbxport doesn't show.
fn view_order(
    view: &ItunesView,
    library: &rbl_index::Library,
    folder: &rbl_index::folder::FolderView,
    keys: &[String],
) -> Result<Vec<crate::music_link::Entry>, String> {
    let shown = match &view.expected {
        Some(crate::music_link::Expected::Playlist { count, .. }) => *count,
        _ => return Err("Only a single iTunes playlist can be reordered.".into()),
    };
    let order = chosen_entries(view, library, folder, keys)?;
    if order.len() != view.entries.len() || order.len() as u64 != shown {
        return Err("Every song of the playlist must be shown to reorder it: clear the search, and make sure no song is hidden.".into());
    }
    Ok(order)
}

/// The order of every row of an open single-playlist view after a drag, by
/// their entry keys, with the state the view showed.
#[tauri::command]
pub async fn itunes_view_order(state: State<'_, Arc<AppState>>, view_id: u32, keys: Vec<String>) -> AppResult<ViewEntriesDto> {
    let gone = || AppError::new(ErrorKind::NotFound, "That playlist is no longer open here. Open it again.");
    let view = view_of(view_id).ok_or_else(gone)?;
    if let Some(label) = &view.waiting {
        return Err(AppError::new(ErrorKind::Conflict, format!("Wait a moment: Music's library hasn't shown “{label}” yet.")));
    }
    let folder = state.folder_view(view_id).ok_or_else(gone)?;
    let library = state.library()?;
    blocking("itunes_view_order", move || {
        let order = view_order(&view, &library, &folder, &keys).map_err(|reason| AppError::new(ErrorKind::Conflict, reason))?;
        let expected = view.expected.clone().ok_or_else(gone)?;
        Ok(ViewEntriesDto { expected, entries: order })
    })
    .await
}

/// The entries the selected rows of an open single-playlist view stand
/// for, by their entry keys: each selected copy of a track is its own row.
#[tauri::command]
pub async fn itunes_view_entries(state: State<'_, Arc<AppState>>, view_id: u32, entries: Vec<String>) -> AppResult<ViewEntriesDto> {
    let gone = || AppError::new(ErrorKind::NotFound, "Only a single iTunes playlist's tracks can be removed from it.");
    let view = view_of(view_id).ok_or_else(gone)?;
    if let Some(label) = &view.waiting {
        return Err(AppError::new(ErrorKind::Conflict, format!("Wait a moment: Music's library hasn't shown “{label}” yet.")));
    }
    let folder = state.folder_view(view_id).ok_or_else(gone)?;
    let library = state.library()?;
    blocking("itunes_view_entries", move || {
        let chosen = chosen_entries(&view, &library, &folder, &entries).map_err(|reason| AppError::new(ErrorKind::Conflict, reason))?;
        if chosen.is_empty() {
            return Err(AppError::new(ErrorKind::NotFound, "Those tracks are no longer in the list."));
        }
        let expected = view.expected.clone().ok_or_else(gone)?;
        Ok(ViewEntriesDto { expected, entries: chosen })
    })
    .await
}

/// Music tracks by their file's path, NFC.
type FileIndex = HashMap<PathBuf, Vec<u64>>;

/// The drop file index for one library generation: built once however many
/// ask for it, a drop waiting for a build already under way.
///
/// A read that changed only playlists (an edit's, say) keeps the index: its
/// `basis`, every playlist track's file, is unchanged. Building it loads the
/// whole library a second time, which a read right after an edit competed
/// with. A kept index lags only for a track in no playlist, so it is kept
/// for at most [`CARRY_FOR`], and a drop that misses with one is matched
/// again against a fresh build ([`file_index_fresh`]). A track the index
/// names that Music no longer has is refused by the send path's live read.
struct IndexCache {
    building: parking_lot::Mutex<()>,
    held: parking_lot::Mutex<Option<Held>>,
}

struct Held {
    /// The generation it serves now.
    generation: u64,
    /// Kept across reads, so built for an older generation.
    carried: bool,
    basis: u64,
    built_at: std::time::Instant,
    index: Arc<FileIndex>,
}

/// How long an index is kept across reads that changed only playlists.
const CARRY_FOR: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// An index and whether it was built for an older read (kept across reads).
type Indexed = (Arc<FileIndex>, bool);

impl IndexCache {
    const fn new() -> Self {
        Self { building: parking_lot::Mutex::new(()), held: parking_lot::Mutex::new(None) }
    }

    fn clear(&self) {
        *self.held.lock() = None;
    }

    /// The index held, whichever read it was built for.
    fn peek(&self) -> Option<Arc<FileIndex>> {
        self.held.lock().as_ref().map(|h| Arc::clone(&h.index))
    }

    /// The index for `generation`, held for it or kept from an older one
    /// with the same `basis`, not yet [`CARRY_FOR`] old.
    fn held(&self, generation: u64, basis: u64, keep: &impl Fn(u64) -> bool) -> Option<Indexed> {
        let mut held = self.held.lock();
        let h = held.as_mut()?;
        if h.generation != generation {
            if h.basis != basis || h.built_at.elapsed() >= CARRY_FOR || !keep(generation) {
                return None;
            }
            tracing::info!(target: "music_speed", "drop file index kept: no playlist track's file changed");
            h.generation = generation;
            h.carried = true;
        }
        Some((Arc::clone(&h.index), h.carried))
    }

    /// The index for `generation`, built from `files` if not held (or if
    /// `fresh`, whatever is held). Kept only if `keep` still says so once it
    /// is built, so a build that outlives the section, or its generation,
    /// holds no paths.
    fn get(
        &self,
        generation: u64,
        basis: u64,
        fresh: bool,
        keep: impl Fn(u64) -> bool,
        files: impl FnOnce() -> AppResult<Vec<(u64, PathBuf)>>,
    ) -> AppResult<Indexed> {
        let held_fresh = |held: Option<Indexed>| held.filter(|(_, carried)| !fresh || !carried);
        if let Some(index) = held_fresh(self.held(generation, basis, &keep)) {
            return Ok(index);
        }
        let _one = self.building.lock();
        if let Some(index) = held_fresh(self.held(generation, basis, &keep)) {
            return Ok(index);
        }
        let began = std::time::Instant::now();
        let mut index: FileIndex = HashMap::new();
        for (track, path) in files()? {
            index.entry(rbl_core::durable::nfc_path(&path)).or_default().push(track);
        }
        tracing::info!(target: "music_speed", ms = rbl_core::time::millis(began.elapsed()), files = index.len(), "drop file index built");
        let index = Arc::new(index);
        // Asked while holding `held`: turning the section off clears `ACTIVE`
        // before `forget` takes it, so no stale index lands after the clear.
        let mut held = self.held.lock();
        if keep(generation) {
            *held = Some(Held { generation, carried: false, basis, built_at: began, index: Arc::clone(&index) });
        }
        Ok((index, false))
    }
}

/// Every library track with a file here, by its file, NFC: read once per
/// library generation, as matching a drop needs, or kept across reads that
/// changed only playlists.
static FILES: IndexCache = IndexCache::new();

/// The newest read's generation and the files its playlists' tracks have.
fn generation_and_basis() -> (u64, u64) {
    current().map_or((0, 0), |(g, snapshot)| (g, basis(&snapshot)))
}

/// Every playlist track's file, as one number: the same files give the same
/// number, in any order. A sum of hashes: it catches a change by accident,
/// not one made to collide, and needn't, since the send path reads every
/// track live.
fn basis(snapshot: &MusicSnapshot) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
    let hasher = BuildHasherDefault::<DefaultHasher>::default();
    snapshot.files.iter().fold(snapshot.files.len() as u64, |sum, entry| sum.wrapping_add(hasher.hash_one(entry)))
}

fn generation() -> u64 {
    current().map_or(0, |(g, _)| g)
}

/// Kept while the section is on and `built` is still the newest read.
fn still_current(built: u64) -> bool {
    ACTIVE.load(Ordering::SeqCst) && generation() == built
}

fn file_index() -> AppResult<Indexed> {
    let (generation, basis) = generation_and_basis();
    FILES.get(generation, basis, false, still_current, native::all_files)
}

/// Built for the newest read, never kept from an older one: for a drop that
/// missed with a kept index.
fn file_index_fresh() -> AppResult<Arc<FileIndex>> {
    let (generation, basis) = generation_and_basis();
    FILES.get(generation, basis, true, still_current, native::all_files).map(|(index, _)| index)
}

/// Builds the drop file index in the background for the newest read, while
/// editing is on, so a drop need not wait for it (§9.11 phase 3). Reads
/// come one settled change at a time, and a build for a generation already
/// held is a lookup, so each request is its own short thread.
pub(crate) fn prebuild() {
    if !ACTIVE.load(Ordering::SeqCst) || current().is_none() || !crate::music_link::app::editing() {
        return;
    }
    std::thread::spawn(|| {
        // Taken before the index's own lock, so a drop never waits on it
        // behind a backup's library export.
        let _one = BACKGROUND_READ.lock();
        // Read now, not when asked: a later read may have come meanwhile.
        if let Err(e) = file_index() {
            tracing::warn!(target: "music_link", "the drop file index could not be built: {}", e.message);
        }
    });
}

/// What a dropped file is in Music.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum TrackMatch {
    /// `held`: the playlist asked about already has this track.
    Track { id: String, held: bool },
    /// Music has no track for this file.
    Missing,
    /// More than one Music track has this file: which to add is unclear.
    Ambiguous,
}

/// Matches files to Music tracks: by path in NFC, then by the same file
/// (device, inode and size) for a path spelled another way (§8a item 4).
#[cfg(unix)]
fn match_files(index: &HashMap<PathBuf, Vec<u64>>, paths: &[PathBuf]) -> Vec<TrackMatch> {
    use std::os::unix::fs::MetadataExt as _;
    // A path spelled another way still has the same file name, nearly
    // always: only Music's files of that name are looked at for the inode.
    let mut by_name: Option<HashMap<std::ffi::OsString, Vec<&PathBuf>>> = None;
    paths
        .iter()
        .map(|path| {
            if path.as_os_str().is_empty() {
                return TrackMatch::Missing;
            }
            let found = index.get(&rbl_core::durable::nfc_path(path)).cloned().or_else(|| {
                let meta = std::fs::metadata(path).ok()?;
                let names = by_name.get_or_insert_with(|| {
                    let mut out: HashMap<std::ffi::OsString, Vec<&PathBuf>> = HashMap::new();
                    for file in index.keys() {
                        if let Some(name) = file.file_name() {
                            out.entry(name.to_ascii_lowercase()).or_default().push(file);
                        }
                    }
                    out
                });
                let same = |m: &std::fs::Metadata| (m.dev(), m.ino(), m.size()) == (meta.dev(), meta.ino(), meta.size());
                let name = rbl_core::durable::nfc_path(path).file_name()?.to_ascii_lowercase();
                let tracks: Vec<u64> = names
                    .get(&name)?
                    .iter()
                    .filter(|file| std::fs::metadata(file).is_ok_and(|m| same(&m)))
                    .flat_map(|file| index.get(*file).into_iter().flatten().copied())
                    .collect();
                (!tracks.is_empty()).then_some(tracks)
            });
            match found.as_deref() {
                Some([one]) => TrackMatch::Track { id: hex(*one), held: false },
                Some([]) | None => TrackMatch::Missing,
                Some(_) => TrackMatch::Ambiguous,
            }
        })
        .collect()
}

#[cfg(not(unix))]
fn match_files(_index: &HashMap<PathBuf, Vec<u64>>, paths: &[PathBuf]) -> Vec<TrackMatch> {
    paths.iter().map(|_| TrackMatch::Missing).collect()
}

/// The Music track each dragged track is, for adding to an iTunes playlist:
/// Collection tracks by id, loose files by their `file:` id.
#[tauri::command]
pub async fn itunes_match_tracks(state: State<'_, Arc<AppState>>, ids: Vec<String>, playlist: Option<String>) -> AppResult<Vec<TrackMatch>> {
    let library = state.library().ok();
    let playlist = playlist.as_deref().and_then(parse_node_id);
    blocking("itunes_match_tracks", move || {
        let paths: Vec<PathBuf> = ids
            .iter()
            .map(|id| match (&library, rbl_index::folder::loose_path(id)) {
                (_, Some(path)) => path.to_path_buf(),
                (Some(library), None) => library.audio_path_of(id).map(PathBuf::from).unwrap_or_default(),
                (None, None) => PathBuf::new(),
            })
            .collect();
        let began = std::time::Instant::now();
        let (index, carried) = file_index()?;
        let index_ms = rbl_core::time::millis(began.elapsed());
        let matching = std::time::Instant::now();
        let mut matches = match_files(&index, &paths);
        let remember = |matches: &[TrackMatch]| {
            remember_files(paths.iter().zip(matches).filter_map(|(path, m)| match m {
                TrackMatch::Track { id, .. } => Some((parse_hex(id)?, path.clone())),
                _ => None,
            }));
        };
        // A kept index may lag for a track in no playlist: a miss is matched
        // again against one built for this read.
        if carried && matches.iter().any(|m| !matches!(m, TrackMatch::Track { .. })) {
            let again = std::time::Instant::now();
            matches = match_files(&*file_index_fresh()?, &paths);
            tracing::info!(target: "music_speed", ms = rbl_core::time::millis(again.elapsed()), "drop matched again: a kept index missed");
        }
        tracing::info!(target: "music_speed", index_ms, match_ms = rbl_core::time::millis(matching.elapsed()), files = paths.len(), "drop matched");
        // Which the playlist already holds, for the Add / Skip question.
        // As Music confirmed it: songs added a moment ago are asked about too.
        let held: HashSet<u64> = match (playlist, confirmed()) {
            (Some(id), Some((_, view, _))) => view.view().playlists.iter().find(|p| p.id == id).map(|p| p.items.iter().copied().collect()).unwrap_or_default(),
            _ => HashSet::new(),
        };
        remember(&matches);
        for m in &mut matches {
            if let TrackMatch::Track { id, held: is_held } = m {
                *is_held = parse_hex(id).is_some_and(|t| held.contains(&t));
            }
        }
        Ok(matches)
    })
    .await
}

#[cfg(target_os = "macos")]
mod native {
    //! iTunesLibrary.framework through the Objective-C runtime, loaded on
    //! first use.

    #![allow(
        unsafe_code,
        reason = "iTunesLibrary is an Objective-C framework, loaded with dlopen and messaged through the objc2 runtime"
    )]

    use std::cell::RefCell;
    use std::ffi::CStr;
    use std::path::PathBuf;
    use std::sync::{Arc, OnceLock};

    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::{AnyClass, AnyObject, NSObject};
    use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
    use objc2_foundation::{
        NSArray, NSDistributedNotificationCenter, NSError, NSNotification, NSNotificationSuspensionBehavior, NSNumber,
        NSString, NSURL,
    };

    use super::{Detail, ExportTrack, LibraryExport, MusicPlaylist, MusicPlaylistKind, MusicSnapshot};
    use crate::error::{AppError, AppResult, ErrorKind};

    pub type OnChange = Arc<dyn Fn() + Send + Sync>;

    const FRAMEWORK: &CStr = c"/System/Library/Frameworks/iTunesLibrary.framework/iTunesLibrary";
    /// `ITLibraryDidChangeNotification`'s value, looked up rather than
    /// spelled, since the header promises the symbol and not its text.
    const CHANGE_SYMBOL: &CStr = c"ITLibraryDidChangeNotification";

    // ITLibPlaylistKind and ITLibMediaItemLocationType, from the SDK headers.
    const KIND_SMART: usize = 1;
    const KIND_GENIUS: usize = 2;
    const KIND_FOLDER: usize = 3;
    const KIND_GENIUS_MIX: usize = 4;
    const LOCATION_FILE: usize = 1;
    /// `ITLibInitOptionLazyLoadData`: read what is asked for, not everything.
    const LAZY: usize = 1;

    /// The framework's handle, opened on first use and never closed. Kept,
    /// because a framework opened `RTLD_LOCAL` is not searched by
    /// `dlsym(RTLD_DEFAULT, …)`; its symbols are found through the handle.
    fn framework() -> AppResult<usize> {
        static HANDLE: OnceLock<usize> = OnceLock::new();
        // SAFETY: a system framework path, opened once and never closed.
        let handle = *HANDLE.get_or_init(|| unsafe { libc::dlopen(FRAMEWORK.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL) } as usize);
        if handle == 0 {
            Err(AppError::new(ErrorKind::NotFound, "This Mac has no iTunesLibrary framework to read Music with."))
        } else {
            Ok(handle)
        }
    }

    fn text(value: Option<Retained<NSString>>) -> String {
        value.map(|s| s.to_string()).unwrap_or_default()
    }

    /// Opens the library, runs `f` on it, and lets go of what it loaded.
    fn with_library<T>(f: impl FnOnce(&AnyObject) -> T) -> AppResult<T> {
        framework()?;
        autoreleasepool(|_| {
            let class = AnyClass::get(c"ITLibrary")
                .ok_or_else(|| AppError::new(ErrorKind::NotFound, "iTunesLibrary did not load."))?;
            let version = NSString::from_str("1.1");
            // SAFETY: +[ITLibrary libraryWithAPIVersion:options:error:]
            // (ITLibrary.h, macOS 10.14+), which answers nil and an error when
            // access is refused.
            let library: Result<Retained<AnyObject>, Retained<NSError>> =
                unsafe { msg_send![class, libraryWithAPIVersion: &*version, options: LAZY, error: _] };
            let library = library.map_err(|error| {
                AppError::new(
                    ErrorKind::ReadOnly,
                    "rbxport could not read your Music library. Allow it in System Settings › Privacy & Security › Media & Apple Music.",
                )
                .with_detail(error.localizedDescription().to_string())
            })?;
            let out = f(&library);
            // SAFETY: -[ITLibrary unloadData] (macOS 10.14+) drops what the
            // read pulled in, so the memory goes with the read.
            unsafe {
                let _: () = msg_send![&*library, unloadData];
            }
            Ok(out)
        })
    }

    pub fn read() -> AppResult<MusicSnapshot> {
        with_library(|library| {
            let mut files = std::collections::HashMap::new();
            let (_, playlists) = walk(library, &mut |track, item| {
                files.entry(track).or_insert_with(|| file_of(item));
            });
            MusicSnapshot { playlists, files }
        })
    }

    /// Every library track with a file on this Mac, by persistent ID: the
    /// whole library, not only tracks in a playlist.
    pub fn all_files() -> AppResult<Vec<(u64, PathBuf)>> {
        with_library(|library| {
            let mut out = Vec::new();
            // SAFETY: ITLibrary's `allMediaItems` and ITLibMediaItem's
            // `persistentID`, read-only, with the declared types.
            unsafe {
                let items: Retained<NSArray<AnyObject>> = msg_send![library, allMediaItems];
                out.reserve(items.len());
                for item in &items {
                    if let Some(path) = file_of(&item) {
                        let id: Retained<NSNumber> = msg_send![&*item, persistentID];
                        out.push((id.unsignedLongLongValue(), path));
                    }
                }
            }
            out
        })
    }

    pub fn read_export(detail: Detail) -> AppResult<LibraryExport> {
        with_library(|library| {
            let mut tracks = std::collections::BTreeMap::new();
            let (library_id, playlists) = walk(library, &mut |track, item| {
                if detail == Detail::Tracks {
                    tracks.entry(track).or_insert_with(|| details_of(item));
                }
            });
            LibraryExport { library_id, exported_at: rbl_core::time::now(), playlists, tracks }
        })
    }

    pub fn library_bundle() -> Option<PathBuf> {
        let out = std::process::Command::new("/usr/bin/defaults")
            .args(["read", "com.apple.Music", "library-url"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let url = NSURL::URLWithString(&NSString::from_str(String::from_utf8(out.stdout).ok()?.trim()))?;
        if !url.isFileURL() {
            return None;
        }
        let path = PathBuf::from(url.path()?.to_string());
        path.is_dir().then_some(path)
    }

    /// Every playlist the user sees, in Music's order: folders, playlists and
    /// smart playlists, not the library itself, built-ins or Genius. Calls
    /// `on_entry` with each entry's track persistent ID and media item.
    /// Answers the library playlist's persistent ID and the playlists.
    fn walk(library: &AnyObject, on_entry: &mut dyn FnMut(u64, &AnyObject)) -> (u64, Vec<MusicPlaylist>) {
        let mut library_id = 0;
        let mut out = Vec::new();
        // SAFETY: every message below is a read-only property of ITLibrary,
        // ITLibPlaylist, ITLibMediaEntity or ITLibMediaItem as the SDK
        // headers declare it, with the declared return type.
        unsafe {
            let playlists: Retained<NSArray<AnyObject>> = msg_send![library, allPlaylists];
            for playlist in &playlists {
                let id: Retained<NSNumber> = msg_send![&*playlist, persistentID];
                let id = id.unsignedLongLongValue();
                // `primary` is macOS 12+; before it the same list is `master`.
                let primary: bool = if msg_send![&*playlist, respondsToSelector: sel!(isPrimary)] {
                    msg_send![&*playlist, isPrimary]
                } else {
                    msg_send![&*playlist, isMaster]
                };
                if primary {
                    library_id = id;
                    continue;
                }
                let distinguished: usize = msg_send![&*playlist, distinguishedKind];
                let visible: bool = msg_send![&*playlist, isVisible];
                let kind: usize = msg_send![&*playlist, kind];
                if distinguished != 0 || !visible || kind == KIND_GENIUS || kind == KIND_GENIUS_MIX {
                    continue;
                }
                let parent: Option<Retained<NSNumber>> = msg_send![&*playlist, parentID];
                let name: Option<Retained<NSString>> = msg_send![&*playlist, name];
                let kind = match kind {
                    KIND_FOLDER => MusicPlaylistKind::Folder,
                    KIND_SMART => MusicPlaylistKind::Smart,
                    _ => MusicPlaylistKind::Playlist,
                };
                let mut items = Vec::new();
                if kind != MusicPlaylistKind::Folder {
                    let entries: Retained<NSArray<AnyObject>> = msg_send![&*playlist, items];
                    items.reserve(entries.len());
                    for item in &entries {
                        let track: Retained<NSNumber> = msg_send![&*item, persistentID];
                        let track = track.unsignedLongLongValue();
                        items.push(track);
                        on_entry(track, &item);
                    }
                }
                out.push(MusicPlaylist {
                    id,
                    parent: parent.map(|p| p.unsignedLongLongValue()),
                    name: text(name),
                    kind,
                    items,
                });
            }
        }
        (library_id, out)
    }

    fn details_of(item: &AnyObject) -> ExportTrack {
        // SAFETY: ITLibMediaItem's, ITLibArtist's and ITLibAlbum's read-only
        // properties, with the types the headers declare.
        unsafe {
            let title: Option<Retained<NSString>> = msg_send![item, title];
            let artist: Option<Retained<AnyObject>> = msg_send![item, artist];
            let artist: Option<Retained<NSString>> = artist.and_then(|a| msg_send![&*a, name]);
            let album: Option<Retained<AnyObject>> = msg_send![item, album];
            let (album_title, album_artist, disc): (Option<Retained<NSString>>, Option<Retained<NSString>>, usize) = match &album {
                Some(a) => (msg_send![&**a, title], msg_send![&**a, albumArtist], msg_send![&**a, discNumber]),
                None => (None, None, 0),
            };
            let genre: Option<Retained<NSString>> = msg_send![item, genre];
            let year: usize = msg_send![item, year];
            let track_number: usize = msg_send![item, trackNumber];
            let comment: Option<Retained<NSString>> = msg_send![item, comments];
            let duration: usize = msg_send![item, totalTime];
            let rating: isize = msg_send![item, rating];
            let computed: bool = msg_send![item, isRatingComputed];
            let bpm: usize = msg_send![item, beatsPerMinute];
            let plays: usize = msg_send![item, playCount];
            ExportTrack {
                title: text(title),
                artist: text(artist),
                album: text(album_title),
                album_artist: text(album_artist),
                genre: text(genre),
                year: year as u64,
                disc_number: disc as u64,
                track_number: track_number as u64,
                duration_ms: duration as u64,
                rating: rating as i64,
                rating_computed: computed,
                comment: text(comment),
                bpm: bpm as u64,
                play_count: plays as u64,
                path: file_of(item),
            }
        }
    }

    /// The local file of a media item, or `None` for one with no file here:
    /// a catalog or cloud entry, a stream, or a URL.
    fn file_of(item: &AnyObject) -> Option<PathBuf> {
        // SAFETY: ITLibMediaItem's `locationType` and `location`.
        unsafe {
            let kind: usize = msg_send![item, locationType];
            if kind != LOCATION_FILE {
                return None;
            }
            let url: Option<Retained<NSURL>> = msg_send![item, location];
            url.and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string()))
        }
    }

    define_class!(
        // SAFETY: NSObject has no subclassing requirements, and the one
        // method added takes and returns what the selector says.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "RBXMusicLibraryObserver"]
        #[ivars = OnChange]
        struct Observer;

        impl Observer {
            #[unsafe(method(libraryDidChange:))]
            fn library_did_change(&self, _note: &NSNotification) {
                (self.ivars())();
            }
        }
    );

    impl Observer {
        fn new(mtm: MainThreadMarker, on_change: OnChange) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(on_change);
            // SAFETY: NSObject's designated initialiser.
            unsafe { msg_send![super(this), init] }
        }
    }

    thread_local! {
        static OBSERVER: RefCell<Option<Retained<Observer>>> = const { RefCell::new(None) };
    }

    fn change_name() -> Option<Retained<NSString>> {
        let handle = framework().ok()?;
        // SAFETY: the symbol is an `NSNotificationName const` (an NSString
        // pointer) exported by the framework just loaded; absent before 13.
        unsafe {
            let symbol = libc::dlsym(handle as *mut libc::c_void, CHANGE_SYMBOL.as_ptr()).cast::<*const NSString>();
            if symbol.is_null() || (*symbol).is_null() {
                return None;
            }
            Retained::retain((*symbol).cast_mut())
        }
    }

    /// Observes Music's library changes, or stops. Runs on the main thread,
    /// where AppKit delivers distributed notifications. `true` when the
    /// notification is being heard; macOS 11 and 12 have none.
    pub fn watch(on_change: Option<OnChange>) -> AppResult<bool> {
        let Some(mtm) = MainThreadMarker::new() else {
            return Err(AppError::new(ErrorKind::Internal, "The Music change listener must start on the main thread."));
        };
        let center = NSDistributedNotificationCenter::defaultCenter();
        if let Some(old) = OBSERVER.with(|held| held.borrow_mut().take()) {
            // SAFETY: the observer was added to this center by this function.
            unsafe { center.removeObserver(&old) };
        }
        // Stopping never loads the framework: the name is only looked up to
        // start listening.
        let Some(on_change) = on_change else { return Ok(false) };
        let Some(name) = change_name() else { return Ok(false) };
        let observer = Observer::new(mtm, on_change);
        // SAFETY: the selector is the one the observer implements, taking
        // the notification; the observer is kept until removed above.
        // DeliverImmediately: AppKit holds distributed notifications back
        // while the app is not frontmost, and a change made in Music is
        // made exactly then.
        unsafe {
            center.addObserver_selector_name_object_suspensionBehavior(
                &observer,
                sel!(libraryDidChange:),
                Some(&name),
                None,
                NSNotificationSuspensionBehavior::DeliverImmediately,
            );
        }
        OBSERVER.with(|held| *held.borrow_mut() = Some(observer));
        Ok(true)
    }
}

#[cfg(not(target_os = "macos"))]
mod native {
    use super::MusicSnapshot;
    use crate::error::{AppError, AppResult, ErrorKind};

    pub type OnChange = std::sync::Arc<dyn Fn() + Send + Sync>;

    pub fn read() -> AppResult<MusicSnapshot> {
        Err(AppError::new(ErrorKind::NotFound, "Music.app exists only on macOS."))
    }

    pub fn all_files() -> AppResult<Vec<(u64, std::path::PathBuf)>> {
        Err(AppError::new(ErrorKind::NotFound, "Music.app exists only on macOS."))
    }

    pub fn read_export(_detail: super::Detail) -> AppResult<super::LibraryExport> {
        Err(AppError::new(ErrorKind::NotFound, "Music.app exists only on macOS."))
    }

    pub fn library_bundle() -> Option<std::path::PathBuf> {
        None
    }

    #[allow(clippy::unnecessary_wraps, clippy::needless_pass_by_value, reason = "the macOS twin can fail and keeps the callback")]
    pub fn watch(_on_change: Option<OnChange>) -> AppResult<bool> {
        Ok(false)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_dropped_file_matches_its_music_track_by_path_or_by_the_same_file() {
        let dir = tempfile::tempdir().unwrap();
        let music = dir.path().join("Music");
        std::fs::create_dir(&music).unwrap();
        let a = music.join("a.mp3");
        let b = music.join("b.mp3");
        std::fs::write(&a, b"a").unwrap();
        std::fs::write(&b, b"b").unwrap();
        // Track 1 has a.mp3 (in no playlist: the index is library-wide); two tracks share b.mp3.
        let index: FileIndex = [(rbl_core::durable::nfc_path(&a), vec![1]), (rbl_core::durable::nfc_path(&b), vec![2, 3])].into_iter().collect();
        // The same file through another spelling of its folder.
        let alias = dir.path().join("Alias");
        std::os::unix::fs::symlink(&music, &alias).unwrap();
        let got = match_files(&index, &[a.clone(), b.clone(), music.join("c.mp3"), alias.join("a.mp3"), PathBuf::new()]);
        assert_eq!(
            got,
            [
                TrackMatch::Track { id: hex(1), held: false },
                TrackMatch::Ambiguous,
                TrackMatch::Missing,
                TrackMatch::Track { id: hex(1), held: false },
                TrackMatch::Missing,
            ]
        );
    }

    /// HOUSE in Music's order: track 1 at 0, track 2 at 1, a cloud-only
    /// entry at 2, track 2 again at 3. The view is sorted so the second copy
    /// of track 2 comes first; library rows 5 and 7 are tracks 1 and 2.
    fn house_view() -> (ItunesView, rbl_index::Library, rbl_index::folder::FolderView) {
        use rbl_index::folder::{FolderEntry, FolderView};
        let source = |position, track| SourceEntry { position, track, path: PathBuf::from("/m/x.mp3") };
        let view = ItunesView {
            expected: Some(crate::music_link::Expected::Playlist { id: 0xA1, name: "HOUSE".into(), parent: None, count: 4, order: "00000000000000AA".into() }),
            waiting: None,
            entries: vec![source(0, 1), source(1, 2), source(3, 2)],
        };
        let mut library = rbl_index::Library::default();
        library.ids = (0..8).map(|n| 1000 + n).collect();
        let mut folder = FolderView::default();
        folder.entries = vec![FolderEntry::Track(7), FolderEntry::Track(7), FolderEntry::Track(5)];
        folder.origin = vec![2, 1, 0];
        (view, library, folder)
    }

    #[test]
    fn each_copy_of_a_repeated_track_has_its_own_entry_key() {
        let (view, library, folder) = house_view();
        let keys: Vec<String> = keys_of(&view, &library, &folder, 2, 0).unwrap().into_iter().map(Option::unwrap).collect();
        assert_eq!(
            keys,
            [
                "entry:00000000000000A1:4:00000000000000AA:3:1007",
                "entry:00000000000000A1:4:00000000000000AA:1:1007",
                "entry:00000000000000A1:4:00000000000000AA:0:1005",
            ]
        );
    }

    #[test]
    fn a_key_removes_exactly_its_own_entry_or_nothing() {
        use crate::music_link::Entry;
        let (view, library, mut folder) = house_view();
        let key = |position: u32, id: u32| format!("entry:00000000000000A1:4:00000000000000AA:{position}:{id}");
        // The second copy alone, then both copies.
        assert_eq!(chosen_entries(&view, &library, &folder, &[key(3, 1007)]), Ok(vec![Entry { position: 3, track: 2 }]));
        assert_eq!(
            chosen_entries(&view, &library, &folder, &[key(1, 1007), key(3, 1007)]),
            Ok(vec![Entry { position: 1, track: 2 }, Entry { position: 3, track: 2 }])
        );
        let refused = |keys: &[String], folder: &rbl_index::folder::FolderView| chosen_entries(&view, &library, folder, keys).is_err();
        // A plain id, a repeated key, a stale count or hash, another
        // playlist, a position that holds another track: nothing at all.
        assert!(refused(&["1007".into()], &folder));
        assert!(refused(&[key(3, 1007), key(3, 1007)], &folder));
        assert!(refused(&["entry:00000000000000A1:5:00000000000000AA:3:1007".into()], &folder));
        assert!(refused(&["entry:00000000000000A1:4:00000000000000BB:3:1007".into()], &folder));
        assert!(refused(&["entry:00000000000000A2:4:00000000000000AA:3:1007".into()], &folder));
        assert!(refused(&[key(0, 1007)], &folder));
        // One good key and one bad one: nothing.
        assert!(refused(&[key(1, 1007), key(2, 1007)], &folder));
        // A copy a search hides is not listed, so it is not removed.
        folder.entries.truncate(1);
        folder.origin.truncate(1);
        assert!(refused(&[key(1, 1007)], &folder));
        assert_eq!(chosen_entries(&view, &library, &folder, &[key(3, 1007)]), Ok(vec![Entry { position: 3, track: 2 }]));
    }

    #[test]
    fn a_reorder_names_every_entry_once_in_the_rows_order() {
        use crate::music_link::Expected;
        let keys = |view: &ItunesView, library, folder| -> Vec<String> { keys_of(view, library, folder, 0, 2).unwrap().into_iter().map(Option::unwrap).collect() };
        let (mut view, library, folder) = house_view();
        // HOUSE holds 4, one of them not shown here: refused.
        let all = keys(&view, &library, &folder);
        assert!(view_order(&view, &library, &folder, &all).unwrap_err().contains("Every song"));
        // Every entry shown: the entries in the order of the keys.
        let source = |position, track| SourceEntry { position, track, path: PathBuf::from("/m/x.mp3") };
        view.expected = Some(Expected::Playlist { id: 0xA1, name: "HOUSE".into(), parent: None, count: 3, order: "00000000000000AA".into() });
        view.entries = vec![source(0, 1), source(1, 2), source(2, 2)];
        let all = keys(&view, &library, &folder);
        let shown = view_order(&view, &library, &folder, &all).unwrap();
        let turned: Vec<String> = all.iter().rev().cloned().collect();
        let mut back = view_order(&view, &library, &folder, &turned).unwrap();
        back.reverse();
        assert_eq!(back, shown);
        // A row missing (a search) or named twice: refused.
        assert!(view_order(&view, &library, &folder, &all[..2]).is_err());
        assert!(view_order(&view, &library, &folder, &[all[0].clone(), all[0].clone(), all[1].clone()]).is_err());
    }

    fn snapshot() -> MusicSnapshot {
        let mut files = HashMap::new();
        files.insert(1, Some(PathBuf::from("/m/a.mp3")));
        files.insert(2, Some(PathBuf::from("/m/b.mp3")));
        files.insert(3, None);
        MusicSnapshot {
            playlists: vec![
                MusicPlaylist { id: 10, parent: None, name: "DJ".into(), kind: MusicPlaylistKind::Folder, items: vec![] },
                MusicPlaylist { id: 11, parent: Some(10), name: "HOUSE".into(), kind: MusicPlaylistKind::Playlist, items: vec![2, 3, 1, 2] },
                MusicPlaylist { id: 12, parent: Some(10), name: "Disco".into(), kind: MusicPlaylistKind::Smart, items: vec![1] },
                MusicPlaylist { id: 13, parent: Some(99), name: "Loose".into(), kind: MusicPlaylistKind::Playlist, items: vec![] },
            ],
            files,
        }
    }

    #[test]
    fn a_drop_waiting_on_a_build_shares_it_and_a_stale_build_is_not_kept() {
        let cache = IndexCache::new();
        let builds = std::sync::atomic::AtomicUsize::new(0);
        let (started, building) = std::sync::mpsc::channel();
        let (finish, wait) = std::sync::mpsc::channel::<()>();
        let counted = &builds;
        let slow = move || {
            counted.fetch_add(1, Ordering::SeqCst);
            started.send(()).unwrap();
            wait.recv().unwrap();
            Ok(vec![(7, PathBuf::from("/Music/a.mp3"))])
        };
        let files = || {
            builds.fetch_add(1, Ordering::SeqCst);
            Ok(vec![(7, PathBuf::from("/Music/a.mp3"))])
        };
        std::thread::scope(|scope| {
            let background = scope.spawn(|| cache.get(1, 0, false, |_| true, slow).unwrap().0);
            building.recv().unwrap();
            let dropped = scope.spawn(|| cache.get(1, 0, false, |_| true, files).unwrap().0);
            finish.send(()).unwrap();
            let dropped = dropped.join().unwrap();
            assert_eq!(dropped.get(&PathBuf::from("/Music/a.mp3")), Some(&vec![7]));
            assert!(Arc::ptr_eq(&dropped, &background.join().unwrap()));
        });
        assert_eq!(builds.load(Ordering::SeqCst), 1, "built once for both");
        // A newer generation builds again; one built after the section went
        // off, or after the generation moved on, is not kept.
        cache.get(2, 1, false, |_| false, files).unwrap();
        cache.get(2, 1, false, |_| true, files).unwrap();
        assert_eq!(builds.load(Ordering::SeqCst), 3);
        cache.get(2, 1, false, |_| true, files).unwrap();
        assert_eq!(builds.load(Ordering::SeqCst), 3, "held");
        cache.clear();
        cache.get(2, 1, false, |_| true, files).unwrap();
        assert_eq!(builds.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn a_read_that_changed_only_playlists_keeps_the_index_until_a_drop_misses() {
        let cache = IndexCache::new();
        let builds = std::sync::atomic::AtomicUsize::new(0);
        let files = || {
            builds.fetch_add(1, Ordering::SeqCst);
            Ok(vec![(7, PathBuf::from("/Music/a.mp3"))])
        };
        let (_, carried) = cache.get(1, 50, false, |_| true, files).unwrap();
        assert!(!carried);
        // The next read changed a playlist, not a track's file: kept.
        let (_, carried) = cache.get(2, 50, false, |_| true, files).unwrap();
        assert!(carried);
        assert_eq!(builds.load(Ordering::SeqCst), 1);
        // A drop that missed asks for one built for this read.
        cache.get(2, 50, true, |_| true, files).unwrap();
        assert_eq!(builds.load(Ordering::SeqCst), 2);
        let (_, carried) = cache.get(2, 50, true, |_| true, files).unwrap();
        assert!(!carried, "built for this read now");
        assert_eq!(builds.load(Ordering::SeqCst), 2);
        // A file changed: built again.
        cache.get(3, 51, false, |_| true, files).unwrap();
        assert_eq!(builds.load(Ordering::SeqCst), 3);
        // The section going off meanwhile keeps nothing.
        assert!(!cache.get(4, 51, false, |_| false, files).unwrap().1);
        assert_eq!(builds.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn the_basis_follows_playlist_tracks_files_in_any_order() {
        let a = snapshot();
        let mut b = snapshot();
        b.playlists.pop();
        assert_eq!(basis(&a), basis(&b), "a playlist change alone");
        b.files.insert(2, Some(PathBuf::from("/m/moved.mp3")));
        assert_ne!(basis(&a), basis(&b));
        b.files.insert(2, Some(PathBuf::from("/m/b.mp3")));
        b.files.insert(4, None);
        assert_ne!(basis(&a), basis(&b), "a new track");
    }

    #[test]
    fn a_read_is_current_only_with_nothing_heard_since_it_began() {
        assert!(current_by(true, false, 4, 4));
        assert!(!current_by(true, false, 5, 4), "a change heard since");
        assert!(!current_by(true, true, 4, 4), "a change waiting to be read");
        assert!(!current_by(false, false, 4, 4), "no notification, or no read");
        // A slow read begun before the one kept is left, so it can't make
        // an older library look current.
        assert!(keeps(5, 5) && keeps(6, 5));
        assert!(!keeps(4, 5));
        // A caller waiting behind a read begun before it asked reads itself;
        // one behind a read begun after it asked takes that read.
        assert!(!joined(3, 3));
        assert!(joined(3, 4));
        // A read that failed never ended well: a caller who asked while it
        // ran (asked 4, the last good read 3) reads for itself.
        assert!(!joined(4, 3));
    }

    #[test]
    fn a_read_after_a_send_waits_only_until_music_has_written_it() {
        let now = std::time::Instant::now();
        assert_eq!(still_writing(None, now), std::time::Duration::ZERO);
        assert_eq!(still_writing(Some(now + WRITTEN_AFTER), now), WRITTEN_AFTER);
        assert_eq!(still_writing(Some(now), now + WRITTEN_AFTER), std::time::Duration::ZERO, "long past");
    }

    #[test]
    fn node_ids_round_trip_as_numbers() {
        assert_eq!(node_id(0x0A), "music:000000000000000A");
        assert_eq!(parse_node_id("music:000000000000000a"), Some(10));
        assert_eq!(parse_node_id("music:F00DFACEB00CD00D"), Some(0xF00D_FACE_B00C_D00D));
        assert_eq!(parse_node_id("dir:1:/x"), None);
    }

    #[test]
    fn what_music_confirmed_is_what_an_edit_is_checked_against_and_a_delete_on_its_way_takes_none() {
        use crate::music_link::{Expected, Recorded};
        use crate::music_pending::{add, Awaited, Badge, Confirmed};
        let raw = Arc::new(snapshot());
        let now = std::time::Instant::now();
        let mut pending = Vec::new();
        add(&mut pending, Awaited::of(&Recorded::Created { id: 20, parent: Some(10), name: "Opener".into(), folder: false }, "New Playlist “Opener”".into(), now));
        add(&mut pending, Awaited::of(&Recorded::Renamed { id: 11, from: "HOUSE".into(), to: "House".into() }, "Rename".into(), now));
        add(&mut pending, Awaited::of(&Recorded::Deleted { id: 13, parent: None, name: "Loose".into(), folder: false }, "Undo".into(), now));
        let confirmed = Confirmed::of(&raw, &pending, now);
        let dto = library_dto(&confirmed, 4);
        let node = |name: &str| dto.nodes.iter().find(|n| n.name == name).unwrap();
        let made = node("Opener");
        assert_eq!((made.parent_id.as_str(), made.depth, made.resort), (node_id(10).as_str(), 1, true));
        assert_eq!(made.waiting.as_ref().map(|w| w.badge), Some(Badge::New));
        // What an edit of it is checked against: as Music confirmed it.
        assert_eq!(made.expected, Expected::of(confirmed.view(), Some(20)));
        assert!(matches!(&made.expected, Some(Expected::Playlist { count: 0, parent: Some(10), .. })));
        let renamed = node("House");
        assert!(matches!(&renamed.expected, Some(Expected::Playlist { name, .. }) if name == "House"));
        assert_eq!(renamed.waiting.as_ref().and_then(|w| w.renamed_from.as_deref()), Some("HOUSE"));
        // DJ holds the new playlist now; the deleted one has no state to edit.
        assert!(matches!(&node("DJ").expected, Some(Expected::Folder { children, .. }) if children.contains(&20)));
        assert!(node("Loose").expected.is_none());
        assert_eq!(dto.top, Expected::of(confirmed.view(), None));
    }

    #[test]
    fn the_tree_nests_by_parent_and_counts_entries_without_a_file() {
        let raw = Arc::new(snapshot());
        let dto = library_dto(&crate::music_pending::Confirmed::of(&raw, &[], std::time::Instant::now()), 3);
        let shape: Vec<(&str, u32, u32, u32)> =
            dto.nodes.iter().map(|n| (n.name.as_str(), n.depth, n.count, n.not_downloaded)).collect();
        // An unknown parent puts a playlist at the top level.
        assert_eq!(shape, vec![("DJ", 0, 0, 0), ("HOUSE", 1, 3, 1), ("Disco", 1, 1, 0), ("Loose", 0, 0, 0)]);
        assert_eq!(dto.nodes[1].parent_id, node_id(10));
        assert_eq!(dto.nodes[3].parent_id, "");
    }

    #[test]
    fn a_playlist_keeps_its_order_and_repeats_and_drops_entries_without_a_file() {
        let paths: Vec<PathBuf> = files_of(&snapshot(), 11).into_iter().map(|(_, p)| p).collect();
        assert_eq!(paths, vec![PathBuf::from("/m/b.mp3"), PathBuf::from("/m/a.mp3"), PathBuf::from("/m/b.mp3")]);
    }

    #[test]
    fn a_folder_lists_each_file_once_across_its_playlists() {
        let paths: Vec<PathBuf> = files_of(&snapshot(), 10).into_iter().map(|(_, p)| p).collect();
        assert_eq!(paths, vec![PathBuf::from("/m/b.mp3"), PathBuf::from("/m/a.mp3")]);
        assert_eq!(files_of(&snapshot(), 404), Vec::new());
    }
}
