//! Edits to Music playlists (docs/plans/music-app-live-link.md §9, P4a).
//!
//! The window asks for one typed [`MusicEdit`] with the state it showed
//! ([`Expected`]); [`run`] takes it through every check in §9.2, in order,
//! and journals what it would send. In this build every edit runs in shadow
//! mode: it is planned, checked against the firewall and probed with reads,
//! and never sent. The app build has no code that can send a change
//! (the sender's change path is compiled into tests only), so that is not a promise of
//! this module but a fact of the binary.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::error::{AppError, AppResult, ErrorKind};
use crate::itunes_link::{hex, hex_id, hex_list, hex_option, MusicPlaylist, MusicPlaylistKind, MusicSnapshot};
use crate::music_firewall::code::{
    FOLDER_PLAYLIST, SPECIAL_FOLDER, SPECIAL_NONE, USER_PLAYLIST,
};
use crate::music_firewall::{build, check_change, AppleEvent, CheckedChange, Code, Context, Desc, Facts};
use crate::music_shadow::{self, Ids, Known, LiveNode, Music, Outcome, Reads};

/// Where a conflicting change most likely came from (Music's library syncs
/// with the person's other devices), as text a message can be built from.
macro_rules! elsewhere {
    () => {
        "perhaps in Music, on your iPhone or on another Mac"
    };
}

/// Apple Music subscription playlists: listed among a folder's children,
/// never written to.
const SUBSCRIPTION_PLAYLIST: Code = *b"cSuP";
/// The most events checked against one read of the facts.
pub const CHUNK: usize = 20;
/// Facts older than this end the chunk and are read again, well inside the
/// firewall's `MAX_FACT_AGE`.
pub const FRESH: Duration = Duration::from_secs(5);

/// A reorder (or its undo) that needs more range moves than this asks
/// first (`reorder-in-music.md` §1); appends never count.
pub const REORDER_ASK_ABOVE: usize = 10;
/// How recent the session's Music backup must be (S7).
pub const BACKUP_WITHIN: Duration = Duration::from_secs(24 * 3600);
/// How many request ids the link store remembers, to refuse a repeat.
const REMEMBERED_REQUESTS: usize = 500;

// ---------------------------------------------------------------- the edit

/// One entry of a playlist: its place in Music's full order (entries with no
/// file on this Mac count) and the track it should hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub position: u32,
    #[serde(with = "hex_id")]
    pub track: u64,
}

/// What the window asks of Music. Every id is a persistent ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MusicEdit {
    Append {
        #[serde(with = "hex_id")]
        playlist: u64,
        #[serde(with = "hex_list")]
        tracks: Vec<u64>,
    },
    Remove {
        #[serde(with = "hex_id")]
        playlist: u64,
        entries: Vec<Entry>,
    },
    CreatePlaylist {
        #[serde(with = "hex_option")]
        parent: Option<u64>,
        name: String,
    },
    CreateFolder {
        #[serde(with = "hex_option")]
        parent: Option<u64>,
        name: String,
    },
    Rename {
        #[serde(with = "hex_id")]
        id: u64,
        name: String,
    },
    /// A playlist, never a folder, into a folder.
    Move {
        #[serde(with = "hex_id")]
        id: u64,
        #[serde(with = "hex_id")]
        into: u64,
    },
    DeletePlaylist {
        #[serde(with = "hex_id")]
        id: u64,
    },
    /// A folder with no playlists in it: the window deletes what is in it
    /// first, one edit each (§9.13c).
    DeleteFolder {
        #[serde(with = "hex_id")]
        id: u64,
    },
    /// Every entry of a playlist in a new order, from the window:
    /// `order[k]` is the entry (by its place in Music's full order now) that
    /// ends up at place k (`reorder-in-music.md` §2).
    Reorder {
        #[serde(with = "hex_id")]
        playlist: u64,
        order: Vec<Entry>,
    },
    /// rbxport's own, for Undo and Redo only: `add` appended, then the
    /// playlist moved into the track sequence `target`. It never removes.
    /// `places`, when given, is each added track's place in `target`
    /// (ascending), so a copy goes back where that copy was.
    Arrange {
        #[serde(with = "hex_id")]
        playlist: u64,
        #[serde(with = "hex_list")]
        target: Vec<u64>,
        #[serde(with = "hex_list")]
        add: Vec<u64>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        places: Vec<u32>,
    },
}

impl MusicEdit {
    /// What it acts on: the playlist or folder it changes, or the folder a
    /// new one goes in (None for the top level).
    fn target(&self) -> Option<u64> {
        match self {
            Self::Append { playlist, .. } | Self::Remove { playlist, .. } | Self::Reorder { playlist, .. } | Self::Arrange { playlist, .. } => Some(*playlist),
            Self::CreatePlaylist { parent, .. } | Self::CreateFolder { parent, .. } => *parent,
            Self::Rename { id, .. } | Self::Move { id, .. } | Self::DeletePlaylist { id } | Self::DeleteFolder { id } => Some(*id),
        }
    }

    /// Every playlist or folder whose facts the edit needs.
    pub(crate) fn touched(&self) -> Vec<u64> {
        match self {
            Self::Move { id, into } => vec![*id, *into],
            other => other.target().into_iter().collect(),
        }
    }

    fn tracks(&self) -> &[u64] {
        match self {
            Self::Append { tracks, .. } | Self::Arrange { add: tracks, .. } => tracks,
            _ => &[],
        }
    }

    /// A short description for the journal and the window.
    fn describe(&self, name: &dyn Fn(u64) -> String) -> String {
        match self {
            Self::Append { playlist, tracks } => format!("add {} to {}", count(tracks.len() as u64, "song", "songs"), name(*playlist)),
            Self::Remove { playlist, entries } => format!("remove {} from {}", count(entries.len() as u64, "entry", "entries"), name(*playlist)),
            Self::CreatePlaylist { parent, name: new } => format!("make playlist \"{new}\" in {}", parent.map_or("the top level".into(), name)),
            Self::CreateFolder { parent, name: new } => format!("make folder \"{new}\" in {}", parent.map_or("the top level".into(), name)),
            Self::Rename { id, name: new } => format!("rename {} to \"{new}\"", name(*id)),
            Self::Move { id, into } => format!("move {} into {}", name(*id), name(*into)),
            Self::DeletePlaylist { id } => format!("delete the playlist {} ({SONGS_STAY})", name(*id)),
            Self::DeleteFolder { id } => format!("delete folder {}", name(*id)),
            Self::Reorder { playlist, .. } => format!("reorder {}", name(*playlist)),
            Self::Arrange { playlist, add, .. } if add.is_empty() => format!("put {} back in order", name(*playlist)),
            Self::Arrange { playlist, add, .. } => format!("put {} back in {}", count(add.len() as u64, "song", "songs"), name(*playlist)),
        }
    }
}

/// What every delete says, so it is never read as losing music: a
/// playlist's songs are never deleted from the library (§8c item 3).
const SONGS_STAY: &str = "its songs stay in your library";

fn count(n: u64, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

/// What the window showed of a playlist, folder or the top level when the
/// edit was asked for, from the iTunesLibrary read it drew. Music must still
/// hold exactly this when the edit is checked (S5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Expected {
    Playlist {
        #[serde(with = "hex_id")]
        id: u64,
        name: String,
        #[serde(with = "hex_option")]
        parent: Option<u64>,
        /// Every entry, those with no file on this Mac too.
        count: u64,
        /// [`order_hash`] of its entries' track persistent IDs in order.
        order: String,
    },
    Folder {
        #[serde(with = "hex_id")]
        id: u64,
        name: String,
        #[serde(with = "hex_option")]
        parent: Option<u64>,
        /// Its child playlists and folders, sorted by persistent ID.
        #[serde(with = "hex_list")]
        children: Vec<u64>,
    },
    Top {
        /// The playlists and folders at the top level, sorted.
        #[serde(with = "hex_list")]
        children: Vec<u64>,
    },
}

impl Expected {
    /// A playlist holding `entries`, (entry id, track) in order.
    fn playlist_with(id: u64, name: String, parent: Option<u64>, entries: &[(i64, u64)]) -> Self {
        Self::Playlist { id, name, parent, count: entries.len() as u64, order: order_hash(entries.iter().map(|(_, t)| *t)) }
    }

    fn id(&self) -> Option<u64> {
        match self {
            Self::Playlist { id, .. } | Self::Folder { id, .. } => Some(*id),
            Self::Top { .. } => None,
        }
    }

    /// The expected state of `id` (None: the top level) in `snapshot`.
    pub fn of(snapshot: &MusicSnapshot, id: Option<u64>) -> Option<Self> {
        let children = children_by_parent(snapshot);
        match id {
            None => Some(Self::Top { children: children.get(&None).cloned().unwrap_or_default() }),
            Some(id) => snapshot.playlists.iter().find(|p| p.id == id).map(|p| Self::of_playlist(p, &children)),
        }
    }

    /// The expected state of every playlist and folder, by persistent ID:
    /// one pass, for a whole tree.
    #[must_use]
    pub fn all(snapshot: &MusicSnapshot) -> HashMap<u64, Self> {
        let children = children_by_parent(snapshot);
        snapshot.playlists.iter().map(|p| (p.id, Self::of_playlist(p, &children))).collect()
    }

    fn of_playlist(playlist: &MusicPlaylist, children: &HashMap<Option<u64>, Vec<u64>>) -> Self {
        let id = playlist.id;
        match playlist.kind {
            MusicPlaylistKind::Folder => Self::Folder {
                id,
                name: playlist.name.clone(),
                parent: playlist.parent,
                children: children.get(&Some(id)).cloned().unwrap_or_default(),
            },
            _ => Self::Playlist {
                id,
                name: playlist.name.clone(),
                parent: playlist.parent,
                count: playlist.items.len() as u64,
                order: order_hash(playlist.items.iter().copied()),
            },
        }
    }
}

/// Each parent's children (None: the top level), sorted, by the parent Music
/// gives: the same rule the live read is compared with, so a playlist whose
/// parent rbxport does not list is not moved to the top here.
fn children_by_parent(snapshot: &MusicSnapshot) -> HashMap<Option<u64>, Vec<u64>> {
    let mut out: HashMap<Option<u64>, Vec<u64>> = HashMap::new();
    for p in &snapshot.playlists {
        out.entry(p.parent).or_default().push(p.id);
    }
    for children in out.values_mut() {
        children.sort_unstable();
    }
    out
}

/// A fingerprint of a playlist's order over its entries' track persistent
/// IDs; the entry count is compared beside it.
pub use rbl_core::order::order_hash;

/// A playlist's or folder's name in `snapshot`, or its persistent ID.
fn name_in(snapshot: &MusicSnapshot, id: u64) -> String {
    snapshot.playlists.iter().find(|p| p.id == id).map_or_else(|| hex(id), |p| p.name.clone())
}

pub(crate) fn same_name(a: &str, b: &str) -> bool {
    a.nfc().eq(b.nfc())
}

/// The confirmation the window got from the person, for the S8 count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Confirmation {
    /// The count the person was shown and agreed to.
    pub count: u64,
}

/// One request from the window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditRequest {
    /// Unique per request: a request seen before is refused.
    pub request: String,
    pub edit: MusicEdit,
    /// The state of each object in [`MusicEdit::touched`] order: for a Move
    /// the playlist then the folder, for a Create its parent (or the top).
    pub expected: Vec<Expected>,
    #[serde(default)]
    pub confirmed: Option<Confirmation>,
    /// Never read from the window, so no request can claim to be an undo
    /// or the canary.
    #[serde(skip)]
    pub purpose: Purpose,
}

impl EditRequest {
    /// A request rbxport makes itself: an undo, or the canary's.
    fn internal(edit: MusicEdit, expected: Vec<Expected>, confirmed: Option<Confirmation>, purpose: Purpose) -> Self {
        Self { request: uuid::Uuid::new_v4().to_string(), edit, expected, confirmed, purpose }
    }
}

/// Why an edit runs: asked for in the window, or made by rbxport itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Purpose {
    #[default]
    Window,
    /// Undo or Redo of a sent edit (§9.3): sent, or refused; never run in
    /// shadow, where it would change nothing.
    Undo(Precondition),
    /// The version check, on its own sandbox playlist (§9.13 P4b-2 item 3).
    Canary,
}

/// What Music must hold for an undo, beyond the state in `expected`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Precondition {
    /// The target holds exactly these tracks, in order. Entry ids are not
    /// compared: Music renumbers them by itself and swaps them between
    /// copies of a track (`reorder-research.md` §6a).
    Tracks(Vec<u64>),
    /// What rbxport's own sent Create made: undone by deleting it, and only
    /// while it is empty (§9.13 (e)).
    Created(u64),
    /// The name or parent in `expected` says it all.
    Shown,
}

// ---------------------------------------------------------------- the link store

/// Whether rbxport may edit Music.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    #[default]
    ReadOnly,
    /// Editing on, Settings › iTunes › *Send edits to Music* (§9.13b):
    /// edits are checked and journalled, and sent to every ticked playlist
    /// and folder and the top level, unless a check holds them in shadow.
    Shadow,
}

/// The library an edit may go to: the one that was open when the person
/// chose to edit (§8a item 1, §8c item 5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Identity {
    #[serde(with = "hex_id")]
    pub source: u64,
    pub library_url: String,
}

/// A Music version on a macOS build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicVersion {
    pub music: String,
    pub os: String,
}

/// The versions edits may be sent with (§9.13 (iv)): seeded with the one the
/// sandbox runs passed on; a hard-rule trip takes its version off, and the
/// canary (P4b-2) adds versions that pass it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Passed(pub Vec<MusicVersion>);

impl Passed {
    fn add(&mut self, version: &MusicVersion) {
        if !self.0.contains(version) {
            self.0.push(version.clone());
        }
    }
}

impl Default for Passed {
    fn default() -> Self {
        Self(vec![MusicVersion { music: "1.5.6".into(), os: "24G517".into() }])
    }
}

/// A playlist or folder rbxport will not edit until the person has looked
/// at it in Music (§9.13 item 4c).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hold {
    #[serde(with = "hex_id")]
    pub id: u64,
    pub name: String,
    pub reason: String,
    pub at: String,
    /// A shrink hold (P4b-2b): the playlist lost entries in Music by no
    /// edit rbxport sent, from this many. It clears by itself once the
    /// playlist is back to this count, or by *That Was Me* for it alone;
    /// *I've Checked It* is for holds after an edit rbxport sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shrank_from: Option<u64>,
}

/// Why nothing is sent to Music until the person has checked it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Suspension {
    pub reason: String,
    pub at: String,
}

/// The link's own state, in the app-support folder. Created only when the
/// iTunes section is turned on (R19).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkStore {
    pub mode: Mode,
    /// Ticked playlists and folders (a folder covers what is in it).
    #[serde(with = "hex_list")]
    pub ticks: Vec<u64>,
    #[serde(default)]
    pub identity: Option<Identity>,
    /// The latest request ids, oldest first.
    #[serde(default)]
    pub requests: VecDeque<String>,
    /// Saved by a build where editing on means *Send edits to Music*:
    /// everything ticked is sent to (§9.13b). A store without it was saved
    /// when editing on meant only checking, or sending only where a
    /// per-playlist switch was on: [`Self::move_to_one_switch`] turns
    /// its editing off once.
    #[serde(default)]
    pub sends_ticked: bool,
    /// Settings › iTunes › *Delete playlists and folders* (§9.13c): with
    /// sending on, a delete the window asks for is sent. Off by default.
    #[serde(default)]
    pub send_deletes: bool,
    /// Playlists and folders rbxport itself deleted, newest last (at most
    /// [`DELETED_KEPT`]): their going is no shrink to hold (§9.13c), even
    /// when the read that shows it comes after a restart.
    #[serde(default, with = "hex_list")]
    pub deleted: Vec<u64>,
    #[serde(default)]
    pub holds: Vec<Hold>,
    #[serde(default)]
    pub suspended: Option<Suspension>,
    /// What rbxport's own sent Creates made, so undo (P4b-2) deletes only
    /// one of these.
    #[serde(default, with = "hex_list")]
    pub created: Vec<u64>,
    #[serde(default)]
    pub passed: Passed,
    /// Each ticked plain playlist's entry count at the last read: the first
    /// read after a start is judged against it, so a loss while rbxport was
    /// closed is caught (§9.13 P4b-2 item 2).
    #[serde(default, with = "crate::itunes_link::hex_map")]
    pub counts: std::collections::BTreeMap<u64, u64>,
    /// The canary's sandbox, once the person confirmed it.
    #[serde(default)]
    pub canary: Option<CanarySetup>,
    /// The versions a reorder may be sent with (`reorder-in-music.md` §10):
    /// empty until the canary's range step passes on one, and a reorder
    /// Music answered in another order than planned takes its version off.
    #[serde(default)]
    pub reorder_passed: Vec<MusicVersion>,
}

/// How many of rbxport's own deletes the link remembers.
pub const DELETED_KEPT: usize = 200;

/// The sandbox the version check runs in (§9.13 P4b-2 item 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CanarySetup {
    /// The folder "rbxport sandbox".
    #[serde(with = "hex_id")]
    pub folder: u64,
    /// A dummy track by the artist "rbxport sandbox".
    #[serde(with = "hex_id")]
    pub track: u64,
    /// A second one, for the range step (`reorder-in-music.md` §10). A
    /// setup from before it is asked for again.
    #[serde(default, with = "hex_option")]
    pub second: Option<u64>,
    /// "rbxport canary", once a sent Create made it.
    #[serde(default, with = "hex_option")]
    pub playlist: Option<u64>,
}

impl LinkStore {
    pub const FILE: &'static str = "link.json";

    pub fn load(dir: &Path) -> AppResult<Option<Self>> {
        match std::fs::read(dir.join(Self::FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| AppError::new(ErrorKind::Malformed, "rbxport's iTunes link settings could not be read.").with_detail(e.to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(AppError::new(ErrorKind::NotFound, "rbxport's iTunes link settings could not be read.").with_detail(e.to_string())),
        }
    }

    pub fn save(&self, dir: &Path) -> AppResult<()> {
        let fail = |e: std::io::Error| AppError::new(ErrorKind::Internal, "rbxport's iTunes link settings could not be saved.").with_detail(e.to_string());
        crate::durable::create_dir_all(dir).map_err(fail)?;
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| AppError::internal(e.to_string()))?;
        crate::durable::write(&dir.join(Self::FILE), &bytes).map_err(fail)
    }

    /// Every ticked id and everything under a ticked folder, in `snapshot`.
    #[must_use]
    pub fn ticked(&self, snapshot: &MusicSnapshot) -> HashSet<u64> {
        below(self.ticks.iter().copied(), snapshot)
    }

    /// Moves a store saved before *Send edits to Music* on the safe side:
    /// editing that was on (only checking, or sending only where a switch
    /// was on) is turned off, so nothing starts sending to a playlist it did
    /// not before; it is turned on again in Settings › iTunes. Whether the
    /// store changed.
    pub fn move_to_one_switch(&mut self) -> bool {
        if std::mem::replace(&mut self.sends_ticked, true) {
            return false;
        }
        if self.mode == Mode::Shadow {
            self.mode = Mode::ReadOnly;
            tracing::warn!(target: "music_link", "editing Music was turned off for the new Send edits to Music switch; turn it on in Settings › iTunes");
        }
        true
    }

    /// *Send edits to Music* on or off. Off also turns *Delete playlists and
    /// folders* off: it is asked about again each time sending is turned on.
    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        if mode == Mode::ReadOnly {
            self.send_deletes = false;
        }
    }

    /// *Delete playlists and folders*: only while edits are sent (§9.13c).
    pub fn set_deletes(&mut self, on: bool) -> AppResult<()> {
        if on && self.mode != Mode::Shadow {
            return Err(AppError::new(ErrorKind::Conflict, "Turn on Send edits to Music first."));
        }
        self.send_deletes = on;
        Ok(())
    }

    /// Records a playlist or folder rbxport deleted: its going is expected.
    pub fn record_delete(&mut self, id: u64) {
        if !self.deleted.contains(&id) {
            self.deleted.push(id);
        }
        self.forget_old_deletes();
    }

    fn forget_old_deletes(&mut self) {
        let over = self.deleted.len().saturating_sub(DELETED_KEPT);
        self.deleted.drain(..over);
    }

    pub fn hold_on(&self, id: u64) -> Option<&Hold> {
        self.holds.iter().find(|h| h.id == id)
    }

    /// Holds each of `ids` that has no hold yet, and suspends sending unless
    /// it is already suspended (§9.13 item 4c).
    pub fn hold(&mut self, ids: impl IntoIterator<Item = u64>, name: impl Fn(u64) -> String, reason: &str) {
        let at = rbl_core::time::now();
        for id in ids {
            self.put(Hold { id, name: name(id), reason: reason.to_owned(), at: at.clone(), shrank_from: None });
        }
        self.suspended.get_or_insert(Suspension { reason: reason.to_owned(), at });
    }

    /// Holds a playlist that lost entries in Music, by no edit rbxport sent,
    /// from `from`, without suspending sending (P4b-2b).
    pub fn hold_shrink(&mut self, id: u64, name: &str, reason: &str, from: u64) {
        self.put(Hold { id, name: name.to_owned(), reason: reason.to_owned(), at: rbl_core::time::now(), shrank_from: Some(from) });
    }

    /// Adds `hold` unless its playlist has one. A hold after a sent edit
    /// reaching a shrink hold makes it that kind: it no longer clears by
    /// itself, nor by *That Was Me*. Otherwise the first reason stays.
    fn put(&mut self, hold: Hold) {
        match self.holds.iter_mut().find(|h| h.id == hold.id) {
            Some(existing) if hold.shrank_from.is_none() => existing.shrank_from = None,
            Some(_) => {}
            None => self.holds.push(hold),
        }
    }

    /// *That Was Me* for one playlist: its shrink hold goes. Whether there
    /// was one; any other hold is left for *I've Checked It*.
    pub fn clear_shrink(&mut self, id: u64) -> bool {
        let before = self.holds.len();
        self.holds.retain(|h| h.id != id || h.shrank_from.is_none());
        self.holds.len() != before
    }

    fn remember(&mut self, request: &str) {
        self.requests.push_back(request.to_owned());
        while self.requests.len() > REMEMBERED_REQUESTS {
            self.requests.pop_front();
        }
    }

    /// Takes in what an edit changed in its copy of the store, `before` →
    /// `after`, field by field (§9.13 item 8), so a copy taken before a slow
    /// edit never overwrites what changed meanwhile: new requests, ticks,
    /// switches and Creates, holds, a suspension, a version taken off.
    pub fn merge_edit(&mut self, before: &Self, after: &Self) {
        for request in after.requests.iter().filter(|r| !before.requests.contains(r)) {
            if !self.requests.contains(request) {
                self.remember(request);
            }
        }
        push_new(&mut self.ticks, &before.ticks, &after.ticks);
        push_new(&mut self.created, &before.created, &after.created);
        push_new(&mut self.deleted, &before.deleted, &after.deleted);
        self.forget_old_deletes();
        for hold in &after.holds {
            if !before.holds.contains(hold) {
                self.put(hold.clone());
            }
        }
        if before.suspended.is_none() && self.suspended.is_none() {
            self.suspended.clone_from(&after.suspended);
        }
        self.passed.0.retain(|v| !before.passed.0.contains(v) || after.passed.0.contains(v));
        for version in after.passed.0.iter().filter(|v| !before.passed.0.contains(v)) {
            self.passed.add(version);
        }
        for (id, n) in &after.counts {
            if before.counts.get(id) != Some(n) {
                self.counts.insert(*id, *n);
            }
        }
        if after.canary != before.canary {
            self.canary.clone_from(&after.canary);
        }
        self.reorder_passed.retain(|v| !before.reorder_passed.contains(v) || after.reorder_passed.contains(v));
        for version in after.reorder_passed.iter().filter(|v| !before.reorder_passed.contains(v)) {
            if !self.reorder_passed.contains(version) {
                self.reorder_passed.push(version.clone());
            }
        }
    }
}

/// Appends to `to` each id `after` has that `before` did not, once.
fn push_new(to: &mut Vec<u64>, before: &[u64], after: &[u64]) {
    for id in after.iter().filter(|id| !before.contains(id)) {
        if !to.contains(id) {
            to.push(*id);
        }
    }
}

/// Each of `roots` listed in `snapshot` and everything under it, walked down
/// from each, each id once, so a loop in Music's parents cannot loop here.
fn below(roots: impl Iterator<Item = u64>, snapshot: &MusicSnapshot) -> HashSet<u64> {
    let children = children_by_parent(snapshot);
    let listed: HashSet<u64> = snapshot.playlists.iter().map(|p| p.id).collect();
    let mut out = HashSet::new();
    let mut stack: Vec<u64> = roots.filter(|id| listed.contains(id)).collect();
    while let Some(id) = stack.pop() {
        if out.insert(id) {
            stack.extend(children.get(&Some(id)).into_iter().flatten().copied());
        }
    }
    out
}

// ---------------------------------------------------------------- the journal

/// One line of the journal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "line", rename_all = "camelCase")]
pub enum JournalLine {
    Begin {
        /// The journal's format, so a later build reads it right.
        v: u32,
        request: String,
        mode: Mode,
        /// Whether this edit sends events to Music, decided here and not
        /// changed by a switch during it. Only an edit that sends can leave
        /// a playlist indeterminate.
        sends: bool,
        /// Why an edit runs in shadow instead.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        not_sent: Option<String>,
        at: String,
        what: String,
        edit: MusicEdit,
        expected: Vec<Expected>,
        /// The affected playlists as Music held them when checked.
        state: Vec<PlaylistState>,
        /// Every check run so far, failed ones too (step 2 in shadow).
        checks: Vec<Check>,
        /// A reorder's plan: the base order is `state[0].entries`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        plan: Option<ReorderPlan>,
    },
    /// An edit refused before its events, after the version and library
    /// gate: what was checked, and why it stopped.
    Refused {
        request: String,
        at: String,
        what: String,
        checks: Vec<Check>,
        reason: String,
        /// What the window asked, and the state it asked it against: so a
        /// refusal can be told from the journal alone (lines before these
        /// fields have neither).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edit: Option<MusicEdit>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        expected: Vec<Expected>,
    },
    Event {
        request: String,
        n: usize,
        what: String,
        aeprint: String,
        check: Result<(), String>,
        outcome: EventOutcome,
        /// The titles Music gave for the tracks and entries it names, so the
        /// log shows what the event acts on, not only ids.
        #[serde(default)]
        tracks: Vec<String>,
        /// When it was checked.
        #[serde(default)]
        at: String,
        /// How long planning and probing it took.
        #[serde(default)]
        ms: u64,
        /// The Apple Events it cost, probes included.
        #[serde(default)]
        reads: u64,
        /// Written just before the event is sent: a [`JournalLine::Sent`]
        /// line follows once Music has been read back.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sent: Option<Pending>,
    },
    /// A sent event, after it: Music's answer and the read-back.
    Sent {
        request: String,
        n: usize,
        answer: Result<String, String>,
        /// Whether Music shows the event: None when the read-back shows
        /// neither it nor Music unchanged.
        applied: Option<bool>,
        /// What the read-back found, or why it does not match the edit.
        read_back: Result<String, String>,
        at: String,
        /// From the send to the end of the read-back.
        ms: u64,
        /// For a Remove, whether its track was in the library, and so was
        /// checked to still be there after (§9.13 item 3.8).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        removed_in_library: Option<bool>,
        /// For a range move, whether both its ends were library tracks, and
        /// so were checked to still be there after.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        moved_in_library: Option<bool>,
    },
    /// The version check ran (§9.13 P4b-2 item 3).
    Canary {
        at: String,
        version: MusicVersion,
        passed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// The person said they had checked Music (*I've Checked It*): edits
    /// that ended indeterminate before this line no longer hold anything.
    Checked { at: String },
    End {
        request: String,
        outcome: EndOutcome,
        #[serde(default)]
        ended_at: String,
        /// The whole edit, from its first check.
        #[serde(default)]
        ms: u64,
        /// Every Apple Event the edit sent, the gate's identity read aside.
        /// Beyond the events' own, these are the fact reads: the first, and
        /// the fresh one before each later chunk.
        #[serde(default)]
        reads: u64,
        /// A hard-rule trip took this version off the passed list: kept
        /// here too, so a settings file that failed to save cannot bring
        /// it back at the next start.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version_off: Option<MusicVersion>,
        /// A reorder answered in another order than planned took this
        /// version off the reorder list (§10).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reorder_off: Option<MusicVersion>,
    },
}

impl JournalLine {
    /// An edit's begin line, once it is checked and its send decision made.
    fn begin(request: &EditRequest, mode: Mode, not_sent: Option<&NotSent>, report: &Report, state: Vec<PlaylistState>, arranged: Option<&Arrangement>) -> Self {
        Self::Begin {
            v: JOURNAL_VERSION,
            request: request.request.clone(),
            mode,
            sends: not_sent.is_none(),
            not_sent: not_sent.map(|n| n.reason.clone()),
            checks: report.checks.clone(),
            at: rbl_core::time::now(),
            what: report.what.clone(),
            edit: request.edit.clone(),
            expected: request.expected.clone(),
            state,
            plan: arranged.map(ReorderPlan::of),
        }
    }
}

/// A reorder's plan, for the journal (§7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReorderPlan {
    #[serde(with = "hex_list")]
    pub target: Vec<u64>,
    #[serde(with = "hex_list")]
    pub add: Vec<u64>,
    /// Each range move, 1-based `[i, j]` as sent.
    pub moves: Vec<[u32; 2]>,
}

impl ReorderPlan {
    fn of(arranged: &Arrangement) -> Self {
        let one_based = |i: usize| u32::try_from(i + 1).unwrap_or(u32::MAX);
        let moves = arranged.moves.iter().map(|m| [one_based(m.first), one_based(m.last)]).collect();
        Self { target: arranged.target.clone(), add: arranged.add.clone(), moves }
    }
}

/// How an edit's events ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum EndOutcome {
    /// Every event was checked (shadow: and none sent), or sent and checked.
    Completed,
    /// Stopped before event `at` (1-based), for `reason`, with nothing sent.
    Refused { at: usize, reason: String },
    /// A clean stop: the events before `at` were sent, each read back as
    /// meant, and event `at` was not sent, or was sent and changed nothing
    /// (a range move Music refused or ignored) (§9.13 item 4b).
    Stopped { at: usize, reason: String },
    /// Event `at` was sent and Music's state after it is not the one meant,
    /// or unknown (§9.13 item 4c).
    Indeterminate { at: usize, reason: String },
    /// Cut off before its end (rbxport quit, say); closed when the person
    /// said they had checked Music.
    CutOff,
}

impl EndOutcome {
    /// How many of an edit's `total` events were sent and read back as meant.
    fn sent(&self, total: usize) -> usize {
        match self {
            Self::Completed => total,
            Self::Stopped { at, .. } => at - 1,
            _ => 0,
        }
    }
}

/// An event line written just before its event is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Pending {
    Pending,
}

/// The journal's format version.
pub const JOURNAL_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistState {
    #[serde(with = "hex_id")]
    pub id: u64,
    pub name: String,
    #[serde(with = "hex_option")]
    pub parent: Option<u64>,
    #[serde(with = "hex_list")]
    pub entries: Vec<u64>,
}

impl PlaylistState {
    /// The touched playlists as rbxport's read names them and Music's holds them.
    fn of(touched: &[u64], names: &HashMap<u64, &MusicPlaylist>, ids: &Ids) -> Vec<Self> {
        touched
            .iter()
            .filter_map(|pid| {
                let p = names.get(pid)?;
                let entries = ids.entries.get(pid).map(|e| e.iter().map(|(_, t)| *t).collect()).unwrap_or_default();
                Some(Self { id: *pid, name: p.name.clone(), parent: p.parent, entries })
            })
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EventOutcome {
    /// The firewall passed it and every reference resolved as meant.
    Matched,
    /// The firewall refused it, or a reference resolved to something else.
    Mismatch,
    /// Nothing to compare a reference with.
    Unverified,
    /// Checked against facts with the edit's earlier events applied in
    /// memory: in shadow mode they were never sent.
    DependsOnEarlier,
}

/// `music-journal.jsonl`: appended one fsynced line at a time.
pub struct Journal {
    path: PathBuf,
}

impl Journal {
    pub const FILE: &'static str = "music-journal.jsonl";

    pub fn at(dir: &Path) -> Self {
        Self { path: dir.join(Self::FILE) }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write(&self, line: &JournalLine) -> AppResult<()> {
        let fail = |e: std::io::Error| AppError::new(ErrorKind::Internal, "rbxport's Music journal could not be written.").with_detail(e.to_string());
        if let Some(dir) = self.path.parent() {
            crate::durable::create_dir_all(dir).map_err(fail)?;
        }
        let mut text = serde_json::to_string(line).map_err(|e| AppError::internal(e.to_string()))?;
        text.push('\n');
        let mut file = OpenOptions::new().create(true).append(true).read(true).open(&self.path).map_err(fail)?;
        // A line torn by a crash mid-write is ended first, so this one is
        // never glued onto it.
        if !ends_with_newline(&mut file).map_err(fail)? {
            text.insert(0, '\n');
        }
        file.write_all(text.as_bytes()).map_err(fail)?;
        rbl_core::durable::flush(&file).map_err(fail)
    }

    /// Requests begun in a sending mode with no end line: their playlists'
    /// outcome is unknown until read again (§8a item 5). A shadow begin
    /// with no end sent nothing and is not one of them.
    pub fn unfinished_sends(&self) -> AppResult<Vec<(String, Vec<u64>)>> {
        Ok(self.unchecked()?.into_iter().filter(|u| u.cut_off).map(|u| (u.request, u.touched.into_iter().map(|(id, _)| id).collect())).collect())
    }

    /// Sending edits the person has yet to check in Music: those cut off
    /// before their end line, and those that ended indeterminate since the
    /// last [`JournalLine::Checked`]. The journal is the durable record of
    /// holds, so a store that could not be saved loses none (§9.13 item 4c).
    pub fn unchecked(&self) -> AppResult<Vec<Unchecked>> {
        self.state().map(|state| state.unchecked)
    }

    /// What the journal holds against sending, in one read of it.
    pub fn state(&self) -> AppResult<JournalState> {
        let mut open: Vec<Unchecked> = Vec::new();
        let mut ended: Vec<Unchecked> = Vec::new();
        let mut versions_off: Vec<MusicVersion> = Vec::new();
        let mut reorder_off: Vec<MusicVersion> = Vec::new();
        let off = |list: &mut Vec<MusicVersion>, v: &Option<MusicVersion>| {
            if let Some(v) = v.as_ref().filter(|v| !list.contains(v)) {
                list.push(v.clone());
            }
        };
        for line in self.lines()? {
            match &line {
                JournalLine::End { version_off, reorder_off: off_reorder, .. } => {
                    off(&mut versions_off, version_off);
                    off(&mut reorder_off, off_reorder);
                }
                JournalLine::Canary { version, passed: true, .. } => {
                    versions_off.retain(|v| v != version);
                    reorder_off.retain(|v| v != version);
                }
                _ => {}
            }
            match line {
                JournalLine::Begin { request, sends: true, edit, state, .. } => {
                    let name = |id: u64| state.iter().find(|p| p.id == id).map_or_else(|| hex(id), |p| p.name.clone());
                    open.push(Unchecked { request, touched: edit.touched().into_iter().map(|id| (id, name(id))).collect(), cut_off: true });
                }
                JournalLine::End { request, outcome, .. } => {
                    if let Some(at) = open.iter().position(|u| u.request == request) {
                        let edit = open.remove(at);
                        if matches!(outcome, EndOutcome::Indeterminate { .. }) {
                            ended.push(Unchecked { cut_off: false, ..edit });
                        }
                    }
                }
                JournalLine::Checked { .. } => ended.clear(),
                _ => {}
            }
        }
        ended.extend(open);
        Ok(JournalState { unchecked: ended, versions_off, reorder_off })
    }

    /// Every line, a torn one from a crash mid-write left out (only ever the
    /// one being written: the last, or one a later write ended).
    fn lines(&self) -> AppResult<Vec<JournalLine>> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(AppError::new(ErrorKind::NotFound, "rbxport's Music journal could not be read.").with_detail(e.to_string())),
        };
        let raw: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        let mut out = Vec::with_capacity(raw.len());
        for (at, line) in raw.iter().enumerate() {
            match serde_json::from_str::<JournalLine>(line) {
                Ok(line) => out.push(line),
                Err(_) if at + 1 == raw.len() || !line.trim_end().ends_with('}') => {}
                Err(e) => {
                    return Err(AppError::new(ErrorKind::Malformed, "rbxport's Music journal has a line it cannot read.")
                        .with_detail(format!("line {}: {e}", at + 1)));
                }
            }
        }
        Ok(out)
    }
}

/// What the journal holds against sending (§9.13 item 4c).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalState {
    /// Sending edits the person has yet to check in Music.
    pub unchecked: Vec<Unchecked>,
    /// Versions a hard-rule trip took off that no later canary passed.
    pub versions_off: Vec<MusicVersion>,
    /// Versions a reorder off its plan took off the reorder list, likewise.
    pub reorder_off: Vec<MusicVersion>,
}

/// A sending edit the person has yet to check in Music.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unchecked {
    pub request: String,
    /// What it touched, with the names Music had for them.
    pub touched: Vec<(u64, String)>,
    /// Cut off before its end line; otherwise it ended indeterminate.
    pub cut_off: bool,
}

fn ends_with_newline(file: &mut std::fs::File) -> std::io::Result<bool> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    if file.metadata()?.len() == 0 {
        return Ok(true);
    }
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0u8; 1];
    file.read_exact(&mut last)?;
    Ok(last[0] == b'\n')
}

// ---------------------------------------------------------------- backups (S7)

/// A Matched set this app session took, and the library bundle it is of.
#[derive(Debug)]
struct Backed {
    at: Instant,
    /// Wall time too: `Instant` stands still while the Mac sleeps.
    taken: std::time::SystemTime,
    library: PathBuf,
}

/// Why S7's backup step did not pass.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Music changed while it was backed up: worth trying again later.
    Changed,
    Other(String),
}

impl Refusal {
    pub fn message(&self) -> String {
        match self {
            Self::Changed => "Music changed while it was backed up. Try again when it is idle.".into(),
            Self::Other(message) => message.clone(),
        }
    }
}

/// Takes a set when told, by a check, that one is still needed: it may
/// first wait for a backup already running.
pub type Take<'a> = dyn Fn(&dyn Fn() -> bool) -> AppResult<Option<crate::music_backup::Taken>> + 'a;

/// S7 for one app session (§9.2 step 6, §9.11): a Matched set of the linked
/// library from this session, taking one if there is none. One backup runs
/// at a time (`music_backup`'s lock), so an edit that comes during the
/// background backup waits for it and then passes on its set.
pub struct Session {
    backed: parking_lot::Mutex<Option<Backed>>,
}

impl Session {
    pub const fn new() -> Self {
        Self { backed: parking_lot::Mutex::new(None) }
    }

    fn fresh(&self, within: Duration, library: &Path) -> bool {
        self.backed.lock().as_ref().is_some_and(|b| {
            let wall = std::time::SystemTime::now().duration_since(b.taken).unwrap_or(Duration::MAX);
            b.at.elapsed() < within && wall < within && b.library == library
        })
    }

    /// Records a set just taken, if it is Matched and of a known library.
    pub fn record(&self, taken: &crate::music_backup::Taken) {
        if let (crate::music_backup::Verification::Matched, Some(library)) = (&taken.manifest.verified, &taken.library) {
            *self.backed.lock() = Some(Backed { at: Instant::now(), taken: std::time::SystemTime::now(), library: library.clone() });
        }
    }

    /// Passes with a Matched set of `library` from within `within`, taking
    /// one with `take` if there is none. How long it waited for a backup
    /// already in progress.
    pub fn ensure(&self, within: Duration, library: &Path, take: &Take<'_>) -> Result<Duration, Refusal> {
        let needed = || !self.fresh(within, library);
        if !needed() {
            return Ok(Duration::ZERO);
        }
        let started = Instant::now();
        let Some(taken) = take(&needed).map_err(|e| Refusal::Other(e.message))? else {
            // Another backup made one while this waited.
            return if needed() { Err(Refusal::Other("No Music backup was made.".into())) } else { Ok(started.elapsed()) };
        };
        if taken.manifest.verified != crate::music_backup::Verification::Matched {
            return Err(Refusal::Changed);
        }
        if taken.library.as_deref() != Some(library) {
            return Err(Refusal::Other("The Music library backed up is not the one editing was turned on for.".into()));
        }
        self.record(&taken);
        // Its own backup's time is not a wait for another one.
        Ok(Duration::ZERO)
    }
}

// ---------------------------------------------------------------- the pipeline

/// What the pipeline needs from the app, so tests can stand in for it.
/// A new method must also be forwarded in [`Counted`], or a default body
/// would silently stand in for the app's.
pub trait Env {
    fn music(&self) -> &dyn Music;
    /// The latest iTunesLibrary read.
    fn snapshot(&self) -> std::sync::Arc<MusicSnapshot>;
    /// The open library is the one recorded (§9.2 step 2).
    fn gate(&self, identity: Option<&Identity>) -> Result<(), String>;
    /// The running Music's version and the macOS build, if known.
    fn version(&self) -> Option<MusicVersion>;
    /// Sends one checked change to Music: the only way an edit reaches it.
    fn send(&self, change: &CheckedChange<'_>) -> AppResult<Desc>;
    /// Stop was pressed during this edit.
    fn stop_requested(&self) -> bool;
    /// Saves holds, a suspension or a version taken off at once, before the
    /// edit goes on (§9.13 item 4c).
    fn persist(&self, link: &LinkStore) -> Result<(), String>;
    /// `done` of an edit's `total` events were sent and read back as meant;
    /// the shrink detector should now expect the target at `expect`.
    fn sent(&self, done: usize, total: usize, expect: Option<Expectation>);
    /// The newest Music backup set, for the banner after a hard-rule trip.
    fn newest_backup(&self) -> Option<String>;
    /// A Matched Music backup of `identity`'s library from this session and
    /// within `within`, taking one if there is none. How long it waited for
    /// a backup already in progress.
    fn backup(&self, within: Duration, identity: &Identity) -> Result<Duration, String>;
    /// The kill switch (S10).
    fn paused(&self) -> bool;
    /// Reads Music's library again, so [`Env::snapshot`] shows what the
    /// canary just made or renamed.
    fn refresh(&self) -> Result<(), String>;
    /// Waits a moment for Music's library to catch up.
    fn wait(&self, how_long: Duration);
    /// The clock the chunking runs on.
    fn now(&self) -> Instant;
    /// Told how old the facts are as each event is checked: for tests.
    fn checked_at(&self, _age: Duration) {}
    /// The Apple Events sent so far, where they are counted.
    fn reads(&self) -> u64 {
        0
    }
    /// What Music confirmed that its library hasn't shown yet: laid on
    /// [`Env::snapshot`], it is what an edit is checked against (b2).
    fn pending(&self) -> Vec<crate::music_pending::Awaited> {
        Vec::new()
    }
}

/// One check the pipeline ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub name: std::borrow::Cow<'static, str>,
    pub passed: bool,
    pub detail: String,
    /// Milliseconds since the previous check, or since the edit began.
    #[serde(default)]
    pub ms: u64,
}

/// One event the edit would send, as checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventReport {
    pub what: String,
    pub aeprint: String,
    pub check: Result<(), String>,
    pub outcome: EventOutcome,
    /// As in the journal's event line.
    pub tracks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Verdict {
    /// Shadow: every event was checked; nothing was sent, for `not_sent`.
    /// `check_first` when only the version check stands in the way, so the
    /// window offers to run it.
    #[serde(rename_all = "camelCase")]
    Checked { sound: bool, not_sent: String, check_first: bool },
    /// Every event was sent, and each read back as meant.
    Sent { events: usize },
    /// A clean stop after `done` of `total` events, each read back as meant;
    /// `by_you` when Stop was pressed.
    #[serde(rename_all = "camelCase")]
    Stopped { done: usize, total: usize, reason: String, by_you: bool },
    /// Music's state after event `done` is not the one meant, or unknown:
    /// its playlists are held and sending is suspended.
    Indeterminate { done: usize, total: usize, reason: String },
    /// The edit stopped at a check, before anything would be sent.
    Refused { reason: String },
    /// The person must confirm `count` first.
    NeedsConfirmation { count: u64, text: String },
}

/// What the window is told about one edit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub what: String,
    pub verdict: Verdict,
    pub checks: Vec<Check>,
    pub events: Vec<EventReport>,
    /// Where the journal is, for Show Log.
    pub journal: String,
    /// What the sent events did, for Undo: None when nothing was sent and
    /// read back as meant.
    #[serde(skip)]
    pub applied: Option<Recorded>,
    /// Refused because Music no longer holds what the edit was asked
    /// against: an undo refused so leaves the history.
    #[serde(skip)]
    pub stale: bool,
}

/// A sent Append or Remove the shrink detector expects to see (§9.13
/// item 5): judged against Music's own read-back, not the snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expectation {
    pub playlist: u64,
    pub before: u64,
    pub after: u64,
    /// The lowest and highest count any of its edits left or started
    /// from: a read anywhere in between is Music's library part-way
    /// through them. For one edit, the lower and higher of before and after.
    pub low: u64,
    pub high: u64,
    /// Where its newest edit began: each event of that edit is told with
    /// it, so they all join.
    pub from: u64,
    pub at: Instant,
}

impl Expectation {
    #[must_use]
    pub fn new(playlist: u64, before: u64, after: u64, at: Instant) -> Self {
        Self { playlist, before, after, low: before.min(after), high: before.max(after), from: before, at }
    }
}

/// Keeps a sent event's expectation (told after each event, from where its
/// edit began). One that goes on from where an open expectation of that
/// playlist ended (a second batch while Music's library still lags), or is
/// a later event of the same edit, joins it, so a read still at the first
/// batch's start isn't taken for a cut; any other replaces it, as before.
pub fn expect(expected: &mut Vec<Expectation>, new: Expectation) {
    let open = |e: &Expectation| new.at.saturating_duration_since(e.at) < EXPECT_FOR;
    let joins = |e: &Expectation| e.playlist == new.playlist && (e.after == new.before || e.from == new.before) && open(e);
    let joined = expected.iter().find(|e| joins(e)).map(|old| Expectation {
        before: old.before,
        low: old.low.min(new.low),
        high: old.high.max(new.high),
        ..new
    });
    expected.retain(|e| e.playlist != new.playlist);
    expected.push(joined.unwrap_or(new));
}

struct Run<'a> {
    report: Report,
    journal: &'a Journal,
    request: &'a str,
    /// What the window asked, for a refusal's journal line.
    asked: &'a EditRequest,
    env: &'a dyn Env,
    /// When the last check ended, or the edit began: each check's `ms`.
    last: Instant,
    /// Past the version and library gate: a refusal from here on is
    /// journalled, so the shadow log shows what stopped each edit.
    journalled: bool,
}

impl Run<'_> {
    fn pass(&mut self, name: &'static str, detail: impl Into<String>) {
        self.check(name, true, detail.into());
    }

    fn fail(&mut self, name: &'static str, detail: impl Into<String>) {
        self.check(name, false, detail.into());
    }

    fn check(&mut self, name: &'static str, passed: bool, detail: String) {
        let now = self.env.now();
        let ms = millis(now.saturating_duration_since(self.last));
        self.last = now;
        self.report.checks.push(Check { name: name.into(), passed, detail, ms });
    }

    /// A refusal because Music no longer holds what the edit was asked
    /// against: an undo refused so is dropped from the history (#506).
    fn stale(mut self, name: &'static str, reason: impl Into<String>) -> Report {
        self.report.stale = true;
        self.refuse(name, reason)
    }

    fn refuse(mut self, name: &'static str, reason: impl Into<String>) -> Report {
        let reason = reason.into();
        self.fail(name, reason.clone());
        if self.journalled {
            let line = JournalLine::Refused {
                request: self.request.to_owned(),
                at: rbl_core::time::now(),
                what: self.report.what.clone(),
                checks: self.report.checks.clone(),
                reason: reason.clone(),
                edit: Some(self.asked.edit.clone()),
                expected: self.asked.expected.clone(),
            };
            if let Err(e) = self.journal.write(&line) {
                tracing::warn!(target: "music_link", "a refusal could not be journalled: {}", e.message);
            }
        }
        self.report.verdict = Verdict::Refused { reason };
        self.report
    }
}

use rbl_core::time::millis;

/// Milliseconds on the edit's clock since `since`.
fn ms_since(env: &dyn Env, since: Instant) -> u64 {
    millis(env.now().saturating_duration_since(since))
}

/// Music, counting the Apple Events an edit sends (reads only: asking which
/// Music process is running sends none).
struct Counting<'a> {
    music: &'a dyn Music,
    reads: std::cell::Cell<u64>,
}

impl Music for Counting<'_> {
    fn process(&self) -> Option<crate::music_firewall::MusicProcess> {
        self.music.process()
    }

    fn read(&self, read: &crate::music_firewall::CheckedRead<'_>, to: crate::music_firewall::MusicProcess) -> AppResult<crate::music_firewall::Desc> {
        self.reads.set(self.reads.get() + 1);
        self.music.read(read, to)
    }
}

/// The app, with its Music counted: whatever the pipeline asks of
/// `env.music()` is in the edit's count, so nothing can go around it.
struct Counted<'a> {
    env: &'a dyn Env,
    music: Counting<'a>,
}

impl Env for Counted<'_> {
    fn music(&self) -> &dyn Music {
        &self.music
    }
    fn snapshot(&self) -> std::sync::Arc<MusicSnapshot> {
        self.env.snapshot()
    }
    fn pending(&self) -> Vec<crate::music_pending::Awaited> {
        self.env.pending()
    }
    fn gate(&self, identity: Option<&Identity>) -> Result<(), String> {
        self.env.gate(identity)
    }
    fn version(&self) -> Option<MusicVersion> {
        self.env.version()
    }
    fn send(&self, change: &CheckedChange<'_>) -> AppResult<Desc> {
        self.music.reads.set(self.music.reads.get() + 1);
        self.env.send(change)
    }
    fn stop_requested(&self) -> bool {
        self.env.stop_requested()
    }
    fn persist(&self, link: &LinkStore) -> Result<(), String> {
        self.env.persist(link)
    }
    fn sent(&self, done: usize, total: usize, expect: Option<Expectation>) {
        self.env.sent(done, total, expect);
    }
    fn newest_backup(&self) -> Option<String> {
        self.env.newest_backup()
    }
    fn backup(&self, within: Duration, identity: &Identity) -> Result<Duration, String> {
        self.env.backup(within, identity)
    }
    fn paused(&self) -> bool {
        self.env.paused()
    }
    fn refresh(&self) -> Result<(), String> {
        self.env.refresh()
    }
    fn wait(&self, how_long: Duration) {
        self.env.wait(how_long);
    }
    fn now(&self) -> Instant {
        self.env.now()
    }
    fn checked_at(&self, age: Duration) {
        self.env.checked_at(age);
    }
    fn reads(&self) -> u64 {
        self.music.reads.get()
    }
}

/// The S8 thresholds (§3, §8c item 1) for a removal of `removed` of `total`.
fn removal_needs_confirmation(removed: u64, total: u64) -> bool {
    removed > (total / 10).max(20)
}

/// Takes one edit through §9.2's steps and journals it. It is sent, one
/// event at a time with §9.13's checks, only when [`not_sent`] finds no
/// reason against it; otherwise it runs in shadow and nothing is sent.
pub fn run(env: &dyn Env, link: &mut LinkStore, journal: &Journal, request: &EditRequest) -> Report {
    // Every Apple Event from here is counted. The gate's library identity
    // read goes to Music directly and is not.
    let counted = Counted { env, music: Counting { music: env.music(), reads: std::cell::Cell::new(0) } };
    let env: &dyn Env = &counted;
    let start = env.now();
    // Checked against what Music confirmed, laid on its library's read
    // (b2): S5 reads every part of `expected` live before anything is
    // sent. The raw read stays the second witness (`known_for`).
    let raw = env.snapshot();
    let snapshot = std::sync::Arc::clone(crate::music_pending::Confirmed::of(&raw, &env.pending(), env.now()).view());
    let names: HashMap<u64, &MusicPlaylist> = snapshot.playlists.iter().map(|p| (p.id, p)).collect();
    let name = |id: u64| names.get(&id).map_or_else(|| hex(id), |p| format!("\"{}\"", p.name));
    let edit = &request.edit;
    let mut run = Run {
        report: Report {
            what: edit.describe(&name),
            verdict: Verdict::Checked { sound: false, not_sent: String::new(), check_first: false },
            checks: Vec::new(),
            events: Vec::new(),
            journal: journal.path().to_string_lossy().into_owned(),
            applied: None,
            stale: false,
        },
        journal,
        request: &request.request,
        asked: request,
        env,
        last: start,
        journalled: false,
    };

    // 1. Mode, kill switch, a repeated request.
    if link.mode != Mode::Shadow {
        return run.refuse("mode", "Send edits to Music is off. Turn it on in Settings › iTunes.");
    }
    if env.paused() {
        return run.refuse("pause", "The iTunes link is paused.");
    }
    if link.requests.iter().any(|r| *r == request.request) {
        return run.refuse("repeat", "This edit was already handled.");
    }
    run.pass("mode", "editing on: sent to what is under iTunes");

    // 2. The library. A failure is reported and the remaining checks still
    // run, so the log shows everything; it always stops the edit being sent.
    let gate = env.gate(link.identity.as_ref());
    match &gate {
        Ok(()) => run.pass("music", "the linked library"),
        Err(reason) => run.fail("music", reason.clone()),
    }
    run.journalled = true;

    // 3. Target (S2), from rbxport's read; Music confirms it below.
    let ticked = link.ticked(&snapshot);
    if let Err(reason) = check_target(edit, &request.expected, &snapshot, &ticked, &request.purpose) {
        return run.stale("target", reason);
    }
    // The one delete ever sent: undoing what rbxport's own sent Create made.
    if let Err(reason) = undo_precondition(request, link, None) {
        return run.stale("precondition", reason);
    }
    if env.music().process().is_none() {
        return run.refuse("music open", "Open Music to edit its playlists.");
    }
    run.pass("target", "ticked, and a playlist or folder rbxport may edit");

    // 4. Holds (§9.13 item 4c), shrink alerts among them (P4b-2 item 2).
    if let Some(hold) = edit.touched().into_iter().find_map(|id| link.hold_on(id)) {
        return run.refuse("hold", format!("{} is on hold: {} Check it in Music, then choose I've Checked It.", name(hold.id), hold.reason));
    }

    // 5. S8, from what the window showed.
    let shown = match shown_count(edit, &request.expected, &snapshot, &request.purpose) {
        Ok(shown) => shown,
        Err(reason) => return run.refuse("plan", reason),
    };
    if let Some(needed) = needs_confirmation(edit, shown) {
        if request.confirmed.as_ref().is_none_or(|c| c.count != needed) {
            run.report.verdict = Verdict::NeedsConfirmation { count: needed, text: confirmation_text(edit, needed, &name) };
            return run.report;
        }
        run.pass("count", format!("{needed} confirmed"));
    }

    // 6. Backups (S7), of the library editing was turned on for.
    match backed(env, link) {
        Ok(detail) => run.pass("backup", detail),
        Err(reason) => return run.refuse("backup", format!("No Music backup could be made, so nothing was changed: {reason}")),
    }

    // 7. Precondition (S5): Music's live state is what the window showed.
    // A Create only adds: what its folder (or the top level) holds is not
    // its precondition. That keeps it from refusing for a sibling it made a
    // moment ago that iTunesLibrary hasn't listed yet, and saves reading
    // every playlist's parent first. Its read-back still checks that exactly
    // one playlist was made, of that kind, with that name, in that folder.
    let known = known_for(edit, &raw, ticked);
    // The facts are as old as the start of the read behind them.
    let read_at = env.now();
    let (facts, ids) = match music_shadow::read_facts(env.music(), &edit.touched(), edit.tracks(), &known) {
        Ok(read) => read,
        Err(e) => return run.refuse("music read", e.full_message()),
    };
    if let Err(changed) = compare(env.music(), &facts, &ids, &request.expected, known.reads == Reads::Identity) {
        return changed.refuse(run, &request.purpose);
    }
    if let Err(reason) = undo_precondition(request, link, Some(&ids)) {
        return run.stale("precondition", reason);
    }
    if let Err((reason, final_status)) = cloud_check(env.music(), &facts, &ids, edit.tracks()) {
        return if final_status { run.stale("icloud", reason) } else { run.refuse("icloud", reason) };
    }
    run.pass("music state", "Music holds what rbxport showed");

    // 8. S8 again, on the fresh read: a reorder planned from S5's own read.
    let arranged = match edit.target().and_then(|pid| ids.entries.get(&pid)).map(|live| arrangement(edit, &tracks(live).collect::<Vec<_>>())) {
        Some(Err(reason)) => return run.stale("music state", reason),
        Some(Ok(arranged)) => arranged,
        None => None,
    };
    let live_total = edit.target().and_then(|pid| ids.playlists.get(&pid)).and_then(|id| facts.playlists.get(id)).map_or(0, |p| p.track_count);
    let live = arranged.as_ref().map_or_else(|| s8_count(edit, live_total), |a| moves_to_ask(a.moves.len()));
    if needs_confirmation(edit, live).is_some_and(|needed| request.confirmed.as_ref().is_none_or(|c| needed > c.count)) {
        return run.stale("count", "More would change than you confirmed. Try again.");
    }

    // 9–11. Events, chunk by chunk, journalled.
    let steps = match steps(edit, &facts, &ids, arranged.as_ref()) {
        Ok(steps) => steps,
        Err(reason) => return run.stale("music state", reason),
    };
    let may_delete = match may_delete(request, &steps, &facts, &ids, link) { Ok(may) => may, Err(reason) => return run.stale("precondition", reason) };
    // The send decision (§9.13 item 1), once, here. An undo is sent or
    // refused: in shadow it would change nothing.
    let reorders = arranged.as_ref().is_some_and(|a| !a.moves.is_empty());
    let not_sent = not_sent(edit, link, &snapshot, env.version().as_ref(), gate.is_ok(), &request.purpose, reorders, &name);
    if let (Purpose::Undo(_), Some(why)) = (&request.purpose, &not_sent) { return run.refuse("undo", format!("Not sent: {}.", why.reason)) }
    link.remember(&request.request);
    let begin = JournalLine::begin(request, link.mode, not_sent.as_ref(), &run.report, PlaylistState::of(&edit.touched(), &names, &ids), arranged.as_ref());
    if let Err(e) = run.journal.write(&begin) {
        return run.refuse("journal", e.full_message());
    }
    let first = (facts, ids, read_at);
    let (outcome, applied, version_off, reorder_off) = match &not_sent {
        None => {
            let plain = |id: u64| names.get(&id).map_or_else(|| hex(id), |p| p.name.clone());
            let mut sending = Sending::new(link, &plain, &name, may_delete);
            let outcome = send_events(env, &mut run, request, &mut sending, known, &steps, first);
            let applied = recorded(edit, &request.expected, &sending, outcome.sent(steps.len()));
            (outcome, applied, sending.version_off.take(), sending.reorder_off.take())
        }
        Some(_) => (events(env, &mut run, request, &known, &steps, first), None, None, None),
    };
    run.report.applied = applied;
    let end = JournalLine::End {
        request: request.request.clone(),
        outcome: outcome.clone(),
        ended_at: rbl_core::time::now(),
        ms: ms_since(env, start),
        reads: env.reads(),
        version_off,
        reorder_off,
    };
    // The end line says it all from here: no separate refusal line.
    run.journalled = false;
    if let Err(e) = run.journal.write(&end) {
        if not_sent.is_some() {
            return run.refuse("journal", e.full_message());
        }
        // Events were sent: the window must hear what happened to them. The
        // begin line with no end suspends sending at the next start.
        tracing::error!(target: "music_link", "a sent edit's end could not be journalled: {}", e.full_message());
    }
    match verdict(outcome, not_sent, steps.len(), &run.report) {
        Ok(verdict) => {
            run.report.verdict = verdict;
            run.report
        }
        Err(reason) => run.refuse("events", reason),
    }
}

/// S7 (§9.2 step 6): a verified backup of the library editing was turned on
/// for, and how long it waited for one in progress.
fn backed(env: &dyn Env, link: &LinkStore) -> Result<String, String> {
    let identity = link.identity.as_ref().ok_or("No library was recorded when editing was turned on.")?;
    Ok(match env.backup(BACKUP_WITHIN, identity)? {
        waited if waited >= Duration::from_secs(1) => format!("a verified Music backup (waited {} s for the one in progress)", waited.as_secs()),
        _ => "a verified Music backup".into(),
    })
}

/// An undo's own precondition (§9.3), beyond the state in `expected`: the
/// one delete is of a playlist rbxport's own sent Create made, and an undo
/// of an Append or Remove finds the very entries the edit left. `ids` is
/// None before Music was read.
fn undo_precondition(request: &EditRequest, link: &LinkStore, ids: Option<&Ids>) -> Result<(), &'static str> {
    match (&request.purpose, ids) {
        (Purpose::Undo(Precondition::Created(made)), None) => {
            let names_it = matches!(&request.edit, MusicEdit::DeletePlaylist { id } | MusicEdit::DeleteFolder { id } if id == made);
            if names_it && link.created.contains(made) { Ok(()) } else { Err("rbxport did not make that playlist itself, so it won't delete it.") }
        }
        (Purpose::Undo(Precondition::Tracks(left)), Some(ids)) => {
            let live = event_target(&request.edit).and_then(|pid| ids.entries.get(&pid));
            if live.is_some_and(|live| tracks(live).eq(left.iter().copied())) { Ok(()) } else { Err(concat!("It changed in Music since that edit, ", elsewhere!(), ", so it can't be undone.")) }
        }
        _ => Ok(()),
    }
}

/// The one playlist or folder an edit may delete, checked again before its
/// event is sent: what rbxport's own sent Create made, being undone, while
/// it is still empty (§9.13 (e)); or, with *Delete playlists and folders*
/// on, the one the window asked to delete (§9.13c). A folder is deleted
/// only empty: the window deletes what is in it first, one edit each.
fn may_delete(request: &EditRequest, steps: &[Step], facts: &Facts, ids: &Ids, link: &LinkStore) -> Result<Option<u64>, &'static str> {
    let one = matches!(steps, [Step::DeletePlaylist | Step::DeleteEmptyFolder]);
    match &request.purpose {
        Purpose::Undo(Precondition::Created(made)) => {
            let empty = ids.playlists.get(made).and_then(|id| facts.playlists.get(id)).is_some_and(|p| p.track_count == 0 && p.entries.is_empty());
            if one && empty { Ok(Some(*made)) } else { Err("It is no longer empty in Music, so it won't be deleted.") }
        }
        Purpose::Window if one && link.send_deletes => Ok(request.edit.target()),
        _ => Ok(None),
    }
}

/// Whether a sent edit goes on Edit › Undo. A delete does not: it has no
/// Undo, like Music (§9.13c); it is still drawn as waiting.
fn on_undo(applied: &Recorded) -> bool {
    !matches!(applied, Recorded::Deleted { .. })
}

/// The window's verdict on an edit whose events ended in `outcome`, or why
/// it was refused before anything was sent.
fn verdict(outcome: EndOutcome, not_sent: Option<NotSent>, total: usize, report: &Report) -> Result<Verdict, String> {
    Ok(match (outcome, not_sent) {
        (EndOutcome::Refused { reason, .. }, _) => return Err(reason),
        (EndOutcome::CutOff, _) => return Err("The edit was cut off.".into()),
        (EndOutcome::Completed, None) => Verdict::Sent { events: total },
        (EndOutcome::Completed, Some(not_sent)) => {
            let sound = report.checks.iter().all(|c| c.passed) && report.events.iter().all(|e| e.check.is_ok() && e.outcome != EventOutcome::Mismatch);
            Verdict::Checked { sound, check_first: not_sent.check_first, not_sent: not_sent.reason }
        }
        (EndOutcome::Stopped { at, reason }, _) => Verdict::Stopped { done: at - 1, total, by_you: reason == STOP_PRESSED, reason },
        (EndOutcome::Indeterminate { at, reason }, _) => Verdict::Indeterminate { done: at, total, reason },
    })
}

/// S14 for every track an Append adds: its iCloud status allows it.
/// With whether the status is one that never changes, so an undo refused
/// for it can never run.
fn cloud_check(music: &dyn Music, facts: &Facts, ids: &Ids, tracks: &[u64]) -> Result<(), (String, bool)> {
    for track in tracks {
        let status = ids.tracks.get(track).ok_or("not found").and_then(|id| music_shadow::read_cloud_status(music, facts, *id).map_err(|_| "unreadable"));
        match status {
            Ok(code) => may_add(code).map_err(|why| (why, !PENDING.iter().any(|(c, _)| *c == code)))?,
            Err(why) => return Err((format!("A track's iCloud status is {why}."), false)),
        }
    }
    Ok(())
}

/// iCloud statuses that may yet settle (Music 1.5.6 has no "waiting" one).
const PENDING: [(Code, &str); 2] = [(*b"kUnk", "unknown"), (*b"kUpP", "not uploaded")];

/// Why an edit stopped when Stop was pressed.
const STOP_PRESSED: &str = "You pressed Stop.";
/// Why an edit stopped when Music quit or relaunched partway through.
const MUSIC_GONE: &str = "Music quit or restarted during the edit.";

/// S14 (§9.13 item 7): whether a track with this iCloud status may be added
/// to a playlist. Only a settled status may; a pending one waits; every
/// other status, listed or not, is refused, so iCloud does not later drop
/// the entry.
fn may_add(status: Code) -> Result<(), String> {
    const SETTLED: [Code; 4] = [*b"kPur", *b"kMat", *b"kUpl", *b"kSub"];
    // "Not uploaded" may never change: say so rather than promise it will.
    const FINAL: [(Code, &str); 6] = [
        (*b"kRej", "ineligible"),
        (*b"kRem", "removed"),
        (*b"kErr", "error"),
        (*b"kDup", "duplicate"),
        (*b"kRev", "no longer available"),
        (*b"kPrR", "prerelease"),
    ];
    let named = |list: &[(Code, &'static str)]| list.iter().find(|(c, _)| *c == status).map(|(_, n)| *n);
    if SETTLED.contains(&status) {
        Ok(())
    } else if let Some(name) = named(&PENDING) {
        Err(format!("Waiting for iCloud: a track is {name} in iCloud. It may stay that way; check the track in Music, and try again once iCloud has it."))
    } else if let Some(name) = named(&FINAL) {
        Err(format!("This track can't be added: iCloud lists it as {name}, and might drop it from the playlist."))
    } else {
        Err(format!("This track can't be added: iCloud gives it the status \"{}\".", crate::music_firewall::show(status)))
    }
}

/// Why an edit runs in shadow; `check_first` when the version check (§9.13
/// (b)) is what stands in the way, so the window offers to run it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotSent {
    pub reason: String,
    pub check_first: bool,
}

impl NotSent {
    fn because(reason: impl Into<String>) -> Self {
        Self { reason: reason.into(), check_first: false }
    }
}

/// Whether `edit` is one of the canary's own: a Create in the sandbox
/// folder, or an Append, Remove, Reorder or Rename of its recorded playlist.
fn canary_edit(edit: &MusicEdit, link: &LinkStore) -> bool {
    let Some(setup) = &link.canary else { return false };
    match edit {
        MusicEdit::CreatePlaylist { parent, .. } => *parent == Some(setup.folder),
        MusicEdit::Append { playlist: id, .. } | MusicEdit::Remove { playlist: id, .. } | MusicEdit::Reorder { playlist: id, .. } | MusicEdit::Rename { id, .. } => {
            setup.playlist == Some(*id)
        }
        _ => false,
    }
}

/// Why an edit runs in shadow instead of being sent (§9.13 item 1), or None
/// when it is sent. Mode (i) was checked first: a read-only link refuses.
/// `reorders` when it sends range moves.
#[allow(clippy::too_many_arguments, reason = "the one send decision, from everything it rests on")]
fn not_sent(
    edit: &MusicEdit,
    link: &LinkStore,
    snapshot: &MusicSnapshot,
    version: Option<&MusicVersion>,
    gate_passed: bool,
    purpose: &Purpose,
    reorders: bool,
    name: &dyn Fn(u64) -> String,
) -> Option<NotSent> {
    // (ii) A delete is sent with *Delete playlists and folders* on (§9.13c),
    // or when it undoes rbxport's own recorded Create (§9.13 (e)): `run` has
    // checked it names that one, still empty.
    let undoes_create = matches!(purpose, Purpose::Undo(Precondition::Created(_)));
    if matches!(edit, MusicEdit::DeletePlaylist { .. } | MusicEdit::DeleteFolder { .. }) && !undoes_create && !link.send_deletes {
        return Some(NotSent::because("Delete playlists and folders is off in Settings › iTunes"));
    }
    // The canary is the exception to (iii) and (iv), on its own playlist only.
    let canary = *purpose == Purpose::Canary;
    if canary && !canary_edit(edit, link) {
        return Some(NotSent::because("the check may change only its own sandbox playlist"));
    }
    if !canary {
        // (iii) Every object it touches is under iTunes (ticked, or in a
        // ticked folder); a Create at the top level always is.
        let ticked = link.ticked(snapshot);
        if let Some(off) = edit.touched().into_iter().find(|id| !ticked.contains(id)) {
            return Some(NotSent::because(format!("{} isn't under iTunes", name(off))));
        }
        // (iv) This Music and macOS have passed the check.
        let check_first = |reason: String| Some(NotSent { reason, check_first: true });
        match version {
            Some(v) if link.passed.0.contains(v) => {}
            Some(v) => return check_first(format!("check first: Music {} on macOS {} has not passed the check on the sandbox playlist", v.music, v.os)),
            None => return Some(NotSent::because("check first: Music's version could not be read")),
        }
        // A range move needs its own pass of the check (§10): a reorder, or
        // an undo that moves entries.
        if reorders && !version.is_some_and(|v| link.reorder_passed.contains(v)) {
            return check_first("check first: the check now covers reordering".into());
        }
    }
    // (v) The library check passed.
    if !gate_passed {
        return Some(NotSent::because("the library check failed"));
    }
    // (vi) Sending is not suspended.
    link.suspended.as_ref().map(|s| NotSent::because(format!("sending is suspended: {}", s.reason)))
}


/// The kind each edit acts on, and the state it must carry, checked against
/// rbxport's own read before Music is asked anything.
fn check_target(edit: &MusicEdit, expected: &[Expected], snapshot: &MusicSnapshot, ticked: &HashSet<u64>, purpose: &Purpose) -> Result<(), String> {
    let kind = |id: u64| snapshot.playlists.iter().find(|p| p.id == id).map(|p| p.kind);
    let ticked_as = |id: u64, want: MusicPlaylistKind| -> Result<(), String> {
        match kind(id) {
            None => Err("That playlist is no longer in Music.".into()),
            Some(_) if !ticked.contains(&id) => Err("Only ticked playlists can be edited.".into()),
            Some(MusicPlaylistKind::Smart) => Err("Smart playlists can't be edited.".into()),
            Some(k) if k != want => Err(match want {
                MusicPlaylistKind::Folder => "That is not a folder.".into(),
                _ => "That is a folder, not a playlist.".into(),
            }),
            Some(_) => Ok(()),
        }
    };
    match edit {
        MusicEdit::Append { playlist, tracks } => {
            if tracks.is_empty() {
                return Err("Nothing to add.".into());
            }
            ticked_as(*playlist, MusicPlaylistKind::Playlist)?;
        }
        MusicEdit::Remove { playlist, entries } => {
            if entries.is_empty() {
                return Err("Nothing to remove.".into());
            }
            let mut positions = HashSet::new();
            if !entries.iter().all(|e| positions.insert(e.position)) {
                return Err("The same entry was named twice.".into());
            }
            ticked_as(*playlist, MusicPlaylistKind::Playlist)?;
        }
        MusicEdit::CreatePlaylist { parent, name } | MusicEdit::CreateFolder { parent, name } => {
            if name.trim().is_empty() {
                return Err("A name is needed.".into());
            }
            if let Some(parent) = parent {
                ticked_as(*parent, MusicPlaylistKind::Folder)?;
            }
        }
        MusicEdit::Rename { id, name } => {
            if name.trim().is_empty() {
                return Err("A name is needed.".into());
            }
            match kind(*id) {
                Some(MusicPlaylistKind::Folder) => ticked_as(*id, MusicPlaylistKind::Folder)?,
                _ => ticked_as(*id, MusicPlaylistKind::Playlist)?,
            }
        }
        MusicEdit::Move { id, into } => {
            ticked_as(*id, MusicPlaylistKind::Playlist).map_err(|e| if kind(*id) == Some(MusicPlaylistKind::Folder) { "Only playlists can be moved.".into() } else { e })?;
            ticked_as(*into, MusicPlaylistKind::Folder)?;
            if snapshot.playlists.iter().any(|p| p.id == *id && p.parent == Some(*into)) {
                return Err("It is already in that folder.".into());
            }
        }
        MusicEdit::DeletePlaylist { id } => ticked_as(*id, MusicPlaylistKind::Playlist)?,
        MusicEdit::DeleteFolder { id } => ticked_as(*id, MusicPlaylistKind::Folder)?,
        MusicEdit::Reorder { playlist, order } => {
            ticked_as(*playlist, MusicPlaylistKind::Playlist)?;
            check_reorder(*playlist, order, expected, snapshot, purpose)?;
        }
        MusicEdit::Arrange { playlist, target, .. } => {
            if !matches!(purpose, Purpose::Undo(_)) {
                return Err("Only Undo and Redo put a playlist back in an order.".into());
            }
            ticked_as(*playlist, MusicPlaylistKind::Playlist)?;
            if target.is_empty() {
                return Err("Nothing to put back.".into());
            }
        }
    }
    // The state the window showed: one per touched object, in order, of
    // the right kind; a Create's is its parent's.
    let wanted: Vec<Option<u64>> = match edit {
        MusicEdit::CreatePlaylist { parent, .. } | MusicEdit::CreateFolder { parent, .. } => vec![*parent],
        other => other.touched().into_iter().map(Some).collect(),
    };
    let fits = |e: &Expected, id: Option<u64>| {
        let folder = id.is_some_and(|id| kind(id) == Some(MusicPlaylistKind::Folder));
        e.id() == id
            && match e {
                Expected::Playlist { .. } => !folder && id.is_some(),
                Expected::Folder { .. } => folder,
                Expected::Top { .. } => id.is_none(),
            }
    };
    if expected.len() != wanted.len() || !expected.iter().zip(&wanted).all(|(e, w)| fits(e, *w)) {
        return Err("The edit did not say what it was shown. Try again.".into());
    }
    Ok(())
}

/// A reorder from the window names every entry of the playlist once, in
/// another order of tracks, and (from the window) is one lift-and-insert
/// of the order shown; the playlist holds no entry rbxport doesn't show
/// (`reorder-in-music.md` §2).
fn check_reorder(playlist: u64, order: &[Entry], expected: &[Expected], snapshot: &MusicSnapshot, purpose: &Purpose) -> Result<(), String> {
    let p = snapshot.playlists.iter().find(|p| p.id == playlist).ok_or("Music no longer has it.")?;
    let hidden = p.items.iter().filter(|t| !matches!(snapshot.files.get(t), Some(Some(_)))).count();
    if hidden > 0 {
        return Err(format!(
            "{} has {} rbxport doesn't show (not downloaded, or Apple Music songs not in your library), so it can't be reordered here. Reorder it in Music.",
            p.name,
            count(hidden as u64, "song", "songs"),
        ));
    }
    let shown = match expected.first() {
        Some(Expected::Playlist { count, .. }) => *count,
        _ => return Err("The edit did not say what it was shown. Try again.".into()),
    };
    let perm: Vec<usize> = order.iter().map(|e| e.position as usize).collect();
    if order.is_empty() || perm.len() as u64 != shown || !crate::music_reorder::is_permutation(&perm) {
        return Err("The reorder did not name every entry of the playlist once. Try again.".into());
    }
    if order.iter().map(|e| e.track).eq(p.items.iter().copied()) {
        return Err("Nothing to reorder.".into());
    }
    if *purpose == Purpose::Window && !crate::music_reorder::lift_and_insert(&perm) {
        return Err("Show the playlist in Music's order and drag again.".into());
    }
    Ok(())
}

/// What a Reorder or an Arrange does to a playlist holding the tracks
/// `live`: the tracks it appends, then its range moves, simulated to the
/// end, which must be the order meant; anything else is refused here,
/// before Begin (`reorder-in-music.md` §5).
struct Arrangement {
    add: Vec<u64>,
    moves: Vec<RangeMove>,
    target: Vec<u64>,
}

use crate::music_reorder::RangeMove;

fn arrangement(edit: &MusicEdit, live: &[u64]) -> Result<Option<Arrangement>, String> {
    let (start, target, add, perm) = match edit {
        MusicEdit::Reorder { order, .. } => {
            if !order.iter().all(|e| live.get(e.position as usize) == Some(&e.track)) {
                return Err("A track is no longer where it was in Music.".into());
            }
            let perm = order.iter().map(|e| e.position as usize).collect();
            (live.to_vec(), order.iter().map(|e| e.track).collect::<Vec<_>>(), Vec::new(), perm)
        }
        MusicEdit::Arrange { target, add, places, .. } => {
            let start: Vec<u64> = live.iter().chain(add).copied().collect();
            let changed = || concat!("It changed in Music since that edit, ", elsewhere!(), ", so it can't be undone.").to_owned();
            // No places: copies matched in order (a reorder's undo adds none).
            let perm = crate::music_reorder::permutation_placing(&start, target, places)
                .filter(|_| places.is_empty() || places.len() == add.len())
                .ok_or_else(changed)?;
            (start, target.clone(), add.clone(), perm)
        }
        _ => return Ok(None),
    };
    let moves = crate::music_reorder::plan(&perm).ok_or("rbxport could not plan the reorder.")?;
    let mut seq = start;
    for m in &moves {
        crate::music_reorder::apply(&mut seq, *m);
    }
    if seq != target {
        return Err("rbxport's plan for the reorder does not reach the order meant, so nothing was sent.".into());
    }
    Ok(Some(Arrangement { add, moves, target }))
}

/// The count S8 judges for an edit of a playlist of `total` entries: once
/// from what the window showed, once from Music's fresh read.
fn s8_count(edit: &MusicEdit, total: u64) -> u64 {
    match edit {
        MusicEdit::Remove { entries, .. } => if removal_needs_confirmation(entries.len() as u64, total) { entries.len() as u64 } else { 0 },
        MusicEdit::DeletePlaylist { .. } => total,
        _ => 0,
    }
}

/// The count to confirm, if this edit needs one. Every delete is confirmed
/// once; that one dialog is also the S8 confirmation.
fn needs_confirmation(edit: &MusicEdit, count: u64) -> Option<u64> {
    match edit {
        MusicEdit::DeletePlaylist { .. } | MusicEdit::DeleteFolder { .. } => Some(count),
        MusicEdit::Remove { .. } | MusicEdit::Reorder { .. } | MusicEdit::Arrange { .. } if count > 0 => Some(count),
        _ => None,
    }
}

/// Step 5's count from what the window showed: S8's for a Remove or a
/// delete; a reorder's range moves, planned from the confirmed view. S5
/// then reads that same order live (count and order hash), so the plan from
/// it, step 8's, is this one.
fn shown_count(edit: &MusicEdit, expected: &[Expected], snapshot: &MusicSnapshot, purpose: &Purpose) -> Result<u64, String> {
    let items = edit.target().and_then(|pid| snapshot.playlists.iter().find(|p| p.id == pid)).map(|p| p.items.as_slice()).unwrap_or_default();
    let (total, order) = match expected.first() {
        Some(Expected::Playlist { count, order, .. }) => (*count, order.as_str()),
        _ => (0, ""),
    };
    // A drag, from the view it was made in, which must still be the one
    // it was asked against.
    if matches!(edit, MusicEdit::Reorder { .. }) && (items.len() as u64 != total || order_hash(items.iter().copied()) != order) {
        return Err("The playlist changed in Music since it was shown. Try again.".into());
    }
    // An Undo plans from what its edit left, which S5 reads live: the view
    // may lag its edit by seconds, and a playlist changed since is S5's to
    // judge (stale, and dropped).
    let items = if let Purpose::Undo(Precondition::Tracks(left)) = purpose { left.as_slice() } else { items };
    let plan = arrangement(edit, items)?;
    Ok(plan.map_or_else(|| s8_count(edit, total), |arranged| moves_to_ask(arranged.moves.len())))
}

/// The moves a reorder asks about first: more than [`REORDER_ASK_ABOVE`].
fn moves_to_ask(moves: usize) -> u64 {
    if moves > REORDER_ASK_ABOVE { moves as u64 } else { 0 }
}

fn confirmation_text(edit: &MusicEdit, n: u64, name: &dyn Fn(u64) -> String) -> String {
    let stay = match n {
        0 => "",
        1 => " The song stays in your library.",
        _ => " The songs stay in your library.",
    };
    match edit {
        MusicEdit::DeletePlaylist { id } => format!(
            "Delete the playlist {} ({})?{stay} The playlist is also removed from your iPhone and other devices. There's no Undo.",
            name(*id),
            count(n, "song", "songs"),
        ),
        MusicEdit::DeleteFolder { id } => format!("Delete the empty folder {}? It is also removed from your iPhone and other devices. There's no Undo.", name(*id)),
        MusicEdit::Remove { playlist, .. } => format!(
            "Remove {} from {}?{stay} The playlist also changes on your iPhone and other devices.",
            count(n, "song", "songs"),
            name(*playlist),
        ),
        MusicEdit::Reorder { playlist, .. } => format!("Reorder {} in Music in {n} steps? Your iPhone may show it in a mixed order for a moment.", name(*playlist)),
        MusicEdit::Arrange { playlist, .. } => format!("Put {} back in order in Music in {n} steps? Your iPhone may show it in a mixed order for a moment.", name(*playlist)),
        _ => String::new(),
    }
}

/// The playlists a child-list comparison counts: plain playlists, folders
/// and subscriptions, but no smart playlist. Music lists built-in smart
/// playlists (Favourite Songs, Music Videos) that iTunesLibrary hides, so
/// every smart playlist, the person's own too, is left out on both sides.
fn listed(node: &LiveNode) -> bool {
    [USER_PLAYLIST, FOLDER_PLAYLIST, SUBSCRIPTION_PLAYLIST].contains(&node.class)
        && [SPECIAL_NONE, SPECIAL_FOLDER].contains(&node.special_kind)
        && !node.smart
}

/// What rbxport's own read tells the live read for `edit`. A Create, Move
/// or Rename reads its folders by identity, not what they hold; only a
/// delete counts what a folder holds, or relies on a playlist being empty.
fn known_for(edit: &MusicEdit, snapshot: &MusicSnapshot, ticked: HashSet<u64>) -> Known {
    use MusicEdit::{CreateFolder, CreatePlaylist, DeleteFolder, DeletePlaylist, Move, Rename};
    Known {
        reads: match edit {
            CreatePlaylist { .. } | CreateFolder { .. } | Move { .. } | Rename { .. } => Reads::Identity,
            DeletePlaylist { .. } | DeleteFolder { .. } => Reads::Delete,
            MusicEdit::Append { .. } | MusicEdit::Remove { .. } | MusicEdit::Reorder { .. } | MusicEdit::Arrange { .. } => Reads::Contents,
        },
        ..Known::from_playlists(&snapshot.playlists, ticked)
    }
}

/// Whether a folder's (or the top level's) live children are the ones the
/// window showed, as [`listed`] counts them. An expected child Music has
/// nowhere is also left out: iTunesLibrary can keep listing a playlist
/// Music no longer has, and one deleted since does no harm.
///
/// Any other child that came, went or moved away still fails. A Create,
/// Move or Rename skips this (`Reads::Identity`); a Create only adds, and its read-back checks
/// that exactly one playlist was made; a retried request is caught by its id.
fn same_children(tree: &[LiveNode], parent: Option<u64>, expected: &[u64]) -> bool {
    let counted: HashSet<u64> = tree.iter().filter(|n| listed(n)).map(|n| n.pid).collect();
    let mut want: Vec<u64> = expected.iter().copied().filter(|pid| counted.contains(pid)).collect();
    let mut have: Vec<u64> = tree.iter().filter(|n| n.parent == parent && listed(n)).map(|n| n.pid).collect();
    want.sort_unstable();
    have.sort_unstable();
    want == have
}

/// How Music's live state differs from what the window showed.
struct Changed {
    why: String,
    /// Only a name or a parent differs: what an undo of an Append or Remove
    /// does not depend on, and what iTunesLibrary may not show yet.
    place: bool,
}

impl<T: Into<String>> From<T> for Changed {
    fn from(why: T) -> Self {
        Self { why: why.into(), place: false }
    }
}

impl Changed {
    fn moved(name: &str) -> Self {
        Self { why: format!("\"{name}\" was renamed or moved in Music since rbxport showed it"), place: true }
    }

    /// The edit refused for it. An undo of an Append or Remove depends on
    /// the entries alone (its precondition): a name or folder iTunesLibrary
    /// has not caught up on yet does not take it out of the history.
    fn refuse(self, run: Run<'_>, purpose: &Purpose) -> Report {
        if self.place && matches!(purpose, Purpose::Undo(Precondition::Tracks(_))) {
            return run.refuse("music state", "Music hasn't shown its new name or folder in rbxport yet. Try again in a moment.");
        }
        run.stale("music state", format!("{}, {ELSEWHERE}. Try again once rbxport shows the change.", self.why))
    }
}

/// Where the change most likely came from, said after a conflict.
const ELSEWHERE: &str = elsewhere!();

/// Music's live state against what the window showed (S5).
/// With `identity` (`Reads::Identity`: a Create, Move or Rename), a folder's or the top level's
/// children are not compared: only that the folder is still where and what
/// it was.
fn compare(music: &dyn Music, facts: &Facts, ids: &Ids, expected: &[Expected], identity: bool) -> Result<(), Changed> {
    let mut tree: Option<Vec<LiveNode>> = ids.tree.clone();
    let named = |pid: u64| -> Result<(String, Option<u64>), String> {
        let id = ids.playlists.get(&pid).ok_or("Music no longer has it")?;
        music_shadow::read_name_and_parent(music, facts, *id).map_err(|e| e.full_message())
    };
    for e in expected {
        match e {
            Expected::Playlist { id, name, parent, count, order } => {
                let entries = ids.entries.get(id).ok_or("Music has no entries for it")?;
                let live_count = ids.playlists.get(id).and_then(|i| facts.playlists.get(i)).map_or(0, |p| p.track_count);
                if live_count != *count || entries.len() as u64 != *count || order_hash(entries.iter().map(|(_, t)| *t)) != *order {
                    return Err(format!("\"{name}\" changed in Music since rbxport showed it").into());
                }
                let (live_name, live_parent) = named(*id)?;
                if !same_name(&live_name, name) || live_parent != *parent {
                    return Err(Changed::moved(name));
                }
            }
            Expected::Folder { id, name, parent, children } => {
                let (live_name, live_parent) = named(*id)?;
                if !same_name(&live_name, name) || live_parent != *parent {
                    return Err(Changed::moved(name));
                }
                if identity {
                    continue;
                }
                let nodes = tree.as_deref().ok_or("Music's folders were not read")?;
                if !same_children(nodes, Some(*id), children) {
                    return Err(format!("What \"{name}\" holds changed in Music since rbxport showed it").into());
                }
            }
            Expected::Top { .. } if identity => {}
            Expected::Top { children } => {
                if tree.is_none() {
                    tree = Some(music_shadow::read_tree(music, facts).map_err(|e| e.full_message())?);
                }
                let nodes = tree.as_deref().unwrap_or(&[]);
                if !same_children(nodes, None, children) {
                    return Err("Music's top level changed since rbxport showed it".into());
                }
            }
        }
    }
    Ok(())
}

/// One event of an edit, before it is built from fresh facts.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Append { track: u64 },
    /// The entry at `position` of the target, which holds `track`: an entry
    /// id is good only for the read it came from, so it is looked up in the
    /// facts of this very event (§12 of `reorder-in-music.md`).
    Remove { position: u32, track: u64 },
    /// `move (tracks first+1 thru last+1 of P) to end of P`, 0-based. Its
    /// read-back expects the order before it with that move applied.
    MoveRange(RangeMove),
    /// A whole playlist, entries and all (§9.13c): its songs stay in the
    /// library. Only an undo of rbxport's own Create needs it empty.
    DeletePlaylist,
    Make { class: Code, name: String, parent: Option<u64> },
    Rename { folder: bool, name: String },
    MoveInto { folder: u64 },
    DeleteEmptyFolder,
}

/// The events an edit is, in the order they would be sent. A removal goes
/// from the last entry backwards, so an edit stopped partway is the
/// playlist's tail and comes back in order.
/// `arranged` is a Reorder's or an Arrange's, planned from these facts.
fn steps(edit: &MusicEdit, facts: &Facts, ids: &Ids, arranged: Option<&Arrangement>) -> Result<Vec<Step>, String> {
    let entries_of = |pid: u64| ids.entries.get(&pid).ok_or_else(|| "Music has no entries for it".to_owned());
    Ok(match edit {
        MusicEdit::Append { tracks, .. } => tracks.iter().map(|t| Step::Append { track: *t }).collect(),
        MusicEdit::Remove { playlist, entries } => {
            let live = entries_of(*playlist)?;
            if !entries.iter().all(|e| entry_at(live, e.position, e.track).is_some()) {
                return Err("A track to remove is no longer where it was in Music".into());
            }
            let mut chosen = entries.clone();
            chosen.sort_by_key(|e| std::cmp::Reverse(e.position));
            chosen.into_iter().map(|Entry { position, track }| Step::Remove { position, track }).collect()
        }
        // One event, like Music (§9.13c): never its entries one by one.
        MusicEdit::DeletePlaylist { .. } => vec![Step::DeletePlaylist],
        MusicEdit::CreatePlaylist { parent, name } => vec![Step::Make { class: USER_PLAYLIST, name: name.trim().to_owned(), parent: *parent }],
        MusicEdit::CreateFolder { parent, name } => vec![Step::Make { class: FOLDER_PLAYLIST, name: name.trim().to_owned(), parent: *parent }],
        // A folder by the class Music read for it just now.
        MusicEdit::Rename { name, id } => {
            let folder = ids.playlists.get(id).and_then(|i| facts.playlists.get(i)).is_some_and(|p| p.class == FOLDER_PLAYLIST);
            vec![Step::Rename { folder, name: name.trim().to_owned() }]
        }
        MusicEdit::Move { into, .. } => vec![Step::MoveInto { folder: *into }],
        MusicEdit::DeleteFolder { .. } => vec![Step::DeleteEmptyFolder],
        MusicEdit::Reorder { .. } | MusicEdit::Arrange { .. } => arrangement_steps(arranged.ok_or("Nothing to reorder.")?),
    })
}

/// An arrangement's events: its appends, then its range moves.
fn arrangement_steps(arranged: &Arrangement) -> Vec<Step> {
    let appends = arranged.add.iter().map(|track| Step::Append { track: *track });
    appends.chain(arranged.moves.iter().copied().map(Step::MoveRange)).collect()
}

/// A range move's 1-based `(i, j)`, as it is sent and probed.
fn one_based(m: RangeMove) -> (i64, i64) {
    let at = |i: usize| i64::try_from(i).map_or(i64::MAX, |i| i + 1);
    (at(m.first), at(m.last))
}

/// The tracks a chunk starting at `from` would need the ids of.
fn chunk_tracks(steps: &[Step], from: usize) -> Vec<u64> {
    steps[from..].iter().take(CHUNK).filter_map(|s| match s {
        Step::Append { track } => Some(*track),
        _ => None,
    }).collect()
}

/// The entry at `position` of one read of a playlist, (entry id, track),
/// when it holds `track`: identity is (position, track), and an entry id is
/// good only for the read it came from.
fn entry_at(entries: &[(i64, u64)], position: u32, track: u64) -> Option<(i64, u64)> {
    entries.get(position as usize).copied().filter(|(_, t)| *t == track)
}

/// The id, in this read, of the entry at `position` of `playlist`.
fn entry_id_at(ids: &Ids, playlist: u64, position: u32, track: u64) -> Option<i64> {
    entry_at(ids.entries.get(&playlist)?, position, track).map(|(e, _)| e)
}

/// A read's tracks in order, without their entry ids.
fn tracks(entries: &[(i64, u64)]) -> impl DoubleEndedIterator<Item = u64> + '_ {
    entries.iter().map(|(_, t)| *t)
}

/// Whether two reads of a playlist hold the same tracks in the same order,
/// whatever their entry ids.
fn same_tracks(a: &[(i64, u64)], b: &[(i64, u64)]) -> bool {
    tracks(a).eq(tracks(b))
}

/// The ids of the last `n` entries of a read: what an Append added, every
/// one read back as meant at the end.
fn last_ids(entries: &[(i64, u64)], n: usize) -> Option<Vec<i64>> {
    Some(entries[entries.len().checked_sub(n)?..].iter().map(|(e, _)| *e).collect())
}

/// Builds one event from facts; None when the facts lack an id it needs.
fn build_event(step: &Step, target: Option<u64>, facts: &Facts, ids: &Ids) -> Option<AppleEvent> {
    let target_id = || target.and_then(|t| ids.playlists.get(&t)).copied();
    Some(match step {
        Step::Append { track } => build::append(facts.library_playlist, *ids.tracks.get(track)?, target_id()?),
        Step::Remove { position, track } => build::remove_entry(target_id()?, entry_id_at(ids, target?, *position, *track)?),
        Step::MoveRange(m) => {
            let (i, j) = one_based(*m);
            build::move_range(target_id()?, i, j)
        }
        Step::DeletePlaylist => build::delete_playlist(target_id()?),
        Step::Make { class, name, parent } => build::make(*class, name, match parent {
            Some(p) => Some(*ids.playlists.get(p)?),
            None => None,
        }),
        Step::Rename { folder, name } => {
            let of = if *folder { build::folder(target_id()?) } else { build::user_playlist(target_id()?) };
            build::rename(of, name)
        }
        Step::MoveInto { folder } => build::move_into(target_id()?, *ids.playlists.get(folder)?),
        Step::DeleteEmptyFolder => build::delete_empty_folder(target_id()?),
    })
}

/// Applies a step that was not sent to a copy of the facts, so the next
/// one is checked as if it had been (shadow mode only).
fn apply(step: &Step, target: Option<u64>, facts: &mut Facts, ids: &Ids) {
    let Some(pid) = target else { return };
    let Some(playlist) = ids.playlists.get(&pid).and_then(|id| facts.playlists.get_mut(id)) else { return };
    match step {
        // `ids` is not changed: the steps go last first, so the positions
        // of the ones after it still hold.
        Step::Remove { position, track } => {
            if entry_id_at(ids, pid, *position, *track).is_some_and(|entry| playlist.entries.remove(&entry)) {
                playlist.track_count = playlist.track_count.saturating_sub(1);
            }
        }
        Step::Append { .. } => playlist.track_count += 1,
        _ => {}
    }
}

/// Steps 9–11: checks each event against fresh facts, a chunk at a time,
/// probes it, and journals it. Answers the end line's outcome.
fn events(
    env: &dyn Env,
    run: &mut Run<'_>,
    request: &EditRequest,
    known: &Known,
    steps: &[Step],
    first: (Facts, Ids, Instant),
) -> EndOutcome {
    let edit = &request.edit;
    let target = event_target(edit);
    let mut seen = HashSet::new();
    let mut applied: Vec<Step> = Vec::new();
    let mut next = 0;
    let mut first = Some(first);
    let refused = |at: usize, reason: String| EndOutcome::Refused { at: at + 1, reason };
    while next < steps.len() {
        // Fresh facts for each chunk. In shadow mode nothing was sent, so
        // Music must still hold the state the window showed; the steps
        // before this chunk are then applied to a copy.
        let precondition = first.is_some();
        let (mut facts, ids, read_at) = if let Some(read) = first.take() {
            read
        } else {
            let at = env.now();
            let (facts, ids) = match music_shadow::read_facts(env.music(), &edit.touched(), &chunk_tracks(steps, next), known) {
                Ok(read) => read,
                Err(e) => return refused(next, e.full_message()),
            };
            if let Err(reason) = compare(env.music(), &facts, &ids, &request.expected, known.reads == Reads::Identity) {
                return refused(next, format!("{}: it changed during the edit, {ELSEWHERE}. Nothing more was checked.", reason.why));
            }
            (facts, ids, at)
        };
        for step in &applied {
            apply(step, target, &mut facts, &ids);
        }
        let started = next;
        while next < steps.len() && next - started < CHUNK {
            // The kill switch, before every event (S10).
            if env.paused() {
                return refused(next, "The iTunes link was paused.".into());
            }
            let age = env.now().saturating_duration_since(read_at);
            if age > FRESH {
                break;
            }
            env.checked_at(age);
            let step = &steps[next];
            let what = format!("{} ({} of {})", run.report.what, next + 1, steps.len());
            let Some(event) = build_event(step, target, &facts, &ids) else {
                return refused(next, "Music no longer has something this edit names.".into());
            };
            let (started_at, reads_before) = (env.now(), env.reads());
            let depends = !applied.is_empty() && matches!(step, Step::Remove { .. } | Step::DeletePlaylist | Step::Append { .. } | Step::MoveRange(_));
            // A range move after one not sent would name other tracks by
            // index: its boundaries are probed only when nothing comes before.
            let ends = if depends { Vec::new() } else { boundaries(step, &ids, target) };
            let planned = music_shadow::plan_probing(env.music(), &facts, &ids, &what, &event, &mut seen, &ends);
            let (ms, reads) = (ms_since(env, started_at), env.reads() - reads_before);
            let outcome = if planned.check.is_err() || planned.probes.iter().any(|p| p.outcome() == Outcome::Mismatch) {
                EventOutcome::Mismatch
            } else if depends {
                EventOutcome::DependsOnEarlier
            } else if planned.probes.iter().all(|p| p.outcome() == Outcome::Matched) {
                EventOutcome::Matched
            } else {
                EventOutcome::Unverified
            };
            let tracks: Vec<String> = planned.probes.iter().filter_map(|p| p.title().map(str::to_owned)).collect();
            // The journal names every song; the window's note does not for a
            // playlist delete, whose songs stay in the library.
            let shown = if matches!(edit, MusicEdit::DeletePlaylist { .. }) { Vec::new() } else { tracks.clone() };
            let line = JournalLine::Event {
                request: request.request.clone(),
                n: next + 1,
                what: what.clone(),
                aeprint: planned.aeprint.clone(),
                check: planned.check.clone(),
                outcome,
                tracks,
                at: rbl_core::time::now(),
                ms,
                reads,
                sent: None,
            };
            if let Err(e) = run.journal.write(&line) {
                return refused(next, e.full_message());
            }
            run.report.events.push(EventReport { what, aeprint: planned.aeprint, check: planned.check.clone(), outcome, tracks: shown });
            if let Err(refusal) = planned.check {
                return refused(next, format!("The firewall refused an event: {refusal}"));
            }
            apply(step, target, &mut facts, &ids);
            applied.push(step.clone());
            next += 1;
        }
        // A read so slow that its facts were stale before any event is not
        // retried for ever while every other edit waits. (The precondition's
        // read may have aged behind the iCloud checks; it is read again.)
        if next == started && !precondition {
            return refused(next, "Music is answering too slowly. Try again when it is idle.".into());
        }
    }
    EndOutcome::Completed
}

// ---------------------------------------------------------------- sending (§9.13)

/// The playlist or folder an edit's events act on: a Create's events act on
/// no existing one, so None for it.
fn event_target(edit: &MusicEdit) -> Option<u64> {
    match edit {
        MusicEdit::CreatePlaylist { .. } | MusicEdit::CreateFolder { .. } => None,
        other => other.target(),
    }
}

/// The track a step adds, for the facts it needs.
fn step_tracks(step: Option<&Step>) -> Vec<u64> {
    match step {
        Some(Step::Append { track }) => vec![*track],
        _ => Vec::new(),
    }
}

/// What a sending edit needs beyond the run: the store its holds and
/// Creates go in, and names for them.
struct Sending<'a> {
    link: &'a mut LinkStore,
    /// A playlist's name as Music has it, for a hold.
    plain: &'a dyn Fn(u64) -> String,
    /// In quotes, for a sentence.
    quoted: &'a dyn Fn(u64) -> String,
    /// The one playlist or folder this edit may delete: rbxport's own
    /// recorded Create, being undone (§9.13 (e)).
    may_delete: Option<u64>,
    progress: Progress,
    /// The target's entries as the last read-back showed them.
    entries: Option<Vec<(i64, u64)>>,
    /// What a sent Create made.
    made: Option<u64>,
    /// The version a hard-rule trip took off, for the end line.
    version_off: Option<MusicVersion>,
    /// The version an order-only mismatch took off the reorder list.
    reorder_off: Option<MusicVersion>,
}

impl<'a> Sending<'a> {
    fn new(link: &'a mut LinkStore, plain: &'a dyn Fn(u64) -> String, quoted: &'a dyn Fn(u64) -> String, may_delete: Option<u64>) -> Self {
        Self { link, plain, quoted, may_delete, progress: Progress::default(), entries: None, made: None, version_off: None, reorder_off: None }
    }

    /// A range move read back in another order than planned: recorded as
    /// what the edit left, and this version off the reorder list (§6).
    fn stop_out_of_order(&mut self, env: &dyn Env, step: &Step, target: Option<u64>, before: &Ids, back: &ReadBack, off: OffPlan) -> String {
        // A move that changed nothing adds no state: the record ends at the
        // last one that did.
        if off == OffPlan::OtherOrder {
            self.verified(step, target, before, back);
        }
        if let Some(version) = env.version() {
            self.link.reorder_passed.retain(|v| *v != version);
            self.reorder_off = Some(version);
            if let Err(e) = env.persist(self.link) {
                tracing::error!(target: "music_link", "a reorder's version could not be taken off: {e}");
            }
        }
        let what = target.map_or_else(|| "the playlist".into(), self.plain);
        match off {
            OffPlan::Refused => format!("Music refused to reorder {what}, and nothing changed. Run Check Sending to Music before reordering again."),
            OffPlan::Ignored => format!("Music did not reorder {what}, and nothing changed. Run Check Sending to Music before reordering again."),
            OffPlan::OtherOrder => format!("{what} is in another order than planned. Nothing was lost. Run Check Sending to Music, then Undo puts it back."),
        }
    }

    /// Records an event read back as meant: the target's count for the
    /// shrink detector, and what a Create made, which joins the ticks at
    /// once and is recorded for undo. Answers the target's
    /// entries as read back.
    fn verified(&mut self, step: &Step, target: Option<u64>, before: &Ids, back: &ReadBack) {
        if let (Step::DeletePlaylist | Step::DeleteEmptyFolder, Some(gone)) = (step, target) {
            self.link.record_delete(gone);
        }
        if let Some(made) = back.made {
            let link = &mut *self.link;
            // Made in a folder, it is ticked through it; at the top level it
            // gets its own tick.
            if matches!(step, Step::Make { parent: None, .. }) && !link.ticks.contains(&made) {
                link.ticks.push(made);
            }
            link.created.push(made);
            self.made = Some(made);
        }
        let (Some((_, read, _)), Some(pid)) = (back.next.as_ref(), target) else { return };
        let entries = read.entries.get(&pid).cloned().unwrap_or_default();
        let was = before.entries.get(&pid);
        let progress = &mut self.progress;
        if progress.playlist.is_none() {
            let order: Vec<u64> = was.map(|w| tracks(w).collect()).unwrap_or_default();
            let states = vec![(order.len() as u64, order_hash(order.iter().copied()))];
            let who = (0..order.len()).collect();
            *progress = Progress { playlist: Some(pid), before: order.len() as u64, order, states, who, ..Progress::default() };
        }
        progress.after = entries.len() as u64;
        progress.states.push((entries.len() as u64, order_hash(tracks(&entries))));
        match step {
            Step::Append { .. } => {
                progress.who.push(progress.order.len() + progress.appended);
                progress.appended += 1;
            }
            Step::MoveRange(m) if m.last < progress.who.len() => crate::music_reorder::apply(&mut progress.who, *m),
            Step::Remove { position, track } => {
                progress.removed.extend(was.and_then(|w| entry_at(w, *position, *track)).map(|(entry, track)| Removal { entry, position: *position, track }));
            }
            _ => {}
        }
        // The shrink baseline follows the edit, so a start after it is not
        // judged against the count before it.
        if let Some(n) = self.link.counts.get_mut(&pid) {
            *n = entries.len() as u64;
        }
        self.entries = Some(entries);
    }
}

/// Facts for a sending edit's next event when the last read has aged: Music
/// must still hold what the last read-back showed (`state`), or, before the
/// first event, what the window showed. A difference is a clean stop.
fn read_again(
    env: &dyn Env,
    request: &EditRequest,
    step: &Step,
    known: &Known,
    state: Option<&[(i64, u64)]>,
    quoted: &dyn Fn(u64) -> String,
) -> Result<(Facts, Ids, Instant), String> {
    let target = event_target(&request.edit);
    let at = env.now();
    let (facts, ids) = music_shadow::read_facts(env.music(), &request.edit.touched(), &step_tracks(Some(step)), known).map_err(|e| e.full_message())?;
    // By tracks: entry ids change by themselves between reads.
    let same = match (state, target) {
        (Some(entries), Some(pid)) => ids.entries.get(&pid).is_some_and(|now| same_tracks(now, entries)),
        _ => compare(env.music(), &facts, &ids, &request.expected, known.reads == Reads::Identity).is_ok(),
    };
    if !same {
        let what = target.map_or_else(|| "Music".into(), quoted);
        return Err(format!("{what} changed in Music during the edit, {ELSEWHERE}."));
    }
    Ok((facts, ids, at))
}

/// The target's count across the Appends or Removes read back as meant.
#[derive(Default)]
struct Progress {
    playlist: Option<u64>,
    before: u64,
    after: u64,
    /// How many Appends were read back as meant: the target's last entries.
    appended: usize,
    /// Each entry removed, in the order sent.
    removed: Vec<Removal>,
    /// The target's tracks before the first event.
    order: Vec<u64>,
    /// (count, order hash) of each state the target was read back in,
    /// the one before the first event first.
    states: Vec<(u64, String)>,
    /// Which entry holds each place now, through the events read back:
    /// `k < order.len()` is the k-th of `order`, and the rest are those
    /// appended, in turn. A move is followed as planned, so copies of a
    /// track keep who they are.
    who: Vec<usize>,
}

impl Progress {
    fn expectation(&self, at: Instant) -> Option<Expectation> {
        Some(Expectation::new(self.playlist?, self.before, self.after, at))
    }
}

/// The hard rule's baseline, read just before an event is sent.
struct Baseline {
    /// Tracks in the library.
    library: u64,
    /// A Remove's track, when the library held it: it must still after.
    removed: Option<u64>,
    /// A range move's ends (its first and last tracks), and those of them
    /// the library held; or, for a playlist delete, its first, middle and
    /// last library tracks (§9.13c): those must still be there after.
    ends: usize,
    moved: Vec<u64>,
    /// Every playlist's persistent ID, before a Create or a delete.
    pids: Option<HashSet<u64>>,
}

fn baseline(music: &dyn Music, step: &Step, target: Option<u64>, facts: &Facts, ids: &Ids) -> AppResult<Baseline> {
    let library = music_shadow::read_library_count(music, facts)?;
    let removed = match step {
        // An entry that was never a library track (an Apple Music song not
        // added to the library) is not checked.
        Step::Remove { track, .. } if music_shadow::in_library(music, facts, *track)? => Some(*track),
        _ => None,
    };
    // A range move: its two ends, each a library track (2 reads), must
    // still be in the library after (`reorder-in-music.md` §5).
    let (mut ends, mut moved) = (0, Vec::new());
    let picked = match (step, target.and_then(|t| ids.entries.get(&t))) {
        (Step::MoveRange(m), Some(entries)) => Some((vec![m.first, m.last], entries)),
        (Step::DeletePlaylist, Some(entries)) if !entries.is_empty() => Some((vec![0, entries.len() / 2, entries.len() - 1], entries)),
        _ => None,
    };
    if let Some((at, entries)) = picked {
        let mut tracks: Vec<u64> = at.iter().filter_map(|i| entries.get(*i).map(|(_, t)| *t)).collect();
        tracks.dedup();
        ends = tracks.len();
        for track in tracks {
            if music_shadow::in_library(music, facts, track)? {
                moved.push(track);
            }
        }
    }
    let pids = match (step, &ids.tree) {
        (Step::Make { .. } | Step::DeletePlaylist | Step::DeleteEmptyFolder, Some(tree)) => Some(tree.iter().map(|n| n.pid).collect()),
        (Step::Make { .. } | Step::DeletePlaylist | Step::DeleteEmptyFolder, None) => {
            Some(music_shadow::read_pids(music, facts)?.into_iter().map(|(pid, _)| pid).collect())
        }
        _ => None,
    };
    Ok(Baseline { library, removed, ends, moved, pids })
}

/// The hard rule across one sent event (§9.13 item 3.8): the library lost
/// no track, and a removed track it held is still there.
enum HardRule {
    Kept,
    /// It could not be read: the outcome is unknown.
    Unread(String),
    /// Broken. When the removed track itself is gone from the library,
    /// this Music version is no longer trusted (`version_off`); a smaller
    /// library alone could be another device's delete landing meanwhile.
    Broken { why: String, version_off: bool },
}

fn hard_rule(music: &dyn Music, facts: &Facts, base: &Baseline, title: &str) -> HardRule {
    let unread = |e: AppError| HardRule::Unread(format!("The library could not be checked after the event: {}", e.full_message()));
    let after = match music_shadow::read_library_count(music, facts) {
        Ok(n) => n,
        Err(e) => return unread(e),
    };
    // The removed track itself gone is this event's doing, whatever else
    // the count shows: the version is not trusted again until it passes.
    match base.removed.map(|track| music_shadow::in_library(music, facts, track)) {
        Some(Ok(false)) => {
            return HardRule::Broken { why: format!("{title} is no longer in your library after it was removed from a playlist."), version_off: true };
        }
        Some(Err(e)) => return unread(e),
        Some(Ok(true)) | None => {}
    }
    for track in &base.moved {
        match music_shadow::in_library(music, facts, *track) {
            Ok(true) => {}
            Ok(false) => return HardRule::Broken { why: "A song is no longer in your library after the event.".into(), version_off: true },
            Err(e) => return unread(e),
        }
    }
    if after < base.library {
        return HardRule::Broken {
            why: format!("Your library has {} after the event.", count(base.library - after, "track fewer", "tracks fewer")),
            version_off: false,
        };
    }
    HardRule::Kept
}

/// A sent event, as Music shows it afterwards (§9.13 item 3.7).
struct ReadBack {
    /// Whether Music shows the event; None when it shows neither the event
    /// nor its state before.
    applied: Option<bool>,
    /// What was read, or why it is not exactly the edit.
    found: Result<String, String>,
    /// The read, as the next event's facts.
    next: Option<(Facts, Ids, Instant)>,
    /// What a Create made.
    made: Option<u64>,
    /// A range move that did not go as planned but lost nothing: a clean
    /// stop, with this read as what the edit left (§6).
    off_plan: Option<OffPlan>,
}

/// How a range move went otherwise than planned, losing nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OffPlan {
    /// The same entries, in another order than planned.
    OtherOrder,
    /// Answered as done, and nothing changed.
    Ignored,
    /// Music answered it with an error, and nothing changed.
    Refused,
}

impl ReadBack {
    fn failed(applied: Option<bool>, why: String) -> Self {
        Self { applied, found: Err(why), next: None, made: None, off_plan: None }
    }

    /// As meant: the read is the next event's facts.
    fn meant(applied: Option<bool>, found: String, next: (Facts, Ids, Instant)) -> Self {
        Self { applied, found: Ok(found), next: Some(next), made: None, off_plan: None }
    }

    /// A single-event edit's read-back: as meant only when Music `shows` the
    /// edit and answered it without an error.
    fn settle(shows: bool, applied: Option<bool>, found: String, answer_error: Option<String>, made: Option<u64>) -> Self {
        match (shows, answer_error) {
            (true, None) => Self { applied, found: Ok(found), next: None, made, off_plan: None },
            (true, Some(why)) => Self::failed(applied, why),
            (false, _) => Self::failed(applied, format!("Music shows {found}, not the edit.")),
        }
    }
}

/// The entry a `duplicate` answered, `file track id N of user playlist id
/// P …`: (N, P).
fn answered_entry(answer: &Desc) -> Option<(i64, i64)> {
    let id_of = |desc: &Desc| match desc {
        Desc::Object(spec) => match spec.key {
            Desc::Int(id) => Some((id, spec.container.clone())),
            _ => None,
        },
        _ => None,
    };
    let (entry, container) = id_of(answer)?;
    Some((entry, id_of(&container)?.0))
}

/// Reads back what one sent event did. Only the event's own target is read;
/// nothing is set against the pre-edit iTunesLibrary read (`known` has
/// every verified event applied).
#[allow(clippy::too_many_arguments, reason = "one event's whole context")]
fn read_back(
    env: &dyn Env,
    step: &Step,
    target: Option<u64>,
    (facts, ids): (&Facts, &Ids),
    answer: &AppResult<Desc>,
    known: &Known,
    next_step: Option<&Step>,
    base: &Baseline,
    expected: &[Expected],
) -> ReadBack {
    let music = env.music();
    let answer_error = answer.as_ref().err().map(|e| format!("Music answered the event with an error: {}", e.full_message()));
    let unread = |e: AppError| ReadBack::failed(None, format!("Music could not be read back: {}", e.full_message()));
    let place = |name: &str, parent: Option<u64>| format!("\"{name}\" in {}", parent.map_or_else(|| "the top level".into(), hex));
    let (old_name, old_parent) = match expected.first() {
        Some(Expected::Playlist { name, parent, .. } | Expected::Folder { name, parent, .. }) => (name.as_str(), *parent),
        _ => ("", None),
    };
    match step {
        Step::Append { .. } | Step::Remove { .. } => {
            let Some(pid) = target else { return ReadBack::failed(None, "The edit names no playlist.".into()) };
            let before = ids.entries.get(&pid).cloned().unwrap_or_default();
            let at = env.now();
            // The next event's track is read with it, saving a read; if that
            // track is what fails (iCloud dropped it), the event is still
            // judged, and the next one reads its own facts.
            let (facts, ids) = match music_shadow::read_facts(music, &[pid], &step_tracks(next_step), known)
                .or_else(|_| music_shadow::read_facts(music, &[pid], &[], known))
            {
                Ok(read) => read,
                Err(e) => return unread(e),
            };
            let now = ids.entries.get(&pid).cloned().unwrap_or_default();
            // By tracks, never entry ids: Music renumbers entries by itself
            // and swaps the ids of a track's copies (§12 of `reorder-in-music.md`).
            let (shows, problem) = match step {
                Step::Append { track } => {
                    let last = now.last().copied();
                    let shows = now.len() == before.len() + 1 && same_tracks(&now[..before.len()], &before) && last.is_some_and(|(_, t)| t == *track);
                    // The read-back by tracks decides. Music's answer is only
                    // logged when it names no entry of that song in the
                    // playlist: an entry id may be renumbered between the
                    // answer and this read (reorder spikes §6a), and a false
                    // hold would suspend sending.
                    // An answer naming another playlist is an append elsewhere,
                    // whatever this one shows: it is still a failure.
                    let answered = answer.as_ref().ok().and_then(answered_entry);
                    let here = ids.playlists.get(&pid).copied();
                    let elsewhere = answered.is_some_and(|(_, p)| Some(p) != here);
                    let named = answered.is_some_and(|(a, p)| Some(p) == here && now.iter().any(|(e, t)| *e == a && t == track));
                    if shows && answer_error.is_none() && !elsewhere && !named {
                        tracing::warn!(target: "music_link", ?answered, "Music's answer to an append names no entry of the song added; the read-back shows it added");
                    }
                    let problem = if !shows {
                        Some(format!("The playlist has {} after one was added to its {}, or its new last entry is not that song.", count(now.len() as u64, "entry", "entries"), before.len()))
                    } else if elsewhere && answer_error.is_none() {
                        Some("Music answered that it added the song to another playlist.".to_owned())
                    } else {
                        answer_error.clone()
                    };
                    (shows, problem)
                }
                Step::Remove { position, track } => {
                    let at = *position as usize;
                    let meant = tracks(&before).enumerate().filter(|(i, _)| *i != at).map(|(_, t)| t);
                    let shows = entry_at(&before, *position, *track).is_some() && now.len() + 1 == before.len() && tracks(&now).eq(meant);
                    let problem = if shows { answer_error.clone() } else {
                        Some(format!("The playlist has {} after one of its {} was removed, or not exactly that entry went.", count(now.len() as u64, "entry", "entries"), before.len()))
                    };
                    (shows, problem)
                }
                _ => unreachable!("only Append and Remove reach here"),
            };
            let applied = if shows { Some(true) } else if same_tracks(&now, &before) { Some(false) } else { None };
            let found = format!("{} entries, {} before", now.len(), before.len());
            match problem {
                Some(why) => ReadBack::failed(applied, why),
                None => ReadBack::meant(applied, found, (facts, ids, at)),
            }
        }
        Step::MoveRange(m) => read_back_move(env, *m, target, ids, answer, answer_error, known),
        Step::Rename { .. } | Step::MoveInto { .. } => {
            let Some(id) = target.and_then(|t| ids.playlists.get(&t)) else { return ReadBack::failed(None, "The edit names no playlist.".into()) };
            let (name, parent) = match music_shadow::read_name_and_parent(music, facts, *id) {
                Ok(read) => read,
                Err(e) => return unread(e),
            };
            let (shows, applied) = match step {
                Step::MoveInto { folder } => {
                    let moved = parent == Some(*folder);
                    (moved && same_name(&name, old_name), if moved { Some(true) } else if parent == old_parent { Some(false) } else { None })
                }
                Step::Rename { name: new, .. } => {
                    let renamed = same_name(&name, new);
                    (renamed && parent == old_parent, if renamed { Some(true) } else if same_name(&name, old_name) { Some(false) } else { None })
                }
                _ => unreachable!("only Rename and Move reach here"),
            };
            ReadBack::settle(shows, applied, place(&name, parent), answer_error, None)
        }
        Step::Make { class, name, parent } => {
            // Exactly one playlist more and none gone; the new one of that
            // class, with that name, in that folder.
            let before = base.pids.clone().unwrap_or_default();
            let now = match music_shadow::read_pids(music, facts) {
                Ok(now) => now,
                Err(e) => return unread(e),
            };
            let new: Vec<(u64, Code)> = now.iter().copied().filter(|(pid, _)| !before.contains(pid)).collect();
            let kept = now.len() == before.len() + new.len();
            let made = match answer {
                Ok(desc @ Desc::Object(_)) => music_shadow::read_made(music, facts, desc).map_err(|e| e.full_message()),
                _ => Err("Music's answer names no new playlist".into()),
            };
            let one = match new.as_slice() {
                [(pid, _)] if kept => Some(*pid),
                _ => None,
            };
            let shows = one.is_some()
                && made.as_ref().is_ok_and(|m| Some(m.pid) == one && m.class == *class && same_name(&m.name, name) && m.parent == *parent);
            let made = made.map_err(|why| tracing::warn!(target: "music_link", "a new playlist could not be read back: {why}")).ok();
            let applied = if new.is_empty() { Some(false) } else if shows { Some(true) } else { None };
            let place = |pid: u64| match &made {
                Some(m) if m.pid == pid => m.parent.map_or_else(|| "the top level".into(), hex),
                _ => "a folder not read".into(),
            };
            let found = format!("{} new: {}", new.len(), new.iter().map(|(pid, _)| format!("{} in {}", hex(*pid), place(*pid))).collect::<Vec<_>>().join(", "));
            ReadBack::settle(shows, applied, found, answer_error, one)
        }
        Step::DeletePlaylist | Step::DeleteEmptyFolder => {
            // Only what was named is gone; every other playlist is still there
            // (a delete moves nothing, so parents are not read again).
            let Some(pid) = target else { return ReadBack::failed(None, "The edit names no playlist.".into()) };
            let now: BTreeSet<u64> = match music_shadow::read_pids(music, facts) {
                Ok(now) => now.into_iter().map(|(pid, _)| pid).collect(),
                Err(e) => return unread(e),
            };
            let before: BTreeSet<u64> = base.pids.iter().flatten().copied().collect();
            let gone = !now.contains(&pid);
            let meant: BTreeSet<u64> = before.iter().copied().filter(|p| *p != pid).collect();
            let shows = gone && now == meant && meant.len() + 1 == before.len();
            let applied = if gone { Some(true) } else if now == before { Some(false) } else { None };
            ReadBack::settle(shows, applied, format!("{} playlists, {} before", now.len(), before.len()), answer_error, None)
        }
    }
}

/// A range move's read-back (§5): the same entries, in the order before
/// it with the move applied. Music's answer is logged, never trusted: it
/// answered positional moves as done that it had sent to the end (spikes
/// R2–R4).
fn read_back_move(env: &dyn Env, m: RangeMove, target: Option<u64>, ids: &Ids, answer: &AppResult<Desc>, answer_error: Option<String>, known: &Known) -> ReadBack {
    let music = env.music();
    let unread = |e: AppError| ReadBack::failed(None, format!("Music could not be read back: {}", e.full_message()));
    // The order before, as the last read-back proved it, with this move.
    let Some(pid) = target else { return ReadBack::failed(None, "The edit names no playlist.".into()) };
    let before: Vec<u64> = ids.entries.get(&pid).map(|e| tracks(e).collect()).unwrap_or_default();
    let mut meant = before.clone();
    crate::music_reorder::apply(&mut meant, m);
    let at = env.now();
    let (facts, ids) = match music_shadow::read_facts(music, &[pid], &[], known) {
        Ok(read) => read,
        Err(e) => return unread(e),
    };
    let now: Vec<u64> = ids.entries.get(&pid).map(|e| tracks(e).collect()).unwrap_or_default();
    let same_entries = crate::music_reorder::permutation(&before, &now).is_some();
    let applied = if now == meant { Some(true) } else if now == before { Some(false) } else { None };
    let found = format!("{} entries, order {}", now.len(), order_hash(now.iter().copied()));
    // Music answered with an error (not a timeout: then it may still
    // be working) and the playlist is exactly as before: it did
    // nothing, and a move is a permutation even if it did later.
    let refused = answer.as_ref().err().is_some_and(crate::music_sender::answered_with_error) && now == before;
    match (now == meant, same_entries, answer_error) {
        (_, _, Some(why)) if refused => ReadBack {
            off_plan: Some(OffPlan::Refused),
            found: Err(format!("{found}: {why}; the playlist is unchanged")),
            ..ReadBack::meant(applied, String::new(), (facts, ids, at))
        },
        (_, _, Some(why)) => ReadBack::failed(applied, why),
        (true, _, None) => ReadBack::meant(applied, format!("{found}, as planned"), (facts, ids, at)),
        (false, true, None) => ReadBack {
            off_plan: Some(if now == before { OffPlan::Ignored } else { OffPlan::OtherOrder }),
            found: Err(format!("{found}: the same entries in another order than planned")),
            ..ReadBack::meant(applied, String::new(), (facts, ids, at))
        },
        (false, false, None) => {
            let why = format!("The playlist has {} after a move within it, {} before, or not the same songs.", count(now.len() as u64, "entry", "entries"), before.len());
            ReadBack::failed(applied, why)
        }
    }
}

/// Holds every playlist the edit touched (a Create at the top touches none:
/// the suspension covers it), suspends sending, and saves both at once
/// (§9.13 item 4c). A hard-rule trip also takes this Music version off the
/// passed list, so the canary must run again.
fn hold_and_suspend(env: &dyn Env, sending: &mut Sending<'_>, edit: &MusicEdit, reason: &str, broken: bool) {
    let link = &mut *sending.link;
    link.hold(edit.touched(), sending.plain, reason);
    if broken {
        if let Some(version) = env.version() {
            link.passed.0.retain(|v| *v != version);
            sending.version_off = Some(version);
        }
    }
    if let Err(e) = env.persist(link) {
        tracing::error!(target: "music_link", "a hold could not be saved: {e}");
    }
}

/// A range move's two ends, `track i of P` and `track j of P` (1-based), to
/// probe beside what the event names (§5). They are never `seen`: after a
/// move the same index names another track.
fn boundaries(step: &Step, ids: &Ids, target: Option<u64>) -> Vec<Desc> {
    let (Step::MoveRange(m), Some(id)) = (step, target.and_then(|t| ids.playlists.get(&t))) else { return Vec::new() };
    let (i, j) = one_based(*m);
    let mut ends = vec![build::entry_at_index(*id, i)];
    if j != i {
        ends.push(build::entry_at_index(*id, j));
    }
    ends
}

/// How a sending edit's planned event checked out, and why it may not be
/// sent: a firewall refusal, a probe Mismatch, or an Unverified probe other
/// than the library playlist an Append's track is named through.
fn judge(planned: &music_shadow::Planned) -> (EventOutcome, Option<String>) {
    let probes = |o: Outcome, library: bool| planned.probes.iter().any(|p| p.outcome() == o && (library || !p.library));
    match &planned.check {
        Err(refusal) => (EventOutcome::Mismatch, Some(format!("The firewall refused an event: {refusal}"))),
        // Music naming something else is a change elsewhere; no answer at all
        // is a song or playlist gone, or Music quitting (said by `send_events`).
        Ok(()) if planned.probes.iter().any(|p| p.outcome() == Outcome::Mismatch && p.persistent_id.is_ok()) => {
            (EventOutcome::Mismatch, Some("Something an event names is now something else in Music.".into()))
        }
        Ok(()) if probes(Outcome::Mismatch, true) => (EventOutcome::Mismatch, Some("Music didn't answer about something an event names: a song or playlist may be gone.".into())),
        Ok(()) if probes(Outcome::Unverified, false) => (EventOutcome::Unverified, Some("Music did not confirm what an event names.".into())),
        Ok(()) => (EventOutcome::Matched, None),
    }
}

/// §9.13 item 3: each event planned against Music as it is now, sent alone,
/// read back, and held to the hard rule. Answers the end line's outcome; an
/// A delete is known as rbxport's own before any read can show it gone and
/// hold it (§9.13c); a failed save only risks that hold.
fn record_delete_now(env: &dyn Env, step: &Step, link: &LinkStore) {
    if matches!(step, Step::DeletePlaylist | Step::DeleteEmptyFolder) {
        if let Err(e) = env.persist(link) {
            tracing::warn!(target: "music_link", "a delete could not be recorded at once: {e}");
        }
    }
}

/// indeterminate one has its holds and suspension saved already.
fn send_events(
    env: &dyn Env,
    run: &mut Run<'_>,
    request: &EditRequest,
    sending: &mut Sending<'_>,
    mut known: Known,
    steps: &[Step],
    first: (Facts, Ids, Instant),
) -> EndOutcome {
    let edit = &request.edit;
    let target = event_target(edit);
    let total = steps.len();
    let mut seen = HashSet::new();
    let started = first.0.process;
    let mut next = Some(first);
    let mut sent = 0;
    let end = |sent: usize, reason: String| {
        if sent == 0 { EndOutcome::Refused { at: 1, reason } } else { EndOutcome::Stopped { at: sent + 1, reason } }
    };
    // A check that failed because Music quit or relaunched says so (stage 1,
    // step 9): asking which Music runs sends no Apple Event.
    let halt = |sent: usize, reason: String| {
        let gone = env.music().process() != Some(started);
        end(sent, if gone { MUSIC_GONE.to_owned() } else { reason })
    };
    let too_slow = || "Music is answering too slowly. Try again when it is idle.".to_owned();
    while sent < total {
        if env.paused() {
            return end(sent, "The iTunes link was paused.".into());
        }
        if env.stop_requested() {
            return end(sent, STOP_PRESSED.into());
        }
        let step = &steps[sent];
        // Facts: the last read-back, or the precondition's read, while
        // fresh. Otherwise read again: Music must still hold what that read
        // showed (continuity), or what the window showed before event 1.
        let fresh = next.take().filter(|(_, _, at)| env.now().saturating_duration_since(*at) <= FRESH);
        let just_read = fresh.is_none();
        let (facts, ids, read_at) = if let Some(read) = fresh {
            read
        } else {
            // Against the target's entries as the last read-back showed
            // them; before any was sent, against `expected`.
            match read_again(env, request, step, &known, sending.entries.as_deref(), sending.quoted) {
                Ok(read) => read,
                Err(reason) => return halt(sent, reason),
            }
        };
        let age = env.now().saturating_duration_since(read_at);
        if age > FRESH {
            return halt(sent, too_slow());
        }
        env.checked_at(age);
        let what = format!("{} ({} of {total})", run.report.what, sent + 1);
        // A delete is sent only of the one `run` allowed (§9.13 (e), §9.13c):
        // a second check behind not_sent (ii), on the send path itself.
        if matches!(step, Step::DeletePlaylist | Step::DeleteEmptyFolder) && (sending.may_delete.is_none() || sending.may_delete != target) {
            return halt(sent, "This delete names a playlist or folder it may not delete.".into());
        }
        let Some(event) = build_event(step, target, &facts, &ids) else {
            return halt(sent, "Music no longer has something this edit names.".into());
        };
        let (started_at, reads_before) = (env.now(), env.reads());
        let planned = music_shadow::plan_probing(env.music(), &facts, &ids, &what, &event, &mut seen, &boundaries(step, &ids, target));
        let (outcome, refusal) = judge(&planned);
        let event_n = sent + 1;
        let tracks: Vec<String> = planned.probes.iter().filter_map(|p| p.title().map(str::to_owned)).collect();
        let title = tracks.first().map_or_else(|| "A track".to_owned(), |t| format!("\"{t}\""));
        let line = |pending: Option<Pending>| JournalLine::Event {
            request: request.request.clone(),
            n: event_n,
            what: what.clone(),
            aeprint: planned.aeprint.clone(),
            check: planned.check.clone(),
            outcome,
            tracks: tracks.clone(),
            at: rbl_core::time::now(),
            ms: ms_since(env, started_at),
            reads: env.reads() - reads_before,
            sent: pending,
        };
        if let Some(reason) = refusal {
            if let Err(e) = run.journal.write(&line(None)) {
                tracing::warn!(target: "music_link", "a refused event could not be journalled: {}", e.message);
            }
            return halt(sent, reason);
        }
        // The facts' age by the firewall's own bound, before and after the
        // hard rule's baseline: a stale read is read again, and checked again.
        let aged = || env.now().saturating_duration_since(read_at) > crate::music_firewall::MAX_FACT_AGE;
        let base = if aged() { None } else {
            match baseline(env.music(), step, target, &facts, &ids) {
                Ok(base) => (!aged()).then_some(base),
                Err(e) => return halt(sent, format!("Music's library could not be counted before the event: {}", e.full_message())),
            }
        };
        let Some(base) = base else {
            if just_read {
                return halt(sent, too_slow());
            }
            continue;
        };
        let context = Context { facts: &facts, target: facts.process, now: Instant::now() };
        let change = match check_change(&event, &context) {
            Ok(change) => change,
            Err(refusal) => return halt(sent, format!("The firewall refused an event: {refusal}")),
        };
        // Journal first: the line is on disk before Music gets the event.
        if let Err(e) = run.journal.write(&line(Some(Pending::Pending))) {
            // A disk error is said as itself, whatever Music did meanwhile.
            return end(sent, e.full_message());
        }
        run.report.events.push(EventReport { what, aeprint: planned.aeprint, check: planned.check, outcome, tracks });
        let sent_at = env.now();
        let answer = env.send(&change);
        let answer_ms = ms_since(env, sent_at);
        sent += 1;
        // What Music should hold now: a failed read-back ends the edit, so
        // `known` is never needed as it was.
        if let Some(n) = target.and_then(|t| known.entries.get_mut(&t)) {
            match step {
                Step::Append { .. } => *n += 1,
                Step::Remove { .. } => *n = n.saturating_sub(1),
                _ => {}
            }
        }
        let back = read_back(env, step, target, (&facts, &ids), &answer, &known, steps.get(sent), &base, &request.expected);
        let rule = hard_rule(env.music(), &facts, &base, &title);
        // Where an event's time goes: Music's own work, or the checks after.
        tracing::info!(target: "music_speed", n = sent, answer_ms, checked_ms = ms_since(env, sent_at).saturating_sub(answer_ms), "Music event sent and read back");
        let line = JournalLine::Sent {
            request: request.request.clone(),
            n: sent,
            answer: answer.as_ref().map(|d| format!("{d:?}")).map_err(AppError::full_message),
            applied: back.applied,
            read_back: back.found.clone(),
            at: rbl_core::time::now(),
            ms: ms_since(env, sent_at),
            removed_in_library: matches!(step, Step::Remove { .. }).then_some(base.removed.is_some()),
            moved_in_library: matches!(step, Step::MoveRange(_)).then_some(base.moved.len() == base.ends),
        };
        let journalled = run.journal.write(&line);
        // The same entries in another order than planned: nothing can be
        // lost, so a clean stop with what Music shows recorded, and the
        // canary must pass range moves again (§6).
        if let (HardRule::Kept, Some(off)) = (&rule, back.off_plan) {
            let mut reason = sending.stop_out_of_order(env, step, target, &ids, &back, off);
            let done = if off == OffPlan::OtherOrder { sent } else { sent - 1 };
            env.sent(done, total, sending.progress.expectation(env.now()));
            if let Err(e) = journalled {
                reason = format!("{reason} {}", e.full_message());
            }
            // A move that changed nothing is not among those done.
            return EndOutcome::Stopped { at: done + 1, reason };
        }
        let failed = match (rule, &back.found) {
            (HardRule::Broken { why, version_off }, _) => {
                let newest = env.newest_backup().map_or_else(String::new, |set| format!(" The newest Music backup is {set}."));
                Some((format!("{why}{newest}"), version_off))
            }
            (HardRule::Unread(why), _) => Some((why, false)),
            (HardRule::Kept, Err(why)) => Some((why.clone(), false)),
            (HardRule::Kept, Ok(_)) => None,
        };
        if let Some((why, broken)) = failed {
            hold_and_suspend(env, sending, edit, &why, broken);
            return EndOutcome::Indeterminate { at: sent, reason: why };
        }
        // Read back as meant.
        sending.verified(step, target, &ids, &back);
        record_delete_now(env, step, sending.link);
        env.sent(sent, total, sending.progress.expectation(env.now()));
        next = back.next;
        if let Err(e) = journalled {
            return EndOutcome::Stopped { at: sent + 1, reason: e.full_message() };
        }
    }
    EndOutcome::Completed
}

// ---------------------------------------------------------------- undo (§9.3, P4b-2)

/// What a sent edit did in Music, as Undo needs it (§9.3). Its inverse is an
/// edit of its own, sent through [`run`] with a precondition; the record of
/// that edit is in turn what Redo undoes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recorded {
    /// Entries appended to `playlist`, which then held `entries`, (entry id,
    /// track) in order: `added` are the ids of its last entries in that read.
    Added { playlist: u64, added: Vec<i64>, entries: Vec<(i64, u64)> },
    /// Entries removed from `playlist`, in the playlist's order, which then
    /// held `entries`; `before` is its whole track sequence before. Undo
    /// puts them back where they were ([`UNDO_REMOVE_IN_PLACE`]), or with
    /// that off appends them at the end (Q2).
    Removed { playlist: u64, before: Vec<u64>, removed: Vec<Removal>, entries: Vec<(i64, u64)> },
    /// `playlist` put in another order: `before` its tracks before, then
    /// it held `entries`; `states` (count, order hash) of every state read
    /// back as meant, oldest first, for the confirmed view.
    Reordered { playlist: u64, before: Vec<u64>, entries: Vec<(i64, u64)>, states: Vec<(u64, String)> },
    /// Tracks put back in `playlist` (an Undo of a Remove): appended, then
    /// moved, to `inserted` (their places in `entries`, ascending).
    Restored { playlist: u64, before: Vec<u64>, inserted: Vec<u32>, entries: Vec<(i64, u64)>, states: Vec<(u64, String)> },
    Renamed { id: u64, from: String, to: String },
    /// A playlist moved from one folder into another. A move from the top
    /// level is not recorded: moving back to the top is not undoable yet.
    Moved { id: u64, from: u64, to: u64 },
    /// What rbxport's own sent Create made.
    Created { id: u64, parent: Option<u64>, name: String, folder: bool },
    /// An undone Create: undoing this makes it again.
    Deleted { id: u64, parent: Option<u64>, name: String, folder: bool },
}

/// One entry a Remove took out: its id when read, its place in the
/// playlist's sequence before the Remove (exact: a Remove goes last first),
/// and its track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Removal {
    pub entry: i64,
    pub position: u32,
    pub track: u64,
}

/// Whether ⌘Z of a Remove puts the songs back where they were (plan §8),
/// rather than at the end. It needs the canary's range step passed, as any
/// reorder does.
pub const UNDO_REMOVE_IN_PLACE: bool = true;

/// Why an inverse cannot be built: from a fresh read, Music no longer shows
/// what the edit left (renamed, moved or deleted since).
const NOT_SHOWN_YET: &str = "Music no longer shows what that edit left.";

impl Recorded {
    /// Points every reference to `old` at `new`: a playlist made again by
    /// Redo has a new persistent ID (§9.3, remapping after a recreate).
    pub fn remap(&mut self, old: u64, new: u64) {
        let swap = |id: &mut u64| {
            if *id == old {
                *id = new;
            }
        };
        match self {
            Self::Added { playlist, .. } | Self::Removed { playlist, .. } | Self::Reordered { playlist, .. } | Self::Restored { playlist, .. } => swap(playlist),
            Self::Renamed { id, .. } => swap(id),
            Self::Moved { id, from, to } => {
                swap(id);
                swap(from);
                swap(to);
            }
            Self::Created { id, parent, .. } | Self::Deleted { id, parent, .. } => {
                swap(id);
                if let Some(parent) = parent {
                    swap(parent);
                }
            }
        }
    }

    /// The playlist or folder this made, and the one it made it again in
    /// place of, when its inverse was undoing a delete: (old, new).
    #[must_use]
    pub fn remade(&self, undone: &Self) -> Option<(u64, u64)> {
        match (undone, self) {
            (Self::Deleted { id: old, .. }, Self::Created { id: new, .. }) if old != new => Some((*old, *new)),
            _ => None,
        }
    }

    /// The menu's "Undo …" label.
    pub fn label(&self, name: &dyn Fn(u64) -> String) -> String {
        match self {
            Self::Added { playlist, .. } => format!("Add to {} (iTunes)", name(*playlist)),
            Self::Removed { playlist, .. } => format!("Remove from {} (iTunes)", name(*playlist)),
            Self::Reordered { playlist, .. } => format!("Reorder {} (iTunes)", name(*playlist)),
            Self::Restored { playlist, .. } => format!("Put Back in {} (iTunes)", name(*playlist)),
            Self::Renamed { from, .. } => format!("Rename {from} (iTunes)"),
            Self::Moved { id, .. } => format!("Move {} (iTunes)", name(*id)),
            Self::Created { name, folder: true, .. } | Self::Deleted { name, folder: true, .. } => format!("New Folder {name} (iTunes)"),
            Self::Created { name, .. } | Self::Deleted { name, .. } => format!("New Playlist {name} (iTunes)"),
        }
    }

    /// The edit that undoes this one, with the state Music must hold for it
    /// (§9.3), or why it must wait for iTunesLibrary to show the edit.
    pub fn inverse(&self, snapshot: &MusicSnapshot) -> Result<EditRequest, String> {
        self.inverse_with(snapshot, UNDO_REMOVE_IN_PLACE)
    }

    /// [`Self::inverse`], with a Remove undone in place or at the end.
    fn inverse_with(&self, snapshot: &MusicSnapshot, in_place: bool) -> Result<EditRequest, String> {
        let listed = |id: u64| snapshot.playlists.iter().find(|p| p.id == id);
        let shown = |id: u64| Expected::of(snapshot, Some(id)).ok_or_else(|| NOT_SHOWN_YET.to_owned());
        // What was left after the edit, whatever iTunesLibrary shows yet:
        // Music is compared with this.
        let left_with = |id: u64, entries: &[(i64, u64)]| -> Result<Expected, String> {
            match shown(id)? {
                Expected::Playlist { id, name, parent, .. } => Ok(Expected::playlist_with(id, name, parent, entries)),
                _ => Err("That is no longer a playlist.".into()),
            }
        };
        let (edit, expected, precondition) = match self {
            Self::Added { playlist, added, entries } => {
                let tail = entries
                    .len()
                    .checked_sub(added.len())
                    .filter(|at| entries[*at..].iter().map(|(e, _)| *e).eq(added.iter().copied()))
                    .ok_or("The entries rbxport added are not the last ones.")?;
                let remove = entries[tail..]
                    .iter()
                    .enumerate()
                    .map(|(i, (_, track))| u32::try_from(tail + i).map(|position| Entry { position, track: *track }))
                    .collect::<Result<_, _>>()
                    .map_err(|_| "The playlist is too long.")?;
                (MusicEdit::Remove { playlist: *playlist, entries: remove }, vec![left_with(*playlist, entries)?], Precondition::Tracks(tracks(entries).collect()))
            }
            Self::Removed { playlist, before, removed, entries } => {
                let add: Vec<u64> = removed.iter().map(|r| r.track).collect();
                let edit = if in_place {
                    let places = removed.iter().map(|r| r.position).collect();
                    MusicEdit::Arrange { playlist: *playlist, target: before.clone(), add, places }
                } else {
                    MusicEdit::Append { playlist: *playlist, tracks: add }
                };
                (edit, vec![left_with(*playlist, entries)?], Precondition::Tracks(tracks(entries).collect()))
            }
            Self::Reordered { playlist, before, entries, .. } => (
                MusicEdit::Arrange { playlist: *playlist, target: before.clone(), add: Vec::new(), places: Vec::new() },
                vec![left_with(*playlist, entries)?],
                Precondition::Tracks(tracks(entries).collect()),
            ),
            Self::Restored { playlist, inserted, entries, .. } => {
                let remove = inserted
                    .iter()
                    .map(|&position| entries.get(position as usize).map(|(_, track)| Entry { position, track: *track }))
                    .collect::<Option<Vec<_>>>()
                    .ok_or("The entries put back are not where they were.")?;
                (MusicEdit::Remove { playlist: *playlist, entries: remove }, vec![left_with(*playlist, entries)?], Precondition::Tracks(tracks(entries).collect()))
            }
            Self::Renamed { id, from, to } => {
                if listed(*id).is_none_or(|p| !same_name(&p.name, to)) {
                    return Err(NOT_SHOWN_YET.into());
                }
                (MusicEdit::Rename { id: *id, name: from.clone() }, vec![shown(*id)?], Precondition::Shown)
            }
            Self::Moved { id, from, to } => {
                if listed(*id).is_none_or(|p| p.parent != Some(*to)) {
                    return Err(NOT_SHOWN_YET.into());
                }
                (MusicEdit::Move { id: *id, into: *from }, vec![shown(*id)?, shown(*from)?], Precondition::Shown)
            }
            Self::Created { id, parent, name, folder } => {
                if listed(*id).is_none() {
                    return Err(NOT_SHOWN_YET.into());
                }
                let (id, parent, name) = (*id, *parent, name.clone());
                let (edit, expected) = if *folder {
                    (MusicEdit::DeleteFolder { id }, Expected::Folder { id, name, parent, children: Vec::new() })
                } else {
                    (MusicEdit::DeletePlaylist { id }, Expected::playlist_with(id, name, parent, &[]))
                };
                (edit, vec![expected], Precondition::Created(id))
            }
            Self::Deleted { id, parent, name, folder } => {
                if listed(*id).is_some() {
                    return Err(NOT_SHOWN_YET.into());
                }
                let into = Expected::of(snapshot, *parent).ok_or("The folder it was in is gone.")?;
                let (parent, name) = (*parent, name.clone());
                let edit = if *folder { MusicEdit::CreateFolder { parent, name } } else { MusicEdit::CreatePlaylist { parent, name } };
                (edit, vec![into], Precondition::Shown)
            }
        };
        // Undo is the person's confirmation of a count S8 would ask about:
        // it takes back only what the edit itself did.
        let total = match expected.first() {
            Some(Expected::Playlist { count, .. }) => *count,
            _ => 0,
        };
        let confirmed = needs_confirmation(&edit, s8_count(&edit, total)).map(|count| Confirmation { count });
        Ok(EditRequest::internal(edit, expected, confirmed, Purpose::Undo(precondition)))
    }

    /// Whether `snapshot` still shows Music as it was before this edit: the
    /// name or parent it had, a Create not listed yet, a playlist made again
    /// still listed under its old ID. iTunesLibrary lags Music, so an undo
    /// whose inverse could not be built for this may yet run.
    #[must_use]
    pub fn not_shown_yet(&self, snapshot: &MusicSnapshot) -> bool {
        let listed = |id: u64| snapshot.playlists.iter().find(|p| p.id == id);
        match self {
            Self::Added { playlist, .. } | Self::Removed { playlist, .. } | Self::Reordered { playlist, .. } | Self::Restored { playlist, .. } => listed(*playlist).is_none(),
            Self::Renamed { id, from, .. } => listed(*id).is_some_and(|p| same_name(&p.name, from)),
            Self::Moved { id, from, .. } => listed(*id).is_some_and(|p| p.parent == Some(*from)),
            Self::Created { id, .. } => listed(*id).is_none(),
            Self::Deleted { id, .. } => listed(*id).is_some(),
        }
    }

    /// What is left of this to undo after its inverse ran partway and did
    /// `done`: an Append whose last entries were removed, or a Remove whose
    /// first tracks were added back.
    #[must_use]
    pub fn left_after(&self, done: &Self) -> Option<Self> {
        match (self, done) {
            // The undo removed the added entries last first: the rest are
            // the last entries it left, under the ids of its last read.
            (Self::Added { playlist, added, .. }, Self::Removed { removed, entries, .. }) => {
                let left = added.len().saturating_sub(removed.len());
                if left == 0 {
                    return None;
                }
                Some(Self::Added { playlist: *playlist, added: last_ids(entries, left)?, entries: entries.clone() })
            }
            (Self::Removed { playlist, before, removed, .. }, Self::Added { added, entries, .. }) => {
                let left = removed.get(added.len()..).unwrap_or_default().to_vec();
                (!left.is_empty()).then(|| Self::Removed { playlist: *playlist, before: before.clone(), removed: left, entries: entries.clone() })
            }
            // Put back partway: what was not appended yet is still out, and
            // the order is not yet the one before.
            (Self::Removed { playlist, before, removed, .. }, Self::Restored { inserted, entries, .. }) => {
                let left = removed.get(inserted.len()..).unwrap_or_default().to_vec();
                (!tracks(entries).eq(before.iter().copied())).then(|| Self::Removed { playlist: *playlist, before: before.clone(), removed: left, entries: entries.clone() })
            }
            (Self::Reordered { playlist, before, .. }, Self::Reordered { entries, states, .. }) => {
                (!tracks(entries).eq(before.iter().copied())).then(|| Self::Reordered { playlist: *playlist, before: before.clone(), entries: entries.clone(), states: states.clone() })
            }
            // Its Remove stopped partway: it went last first, so the rest
            // keep their places.
            (Self::Restored { playlist, before, inserted, states, .. }, Self::Removed { removed, entries, .. }) => {
                let gone: HashSet<u32> = removed.iter().map(|r| r.position).collect();
                let left: Vec<u32> = inserted.iter().copied().filter(|p| !gone.contains(p)).collect();
                (!left.is_empty()).then(|| Self::Restored { playlist: *playlist, before: before.clone(), inserted: left, entries: entries.clone(), states: states.clone() })
            }
            _ => None,
        }
    }
}

/// Why an inverse could not be built, and whether that may pass: Music's
/// library read may not show the edit yet.
#[derive(Clone, Copy)]
pub(crate) struct Unbuilt<'a> {
    pub why: &'a str,
    pub may_pass: bool,
}

/// What becomes of a Music history entry after Undo (`undo`) or Redo ran
/// its inverse (`ran`), or could not build it: the note for the window, or
/// why it did not run (§9.3, #506).
///
/// - Sent: the entry goes to the other stack as what the inverse did; a
///   playlist made again is remapped throughout.
/// - Stopped partway: what the inverse did goes to the other stack, and
///   what it did not reach stays on this one.
/// - Indeterminate, refused because Music no longer holds what it undoes,
///   or an inverse that cannot be built and never will be: dropped. One
///   that may yet be built (iTunesLibrary behind) is kept.
/// - Refused for any other reason (sending off, a hold, no backup, Music
///   closed or busy): kept, to run later.
pub(crate) fn settle(history: &mut crate::state::EditHistory, undo: bool, entry: &crate::state::MusicEntry, ran: Result<&Report, Unbuilt<'_>>) -> Result<String, Unsettled> {
    let report = match ran {
        Ok(report) => report,
        Err(Unbuilt { may_pass: true, .. }) => return Err(Unsettled::Kept("Music hasn't shown that edit in rbxport yet. Try again in a moment.".into())),
        Err(Unbuilt { why, .. }) => {
            history.take_music(undo, entry.seq);
            return Err(Unsettled::Gone(format!("{why} It was taken out of {}.", if undo { "Undo" } else { "Redo" })));
        }
    };
    let finished = |history: &mut crate::state::EditHistory, done: &Recorded| {
        history.push_music(!undo, entry.label.clone(), done.clone());
        if let Some((old, new)) = done.remade(&entry.record) {
            history.remap_music(old, new);
        }
    };
    match (&report.verdict, &report.applied) {
        (Verdict::Sent { .. }, Some(done)) => {
            history.take_music(undo, entry.seq);
            finished(history, done);
            Ok(format!("{} in Music ({}), checked.", if undo { "Undone" } else { "Redone" }, report.what))
        }
        (Verdict::Stopped { done: n, total, reason, .. }, Some(done)) => {
            history.take_music(undo, entry.seq);
            if let Some(left) = entry.record.left_after(done) {
                history.push_music(undo, entry.label.clone(), left);
            }
            finished(history, done);
            Err(Unsettled::Gone(format!("stopped after {n} of {total}: {reason} The {n} sent are in Music, each checked.")))
        }
        // Stopped with nothing done (Music refused or ignored its first
        // move): it stays, to run again.
        (Verdict::Stopped { reason, .. }, None) => Err(Unsettled::Kept(reason.clone())),
        (Verdict::Refused { reason }, _) if !report.stale => Err(Unsettled::Kept(reason.clone())),
        (Verdict::Refused { reason }, _) => {
            history.take_music(undo, entry.seq);
            Err(Unsettled::Gone(reason.clone()))
        }
        (Verdict::Indeterminate { reason, .. }, _) => {
            history.take_music(undo, entry.seq);
            Err(Unsettled::Gone(format!("{reason} What it touched is on hold until you check it in Music.")))
        }
        // More than [`REORDER_ASK_ABOVE`] moves: asked first, and kept.
        (Verdict::NeedsConfirmation { count, text }, _) => Err(Unsettled::Ask { count: *count, text: text.clone() }),
        _ => {
            history.take_music(undo, entry.seq);
            Err(Unsettled::Gone("Music's answer was not the one meant.".into()))
        }
    }
}

/// Why an Undo or Redo of a Music entry did not run whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Unsettled {
    /// It may run later and stays on its stack, where it is the next
    /// Undo (or Redo): the window offers to take it out, so older edits
    /// can be undone (P4b-2b).
    Kept(String),
    /// It is off its stack (or what it did not reach is), for this reason.
    Gone(String),
    /// It needs `count` range moves: the window asks with `text`, then
    /// runs it again confirmed. It stays on its stack.
    Ask { count: u64, text: String },
}

/// What the sent events of `edit` did, `done` of them read back as meant.
fn recorded(edit: &MusicEdit, expected: &[Expected], sending: &Sending<'_>, done: usize) -> Option<Recorded> {
    if done == 0 {
        return None;
    }
    let (old_name, old_parent) = match expected.first() {
        Some(Expected::Playlist { name, parent, .. } | Expected::Folder { name, parent, .. }) => (name.clone(), *parent),
        _ => (String::new(), None),
    };
    let folder = matches!(edit, MusicEdit::CreateFolder { .. } | MusicEdit::DeleteFolder { .. });
    Some(match edit {
        MusicEdit::Append { playlist, .. } => {
            // Each Append read back as meant left its track last, so they
            // are the last entries, under the ids of the last read.
            let entries = sending.entries.clone()?;
            Recorded::Added { playlist: *playlist, added: last_ids(&entries, sending.progress.appended)?, entries }
        }
        MusicEdit::Remove { playlist, .. } => {
            // Sent last first: the playlist's order is the reverse.
            let removed = sending.progress.removed.iter().rev().copied().collect();
            Recorded::Removed { playlist: *playlist, before: sending.progress.order.clone(), removed, entries: sending.entries.clone()? }
        }
        MusicEdit::Reorder { playlist, .. } | MusicEdit::Arrange { playlist, .. } => {
            let progress = &sending.progress;
            let (before, entries, states) = (progress.order.clone(), sending.entries.clone()?, progress.states.clone());
            let now: Vec<u64> = tracks(&entries).collect();
            if progress.appended == 0 {
                // Music refused its only move: nothing to undo.
                return (now != before).then_some(Recorded::Reordered { playlist: *playlist, before, entries, states });
            }
            // Where the appended songs are now, from the last read itself,
            // not from the plan alone: a move Music made otherwise would
            // point the record at other songs. Each entry is followed
            // through the moves read back as meant, and only a last read
            // off the plan is matched by copies in order.
            let appended = match edit {
                MusicEdit::Arrange { add, .. } => add.get(..progress.appended)?,
                _ => return None,
            };
            let start: Vec<u64> = before.iter().chain(appended).copied().collect();
            let followed: Vec<u64> = progress.who.iter().map(|&i| start.get(i).copied()).collect::<Option<_>>()?;
            let from = crate::music_reorder::permutation(&followed, &now)?;
            let inserted = from.iter().enumerate().filter(|(_, i)| progress.who[**i] >= before.len()).map(|(k, _)| u32::try_from(k).ok()).collect::<Option<_>>()?;
            Recorded::Restored { playlist: *playlist, before, inserted, entries, states }
        }
        MusicEdit::Rename { id, name } => Recorded::Renamed { id: *id, from: old_name, to: name.trim().to_owned() },
        MusicEdit::Move { id, into } => Recorded::Moved { id: *id, from: old_parent?, to: *into },
        MusicEdit::CreatePlaylist { parent, name } | MusicEdit::CreateFolder { parent, name } => {
            Recorded::Created { id: sending.made?, parent: *parent, name: name.trim().to_owned(), folder }
        }
        MusicEdit::DeletePlaylist { id } | MusicEdit::DeleteFolder { id } => Recorded::Deleted { id: *id, parent: old_parent, name: old_name, folder },
    })
}


// ---------------------------------------------------------------- shrink alerts

/// A ticked playlist that lost many entries, or vanished, in one read
/// (§8a item 12), or never showed an edit rbxport sent (§9.13 item 5). It
/// stays read-only until it recovers or the person says it was them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShrinkAlert {
    pub id: u64,
    pub name: String,
    pub before: u64,
    /// None when the playlist is gone.
    pub after: Option<u64>,
    /// About an edit rbxport sent: never shown by a read within
    /// [`EXPECT_FOR`], or cut below it while its expectation was open.
    /// `before` is the count the edit left. Held as a sent edit's hold:
    /// sending suspended, and only *I've Checked It* clears it.
    pub sent_edit: bool,
}

/// How long a sent edit's expectation stays open.
pub const EXPECT_FOR: Duration = Duration::from_secs(120);

/// Whether going from `before` to `after` entries is a shrink to alert on:
/// more than max(20, 10 %), or more than half of a playlist of 4 or more.
pub(crate) fn shrank(before: u64, after: u64) -> bool {
    let lost = before.saturating_sub(after);
    lost > (before / 10).max(20) || (before >= 4 && lost * 2 > before)
}

/// Alerts raised by comparing two reads, for the ticked plain playlists.
///
/// A playlist rbxport sent an edit to is judged against Music's own
/// read-back after it (`expected`), not against the read before (§9.13
/// item 5). An expectation closes on a read of its count after, or of more
/// after an Append (another device may have added meanwhile). iTunesLibrary
/// lags Music, so a read anywhere from the count before to the count after
/// is the edit part-way shown, and above it after a Remove too; these are
/// tolerated while it is open. A cut below that alerts by the `shrank` rule
/// against the count after. An Append still not shown after [`EXPECT_FOR`]
/// alerts (it never closes silently); a Remove that still shows more than
/// it should lost nothing, and closes then. A playlist that had no entries
/// and is gone raises nothing ([`lost`]).
#[must_use]
pub fn shrink_alerts(
    before: &MusicSnapshot,
    after: &MusicSnapshot,
    ticked: &HashSet<u64>,
    expected: &mut Vec<Expectation>,
    now: Instant,
) -> Vec<ShrinkAlert> {
    let counts: HashMap<u64, u64> = after.playlists.iter().map(|p| (p.id, p.items.len() as u64)).collect();
    let mut out = Vec::new();
    for p in before.playlists.iter().filter(|p| p.kind == MusicPlaylistKind::Playlist && ticked.contains(&p.id)) {
        let is = counts.get(&p.id).copied();
        let alert = |before: u64, sent_edit: bool| ShrinkAlert { id: p.id, name: p.name.clone(), before, after: is, sent_edit };
        if let Some(at) = expected.iter().position(|e| e.playlist == p.id) {
            let e = &expected[at];
            let grows = e.after > e.before;
            match is {
                Some(n) if n == e.after || (grows && n > e.high) => {
                    expected.remove(at);
                }
                Some(n) if n >= e.low || !shrank(e.after, n) => {}
                // Cut below what an edit rbxport just sent left (iCloud
                // putting back an old copy, say): about that edit.
                _ => {
                    out.push(alert(e.after, true));
                    expected.remove(at);
                }
            }
            continue;
        }
        let was = p.items.len() as u64;
        if lost(&p.name, was, is) {
            out.push(alert(was, false));
        }
    }
    let name = |id: u64| after.playlists.iter().chain(&before.playlists).find(|p| p.id == id).map_or_else(|| hex(id), |p| p.name.clone());
    expected.retain(|e| {
        let open = now.saturating_duration_since(e.at) < EXPECT_FOR;
        let is = counts.get(&e.playlist).copied();
        let kept = e.after < e.before && is.is_some_and(|n| n >= e.after);
        if !open && !kept {
            out.push(ShrinkAlert { id: e.playlist, name: name(e.playlist), before: e.after, after: is, sent_edit: true });
        }
        open
    });
    out
}

/// Judges a new read of Music (§9.13 item 5, P4b-2 item 2, P4b-2b) in the
/// link store: against the read before it (`before`), or with None, against
/// the counts saved at the last read (the first read after opening). A
/// shrink alert holds its playlist: one about an edit rbxport sent also
/// suspends sending; a plain one holds that playlist alone, and clears by
/// itself once it is back to its count. The counts are kept for the next
/// start. The alerts raised, and whether the store changed.
pub fn judge_read(store: &mut LinkStore, expected: &mut Vec<Expectation>, before: Option<&MusicSnapshot>, after: &MusicSnapshot, now: Instant) -> (Vec<ShrinkAlert>, bool) {
    let mut raised = match before {
        Some(before) => shrink_alerts(before, after, &store.ticked(before), expected, now),
        None => baseline_alerts(&store.counts, after),
    };
    // Gone because rbxport deleted it (§9.13c): nothing to hold.
    raised.retain(|alert| alert.after.is_some() || !store.deleted.contains(&alert.id));
    let counts = counts_of(after, &store.ticked(after));
    let mut changed = !raised.is_empty() || counts != store.counts;
    store.counts = counts;
    // Back to where it was: the glitch put itself right.
    if store.holds.iter().any(|h| h.shrank_from.is_some()) {
        let live: HashMap<u64, u64> = after.playlists.iter().map(|p| (p.id, p.items.len() as u64)).collect();
        let holds = store.holds.len();
        store.holds.retain(|h| {
            let back = h.shrank_from.is_some_and(|from| live.get(&h.id).is_some_and(|n| *n >= from));
            if back {
                tracing::info!(target: "music_link", playlist = h.name, "a shrink hold cleared: the playlist is back to its count");
            }
            !back
        });
        changed |= store.holds.len() != holds;
    }
    for alert in &raised {
        let reason = alert_reason(alert);
        if alert.sent_edit {
            store.hold([alert.id], |_| alert.name.clone(), &reason);
        } else {
            store.hold_shrink(alert.id, &alert.name, &reason, alert.before);
        }
    }
    (raised, changed)
}

/// Each ticked plain playlist's entry count in `snapshot`: the baseline the
/// next start's first read is judged against.
#[must_use]
pub fn counts_of(snapshot: &MusicSnapshot, ticked: &HashSet<u64>) -> std::collections::BTreeMap<u64, u64> {
    snapshot.playlists.iter().filter(|p| p.kind == MusicPlaylistKind::Playlist && ticked.contains(&p.id)).map(|p| (p.id, p.items.len() as u64)).collect()
}

/// Alerts for the first read after a start, against the counts saved at the
/// last read (§9.13 P4b-2 item 2): a playlist that lost entries, or went,
/// while rbxport was closed.
#[must_use]
pub fn baseline_alerts(counts: &std::collections::BTreeMap<u64, u64>, now: &MusicSnapshot) -> Vec<ShrinkAlert> {
    let by_id: HashMap<u64, &MusicPlaylist> = now.playlists.iter().map(|p| (p.id, p)).collect();
    counts
        .iter()
        .filter_map(|(id, was)| {
            let found = by_id.get(id);
            let is = found.map(|p| p.items.len() as u64);
            let name = found.map_or_else(|| hex(*id), |p| p.name.clone());
            lost(&name, *was, is).then_some(ShrinkAlert {
                id: *id,
                name,
                before: *was,
                after: is,
                sent_edit: false,
            })
        })
        .collect()
}

/// Whether a ticked playlist that held `was` entries, and now `is` (None:
/// gone), must be held, with no edit rbxport sent to explain it. One that held none and is
/// gone lost nothing, and nothing can be sent to it any more: it is logged,
/// not held. Undoing rbxport's own Create is such a delete, and the read
/// that shows it may come after a restart.
fn lost(name: &str, was: u64, is: Option<u64>) -> bool {
    match is {
        Some(n) => shrank(was, n),
        None if was == 0 => {
            tracing::info!(target: "music_link", playlist = %name, "an empty ticked playlist is gone from Music; nothing to hold");
            false
        }
        None => true,
    }
}

/// A shrink alert as a hold's reason (§9.13 P4b-2 item 2).
#[must_use]
pub fn alert_reason(alert: &ShrinkAlert) -> String {
    match alert.after {
        None => "it is gone from Music.".into(),
        Some(n) if alert.sent_edit => format!("Music shows {} where an edit rbxport sent left {}.", count(n, "entry", "entries"), alert.before),
        Some(n) => format!("it lost {} in Music ({} before).", count(alert.before.saturating_sub(n), "entry", "entries"), alert.before),
    }
}

/// A playlist's entries, (entry id, track), as Music holds them now: the
/// forced re-read after a sent Append (§9.13 item 5).
pub fn read_entries(music: &dyn Music, ticked: HashSet<u64>, playlist: u64) -> AppResult<Vec<(i64, u64)>> {
    // Nothing set against iTunesLibrary's counts, which may lag: an
    // emptied playlist must read as empty, not as a disagreement.
    let known = Known { ticked, ..Known::default() };
    let (_, ids) = music_shadow::read_facts(music, &[playlist], &[], &known)?;
    Ok(ids.entries.get(&playlist).cloned().unwrap_or_default())
}

/// When an Append's entries are read again after it was sent: the forced
/// re-reads, the last at the end of the shrink expectation's window.
pub const REREAD_AT: [Duration; 2] = [Duration::from_secs(30), EXPECT_FOR];

/// An Append's entries to read again, by playlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reread {
    pub playlist: u64,
    /// (entry id as `duplicate` answered, track) of each entry it added.
    pub added: Vec<(i64, u64)>,
    /// How many copies of each added track the playlist held after it.
    pub copies: std::collections::BTreeMap<u64, usize>,
    pub at: Instant,
    /// How many of its re-reads are done.
    pub passes: usize,
}

impl Reread {
    /// When it is next due.
    #[must_use]
    pub fn due(&self) -> Instant {
        self.at + REREAD_AT[self.passes.min(REREAD_AT.len() - 1)]
    }
}

/// The re-reads after an edit that did `applied`: an Append's entries join
/// them, and entries a Remove (an undo, say) took out leave them, with the
/// copies of their tracks it took.
pub fn merge_reread(open: &mut Vec<Reread>, applied: &Recorded, at: Instant) {
    match applied {
        Recorded::Added { playlist, added, entries } => {
            let ids: HashSet<i64> = added.iter().copied().collect();
            let added: Vec<(i64, u64)> = entries.iter().copied().filter(|(e, _)| ids.contains(e)).collect();
            let tracks: HashSet<u64> = added.iter().map(|(_, t)| *t).collect();
            let mut copies = std::collections::BTreeMap::new();
            for (_, track) in entries.iter().filter(|(_, t)| tracks.contains(t)) {
                *copies.entry(*track).or_insert(0) += 1;
            }
            open.push(Reread { playlist: *playlist, added, copies, at, passes: 0 });
        }
        // Put back: its appended entries are read again, as an Append's.
        Recorded::Restored { playlist, inserted, entries, .. } => {
            let added: Vec<i64> = inserted.iter().filter_map(|p| entries.get(*p as usize).map(|(e, _)| *e)).collect();
            merge_reread(open, &Recorded::Added { playlist: *playlist, added, entries: entries.clone() }, at);
        }
        Recorded::Removed { playlist, removed, .. } => {
            for reread in open.iter_mut().filter(|r| r.playlist == *playlist) {
                reread.added.retain(|(e, _)| !removed.iter().any(|r| r.entry == *e));
                for track in removed.iter().map(|r| &r.track) {
                    if let Some(n) = reread.copies.get_mut(track) {
                        *n = n.saturating_sub(1);
                    }
                }
            }
            open.retain(|r| !r.added.is_empty());
        }
        _ => {}
    }
}

/// One pass of the forced re-reads `due` (§9.13 item 5, P4b-2b): each
/// playlist's entries read once with `read`. An added entry missing by id
/// whose track is also short of the copies the playlist held after the
/// Append holds the playlist. Entry ids that changed with every track still
/// there (iCloud rewrote the playlist) hold nothing, and are logged. A
/// playlist that cannot be read is logged and skipped (on the last pass,
/// not read again). The holds to raise: (playlist, reason).
pub fn reread_due(due: &[Reread], read: &mut dyn FnMut(u64) -> AppResult<Vec<(i64, u64)>>) -> Vec<(u64, String)> {
    type Added = (Vec<(i64, u64)>, std::collections::BTreeMap<u64, usize>);
    let mut by_playlist: std::collections::BTreeMap<u64, Added> = std::collections::BTreeMap::new();
    for reread in due {
        let (added, copies) = by_playlist.entry(reread.playlist).or_default();
        added.extend(&reread.added);
        for (track, n) in &reread.copies {
            let held = copies.entry(*track).or_default();
            *held = (*held).max(*n);
        }
    }
    let mut holds = Vec::new();
    for (playlist, (added, copies)) in by_playlist {
        let live = match read(playlist) {
            Ok(live) => live,
            Err(e) => {
                tracing::warn!(target: "music_link", "an added playlist could not be read again: {}", e.full_message());
                continue;
            }
        };
        let ids: HashSet<i64> = live.iter().map(|(e, _)| *e).collect();
        let mut have: HashMap<u64, usize> = HashMap::new();
        for (_, track) in &live {
            *have.entry(*track).or_default() += 1;
        }
        // Copies decide; ids that changed with every copy there are logged,
        // to learn whether iCloud rewrites them.
        let by_id = added.iter().filter(|(e, _)| !ids.contains(e)).count();
        let short: usize = copies.iter().map(|(t, n)| n.saturating_sub(have.get(t).copied().unwrap_or(0))).sum();
        if short > 0 {
            tracing::warn!(target: "music_link", playlist, short, "entries rbxport added are gone from Music");
            holds.push((playlist, format!("Music no longer has {} rbxport added in the last 2 minutes (iCloud, or removed by hand).", count(short as u64, "entry", "entries"))));
        } else if by_id > 0 {
            tracing::info!(target: "music_link", playlist, by_id, "entry ids rewritten: the added tracks are all there under other entry ids");
        }
    }
    holds
}

// ---------------------------------------------------------------- the canary (§9.13 P4b-2 item 3)

/// The sandbox folder's name, and the artist of its dummy tracks.
pub const SANDBOX: &str = "rbxport sandbox";
/// The canary's own playlist, in the sandbox folder.
pub const CANARY: &str = "rbxport canary";
const CANARY_CHECKING: &str = "rbxport canary (checking)";

/// What the person is asked to confirm before the first check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxProposal {
    #[serde(with = "hex_id")]
    pub folder: u64,
    #[serde(with = "hex_id")]
    pub track: u64,
    #[serde(with = "hex_id")]
    pub second: u64,
    /// The dummy tracks' titles.
    pub title: String,
    pub second_title: String,
}

/// The sandbox to propose: the one folder named "rbxport sandbox", and the
/// first two tracks by the artist "rbxport sandbox" that rbxport shows.
pub fn propose_sandbox(env: &dyn Env) -> Result<SandboxProposal, String> {
    let snapshot = env.snapshot();
    let folders: Vec<u64> = snapshot.playlists.iter().filter(|p| p.kind == MusicPlaylistKind::Folder && same_name(&p.name, SANDBOX)).map(|p| p.id).collect();
    let [folder] = folders.as_slice() else {
        return Err(format!("The check needs one folder named \"{SANDBOX}\" in Music, and there are {}.", folders.len()));
    };
    let (facts, _) = music_shadow::read_facts(env.music(), &[], &[], &Known::default()).map_err(|e| e.full_message())?;
    let tracks = music_shadow::tracks_by(env.music(), &facts, SANDBOX).map_err(|e| e.full_message())?;
    let two: Vec<(u64, String)> = tracks.into_iter().take(2).collect();
    let [(track, title), (second, second_title)] =
        <[(u64, String); 2]>::try_from(two).map_err(|_| format!("The check needs two tracks by the artist \"{SANDBOX}\" in Music."))?;
    // The check adds them to a playlist: iCloud must allow that (S14).
    let (facts, ids) = music_shadow::read_facts(env.music(), &[], &[track, second], &Known::default()).map_err(|e| e.full_message())?;
    cloud_check(env.music(), &facts, &ids, &[track, second]).map_err(|(why, _)| format!("The check can't use \"{title}\" and \"{second_title}\": {why}"))?;
    Ok(SandboxProposal { folder: *folder, track, second, title, second_title })
}

/// Records the sandbox the person confirmed, and ticks its folder so the
/// firewall's allowlist (S2) admits it. A setup again in the same folder
/// keeps the canary playlist it made.
pub fn set_up_sandbox(env: &dyn Env, link: &mut LinkStore, folder: u64, track: u64, second: u64) -> Result<(), String> {
    if track == second {
        return Err("The check needs two different tracks.".into());
    }
    check_sandbox(env, link, folder, &[track, second])?;
    let playlist = link.canary.as_ref().filter(|c| c.folder == folder).and_then(|c| c.playlist);
    link.canary = Some(CanarySetup { folder, track, second: Some(second), playlist });
    Ok(())
}

/// Whether the version check must ask for its sandbox first: none set up,
/// or one from before the range step.
#[must_use]
pub fn needs_sandbox(link: &LinkStore) -> bool {
    link.canary.as_ref().is_none_or(|c| c.second.is_none())
}

/// The sandbox folder and its dummy tracks are still as set up; the folder
/// is ticked.
fn check_sandbox(env: &dyn Env, link: &mut LinkStore, folder: u64, tracks: &[u64]) -> Result<(), String> {
    sandbox_folder(&env.snapshot(), folder)?;
    for track in tracks {
        sandbox_track(env.music(), *track)?;
    }
    if !link.ticks.contains(&folder) {
        link.ticks.push(folder);
    }
    Ok(())
}

fn sandbox_folder(snapshot: &MusicSnapshot, folder: u64) -> Result<(), String> {
    match snapshot.playlists.iter().find(|p| p.id == folder) {
        Some(p) if p.kind == MusicPlaylistKind::Folder && same_name(&p.name, SANDBOX) => Ok(()),
        _ => Err(format!("The folder \"{SANDBOX}\" set up for the check is gone or renamed in Music. Set it up again.")),
    }
}

/// The dummy is still in the library, by the sandbox artist.
fn sandbox_track(music: &dyn Music, track: u64) -> Result<(), String> {
    let gone = || format!("The check's track by \"{SANDBOX}\" is gone from Music. Set it up again.");
    let (facts, ids) = music_shadow::read_facts(music, &[], &[track], &Known::default()).map_err(|_| gone())?;
    let id = ids.tracks.get(&track).ok_or_else(gone)?;
    let artist = music_shadow::read_artist(music, &facts, *id).map_err(|e| e.full_message())?;
    if same_name(&artist, SANDBOX) { Ok(()) } else { Err(gone()) }
}

/// The version check (§9.13 (b), P4b-2 item 3): on the canary playlist in
/// the sandbox, made by a sent Create if missing, it appends the dummy A,
/// then B twice, moves A and the first B to the end in one range move
/// (`reorder-in-music.md` §10), removes the three, renames the playlist and
/// renames it back, each event with every check `run` makes. A pass records this Music and macOS as passed.
/// A failure after anything was sent holds the canary playlist and
/// suspends sending, as any indeterminate edit does.
pub fn canary(env: &dyn Env, link: &mut LinkStore, journal: &Journal) -> Result<MusicVersion, String> {
    let version = env.version().ok_or("Music's version could not be read.")?;
    let outcome = canary_events(env, link, journal);
    let ran = JournalLine::Canary { at: rbl_core::time::now(), version: version.clone(), passed: outcome.is_ok(), reason: outcome.as_ref().err().cloned() };
    match outcome {
        Ok(()) => {
            journal.write(&ran).map_err(|e| e.full_message())?;
            link.passed.add(&version);
            // Every pass includes the range step.
            if !link.reorder_passed.contains(&version) {
                link.reorder_passed.push(version.clone());
            }
            Ok(version)
        }
        Err(reason) => {
            if let Err(e) = journal.write(&ran) {
                tracing::warn!(target: "music_link", "a failed check could not be journalled: {}", e.message);
            }
            Err(reason)
        }
    }
}

fn canary_events(env: &dyn Env, link: &mut LinkStore, journal: &Journal) -> Result<(), String> {
    let setup = link.canary.clone().ok_or("The check's sandbox is not set up.")?;
    let Some(second) = setup.second else {
        // Asked for again; a setup in the same folder keeps the playlist.
        return Err(format!("The check now needs a second track by \"{SANDBOX}\". Set it up again."));
    };
    if let Err(why) = check_sandbox(env, link, setup.folder, &[setup.track, second]) {
        // The next check asks for the sandbox again.
        link.canary = None;
        return Err(why);
    }
    let listed = |id: u64| env.snapshot().playlists.iter().any(|p| p.id == id && p.parent == Some(setup.folder) && p.kind == MusicPlaylistKind::Playlist);
    let playlist = if let Some(id) = setup.playlist.filter(|id| listed(*id)) {
        id
    } else {
        let made = canary_step(env, link, journal, MusicEdit::CreatePlaylist { parent: Some(setup.folder), name: CANARY.into() }, Expected::of(&env.snapshot(), Some(setup.folder)))?;
        let Some(Recorded::Created { id, .. }) = made else { return Err("The check's playlist was not made.".into()) };
        if let Some(setup) = link.canary.as_mut() {
            setup.playlist = Some(id);
        }
        // iTunesLibrary must list it before an edit can name it.
        if !wait_for_view(env, |_| listed(id))? {
            return Err(format!("Music made \"{CANARY}\" but rbxport can't see it yet. Run the check again in a minute."));
        }
        id
    };
    // Only the dummies may be in it: the check never touches anything else.
    let (facts, ids) = music_shadow::read_facts(env.music(), &[playlist], &[], &Known { ticked: link.ticked(&env.snapshot()), ..Known::default() })
        .map_err(|e| e.full_message())?;
    let mut entries = ids.entries.get(&playlist).cloned().unwrap_or_default();
    if entries.iter().any(|(_, t)| *t != setup.track && *t != second) {
        return Err(format!("\"{CANARY}\" holds a track other than the check's own. Empty it in Music, then run the check again."));
    }
    let shown = |name: &str, entries: &[(i64, u64)]| Expected::playlist_with(playlist, name.into(), Some(setup.folder), entries);
    // A check stopped before its rename back left the other name: put back first.
    let named = ids.playlists.get(&playlist).map(|id| music_shadow::read_name_and_parent(env.music(), &facts, *id)).transpose().map_err(|e| e.full_message())?;
    if named.is_some_and(|(name, _)| same_name(&name, CANARY_CHECKING)) {
        canary_step(env, link, journal, MusicEdit::Rename { id: playlist, name: CANARY.into() }, Some(shown(CANARY_CHECKING, &entries)))?;
    }
    for add in [vec![setup.track], vec![second, second]] {
        match canary_step(env, link, journal, MusicEdit::Append { playlist, tracks: add }, Some(shown(CANARY, &entries)))? {
            Some(Recorded::Added { entries: now, .. }) => entries = now,
            _ => return Err("The check's add did not read back.".into()),
        }
    }
    // The range step: …A, B₁, B₂ becomes …B₂, A, B₁ by one move of A and
    // B₁ to the end. A single-track move, a reversed range and an ignored
    // move each read back otherwise. It is planned from iTunesLibrary's
    // read, as a drag in the window is, so that read must show the adds.
    let now: Vec<u64> = tracks(&entries).collect();
    let n = now.len();
    if n < 3 {
        return Err("The check's adds did not read back.".into());
    }
    let entry = |k: usize, track: u64| u32::try_from(k).map(|position| Entry { position, track }).map_err(|_| "The check's playlist is too long.");
    let order = (0..n - 3).chain([n - 1, n - 3, n - 2]).map(|k| entry(k, now[k])).collect::<Result<Vec<_>, _>>()?;
    if !wait_for_view(env, |s| s.playlists.iter().any(|p| p.id == playlist && p.items == now))? {
        return Err(format!("rbxport can't see the check's adds in \"{CANARY}\" yet. Run the check again in a minute."));
    }
    match canary_step(env, link, journal, MusicEdit::Reorder { playlist, order }, Some(shown(CANARY, &entries)))? {
        Some(Recorded::Reordered { entries: moved, .. }) if tracks(&moved).skip(n - 3).eq([second, setup.track, second]) => entries = moved,
        _ => return Err("The check's reorder did not read back.".into()),
    }
    let remove = (n - 3..n).map(|k| entry(k, entries[k].1)).collect::<Result<Vec<_>, _>>()?;
    match canary_step(env, link, journal, MusicEdit::Remove { playlist, entries: remove }, Some(shown(CANARY, &entries)))? {
        Some(Recorded::Removed { entries: now, .. }) if now.len() == n - 3 => entries = now,
        _ => return Err("The check's remove did not read back.".into()),
    }
    canary_step(env, link, journal, MusicEdit::Rename { id: playlist, name: CANARY_CHECKING.into() }, Some(shown(CANARY, &entries)))?;
    canary_step(env, link, journal, MusicEdit::Rename { id: playlist, name: CANARY.into() }, Some(shown(CANARY_CHECKING, &entries)))?;
    Ok(())
}

/// Whether iTunesLibrary's read shows `ok`, reading again each second for
/// up to 30 s.
fn wait_for_view(env: &dyn Env, ok: impl Fn(&MusicSnapshot) -> bool) -> Result<bool, String> {
    for _ in 0..30 {
        if ok(&env.snapshot()) {
            return Ok(true);
        }
        env.wait(Duration::from_secs(1));
        env.refresh()?;
    }
    Ok(ok(&env.snapshot()))
}

/// One of the canary's edits through `run`, which must be sent whole. An
/// edit sent with an outcome not the one meant has held the canary playlist
/// and suspended sending already (§9.13 P4b-2 item 3); one refused before
/// it was sent leaves a playlist the next check takes as it is (the dummy
/// in it, or the other name).
fn canary_step(env: &dyn Env, link: &mut LinkStore, journal: &Journal, edit: MusicEdit, expected: Option<Expected>) -> Result<Option<Recorded>, String> {
    let expected = expected.ok_or("The sandbox folder is not in rbxport's read of Music.")?;
    let report = run(env, link, journal, &EditRequest::internal(edit, vec![expected], None, Purpose::Canary));
    Err(match report.verdict {
        Verdict::Sent { .. } => return Ok(report.applied),
        Verdict::Refused { reason } | Verdict::Stopped { reason, .. } | Verdict::Indeterminate { reason, .. } => format!("The check on the sandbox playlist failed: {reason}"),
        Verdict::Checked { not_sent, .. } => format!("The check was not sent: {not_sent}"),
        Verdict::NeedsConfirmation { text, .. } => text,
    })
}

// ---------------------------------------------------------------- the app

pub mod app {
    //! The link as the running app holds it, and the commands the window
    //! calls. One edit at a time (S11); never under `edit_gate` (§8a item 19).

    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use parking_lot::Mutex;
    use serde::Serialize;
    use tauri::State;

    use super::{run, EditRequest, EndOutcome, Env, Expectation, Identity, Journal, JournalLine, LinkStore, Mode, MusicVersion, Report, Suspension, BACKUP_WITHIN};
    use super::{Recorded, Refusal, Reread, SandboxProposal, Session};
    use crate::music_firewall::{CheckedChange, Desc};
    use crate::commands::blocking;
    use crate::error::{AppError, AppResult, ErrorKind};
    use crate::itunes_link::{node_id, parse_node_id, MusicSnapshot};
    use crate::music_shadow::{Music, RealMusic};
    use crate::state::AppState;

    /// The link store as loaded; None until the section is turned on.
    static LINK: Mutex<Option<(PathBuf, LinkStore)>> = Mutex::new(None);
    /// One edit at a time.
    static EDITING: Mutex<()> = Mutex::new(());
    static PAUSED: AtomicBool = AtomicBool::new(false);
    /// Sent edits the shrink detector expects to see (§9.13 item 5).
    static EXPECTED: Mutex<Vec<Expectation>> = Mutex::new(Vec::new());
    /// Whether the read after the link store was opened has been judged
    /// against its saved counts (§9.13 P4b-2 item 2).
    static BASELINED: AtomicBool = AtomicBool::new(false);
    /// Sent Appends whose entries are read again (§9.13 item 5).
    static REREADS: Mutex<Vec<Reread>> = Mutex::new(Vec::new());
    /// Edits Music confirmed that its library hasn't shown yet
    /// (`music_pending`). Taken alone: nothing else is locked under it.
    static PENDING: Mutex<Vec<crate::music_pending::Awaited>> = Mutex::new(Vec::new());
    /// Bumped whenever PENDING changes, so the view drawn from it is made
    /// again only then.
    static EPOCH: AtomicU64 = AtomicU64::new(0);

    /// Changes PENDING, a leaf: nothing is locked while it is held.
    fn with_pending<T>(change: impl FnOnce(&mut Vec<crate::music_pending::Awaited>) -> T) -> T {
        let mut pending = PENDING.lock();
        // Nothing waiting is the common case: no copy to compare against.
        let before = (!pending.is_empty()).then(|| pending.clone());
        let out = change(&mut pending);
        if before.map_or(!pending.is_empty(), |before| *pending != before) {
            EPOCH.fetch_add(1, Ordering::SeqCst);
        }
        out
    }

    /// Edits Music confirmed that its library still didn't show after
    /// [`crate::music_pending::WAIT_FOR`]: for the window's warning, with
    /// Reload, for a few minutes. A leaf.
    static LATE: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());
    const LATE_SHOWN: Duration = Duration::from_secs(10 * 60);

    /// [`crate::music_pending::settle`], keeping what was late.
    fn settle_pending(pending: &mut Vec<crate::music_pending::Awaited>, read: Option<&MusicSnapshot>) {
        let now = Instant::now();
        let late = crate::music_pending::settle(pending, read, now);
        if !late.is_empty() {
            LATE.lock().extend(late.into_iter().map(|label| (label, now)));
        }
    }

    fn late_now() -> Vec<String> {
        let mut late = LATE.lock();
        late.retain(|(_, at)| at.elapsed() < LATE_SHOWN);
        late.iter().map(|(label, _)| label.clone()).collect()
    }

    /// The window's OK on the late warning.
    #[tauri::command]
    pub async fn itunes_clear_late(state: State<'_, Arc<AppState>>) -> AppResult<LinkDto> {
        LATE.lock().clear();
        let dir = dir(&state);
        let link = LINK.lock();
        let (at, store) = link.as_ref().filter(|(at, _)| *at == dir).ok_or_else(not_open)?;
        Ok(dto(at, store))
    }

    /// What Music confirmed that its library hasn't shown, laid on `raw`
    /// to tell what is late, and its epoch. What a hold or the suspension
    /// stands against, what another Music confirmed, and what waited too
    /// long are let go first. Never called holding LINK or SNAPSHOT.
    pub(crate) fn overlay(raw: Option<&MusicSnapshot>) -> (u64, Vec<crate::music_pending::Awaited>) {
        // Nothing waiting, the common case: no locks taken, no Music asked.
        if PENDING.lock().is_empty() {
            return (EPOCH.load(Ordering::SeqCst), Vec::new());
        }
        let music = crate::music_sender::music_process();
        let (held, suspended): (std::collections::HashSet<u64>, bool) =
            LINK.lock().as_ref().map(|(_, store)| (store.holds.iter().map(|h| h.id).collect(), store.suspended.is_some())).unwrap_or_default();
        with_pending(|pending| {
            crate::music_pending::prune(pending, &|id| held.contains(&id), suspended, music);
            settle_pending(pending, raw);
        });
        let pending = PENDING.lock();
        (EPOCH.load(Ordering::SeqCst), pending.clone())
    }

    /// Lets go of everything waiting: the section is off, and it holds paths.
    pub(crate) fn forget_pending() {
        with_pending(Vec::clear);
        LATE.lock().clear();
    }

    /// The late warning comes on time even when Music's library never
    /// changes (nothing else would make the window ask): once what waits
    /// expires, the window is told to draw again. One timer at a time.
    fn warn_when_late<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
        static TIMING: AtomicBool = AtomicBool::new(false);
        if TIMING.swap(true, Ordering::SeqCst) {
            return;
        }
        let app = app.clone();
        std::thread::spawn(move || loop {
            let next = PENDING.lock().iter().map(|a| a.at + crate::music_pending::WAIT_FOR).min();
            let Some(next) = next else {
                TIMING.store(false, Ordering::SeqCst);
                // One added just now, while this was stopping, still gets its timer.
                if PENDING.lock().is_empty() || TIMING.swap(true, Ordering::SeqCst) {
                    return;
                }
                continue;
            };
            std::thread::sleep(next.saturating_duration_since(Instant::now()) + Duration::from_millis(200));
            crate::itunes_link::view_changed(&app);
        });
    }
    /// A read for a delete that waits for Music's library is running
    /// (macOS 11, 12, where Music sends no notice).
    static CATCHING_UP: AtomicBool = AtomicBool::new(false);
    /// The re-read worker is running.
    static REREADING: AtomicBool = AtomicBool::new(false);

    /// Stop was pressed during the edit running now.
    static STOP: AtomicBool = AtomicBool::new(false);
    /// What the window is told as a long edit's events are sent.
    const PROGRESS_EVENT: &str = "itunes-progress";
    /// S7 for this run of the app: its Matched Music backup, if any.
    static BACKUPS: Session = Session::new();
    /// A background backup is running (§9.11 phase 2).
    static BACKGROUND: AtomicBool = AtomicBool::new(false);
    /// How long the background backup waits before its one retry, after
    /// Music changed during the first.
    const RETRY: Duration = Duration::from_secs(60);

    /// S7's backup step, for an edit or in the background. A background
    /// backup reads the library behind `BACKGROUND_READ`, so background loads
    /// go one at a time; an edit's own backup never waits on it.
    fn ensure_backup(backups: &std::path::Path, within: Duration, identity: &Identity, background: bool) -> Result<Duration, Refusal> {
        let read = |detail: crate::itunes_link::Detail| {
            let _one = background.then(|| crate::itunes_link::BACKGROUND_READ.lock());
            crate::itunes_link::read_export(detail)
        };
        BACKUPS.ensure(within, std::path::Path::new(&identity.library_url), &|needed| {
            let sources = crate::music_backup::Sources {
                read: &read,
                bundle: crate::itunes_link::library_bundle(),
                wait: &std::thread::sleep,
                pin: false,
            };
            crate::music_backup::take_waiting(backups, &sources, crate::music_backup::WAIT, needed)
        })
    }

    /// Back Up Now: a pinned set, which also counts for S7.
    #[tauri::command]
    pub async fn itunes_backup(state: State<'_, Arc<AppState>>) -> AppResult<crate::music_backup::MusicBackupDto> {
        let destination = crate::music_backup::root(&state.backup_destination());
        blocking("itunes_backup", move || {
            let taken = crate::music_backup::take(&destination)?;
            BACKUPS.record(&taken);
            Ok(crate::music_backup::dto(&taken))
        })
        .await
    }

    /// Whether Music editing (shadow mode) is on.
    pub(crate) fn editing() -> bool {
        LINK.lock().as_ref().is_some_and(|(_, store)| store.mode == Mode::Shadow)
    }

    /// The recorded library, while the link is open in shadow mode.
    fn editing_identity() -> Option<Identity> {
        LINK.lock().as_ref().filter(|(_, store)| store.mode == Mode::Shadow).and_then(|(_, store)| store.identity.clone())
    }

    /// Runs `job` on its own thread unless one marked by `flag` still runs.
    /// The flag is cleared however the job ends, a panic included.
    pub(super) fn once(flag: &'static AtomicBool, job: impl FnOnce() + Send + 'static) -> Option<std::thread::JoinHandle<()>> {
        struct Clear(&'static AtomicBool);
        impl Drop for Clear {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        if flag.swap(true, Ordering::SeqCst) {
            return None;
        }
        Some(std::thread::spawn(move || {
            let _clear = Clear(flag);
            job();
        }))
    }

    /// What turning editing on starts in the background: S7's backup, the
    /// drop file index, and a warm-up of Music's Apple Event path.
    fn editing_started(backups: PathBuf) {
        start_background_backup(backups);
        crate::itunes_link::prebuild();
        once(&WARMING, warm_up);
    }

    static WARMING: AtomicBool = AtomicBool::new(false);

    /// The reads an edit's first checks and a Create's read-back make, made
    /// once in the background, so the first edit after launch doesn't pay
    /// for Music's cold start (it took about 1 s, later ones 0.2 s). Reads
    /// only, through the firewall; Music is never opened for it.
    fn warm_up() {
        let began = Instant::now();
        let warmed = crate::music_shadow::read_facts(&RealMusic, &[], &[], &super::Known::default())
            .and_then(|(facts, _)| crate::music_shadow::read_pids(&RealMusic, &facts));
        match warmed {
            Ok(pids) => tracing::info!(target: "music_speed", ms = rbl_core::time::millis(began.elapsed()), playlists = pids.len(), "Music's Apple Event path warmed"),
            Err(e) => tracing::info!(target: "music_speed", "Music's Apple Event path not warmed: {}", e.message),
        }
    }

    /// Takes S7's backup in the background once editing is on, so the first
    /// edit need not wait for it (§9.11 phase 2). An edit that comes while it
    /// runs waits for it. If Music changed during it, it tries once more a
    /// minute later, holding nothing meanwhile; any other failure is only
    /// logged, and the next edit backs up itself.
    fn start_background_backup(backups: PathBuf) {
        let attempt = move || {
            let identity = editing_identity()?;
            let outcome = ensure_backup(&backups, BACKUP_WITHIN, &identity, true);
            if let Err(refusal) = &outcome {
                tracing::warn!(target: "music_link", "the background Music backup did not pass: {}", refusal.message());
            }
            Some(outcome)
        };
        once(&BACKGROUND, move || {
            if let Some(Err(Refusal::Changed)) = attempt() {
                std::thread::sleep(RETRY);
                if crate::itunes_link::watching() {
                    attempt();
                }
            }
        });
    }

    fn dir(state: &AppState) -> PathBuf {
        state.backup_dir().join("music-link")
    }

    /// What the window shows of the link.
    #[derive(Debug, Clone, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct LinkDto {
        pub mode: Mode,
        /// Node ids, as the tree names them.
        pub ticks: Vec<String>,
        /// Settings › iTunes › *Delete playlists and folders*.
        pub send_deletes: bool,
        pub holds: Vec<HoldDto>,
        pub suspended: Option<Suspension>,
        pub paused: bool,
        pub journal: String,
        /// Edits Music confirmed that its library hasn't shown yet, for
        /// the iTunes bar.
        pub pending: Vec<PendingDto>,
        /// Edits its library still didn't show after 2 minutes: the bar
        /// warns, with Reload.
        pub late: Vec<String>,
    }

    /// One edit waiting for Music's library, by node id (`music_pending`).
    #[derive(Debug, Clone, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct PendingDto {
        pub id: String,
        pub label: String,
    }

    fn pending_dto(a: &crate::music_pending::Awaited) -> PendingDto {
        PendingDto { id: node_id(a.object), label: a.label.clone() }
    }

    /// A hold, by node id.
    #[derive(Debug, Clone, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct HoldDto {
        pub id: String,
        pub name: String,
        pub reason: String,
        pub at: String,
        /// A shrink hold, cleared by *That Was Me* for it alone.
        pub shrink: bool,
    }

    fn dto(dir: &std::path::Path, store: &LinkStore) -> LinkDto {
        LinkDto {
            mode: store.mode,
            ticks: store.ticks.iter().map(|id| node_id(*id)).collect(),
            send_deletes: store.send_deletes,
            holds: store.holds.iter().map(|h| HoldDto { id: node_id(h.id), name: h.name.clone(), reason: h.reason.clone(), at: h.at.clone(), shrink: h.shrank_from.is_some() }).collect(),
            suspended: store.suspended.clone(),
            paused: PAUSED.load(Ordering::SeqCst),
            journal: Journal::at(dir).path().to_string_lossy().into_owned(),
            // Only listed: LINK is held here, so nothing is settled or
            // pruned (that takes LINK, or is judged against a read).
            pending: PENDING.lock().iter().filter(|a| a.live(Instant::now())).map(pending_dto).collect(),
            late: late_now(),
        }
    }

    fn parse_ticks(ticks: &[String]) -> Vec<u64> {
        ticks.iter().filter_map(|t| parse_node_id(t)).collect()
    }

    /// The playlists held after a shrink alert: a sync asks about each
    /// before it writes one to a stick (`music-to-usb.md` §6). Empty while
    /// the link is not open.
    pub(crate) fn shrink_held() -> std::collections::HashSet<u64> {
        LINK.lock().as_ref().map(|(_, store)| store.holds.iter().filter(|h| h.shrank_from.is_some()).map(|h| h.id).collect()).unwrap_or_default()
    }

    /// The ticked set, for a read of Music that has just been taken: the
    /// shrink detector's input. Empty while the link is not open.
    pub(crate) fn ticked(snapshot: &MusicSnapshot) -> std::collections::HashSet<u64> {
        LINK.lock().as_ref().map(|(_, store)| store.ticked(snapshot)).unwrap_or_default()
    }

    /// Judges a new read of Music with [`super::judge_read`] and saves what
    /// changed: against the read before it, or, first after the link store
    /// was opened (or the section turned back on), against the saved counts.
    /// Called in the order the reads were kept, under `itunes_link`'s
    /// JUDGING, and never holding SNAPSHOT.
    pub(crate) fn observe(before: Option<&MusicSnapshot>, after: &MusicSnapshot) {
        with_pending(|pending| settle_pending(pending, Some(after)));
        let mut link = LINK.lock();
        let Some((dir, store)) = link.as_mut() else { return };
        let first = !BASELINED.swap(true, Ordering::SeqCst);
        let before = match (before, first) {
            (_, true) => None,
            (Some(before), false) => Some(before),
            // Judged already since the store was opened (`judge_latest`
            // came after a read that was).
            (None, false) => return,
        };
        let (raised, changed) = super::judge_read(store, &mut EXPECTED.lock(), before, after, Instant::now());
        for alert in &raised {
            tracing::warn!(target: "music_link", playlist = alert.name, before = alert.before, after = ?alert.after, sent_edit = alert.sent_edit, "a ticked playlist shrank in Music");
        }
        if changed {
            if let Err(e) = store.save(dir) {
                tracing::error!(target: "music_link", "the shrink detector's holds or counts could not be saved: {}", e.full_message());
            }
        }
    }

    /// The next read is judged against the saved counts: the store was just
    /// opened, or the section turned back on after Music went unread.
    pub(crate) fn rebaseline() {
        BASELINED.store(false, Ordering::SeqCst);
    }

    /// Opens the link store when the section is turned on, creating it from
    /// the window's old ticks the first time only (§9.2).
    #[tauri::command]
    pub async fn itunes_link_open<R: tauri::Runtime>(app: tauri::AppHandle<R>, state: State<'_, Arc<AppState>>, legacy_ticks: Vec<String>) -> AppResult<LinkDto> {
        let dir = dir(&state);
        let backups = crate::music_backup::root(&state.backup_destination());
        blocking("itunes_link_open", move || {
            let mut link = LINK.lock();
            if let Some((at, store)) = link.as_ref().filter(|(at, _)| *at == dir) {
                return Ok(dto(at, store));
            }
            let mut store = if let Some(store) = LinkStore::load(&dir)? {
                store
            } else {
                let store = LinkStore { ticks: parse_ticks(&legacy_ticks), sends_ticked: true, ..LinkStore::default() };
                store.save(&dir)?;
                store
            };
            if store.move_to_one_switch() {
                store.save(&dir)?;
            }
            // Held in memory even if this save fails: the journal holds them
            // again at the next start.
            if suspend_at_start(&mut store, &Journal::at(&dir)) {
                if let Err(e) = store.save(&dir) {
                    tracing::error!(target: "music_link", "holds found at start could not be saved: {}", e.full_message());
                }
            }
            // A read already taken is judged against the saved counts now;
            // otherwise the first read is.
            rebaseline();
            *link = Some((dir.clone(), store));
            drop(link);
            crate::itunes_link::judge_latest();
            let out = current()?;
            // A Settings window opened before the link can show its switch now.
            let _ = tauri::Emitter::emit(&app, "itunes:link", ());
            let editing = LINK.lock().as_ref().is_some_and(|(_, store)| store.mode == Mode::Shadow);
            if editing {
                editing_started(backups);
            }
            Ok(out)
        })
        .await
    }

    /// An unfinished sending edit in the journal holds what it touched and
    /// suspends sending; an unreadable journal suspends sending (§9.13
    /// item 4). Whether the store changed.
    pub(super) fn suspend_at_start(store: &mut LinkStore, journal: &Journal) -> bool {
        let before = store.clone();
        match journal.state() {
            Ok(state) => {
                // A version a hard-rule trip took off stays off, saved or not.
                store.passed.0.retain(|v| !state.versions_off.contains(v));
                store.reorder_passed.retain(|v| !state.reorder_off.contains(v));
                for edit in state.unchecked {
                    tracing::warn!(target: "music_link", request = edit.request, cut_off = edit.cut_off, "an edit was not checked in Music; its playlists are held");
                    let reason = if edit.cut_off { "An edit was cut off before it finished." } else { "An edit's outcome in Music was not the one meant: see the log." };
                    let names: std::collections::HashMap<u64, String> = edit.touched.iter().cloned().collect();
                    store.hold(edit.touched.iter().map(|(id, _)| *id), |id| names.get(&id).cloned().unwrap_or_else(|| crate::itunes_link::hex(id)), reason);
                }
            }
            Err(e) => {
                tracing::warn!(target: "music_link", "the Music journal could not be read: {}", e.message);
                store.hold([], crate::itunes_link::hex, &format!("rbxport's Music journal can't be read: {}", e.full_message()));
            }
        }
        *store != before
    }

    /// Takes in what an edit changed (`before` → `after`) at once, and keeps
    /// it in memory even if it cannot be saved: a hold must hold for this
    /// session whatever the disk does (the journal holds it at the next).
    /// With `save`, it is saved even when nothing new came in, so a save
    /// that failed earlier in the edit is tried again and reported.
    fn merge_kept(before: &LinkStore, after: &LinkStore, save: bool) -> AppResult<()> {
        let mut link = LINK.lock();
        let (dir, store) = link.as_mut().ok_or_else(not_open)?;
        let held = store.clone();
        store.merge_edit(before, after);
        if save || *store != held { store.save(dir) } else { Ok(()) }
    }

    fn with_store<T>(f: impl FnOnce(&std::path::Path, &mut LinkStore) -> AppResult<T>) -> AppResult<T> {
        let mut link = LINK.lock();
        let (dir, store) = link.as_mut().ok_or_else(not_open)?;
        let mut changed = store.clone();
        let out = f(dir, &mut changed)?;
        if changed != *store {
            changed.save(dir)?;
            *store = changed;
        }
        Ok(out)
    }

    #[tauri::command]
    pub async fn itunes_set_ticks(ticks: Vec<String>) -> AppResult<LinkDto> {
        blocking("itunes_set_ticks", move || {
            with_store(|dir, store| {
                store.ticks = parse_ticks(&ticks);
                Ok(dto(dir, store))
            })
        })
        .await
    }

    /// Settings › iTunes › *Send edits to Music*: read-only, or editing that
    /// sends to everything ticked. Choosing it records which library is
    /// open, so an edit can never go to another one (§8a item 1). The main
    /// window is told (`itunes:link`), as Settings may be a window of its own.
    #[tauri::command]
    pub async fn itunes_set_mode<R: tauri::Runtime>(app: tauri::AppHandle<R>, state: State<'_, Arc<AppState>>, mode: Mode) -> AppResult<LinkDto> {
        let backups = crate::music_backup::root(&state.backup_destination());
        blocking("itunes_set_mode", move || {
            let identity = match mode {
                Mode::Shadow => Some(identity()?),
                Mode::ReadOnly => None,
            };
            let out = with_store(|dir, store| {
                store.set_mode(mode);
                if identity.is_some() {
                    store.identity = identity;
                }
                Ok(dto(dir, store))
            })?;
            let _ = tauri::Emitter::emit(&app, "itunes:link", ());
            // After `LINK` is released: the backup reads it.
            if mode == Mode::Shadow {
                editing_started(backups);
            }
            Ok(out)
        })
        .await
    }

    /// Settings › iTunes › *Delete playlists and folders* (§9.13c). Every
    /// window is told (`itunes:link`).
    #[tauri::command]
    pub async fn itunes_set_deletes<R: tauri::Runtime>(app: tauri::AppHandle<R>, on: bool) -> AppResult<LinkDto> {
        blocking("itunes_set_deletes", move || {
            let out = with_store(|dir, store| {
                store.set_deletes(on)?;
                Ok(dto(dir, store))
            })?;
            let _ = tauri::Emitter::emit(&app, "itunes:link", ());
            Ok(out)
        })
        .await
    }

    /// The link as it is now, without changing it.
    fn current() -> AppResult<LinkDto> {
        LINK.lock().as_ref().map(|(dir, store)| dto(dir, store)).ok_or_else(not_open)
    }

    fn not_open() -> AppError {
        AppError::new(ErrorKind::NotFound, "Turn the iTunes section on first.")
    }

    /// The link's state after a read of Music: alerts may have changed.
    #[tauri::command]
    pub fn itunes_link_state() -> AppResult<LinkDto> {
        current()
    }

    /// Stop: the running edit ends cleanly before its next event.
    #[tauri::command]
    pub fn itunes_stop() {
        STOP.store(true, Ordering::SeqCst);
    }

    /// I've Checked It in Music: clears every hold and the suspension, and
    /// closes edits that were cut off, so they do not hold again at the
    /// next start. Refused while the journal can't be read.
    #[tauri::command]
    pub async fn itunes_clear_holds() -> AppResult<LinkDto> {
        blocking("itunes_clear_holds", move || {
            let _one = EDITING.try_lock().ok_or_else(|| AppError::new(ErrorKind::Conflict, "An iTunes edit is still running."))?;
            with_store(|dir, store| {
                clear_holds(&Journal::at(dir), store)?;
                Ok(dto(dir, store))
            })
        })
        .await
    }

    /// I've Checked It, on the store and the journal: edits cut off get
    /// their end line, then a `checked` line, then the holds and the
    /// suspension go. Nothing changes while the journal can't be read.
    pub(super) fn clear_holds(journal: &Journal, store: &mut LinkStore) -> AppResult<()> {
        let open = journal.unfinished_sends().map_err(|e| {
            AppError::new(ErrorKind::Conflict, "rbxport's Music journal can't be read, so sending stays off. Move it aside in Finder (Show Log), then try again.")
                .with_detail(e.full_message())
        })?;
        for (request, _) in open {
            let end = JournalLine::End { request, outcome: EndOutcome::CutOff, ended_at: rbl_core::time::now(), ms: 0, reads: 0, version_off: None, reorder_off: None };
            journal.write(&end)?;
        }
        journal.write(&JournalLine::Checked { at: rbl_core::time::now() })?;
        // The person has looked at them: no re-read raises them again.
        REREADS.lock().retain(|r| store.hold_on(r.playlist).is_none_or(|h| h.shrank_from.is_some()));
        // Shrink holds have their own *That Was Me*: this button is for what
        // an edit rbxport sent left (P4b-2b).
        store.holds.retain(|h| h.shrank_from.is_some());
        store.suspended = None;
        Ok(())
    }

    /// *That Was Me* for one playlist's shrink hold (P4b-2b).
    #[tauri::command]
    pub async fn itunes_clear_shrink(id: String) -> AppResult<LinkDto> {
        blocking("itunes_clear_shrink", move || {
            let id = parse_node_id(&id).ok_or_else(|| AppError::new(ErrorKind::Malformed, "That is not a Music playlist."))?;
            with_store(|dir, store| {
                if !store.clear_shrink(id) {
                    return Err(AppError::new(ErrorKind::Conflict, "That playlist has no hold That Was Me clears."));
                }
                tracing::info!(target: "music_link", playlist = crate::itunes_link::hex(id), "That Was Me: a shrink hold cleared by the person");
                Ok(dto(dir, store))
            })
        })
        .await
    }

    #[tauri::command]
    pub fn itunes_pause(on: bool) -> AppResult<LinkDto> {
        PAUSED.store(on, Ordering::SeqCst);
        current()
    }

    fn identity() -> AppResult<Identity> {
        let source = crate::music_shadow::read_library_identity(&RealMusic).map_err(|e| {
            AppError::new(e.kind, format!("rbxport could not ask Music which library is open: {}", e.message)).with_detail(e.detail.unwrap_or_default())
        })?;
        // Both halves must be known: an unread bundle path would let any
        // library pass that half of the check.
        let library_url = crate::itunes_link::library_bundle()
            .map(|p| p.to_string_lossy().into_owned())
            .ok_or_else(|| AppError::new(ErrorKind::NotFound, "rbxport could not tell where Music keeps its library."))?;
        Ok(Identity { source, library_url })
    }

    /// The macOS build, read once: it cannot change without a restart.
    fn os_build() -> Option<String> {
        static BUILD: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
        BUILD
            .get_or_init(|| {
                let out = std::process::Command::new("/usr/sbin/sysctl").args(["-n", "kern.osversion"]).output().ok()?;
                out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
            })
            .clone()
    }

    /// Music's version, read once per Music process: it cannot change
    /// without a relaunch.
    fn music_version() -> Option<String> {
        static VERSION: Mutex<Option<(crate::music_firewall::MusicProcess, String)>> = Mutex::new(None);
        let process = crate::music_sender::music_process()?;
        let mut held = VERSION.lock();
        if let Some((_, version)) = held.as_ref().filter(|(at, _)| *at == process) {
            return Some(version.clone());
        }
        let version = crate::music_sender::music_version()?;
        *held = Some((process, version.clone()));
        Some(version)
    }

    struct RealEnv<R: tauri::Runtime> {
        /// Read again by [`Env::refresh`].
        snapshot: Mutex<Arc<MusicSnapshot>>,
        backups: PathBuf,
        /// The store as the edit copied it, to merge what it saves into.
        before: LinkStore,
        app: tauri::AppHandle<R>,
    }

    impl<R: tauri::Runtime> RealEnv<R> {
        /// The app for one run (an edit, an undo, the canary): the store
        /// copied out, so a slow run never holds it; what the run changed is
        /// merged back field by field with [`merge_kept`] (§9.13 item 8).
        /// Called holding `EDITING`.
        fn open(app: &tauri::AppHandle<R>, backups: PathBuf) -> AppResult<(Self, LinkStore, Journal)> {
            STOP.store(false, Ordering::SeqCst);
            let snapshot = crate::itunes_link::snapshot()?;
            let (dir, before) = LINK.lock().clone().ok_or_else(not_open)?;
            let store = before.clone();
            Ok((Self { snapshot: Mutex::new(snapshot), backups, before, app: app.clone() }, store, Journal::at(&dir)))
        }
    }

    /// One long edit's progress, for the window's Stop.
    #[derive(Debug, Clone, Serialize)]
    struct ProgressDto {
        done: usize,
        total: usize,
    }

    impl<R: tauri::Runtime> Env for RealEnv<R> {
        fn music(&self) -> &dyn Music {
            &RealMusic
        }

        fn snapshot(&self) -> Arc<MusicSnapshot> {
            Arc::clone(&self.snapshot.lock())
        }

        fn pending(&self) -> Vec<crate::music_pending::Awaited> {
            overlay(Some(&self.snapshot())).1
        }

        fn refresh(&self) -> Result<(), String> {
            crate::itunes_link::refresh_now(&self.app).map_err(|e| e.full_message())?;
            *self.snapshot.lock() = crate::itunes_link::snapshot().map_err(|e| e.full_message())?;
            Ok(())
        }

        fn wait(&self, how_long: Duration) {
            std::thread::sleep(how_long);
        }

        fn gate(&self, recorded: Option<&Identity>) -> Result<(), String> {
            let recorded = recorded.ok_or("No library was recorded when editing was turned on.")?;
            let open = identity().map_err(|e| e.message)?;
            if open != *recorded {
                return Err("A different Music library is open than when editing was turned on.".into());
            }
            Ok(())
        }

        fn backup(&self, within: Duration, identity: &Identity) -> Result<Duration, String> {
            ensure_backup(&self.backups, within, identity, false).map_err(|r| r.message())
        }

        fn paused(&self) -> bool {
            PAUSED.load(Ordering::SeqCst)
        }

        fn now(&self) -> Instant {
            Instant::now()
        }

        fn version(&self) -> Option<MusicVersion> {
            Some(MusicVersion { music: music_version()?, os: os_build()? })
        }

        fn send(&self, change: &CheckedChange<'_>) -> AppResult<Desc> {
            crate::music_sender::send_change(change)
        }

        fn stop_requested(&self) -> bool {
            STOP.load(Ordering::SeqCst)
        }

        fn persist(&self, link: &LinkStore) -> Result<(), String> {
            merge_kept(&self.before, link, false).map_err(|e| e.full_message())
        }

        fn sent(&self, done: usize, total: usize, expect: Option<Expectation>) {
            use tauri::Emitter as _;
            crate::itunes_link::sent_just_now();
            if let Some(expect) = expect {
                super::expect(&mut EXPECTED.lock(), expect);
            }
            if let Err(e) = self.app.emit(PROGRESS_EVENT, ProgressDto { done, total }) {
                tracing::warn!(target: "music_link", "progress could not be shown: {e}");
            }
        }

        fn newest_backup(&self) -> Option<String> {
            let (path, _) = crate::music_backup::latest(&self.backups)?;
            Some(path.to_string_lossy().into_owned())
        }
    }

    /// Show Log: the journal, revealed in Finder.
    #[tauri::command]
    pub async fn itunes_show_log<R: tauri::Runtime>(app: tauri::AppHandle<R>) -> AppResult<()> {
        use tauri_plugin_opener::OpenerExt as _;
        let dir = LINK.lock().as_ref().map(|(dir, _)| dir.clone()).ok_or_else(not_open)?;
        let journal = Journal::at(&dir);
        let path = if journal.path().exists() { journal.path().to_path_buf() } else { dir };
        app.opener()
            .reveal_item_in_dir(&path)
            .map_err(|e| AppError::new(ErrorKind::NotFound, "The iTunes edit log could not be shown.").with_detail(e.to_string()))
    }

    fn busy() -> AppError {
        AppError::new(ErrorKind::Conflict, "Another iTunes edit is still running.")
    }

    /// What Edit › Undo calls an edit, by the names as Music confirmed them.
    fn label_now(recorded: &Recorded) -> String {
        let confirmed = crate::itunes_link::confirmed();
        let view = confirmed.as_ref().map(|(_, c, _)| c.view());
        recorded.label(&|id: u64| view.map_or_else(|| crate::itunes_link::hex(id), |s| super::name_in(s, id)))
    }

    /// The app's side of one run: the store copied out, so a slow edit never
    /// holds it, and what it changed merged back field by field (§9.13
    /// item 8); then the re-reads of what it sent, and what the window draws
    /// as waiting for Music's library. Called holding `EDITING`.
    fn run_one<R: tauri::Runtime>(app: &tauri::AppHandle<R>, backups: PathBuf, request: &EditRequest) -> AppResult<Report> {
        let (env, mut store, journal) = RealEnv::open(app, backups)?;
        let mut report = run(&env, &mut store, &journal, request);
        // The window hears what was sent whether or not the settings save.
        if let Err(e) = merge_kept(&env.before, &store, true) {
            tracing::error!(target: "music_link", "the link settings could not be saved after an edit: {}", e.full_message());
            report.checks.push(super::Check { name: "settings".into(), passed: false, detail: e.full_message(), ms: 0 });
        }
        // What Music confirmed of what the edit touched is let go, so the
        // next edit is checked against Music's library as it reads, when
        // it was wrong (Music didn't hold it: S5 refused what the window
        // showed, and that was the view, not an older drawing of it), or
        // when the edit ended in doubt.
        let refused_by_music = report.checks.iter().any(|c| !c.passed && c.name == "music state");
        let view_wrong = refused_by_music
            && crate::itunes_link::confirmed().is_some_and(|(_, view, _)| request.expected.iter().all(|e| super::Expected::of(view.view(), e.id()).as_ref() == Some(e)));
        if view_wrong || matches!(report.verdict, super::Verdict::Indeterminate { .. } | super::Verdict::Stopped { by_you: false, .. }) {
            with_pending(|pending| crate::music_pending::forget(pending, &request.edit.touched()));
            crate::itunes_link::view_changed(app);
        }
        if let Some(applied) = &report.applied {
            reread_later(app, applied);
            // Built before PENDING is locked, and the newest read taken only
            // after it is added: nothing is locked under PENDING, and a read
            // kept in between has either settled it or is the one taken.
            // What a Remove left is told from the state S5 checked; the files
            // of tracks the library read lacks, from the drop that added them.
            let awaited = crate::music_pending::Awaited::of(applied, label_now(applied), Instant::now());
            let missing = awaited.tracks_without_files(crate::itunes_link::latest().as_deref());
            let awaited = awaited.with_files(crate::itunes_link::files_for(&missing));
            // Not once the section is off: what it held is let go then.
            // What waited too long goes first, so nothing stale is joined.
            let awaited = awaited.in_process(env.music().process());
            if crate::itunes_link::watching() {
                with_pending(|pending| crate::music_pending::add(pending, awaited));
                warn_when_late(app);
            }
            // A slow edit Music's library already shows waits for nothing;
            // what waited too long goes too.
            let read = crate::itunes_link::latest();
            with_pending(|pending| settle_pending(pending, read.as_deref()));
            // The window draws what Music confirmed from the library it reads.
            crate::itunes_link::view_changed(app);
        }
        Ok(report)
    }

    /// One edit: checked and journalled, and sent where §9.13 allows it.
    /// What it sent goes on the Undo stack (§9.3).
    #[tauri::command]
    pub async fn itunes_edit<R: tauri::Runtime>(app: tauri::AppHandle<R>, state: State<'_, Arc<AppState>>, request: EditRequest) -> AppResult<Report> {
        let backups = crate::music_backup::root(&state.backup_destination());
        let state = Arc::clone(&state);
        blocking("itunes_edit", move || {
            let _one = EDITING.try_lock().ok_or_else(busy)?;
            // Never an undo or the canary from the window, whatever it sent.
            let request = EditRequest { purpose: super::Purpose::Window, ..request };
            // On what Music's library hasn't shown yet, it waits, at once:
            // the window's `expected` was drawn before the library showed it,
            // so a read now could only turn this into a refusal by S5. Where
            // Music sends no notice (macOS 11, 12), a read in the background
            // lets the window catch up.
            let waiting = crate::music_pending::refusal_for_edit(&PENDING.lock(), &request.edit, Instant::now());
            if let Some(why) = waiting {
                tracing::info!(target: "music_link", "an edit waits for Music's library: {why}");
                // One such read at a time, however often it is asked.
                if !crate::itunes_link::notifying() && !CATCHING_UP.swap(true, Ordering::SeqCst) {
                    let app = app.clone();
                    std::thread::spawn(move || {
                        // Cleared however the read ends, a panic included.
                        struct Done;
                        impl Drop for Done {
                            fn drop(&mut self) {
                                CATCHING_UP.store(false, Ordering::SeqCst);
                            }
                        }
                        let _done = Done;
                        if let Err(e) = crate::itunes_link::refresh_now(&app) {
                            tracing::warn!(target: "music_link", "Music's library could not be read for a waiting edit: {}", e.message);
                        }
                    });
                }
                return Err(AppError::new(ErrorKind::Conflict, why));
            }
            let report = run_one(&app, backups, &request)?;
            if let Some(applied) = report.applied.as_ref().filter(|a| super::on_undo(a)) {
                let label = label_now(applied);
                state.edit_history.lock().record_music(label, applied.clone());
                crate::commands::announce_history(&app, &state);
            }
            Ok(report)
        })
        .await
    }

    /// Edit › Undo or Redo of a Music entry (§9.3): its inverse sent through
    /// the same checks as any edit, never under `edit_gate`. A refusal keeps
    /// the entry when it may yet run, and drops it when Music no longer
    /// holds what it undoes; an inverse that stopped partway leaves what it
    /// did not reach on its stack. Answers the note for the window.
    /// What an Undo or Redo of a Music entry came to, short of an error.
    pub(crate) enum Stepped {
        /// Sent and checked: the note for the window.
        Done(String),
        /// Refused, and still the next step: why, for the window to offer
        /// Take Out.
        Kept(String),
        /// Not run: it needs `count` range moves, asked about first with
        /// `text`. Still the next step.
        Ask { count: u64, text: String },
    }

    pub(crate) fn step_music<R: tauri::Runtime>(
        app: &tauri::AppHandle<R>,
        state: &AppState,
        undo: bool,
        entry: &crate::state::MusicEntry,
        confirmed: Option<u64>,
    ) -> AppResult<Stepped> {
        let _one = EDITING.try_lock().ok_or_else(busy)?;
        let verb = if undo { "undo" } else { "redo" };
        // Another Undo or Redo may have run it while this one waited.
        if state.edit_history.lock().music_next(undo).is_none_or(|next| next.seq != entry.seq) {
            return Err(AppError::new(ErrorKind::Conflict, format!("Choose {} again: the history changed meanwhile.", if undo { "Undo" } else { "Redo" })));
        }
        // The inverse is built from Music's state as confirmed (b2): from
        // what Music read back, where its library hasn't shown it yet, and
        // otherwise from iTunesLibrary, read now unless the last read
        // already shows every change Music has announced. What it still
        // cannot build, Music no longer holds, unless the read shows the
        // state before the edit while it is recent (iTunesLibrary lags),
        // or no read was taken (the link not watching).
        // Not for a Redo of an undone Create: the library must stop listing
        // the playlist first, and only a read shows that.
        let object = crate::music_pending::object_of(&entry.record);
        let confirmed_here = !matches!(entry.record, Recorded::Deleted { .. }) && PENDING.lock().iter().any(|a| a.object == object);
        if !confirmed_here && !crate::itunes_link::read_is_current() {
            crate::itunes_link::refresh_now_unless_current(app)?;
        }
        // An edit Music's library still hasn't shown waits, with no Keep or
        // Take Out: the window shows it waiting.
        let raw = crate::itunes_link::latest();
        if let Some(why) = crate::music_pending::refusal_for_step(&PENDING.lock(), &entry.record, raw.as_deref(), Instant::now()) {
            return Err(AppError::new(ErrorKind::Conflict, why));
        }
        crate::itunes_link::snapshot()?;
        let (_, view, snapshot) = crate::itunes_link::confirmed().ok_or_else(|| AppError::new(ErrorKind::NotFound, "Music's library has not been read."))?;
        let ran = match entry.record.inverse(view.view()) {
            Ok(mut request) => {
                // The count the person agreed to when asked (a reorder's
                // moves); an S8 count the inverse confirms itself stays.
                if request.confirmed.is_none() {
                    request.confirmed = confirmed.map(|count| super::Confirmation { count });
                }
                Ok(run_one(app, crate::music_backup::root(&state.backup_destination()), &request)?)
            }
            Err(why) => Err(why),
        };
        let may_pass = !crate::itunes_link::watching() || (entry.at.elapsed() < super::EXPECT_FOR && entry.record.not_shown_yet(&snapshot));
        let ran = ran.as_ref().map_err(|why| super::Unbuilt { why, may_pass });
        let why = |why: String| format!("Can't {verb} {}: {why}", entry.label);
        match super::settle(&mut state.edit_history.lock(), undo, entry, ran) {
            Ok(note) => Ok(Stepped::Done(note)),
            Err(super::Unsettled::Kept(reason)) => Ok(Stepped::Kept(why(reason))),
            Err(super::Unsettled::Ask { count, text }) => Ok(Stepped::Ask { count, text }),
            Err(super::Unsettled::Gone(reason)) => Err(AppError::new(ErrorKind::Conflict, why(reason))),
        }
    }

    /// Reads an Append's entries again at 30 s and at the end of the shrink
    /// window, with a fresh read of Music's library for the shrink detector
    /// each time (§9.13 item 5, P4b-2 item 2). An undo's removal takes its
    /// entries out first. One worker serves every Append in the window.
    fn reread_later<R: tauri::Runtime>(app: &tauri::AppHandle<R>, applied: &Recorded) {
        let mut rereads = REREADS.lock();
        super::merge_reread(&mut rereads, applied, Instant::now());
        // Set and cleared under `REREADS`, so no re-read is left without a worker.
        if rereads.is_empty() || REREADING.swap(true, Ordering::SeqCst) {
            return;
        }
        let app = app.clone();
        std::thread::spawn(move || loop {
            let next = {
                let rereads = REREADS.lock();
                let Some(next) = rereads.iter().map(Reread::due).min() else {
                    REREADING.store(false, Ordering::SeqCst);
                    return;
                };
                next
            };
            // A few seconds at most, so an Append made meanwhile is not late.
            let wait = next.saturating_duration_since(Instant::now());
            std::thread::sleep(wait.min(Duration::from_secs(5)));
            if wait <= Duration::from_secs(5) {
                reread_pass(&app);
            }
        });
    }

    /// One forced re-read: Music's library, then the due Appends' entries
    /// ([`super::reread_due`]), not while an edit (an undo, say) runs.
    fn reread_pass<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
        if let Err(e) = crate::itunes_link::refresh_now(app) {
            tracing::warn!(target: "music_link", "Music's library could not be read again after an edit: {}", e.message);
        }
        let now = Instant::now();
        let due: Vec<Reread> = REREADS.lock().iter().filter(|r| r.due() <= now).cloned().collect();
        if due.is_empty() {
            return;
        }
        let holds = {
            let _one = EDITING.lock();
            let snapshot = crate::itunes_link::latest();
            let ticked = snapshot.as_deref().map(ticked).unwrap_or_default();
            let holds = super::reread_due(&due, &mut |playlist| super::read_entries(&RealMusic, ticked.clone(), playlist));
            let name = |id: u64| snapshot.as_deref().map_or_else(|| crate::itunes_link::hex(id), |s| super::name_in(s, id));
            if !holds.is_empty() {
                if let Err(e) = with_store(|_, store| {
                    for (playlist, reason) in &holds {
                        store.hold([*playlist], name, reason);
                    }
                    Ok(())
                }) {
                    tracing::error!(target: "music_link", "a hold could not be saved: {}", e.full_message());
                }
            }
            holds
        };
        let mut rereads = REREADS.lock();
        for reread in rereads.iter_mut().filter(|r| due.iter().any(|d| d.playlist == r.playlist && d.at == r.at && d.passes == r.passes)) {
            reread.passes += 1;
        }
        rereads.retain(|r| r.passes < super::REREAD_AT.len() && !holds.iter().any(|(p, _)| *p == r.playlist));
    }

    /// What the version check came to, for the window.
    #[derive(Debug, Clone, Serialize)]
    #[serde(tag = "kind", rename_all = "camelCase")]
    pub enum CanaryDto {
        /// The person must first confirm the sandbox.
        NeedsSetup { proposal: SandboxProposal },
        Passed { version: MusicVersion },
    }

    /// The version check (§9.13 (b)): asks for the sandbox first if none is
    /// set up, then runs on it.
    #[tauri::command]
    pub async fn itunes_canary<R: tauri::Runtime>(app: tauri::AppHandle<R>, state: State<'_, Arc<AppState>>) -> AppResult<CanaryDto> {
        let backups = crate::music_backup::root(&state.backup_destination());
        blocking("itunes_canary", move || {
            let _one = EDITING.try_lock().ok_or_else(busy)?;
            let (env, mut store, journal) = RealEnv::open(&app, backups)?;
            let failed = |why: String| AppError::new(ErrorKind::Conflict, why);
            if super::needs_sandbox(&store) {
                return super::propose_sandbox(&env).map(|proposal| CanaryDto::NeedsSetup { proposal }).map_err(failed);
            }
            let outcome = super::canary(&env, &mut store, &journal);
            merge_kept(&env.before, &store, true)?;
            outcome.map(|version| CanaryDto::Passed { version }).map_err(failed)
        })
        .await
    }

    /// The sandbox the person confirmed for the version check.
    #[tauri::command]
    pub async fn itunes_canary_setup<R: tauri::Runtime>(app: tauri::AppHandle<R>, state: State<'_, Arc<AppState>>, folder: String, track: String, second: String) -> AppResult<LinkDto> {
        let backups = crate::music_backup::root(&state.backup_destination());
        blocking("itunes_canary_setup", move || {
            let _one = EDITING.try_lock().ok_or_else(busy)?;
            let bad = || AppError::new(ErrorKind::Malformed, "That is not a persistent ID.");
            let parse = |hex: &str| crate::itunes_link::parse_hex(hex).ok_or_else(bad);
            let (folder, track, second) = (parse(&folder)?, parse(&track)?, parse(&second)?);
            let (env, mut store, _) = RealEnv::open(&app, backups)?;
            super::set_up_sandbox(&env, &mut store, folder, track, second).map_err(|why| AppError::new(ErrorKind::Conflict, why))?;
            merge_kept(&env.before, &store, true)?;
            current()
        })
        .await
    }
}

#[cfg(test)]
#[path = "music_link_tests.rs"]
mod tests;
