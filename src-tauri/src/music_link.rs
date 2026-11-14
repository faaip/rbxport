//! Edits to Music playlists (docs/plans/music-app-live-link.md §9, P4a).
//!
//! The window asks for one typed [`MusicEdit`] with the state it showed
//! ([`Expected`]); [`run`] takes it through every check in §9.2, in order,
//! and journals what it would send. In this build every edit runs in shadow
//! mode: it is planned, checked against the firewall and probed with reads,
//! and never sent. The app build has no code that can send a change
//! (the sender's change path is compiled into tests only), so that is not a promise of
//! this module but a fact of the binary.

use std::collections::{HashMap, HashSet, VecDeque};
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
use crate::music_firewall::{build, AppleEvent, Code, Facts};
use crate::music_shadow::{self, Ids, Known, LiveNode, Music, Outcome};

/// Apple Music subscription playlists: listed among a folder's children,
/// never written to.
const SUBSCRIPTION_PLAYLIST: Code = *b"cSuP";
/// The most events checked against one read of the facts.
pub const CHUNK: usize = 20;
/// Facts older than this end the chunk and are read again, well inside the
/// firewall's `MAX_FACT_AGE`.
pub const FRESH: Duration = Duration::from_secs(5);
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
    /// An empty folder only.
    DeleteFolder {
        #[serde(with = "hex_id")]
        id: u64,
    },
}

impl MusicEdit {
    /// What it acts on: the playlist or folder it changes, or the folder a
    /// new one goes in (None for the top level).
    fn target(&self) -> Option<u64> {
        match self {
            Self::Append { playlist, .. } | Self::Remove { playlist, .. } => Some(*playlist),
            Self::CreatePlaylist { parent, .. } | Self::CreateFolder { parent, .. } => *parent,
            Self::Rename { id, .. } | Self::Move { id, .. } | Self::DeletePlaylist { id } | Self::DeleteFolder { id } => Some(*id),
        }
    }

    /// Every playlist or folder whose facts the edit needs.
    fn touched(&self) -> Vec<u64> {
        match self {
            Self::Move { id, into } => vec![*id, *into],
            other => other.target().into_iter().collect(),
        }
    }

    fn tracks(&self) -> &[u64] {
        match self {
            Self::Append { tracks, .. } => tracks,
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

fn same_name(a: &str, b: &str) -> bool {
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
}

// ---------------------------------------------------------------- the link store

/// Whether rbxport may edit Music. `Send` does not exist in this build.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    #[default]
    ReadOnly,
    /// Edits are checked and journalled, never sent.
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

    /// Every ticked id and everything under a ticked folder, in `snapshot`:
    /// walked down from each tick, each id once, so a loop in Music's
    /// parents cannot loop here.
    #[must_use]
    pub fn ticked(&self, snapshot: &MusicSnapshot) -> HashSet<u64> {
        let children = children_by_parent(snapshot);
        let listed: HashSet<u64> = snapshot.playlists.iter().map(|p| p.id).collect();
        let mut out = HashSet::new();
        let mut stack: Vec<u64> = self.ticks.iter().copied().filter(|id| listed.contains(id)).collect();
        while let Some(id) = stack.pop() {
            if out.insert(id) {
                stack.extend(children.get(&Some(id)).into_iter().flatten().copied());
            }
        }
        out
    }

    fn remember(&mut self, request: &str) {
        self.requests.push_back(request.to_owned());
        while self.requests.len() > REMEMBERED_REQUESTS {
            self.requests.pop_front();
        }
    }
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
        /// Whether this edit sends events to Music. Only an edit that sends
        /// can leave a playlist indeterminate; in this build, never.
        sends: bool,
        at: String,
        what: String,
        edit: MusicEdit,
        expected: Vec<Expected>,
        /// The affected playlists as Music held them when checked.
        state: Vec<PlaylistState>,
        /// Every check run so far, failed ones too (step 2 in shadow).
        checks: Vec<Check>,
    },
    /// An edit refused before its events, after the version and library
    /// gate: what was checked, and why it stopped.
    Refused {
        request: String,
        at: String,
        what: String,
        checks: Vec<Check>,
        reason: String,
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
    },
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
    },
}

/// How an edit's events ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum EndOutcome {
    /// Every event was checked (shadow: and none sent).
    Completed,
    /// Stopped before event `at` (1-based), for `reason`.
    Refused { at: usize, reason: String },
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
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(AppError::new(ErrorKind::NotFound, "rbxport's Music journal could not be read.").with_detail(e.to_string())),
        };
        let mut open: Vec<(String, Vec<u64>)> = Vec::new();
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        for (at, raw) in lines.iter().enumerate() {
            let line = match serde_json::from_str::<JournalLine>(raw) {
                Ok(line) => line,
                // A torn line from a crash mid-write: only ever the one being
                // written, so the last, or one a later write ended.
                Err(_) if at + 1 == lines.len() || !raw.trim_end().ends_with('}') => continue,
                Err(e) => {
                    return Err(AppError::new(ErrorKind::Malformed, "rbxport's Music journal has a line it cannot read.")
                        .with_detail(format!("line {}: {e}", at + 1)));
                }
            };
            match line {
                JournalLine::Begin { request, sends: true, edit, .. } => open.push((request, edit.touched())),
                JournalLine::End { request, .. } => open.retain(|(r, _)| *r != request),
                _ => {}
            }
        }
        Ok(open)
    }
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
    /// The Music version and macOS build are the tested ones, and the open
    /// library is the one recorded (§9.2 step 2).
    fn gate(&self, identity: Option<&Identity>) -> Result<(), String>;
    /// A Matched Music backup of `identity`'s library from this session and
    /// within `within`, taking one if there is none. How long it waited for
    /// a backup already in progress.
    fn backup(&self, within: Duration, identity: &Identity) -> Result<Duration, String>;
    /// The kill switch (S10).
    fn paused(&self) -> bool;
    /// Whether a shrink alert holds this playlist read-only.
    fn shrink_locked(&self, playlist: u64) -> bool;
    /// The clock the chunking runs on.
    fn now(&self) -> Instant;
    /// Told how old the facts are as each event is checked: for tests.
    fn checked_at(&self, _age: Duration) {}
    /// The Apple Events sent so far, where they are counted.
    fn reads(&self) -> u64 {
        0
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
    /// Shadow: every event was checked; nothing was sent.
    Checked { sound: bool },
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
}

struct Run<'a> {
    report: Report,
    journal: &'a Journal,
    request: &'a str,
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
    fn gate(&self, identity: Option<&Identity>) -> Result<(), String> {
        self.env.gate(identity)
    }
    fn backup(&self, within: Duration, identity: &Identity) -> Result<Duration, String> {
        self.env.backup(within, identity)
    }
    fn paused(&self) -> bool {
        self.env.paused()
    }
    fn shrink_locked(&self, playlist: u64) -> bool {
        self.env.shrink_locked(playlist)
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

/// Takes one edit through §9.2's steps and journals it. Nothing is sent.
pub fn run(env: &dyn Env, link: &mut LinkStore, journal: &Journal, request: &EditRequest) -> Report {
    // Every Apple Event from here is counted. The gate's library identity
    // read goes to Music directly and is not.
    let counted = Counted { env, music: Counting { music: env.music(), reads: std::cell::Cell::new(0) } };
    let env: &dyn Env = &counted;
    let start = env.now();
    let snapshot = env.snapshot();
    let names: HashMap<u64, &MusicPlaylist> = snapshot.playlists.iter().map(|p| (p.id, p)).collect();
    let name = |id: u64| names.get(&id).map_or_else(|| hex(id), |p| format!("\"{}\"", p.name));
    let edit = &request.edit;
    let mut run = Run {
        report: Report {
            what: edit.describe(&name),
            verdict: Verdict::Checked { sound: false },
            checks: Vec::new(),
            events: Vec::new(),
            journal: journal.path().to_string_lossy().into_owned(),
        },
        journal,
        request: &request.request,
        env,
        last: start,
        journalled: false,
    };

    // 1. Mode, kill switch, a repeated request.
    if link.mode != Mode::Shadow {
        return run.refuse("mode", "Editing Music playlists is turned off. Choose it in Choose Playlists.");
    }
    if env.paused() {
        return run.refuse("pause", "The iTunes link is paused.");
    }
    if link.requests.iter().any(|r| *r == request.request) {
        return run.refuse("repeat", "This edit was already handled.");
    }
    run.pass("mode", "shadow: checked and logged, never sent");

    // 2. Version and library. In shadow a failure is reported and the
    // remaining checks still run, so the log shows everything.
    match env.gate(link.identity.as_ref()) {
        Ok(()) => run.pass("music", "tested Music version, and the linked library"),
        Err(reason) => run.fail("music", reason),
    }
    run.journalled = true;

    // 3. Target (S2), from rbxport's read; Music confirms it below.
    let ticked = link.ticked(&snapshot);
    if let Err(reason) = check_target(edit, &request.expected, &snapshot, &ticked) {
        return run.refuse("target", reason);
    }
    if env.music().process().is_none() {
        return run.refuse("target", "Open Music to edit its playlists.");
    }
    run.pass("target", "ticked, and a playlist or folder rbxport may edit");

    // 4. Shrink lock.
    if let Some(locked) = edit.touched().into_iter().find(|id| env.shrink_locked(*id)) {
        return run.refuse("shrink", format!("{} lost many tracks in Music recently. Check it, then choose That Was Me.", name(locked)));
    }

    // 5. S8, from what the window showed.
    let shown_total = match request.expected.first() {
        Some(Expected::Playlist { count, .. }) => *count,
        _ => 0,
    };
    let shown = s8_count(edit, shown_total);
    if let Some(needed) = needs_confirmation(edit, shown) {
        if request.confirmed.as_ref().is_none_or(|c| c.count != needed) {
            run.report.verdict = Verdict::NeedsConfirmation { count: needed, text: confirmation_text(edit, needed, &name) };
            return run.report;
        }
        run.pass("count", format!("{needed} confirmed"));
    }

    // 6. Backups (S7), of the library editing was turned on for.
    let backed = match link.identity.as_ref() {
        Some(identity) => env.backup(BACKUP_WITHIN, identity),
        None => Err("No library was recorded when editing was turned on.".into()),
    };
    match backed {
        Err(reason) => return run.refuse("backup", format!("No Music backup could be made, so nothing was changed: {reason}")),
        Ok(waited) if waited >= Duration::from_secs(1) => {
            run.pass("backup", format!("a verified Music backup (waited {} s for the one in progress)", waited.as_secs()));
        }
        Ok(_) => run.pass("backup", "a verified Music backup"),
    }

    // 7. Precondition (S5): Music's live state is what the window showed.
    let known = Known::from_playlists(&snapshot.playlists, ticked.clone());
    // The facts are as old as the start of the read behind them.
    let read_at = env.now();
    let (facts, ids) = match music_shadow::read_facts(env.music(), &edit.touched(), edit.tracks(), &known) {
        Ok(read) => read,
        Err(e) => return run.refuse("music state", e.full_message()),
    };
    if let Err(reason) = compare(env.music(), &facts, &ids, &request.expected) {
        return run.refuse("music state", format!("{reason}. The edit wasn't applied."));
    }
    if let MusicEdit::Append { tracks, .. } = edit {
        for track in tracks {
            let status = ids.tracks.get(track).ok_or("not found").and_then(|id| {
                music_shadow::read_cloud_status(env.music(), &facts, *id).map_err(|_| "unreadable")
            });
            match status {
                Ok(code) if SETTLED.contains(&code) => {}
                Ok(code) => return run.refuse("icloud", format!("Waiting for iCloud: a track is {} in iCloud.", crate::music_firewall::show(code))),
                Err(why) => return run.refuse("icloud", format!("A track's iCloud status is {why}.")),
            }
        }
    }
    run.pass("music state", "Music holds what rbxport showed");

    // 8. S8 again, on the fresh read.
    let live_total = edit.target().and_then(|pid| ids.playlists.get(&pid)).and_then(|id| facts.playlists.get(id)).map_or(0, |p| p.track_count);
    let live = s8_count(edit, live_total);
    if needs_confirmation(edit, live).is_some_and(|needed| request.confirmed.as_ref().is_none_or(|c| needed > c.count)) {
        return run.refuse("count", "More would change than you confirmed. Try again.");
    }

    // 9–11. Events, chunk by chunk, journalled.
    let steps = match steps(edit, &ids) {
        Ok(steps) => steps,
        Err(reason) => return run.refuse("music state", reason),
    };
    let state = edit
        .touched()
        .into_iter()
        .filter_map(|pid| {
            let p = names.get(&pid)?;
            Some(PlaylistState { id: pid, name: p.name.clone(), parent: p.parent, entries: ids.entries.get(&pid).map(|e| e.iter().map(|(_, t)| *t).collect()).unwrap_or_default() })
        })
        .collect();
    link.remember(&request.request);
    let begin = JournalLine::Begin {
        v: JOURNAL_VERSION,
        request: request.request.clone(),
        mode: link.mode,
        sends: false,
        checks: run.report.checks.clone(),
        at: rbl_core::time::now(),
        what: run.report.what.clone(),
        edit: edit.clone(),
        expected: request.expected.clone(),
        state,
    };
    if let Err(e) = run.journal.write(&begin) {
        return run.refuse("journal", e.full_message());
    }
    let outcome = events(env, &mut run, request, &known, &steps, (facts, ids, read_at));
    let end = JournalLine::End {
        request: request.request.clone(),
        outcome: outcome.clone(),
        ended_at: rbl_core::time::now(),
        ms: ms_since(env, start),
        reads: env.reads(),
    };
    // The end line says it all from here: no separate refusal line.
    run.journalled = false;
    if let Err(e) = run.journal.write(&end) {
        return run.refuse("journal", e.full_message());
    }
    if let EndOutcome::Refused { reason, .. } = outcome {
        return run.refuse("events", reason);
    }
    let sound = run.report.checks.iter().all(|c| c.passed) && run.report.events.iter().all(|e| e.check.is_ok() && e.outcome != EventOutcome::Mismatch);
    run.report.verdict = Verdict::Checked { sound };
    run.report
}

/// Statuses after which iCloud knows a track (S14).
const SETTLED: [Code; 4] = [*b"kPur", *b"kMat", *b"kUpl", *b"kSub"];


/// The kind each edit acts on, and the state it must carry, checked against
/// rbxport's own read before Music is asked anything.
fn check_target(edit: &MusicEdit, expected: &[Expected], snapshot: &MusicSnapshot, ticked: &HashSet<u64>) -> Result<(), String> {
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
        MusicEdit::Remove { .. } if count > 0 => Some(count),
        _ => None,
    }
}

fn confirmation_text(edit: &MusicEdit, n: u64, name: &dyn Fn(u64) -> String) -> String {
    let stay = match n {
        0 => "",
        1 => " The song stays in your library.",
        _ => " The songs stay in your library.",
    };
    match edit {
        MusicEdit::DeletePlaylist { id } => format!(
            "Delete the playlist {} ({})?{stay} The playlist is also removed from your iPhone and other devices.",
            name(*id),
            count(n, "song", "songs"),
        ),
        MusicEdit::DeleteFolder { id } => format!("Delete the empty folder {}? It is also removed from your iPhone and other devices.", name(*id)),
        MusicEdit::Remove { playlist, .. } => format!(
            "Remove {} from {}?{stay} The playlist also changes on your iPhone and other devices.",
            count(n, "song", "songs"),
            name(*playlist),
        ),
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

/// Whether a folder's (or the top level's) live children are the ones the
/// window showed, as [`listed`] counts them. An expected child Music has
/// nowhere is also left out: iTunesLibrary can keep listing a playlist
/// Music no longer has, and one deleted since does no harm.
///
/// Any other child that came, went or moved away still fails, so a Create
/// sent twice is still caught.
fn same_children(tree: &[LiveNode], parent: Option<u64>, expected: &[u64]) -> bool {
    let counted: HashSet<u64> = tree.iter().filter(|n| listed(n)).map(|n| n.pid).collect();
    let mut want: Vec<u64> = expected.iter().copied().filter(|pid| counted.contains(pid)).collect();
    let mut have: Vec<u64> = tree.iter().filter(|n| n.parent == parent && listed(n)).map(|n| n.pid).collect();
    want.sort_unstable();
    have.sort_unstable();
    want == have
}

/// Music's live state against what the window showed (S5).
fn compare(music: &dyn Music, facts: &Facts, ids: &Ids, expected: &[Expected]) -> Result<(), String> {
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
                    return Err("It changed in Music since you started".into());
                }
                let (live_name, live_parent) = named(*id)?;
                if !same_name(&live_name, name) || live_parent != *parent {
                    return Err("It was renamed or moved in Music since you started".into());
                }
            }
            Expected::Folder { id, name, parent, children } => {
                let (live_name, live_parent) = named(*id)?;
                if !same_name(&live_name, name) || live_parent != *parent {
                    return Err("It was renamed or moved in Music since you started".into());
                }
                let nodes = tree.as_deref().ok_or("Music's folders were not read")?;
                if !same_children(nodes, Some(*id), children) {
                    return Err("What it holds changed in Music since you started".into());
                }
            }
            Expected::Top { children } => {
                if tree.is_none() {
                    tree = Some(music_shadow::read_tree(music, facts).map_err(|e| e.full_message())?);
                }
                let nodes = tree.as_deref().unwrap_or(&[]);
                if !same_children(nodes, None, children) {
                    return Err("Music's top level changed since you started".into());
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
    Remove { entry: i64 },
    DeleteEmptyPlaylist,
    Make { class: Code, name: String, parent: Option<u64> },
    Rename { folder: bool, name: String },
    MoveInto { folder: u64 },
    DeleteEmptyFolder,
}

/// The events an edit is, in the order they would be sent. A removal goes
/// from the last entry backwards, so an edit stopped partway is the
/// playlist's tail and comes back in order.
fn steps(edit: &MusicEdit, ids: &Ids) -> Result<Vec<Step>, String> {
    let entries_of = |pid: u64| ids.entries.get(&pid).ok_or_else(|| "Music has no entries for it".to_owned());
    Ok(match edit {
        MusicEdit::Append { tracks, .. } => tracks.iter().map(|t| Step::Append { track: *t }).collect(),
        MusicEdit::Remove { playlist, entries } => {
            let live = entries_of(*playlist)?;
            let mut chosen: Vec<(u32, i64)> = Vec::with_capacity(entries.len());
            for entry in entries {
                match live.get(entry.position as usize) {
                    Some((id, track)) if *track == entry.track => chosen.push((entry.position, *id)),
                    _ => return Err("A track to remove is no longer where it was in Music".into()),
                }
            }
            chosen.sort_by_key(|c| std::cmp::Reverse(c.0));
            chosen.into_iter().map(|(_, entry)| Step::Remove { entry }).collect()
        }
        MusicEdit::DeletePlaylist { id } => {
            let live = entries_of(*id)?;
            live.iter().rev().map(|(entry, _)| Step::Remove { entry: *entry }).chain([Step::DeleteEmptyPlaylist]).collect()
        }
        MusicEdit::CreatePlaylist { parent, name } => vec![Step::Make { class: USER_PLAYLIST, name: name.trim().to_owned(), parent: *parent }],
        MusicEdit::CreateFolder { parent, name } => vec![Step::Make { class: FOLDER_PLAYLIST, name: name.trim().to_owned(), parent: *parent }],
        MusicEdit::Rename { name, id } => vec![Step::Rename { folder: ids.tree.as_ref().is_some_and(|t| t.iter().any(|n| n.pid == *id && n.class == FOLDER_PLAYLIST)), name: name.trim().to_owned() }],
        MusicEdit::Move { into, .. } => vec![Step::MoveInto { folder: *into }],
        MusicEdit::DeleteFolder { .. } => vec![Step::DeleteEmptyFolder],
    })
}

/// The tracks a chunk starting at `from` would need the ids of.
fn chunk_tracks(steps: &[Step], from: usize) -> Vec<u64> {
    steps[from..].iter().take(CHUNK).filter_map(|s| match s {
        Step::Append { track } => Some(*track),
        _ => None,
    }).collect()
}

/// Builds one event from facts; None when the facts lack an id it needs.
fn build_event(step: &Step, target: Option<u64>, facts: &Facts, ids: &Ids) -> Option<AppleEvent> {
    let target_id = || target.and_then(|t| ids.playlists.get(&t)).copied();
    Some(match step {
        Step::Append { track } => build::append(facts.library_playlist, *ids.tracks.get(track)?, target_id()?),
        Step::Remove { entry } => build::remove_entry(target_id()?, *entry),
        Step::DeleteEmptyPlaylist => build::delete_empty_playlist(target_id()?),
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
    let Some(id) = target.and_then(|t| ids.playlists.get(&t)) else { return };
    let Some(playlist) = facts.playlists.get_mut(id) else { return };
    match step {
        Step::Remove { entry } => {
            if playlist.entries.remove(entry) {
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
    // A Create names its parent as its target; its events act on no
    // existing playlist, so nothing is applied to one (kept explicit).
    let target = match edit {
        MusicEdit::CreatePlaylist { .. } | MusicEdit::CreateFolder { .. } => None,
        other => other.target(),
    };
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
            if let Err(reason) = compare(env.music(), &facts, &ids, &request.expected) {
                return refused(next, format!("{reason} during the edit. Nothing more was checked."));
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
            let planned = music_shadow::plan_probing(env.music(), &facts, &ids, &what, &event, &mut seen);
            let (ms, reads) = (ms_since(env, started_at), env.reads() - reads_before);
            let depends = !applied.is_empty() && matches!(step, Step::Remove { .. } | Step::DeleteEmptyPlaylist | Step::Append { .. });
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

// ---------------------------------------------------------------- shrink alerts

/// A ticked playlist that lost many entries, or vanished, in one read
/// (§8a item 12). It stays read-only until it recovers or the person says
/// it was them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShrinkAlert {
    #[serde(with = "hex_id")]
    pub id: u64,
    pub name: String,
    pub before: u64,
    /// None when the playlist is gone.
    pub after: Option<u64>,
}

/// Whether going from `before` to `after` entries is a shrink to alert on:
/// more than max(20, 10 %), or more than half of a playlist of 4 or more.
fn shrank(before: u64, after: u64) -> bool {
    let lost = before.saturating_sub(after);
    lost > (before / 10).max(20) || (before >= 4 && lost * 2 > before)
}

/// Alerts raised by comparing two reads, for the ticked plain playlists.
/// In this build nothing is sent, so there are no expected changes of
/// rbxport's own to leave out: every shrink is someone else's.
#[must_use]
pub fn shrink_alerts(before: &MusicSnapshot, after: &MusicSnapshot, ticked: &HashSet<u64>) -> Vec<ShrinkAlert> {
    let now: HashMap<u64, &MusicPlaylist> = after.playlists.iter().map(|p| (p.id, p)).collect();
    before
        .playlists
        .iter()
        .filter(|p| p.kind == MusicPlaylistKind::Playlist && ticked.contains(&p.id))
        .filter_map(|p| {
            let was = p.items.len() as u64;
            match now.get(&p.id) {
                None => Some(ShrinkAlert { id: p.id, name: p.name.clone(), before: was, after: None }),
                Some(q) if shrank(was, q.items.len() as u64) => {
                    Some(ShrinkAlert { id: p.id, name: p.name.clone(), before: was, after: Some(q.items.len() as u64) })
                }
                Some(_) => None,
            }
        })
        .collect()
}

/// Open alerts after a read: new ones added, and any whose playlist is back
/// to its count before cleared.
pub fn update_alerts(open: &mut Vec<ShrinkAlert>, raised: Vec<ShrinkAlert>, after: &MusicSnapshot) {
    let counts: HashMap<u64, u64> = after.playlists.iter().map(|p| (p.id, p.items.len() as u64)).collect();
    open.retain(|a| counts.get(&a.id).is_none_or(|n| *n < a.before));
    for alert in raised {
        if !open.iter().any(|a| a.id == alert.id) {
            open.push(alert);
        }
    }
}

// ---------------------------------------------------------------- the app

pub mod app {
    //! The link as the running app holds it, and the commands the window
    //! calls. One edit at a time (S11); never under `edit_gate` (§8a item 19).

    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use parking_lot::Mutex;
    use serde::Serialize;
    use tauri::State;

    use super::{run, update_alerts, EditRequest, Env, Identity, Journal, LinkStore, Mode, Report, ShrinkAlert, BACKUP_WITHIN};
    use super::{Refusal, Session};
    use crate::commands::blocking;
    use crate::error::{AppError, AppResult, ErrorKind};
    use crate::itunes_link::{node_id, parse_node_id, MusicSnapshot};
    use crate::music_shadow::{Music, RealMusic};
    use crate::state::AppState;

    /// The Music and macOS versions edits have been tried on (§8c item 3,
    /// item 5): Music 1.5.6 on macOS 15.7.4.
    const TESTED: &[(&str, &str)] = &[("1.5.6", "24G517")];

    /// The link store as loaded; None until the section is turned on.
    static LINK: Mutex<Option<(PathBuf, LinkStore)>> = Mutex::new(None);
    /// One edit at a time.
    static EDITING: Mutex<()> = Mutex::new(());
    static PAUSED: AtomicBool = AtomicBool::new(false);
    static ALERTS: Mutex<Vec<ShrinkAlert>> = Mutex::new(Vec::new());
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

    /// What turning editing on starts in the background: S7's backup and the
    /// drop file index.
    fn editing_started(backups: PathBuf) {
        start_background_backup(backups);
        crate::itunes_link::prebuild();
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
        pub paused: bool,
        pub alerts: Vec<ShrinkAlert>,
        pub journal: String,
    }

    fn dto(dir: &std::path::Path, store: &LinkStore) -> LinkDto {
        LinkDto {
            mode: store.mode,
            ticks: store.ticks.iter().map(|id| node_id(*id)).collect(),
            paused: PAUSED.load(Ordering::SeqCst),
            alerts: ALERTS.lock().clone(),
            journal: Journal::at(dir).path().to_string_lossy().into_owned(),
        }
    }

    fn parse_ticks(ticks: &[String]) -> Vec<u64> {
        ticks.iter().filter_map(|t| parse_node_id(t)).collect()
    }

    /// The ticked set, for a read of Music that has just been taken: the
    /// shrink detector's input. Empty while the link is not open.
    pub(crate) fn ticked(snapshot: &MusicSnapshot) -> std::collections::HashSet<u64> {
        LINK.lock().as_ref().map(|(_, store)| store.ticked(snapshot)).unwrap_or_default()
    }

    /// Records the alerts a new read raised and clears recovered ones.
    pub(crate) fn observe(before: &MusicSnapshot, after: &MusicSnapshot) {
        let ticked = ticked(before);
        if ticked.is_empty() {
            return;
        }
        let raised = super::shrink_alerts(before, after, &ticked);
        for alert in &raised {
            tracing::warn!(target: "music_link", playlist = alert.name, before = alert.before, after = ?alert.after, "a ticked playlist shrank in Music");
        }
        update_alerts(&mut ALERTS.lock(), raised, after);
    }

    /// Opens the link store when the section is turned on, creating it from
    /// the window's old ticks the first time only (§9.2).
    #[tauri::command]
    pub async fn itunes_link_open(state: State<'_, Arc<AppState>>, legacy_ticks: Vec<String>) -> AppResult<LinkDto> {
        let dir = dir(&state);
        let backups = crate::music_backup::root(&state.backup_destination());
        blocking("itunes_link_open", move || {
            let mut link = LINK.lock();
            if let Some((at, store)) = link.as_ref().filter(|(at, _)| *at == dir) {
                return Ok(dto(at, store));
            }
            match Journal::at(&dir).unfinished_sends() {
                Ok(open) if !open.is_empty() => tracing::warn!(target: "music_link", ?open, "edits were cut off; their playlists are indeterminate"),
                Ok(_) => {}
                Err(e) => tracing::warn!(target: "music_link", "the Music journal could not be read: {}", e.message),
            }
            let store = if let Some(store) = LinkStore::load(&dir)? {
                store
            } else {
                let store = LinkStore { ticks: parse_ticks(&legacy_ticks), ..LinkStore::default() };
                store.save(&dir)?;
                store
            };
            let out = dto(&dir, &store);
            let editing = store.mode == Mode::Shadow;
            *link = Some((dir, store));
            drop(link);
            if editing {
                editing_started(backups);
            }
            Ok(out)
        })
        .await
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

    /// Read-only, or shadow. Choosing shadow records which library is open,
    /// so an edit can never go to another one (§8a item 1).
    #[tauri::command]
    pub async fn itunes_set_mode(state: State<'_, Arc<AppState>>, mode: Mode) -> AppResult<LinkDto> {
        let backups = crate::music_backup::root(&state.backup_destination());
        blocking("itunes_set_mode", move || {
            let identity = match mode {
                Mode::Shadow => Some(identity()?),
                Mode::ReadOnly => None,
            };
            let out = with_store(|dir, store| {
                store.mode = mode;
                if identity.is_some() {
                    store.identity = identity;
                }
                Ok(dto(dir, store))
            })?;
            // After `LINK` is released: the backup reads it.
            if mode == Mode::Shadow {
                editing_started(backups);
            }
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

    #[tauri::command]
    pub fn itunes_pause(on: bool) -> AppResult<LinkDto> {
        PAUSED.store(on, Ordering::SeqCst);
        current()
    }

    /// That Was Me: clears a shrink alert.
    #[tauri::command]
    #[allow(clippy::needless_pass_by_value, reason = "a command takes its arguments by value")]
    pub fn itunes_clear_alert(id: String) -> AppResult<LinkDto> {
        let id = parse_node_id(&id);
        ALERTS.lock().retain(|a| Some(a.id) != id);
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

    struct RealEnv {
        snapshot: Arc<MusicSnapshot>,
        backups: PathBuf,
    }

    impl Env for RealEnv {
        fn music(&self) -> &dyn Music {
            &RealMusic
        }

        fn snapshot(&self) -> Arc<MusicSnapshot> {
            Arc::clone(&self.snapshot)
        }

        fn gate(&self, recorded: Option<&Identity>) -> Result<(), String> {
            let version = music_version().unwrap_or_default();
            let build = os_build().unwrap_or_default();
            if !TESTED.iter().any(|(v, b)| *v == version && *b == build) {
                return Err(format!("Edits have not been tested with Music {version} on macOS build {build}."));
            }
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

        fn shrink_locked(&self, playlist: u64) -> bool {
            ALERTS.lock().iter().any(|a| a.id == playlist)
        }

        fn now(&self) -> Instant {
            Instant::now()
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

    /// One edit, checked and journalled in shadow mode. Nothing is sent.
    #[tauri::command]
    pub async fn itunes_edit(state: State<'_, Arc<AppState>>, request: EditRequest) -> AppResult<Report> {
        let backups = crate::music_backup::root(&state.backup_destination());
        blocking("itunes_edit", move || {
            let _one = EDITING.try_lock().ok_or_else(|| AppError::new(ErrorKind::Conflict, "Another iTunes edit is still running."))?;
            let snapshot = crate::itunes_link::snapshot()?;
            let env = RealEnv { snapshot, backups };
            // The store is copied out, so a slow edit never holds it; only
            // what the edit changes (the request it remembers) is saved back.
            let (dir, mut store) = LINK.lock().clone().ok_or_else(not_open)?;
            let journal = Journal::at(&dir);
            let report = run(&env, &mut store, &journal, &request);
            with_store(|_, held| {
                held.requests = store.requests;
                Ok(())
            })?;
            Ok(report)
        })
        .await
    }
}

#[cfg(test)]
#[path = "music_link_tests.rs"]
mod tests;
