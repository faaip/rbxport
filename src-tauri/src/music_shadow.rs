//! Shadow mode (docs/plans/music-app-live-link.md, S10, §8c item 4a): every
//! change to Music is planned, built, checked and probed with reads, then
//! logged, and never sent.
//!
//! - **Facts** come from a fresh Apple Event read of the running Music, so
//!   the firewall judges the change against Music's own ids, classes and
//!   counts, hidden entries included.
//! - **Probes** send a `get` with the exact specifier each change names, to
//!   prove it resolves to the object meant: the persistent ID, class and
//!   name Music answers are set against what rbxport expected.
//!
//! Nothing here can send a change: every event goes through
//! [`check_read`] before it reaches [`Music`], which takes only reads.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use crate::error::{AppError, AppResult, ErrorKind};
use crate::itunes_link::{hex, parse_hex};
use crate::music_firewall::code::{
    ARTIST, CLASS, CLOUD_STATUS, FOLDER_PLAYLIST, FORM_ID, FORM_INDEX, GENIUS, ID, KIND, LIBRARY_PLAYLIST, LIBRARY_SOURCE, NAME, PARENT, PERSISTENT_ID, PLAYLIST,
    PROPERTY, SMART, SOURCE, SPECIAL_KIND, TRACK, USER_PLAYLIST,
};
use crate::music_firewall::{
    build, check_change, check_read, AppleEvent, CheckedRead, Code, Context, Desc, Facts, MusicProcess, PlaylistFacts,
};

/// What shadow mode talks to: the running Music, or a fake in tests. It is
/// handed only reads that passed the firewall.
pub trait Music {
    fn process(&self) -> Option<MusicProcess>;
    /// Sends a read and answers its result.
    fn read(&self, read: &CheckedRead<'_>, to: MusicProcess) -> AppResult<Desc>;
}

/// The running Music, through the sender.
pub struct RealMusic;

impl Music for RealMusic {
    fn process(&self) -> Option<MusicProcess> {
        crate::music_sender::music_process()
    }

    fn read(&self, read: &CheckedRead<'_>, to: MusicProcess) -> AppResult<Desc> {
        crate::music_sender::send_read(read, to)
    }
}

fn unexpected(what: &str, got: &Desc) -> AppError {
    AppError::new(ErrorKind::Conflict, format!("Music answered {what} unexpectedly.")).with_detail(format!("{got:?}"))
}

fn int(what: &str, got: Desc) -> AppResult<i64> {
    match got {
        Desc::Int(value) => Ok(value),
        other => Err(unexpected(what, &other)),
    }
}

/// A list Music answered, or one item, which is how it answers a list of one.
fn list(got: Desc) -> Vec<Desc> {
    match got {
        Desc::List(items) => items,
        single => vec![single],
    }
}

fn ints(what: &str, got: Desc) -> AppResult<Vec<i64>> {
    list(got).into_iter().map(|item| int(what, item)).collect()
}

fn one(what: &str, got: Desc) -> AppResult<i64> {
    match ints(what, got)?.as_slice() {
        [id] => Ok(*id),
        [] => Err(AppError::new(ErrorKind::NotFound, format!("Music has no {what}."))),
        _ => Err(AppError::new(ErrorKind::Conflict, format!("Music has more than one {what}."))),
    }
}

/// A persistent ID Music answered as hex text.
fn pid_of(what: &str, got: &Desc) -> AppResult<u64> {
    match got {
        Desc::Text(text) => parse_hex(text),
        _ => None,
    }
    .ok_or_else(|| unexpected(what, got))
}

/// Music's "no such object" (-1728) for the read that failed.
fn no_such_object(e: &AppError) -> bool {
    e.kind == ErrorKind::NotFound && e.detail.as_deref().is_some_and(|d| d.starts_with("error -1728"))
}

fn changed_while_read() -> AppError {
    AppError::new(ErrorKind::Conflict, "Music's playlists changed while they were read.")
}

fn code_of(what: &str, got: Desc) -> AppResult<Code> {
    match got {
        Desc::Type(c) | Desc::Enum(c) => Ok(c),
        other => Err(unexpected(what, &other)),
    }
}

fn boolean(what: &str, got: Desc) -> AppResult<bool> {
    match got {
        Desc::Bool(value) => Ok(value),
        other => Err(unexpected(what, &other)),
    }
}

/// Reads from one Music process, each through the firewall.
struct Reader<'m> {
    music: &'m dyn Music,
    process: MusicProcess,
}

impl Reader<'_> {
    fn send(&self, event: &AppleEvent) -> AppResult<Desc> {
        let read = check_read(event).map_err(|r| AppError::new(ErrorKind::Internal, r.to_string()))?;
        self.music.read(&read, self.process).map_err(|e| {
            let what = event.direct.as_ref().map(describe_ref).unwrap_or_default();
            let detail = e.detail.clone().map(|d| format!("{d}; ")).unwrap_or_default();
            e.with_detail(format!("{detail}reading {what}"))
        })
    }

    fn get(&self, property: Code, of: Desc) -> AppResult<Desc> {
        self.send(&build::get(build::property(property, of)))
    }

    fn count(&self, class: Code, of: Desc) -> AppResult<i64> {
        int("a count", self.send(&build::count(class, of))?)
    }
}

/// The ids Music uses for the persistent IDs rbxport knows, from one read,
/// and the way back from each id to the persistent ID it should resolve to.
#[derive(Debug, Default, Clone)]
pub struct Ids {
    pub playlists: HashMap<u64, i64>,
    pub tracks: HashMap<u64, i64>,
    /// Each playlist's entries in order: (entry id, track persistent ID).
    pub entries: HashMap<u64, Vec<(i64, u64)>>,
    /// Every playlist in the library with its parent, when a folder was
    /// read (that read needs them all).
    pub tree: Option<Vec<LiveNode>>,
    by_playlist: HashMap<i64, u64>,
    by_track: HashMap<i64, u64>,
    by_entry: HashMap<(i64, i64), u64>,
}

impl Ids {
    fn index(&mut self) {
        self.by_playlist = self.playlists.iter().map(|(pid, id)| (*id, *pid)).collect();
        self.by_track = self.tracks.iter().map(|(pid, id)| (*id, *pid)).collect();
        self.by_entry = self
            .entries
            .iter()
            .filter_map(|(pid, entries)| self.playlists.get(pid).map(|id| (*id, entries)))
            .flat_map(|(id, entries)| entries.iter().map(move |(entry, track)| ((id, *entry), *track)))
            .collect();
    }

    /// The persistent ID a reference in a change should resolve to. The
    /// form is told first: `track 3 of P` is the third entry in play order,
    /// not entry id 3.
    fn expected(&self, desc: &Desc) -> Option<u64> {
        let Desc::Object(spec) = desc else { return None };
        if spec.form == FORM_INDEX {
            let (TRACK, Desc::Int(i), Desc::Object(c)) = (spec.class, &spec.key, &spec.container) else { return None };
            let (USER_PLAYLIST, Desc::Int(playlist)) = (c.class, &c.key) else { return None };
            let at = usize::try_from(*i).ok()?.checked_sub(1)?;
            return self.entries.get(self.by_playlist.get(playlist)?)?.get(at).map(|(_, t)| *t);
        }
        if spec.form != FORM_ID {
            return None;
        }
        let Desc::Int(id) = spec.key else { return None };
        match (spec.class, &spec.container) {
            (TRACK, Desc::Object(c)) if c.class == LIBRARY_PLAYLIST => self.by_track.get(&id).copied(),
            (TRACK, Desc::Object(c)) => match c.key {
                Desc::Int(playlist) => self.by_entry.get(&(playlist, id)).copied(),
                _ => None,
            },
            (USER_PLAYLIST | FOLDER_PLAYLIST | PLAYLIST, _) => self.by_playlist.get(&id).copied(),
            _ => None,
        }
    }
}

/// What rbxport already knows from its own read of the library
/// (iTunesLibrary), to set the Apple Event read against.
#[derive(Debug, Default, Clone)]
pub struct Known {
    /// The user's ticked set, a folder counting for what is in it.
    pub ticked: HashSet<u64>,
    /// The playlists in each folder, by persistent ID.
    pub children: HashMap<u64, usize>,
    /// The entries of each playlist, hidden ones included, by persistent ID.
    pub entries: HashMap<u64, usize>,
    /// What the edit reads of the folders and playlists it touches.
    pub reads: Reads,
}

/// What an edit reads of what it touches.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Reads {
    /// What each holds: a folder's children, by two reads that must agree;
    /// a playlist's entries. An Append or a Remove.
    #[default]
    Contents,
    /// A folder by its identity, not what it holds: a Create, which only
    /// adds to it, and a Move or Rename. Its kind, smart and genius flags
    /// are still read; its child count is unknown, which no emptiness
    /// check can pass on.
    Identity,
    /// What each holds, and a playlist Music reads as empty must be one
    /// iTunesLibrary lists no entries in either. Only a delete relies on
    /// emptiness; for any other edit iTunesLibrary, which lags, may still
    /// list entries Music has removed.
    Delete,
}

impl Known {
    /// From an iTunesLibrary read.
    pub fn from_playlists(playlists: &[crate::itunes_link::MusicPlaylist], ticked: HashSet<u64>) -> Self {
        let mut children: HashMap<u64, usize> = playlists
            .iter()
            .filter(|p| p.kind == crate::itunes_link::MusicPlaylistKind::Folder)
            .map(|p| (p.id, 0))
            .collect();
        for parent in playlists.iter().filter_map(|p| p.parent) {
            *children.entry(parent).or_default() += 1;
        }
        let entries = playlists
            .iter()
            .filter(|p| p.kind != crate::itunes_link::MusicPlaylistKind::Folder)
            .map(|p| (p.id, p.items.len()))
            .collect();
        Self { ticked, children, entries, reads: Reads::Contents }
    }
}

/// Reads the facts for a change touching `playlists` and `tracks`, by
/// persistent ID.
pub fn read_facts(music: &dyn Music, playlists: &[u64], tracks: &[u64], known: &Known) -> AppResult<(Facts, Ids)> {
    let ticked = &known.ticked;
    let process = music
        .process()
        .ok_or_else(|| AppError::new(ErrorKind::NotFound, "Music is not open. rbxport does not open it in shadow mode."))?;
    // The facts are as old as the first read behind them.
    let read_at = Instant::now();
    let r = Reader { music, process };
    let source = one("library source", r.get(ID, build::whose(SOURCE, Desc::Null, KIND, Desc::Enum(LIBRARY_SOURCE)))?)?;
    let source_ref = || build::by_id(SOURCE, source, Desc::Null);
    let library_playlist = one("library playlist", r.get(ID, build::every(LIBRARY_PLAYLIST, source_ref()))?)?;
    let mut ids = Ids::default();
    let mut facts = Facts {
        process,
        read_at,
        library_source: source,
        library_playlist,
        playlists: HashMap::new(),
        tracks: HashSet::new(),
        settable: HashSet::new(),
        addable: HashSet::new(),
        // Not known yet: until Music's media folder and Keep Organized
        // setting are read, no track's title, artist or album may change.
        files_stay_put: HashSet::new(),
    };
    let mut tree: Option<Vec<LiveNode>> = None;
    for pid in playlists {
        let found = build::whose(PLAYLIST, source_ref(), PERSISTENT_ID, Desc::Text(hex(*pid)));
        let id = one("playlist with that persistent ID", r.get(ID, found)?)?;
        let at = || build::by_id(PLAYLIST, id, source_ref());
        let class = code_of("a playlist's class", r.get(CLASS, at())?)?;
        let special_kind = code_of("a playlist's special kind", r.get(SPECIAL_KIND, at())?)?;
        let mut playlist = PlaylistFacts { class, special_kind, ticked: ticked.contains(pid), ..PlaylistFacts::default() };
        if class == USER_PLAYLIST || class == FOLDER_PLAYLIST {
            playlist.smart = boolean("smart", r.get(SMART, at())?)?;
            playlist.genius = boolean("genius", r.get(GENIUS, at())?)?;
        }
        if class == FOLDER_PLAYLIST && known.reads == Reads::Identity {
            // A Create, Move or Rename reads it by identity: what it holds
            // isn't read, so its count is unknown, never one an emptiness
            // check could pass on.
            playlist.child_count = u64::MAX;
        } else if class == FOLDER_PLAYLIST {
            // Two reads must agree on what a folder holds, so a read that
            // missed something cannot make a full folder look empty. Music
            // has no working `whose parent`, so the Apple Event side asks
            // every playlist for its parent, once per call.
            if tree.is_none() {
                tree = Some(read_tree_with(&r, source)?);
            }
            let read = tree.as_ref().map_or(0, |all| all.iter().filter(|node| node.parent == Some(*pid)).count());
            let listed = known.children.get(pid).copied().ok_or_else(|| {
                AppError::new(ErrorKind::Conflict, "rbxport's own read of the library does not know this folder.")
            })?;
            if read != listed {
                return Err(AppError::new(ErrorKind::Conflict, "Music's two reads disagree about what this folder holds.")
                    .with_detail(format!("{read} by Apple Event, {listed} by iTunesLibrary")));
            }
            playlist.child_count = read.max(listed) as u64;
        } else {
            // Counted first: Music answers "no such object" for every track of
            // an empty playlist rather than an empty list. Counted again after,
            // so the entries read are the playlist's whole, unchanged content.
            let counted = r.count(TRACK, at())?;
            let (entry_ids, entry_tracks) = if counted == 0 {
                (Vec::new(), Vec::new())
            } else {
                (ints("a playlist's entries", r.get(ID, build::every(TRACK, at()))?)?, list(r.get(PERSISTENT_ID, build::every(TRACK, at()))?))
            };
            // An empty count is what lets a playlist be deleted: iTunesLibrary
            // must not list entries in it.
            if known.reads == Reads::Delete && counted == 0 && known.entries.get(pid).copied().unwrap_or(0) > 0 {
                return Err(AppError::new(ErrorKind::Conflict, "Music's two reads disagree about whether this playlist is empty."));
            }
            playlist.track_count = u64::try_from(counted).unwrap_or(0);
            if r.count(TRACK, at())? != counted || entry_ids.len() != entry_tracks.len() || playlist.track_count != entry_ids.len() as u64 {
                return Err(AppError::new(ErrorKind::Conflict, "The playlist changed while it was read."));
            }
            let mut entries = Vec::with_capacity(entry_ids.len());
            for (entry, track) in entry_ids.iter().zip(entry_tracks) {
                entries.push((*entry, pid_of("a persistent ID", &track)?));
            }
            playlist.entries = entry_ids.into_iter().collect();
            ids.entries.insert(*pid, entries);
        }
        facts.playlists.insert(id, playlist);
        ids.playlists.insert(*pid, id);
    }
    let library = build::by_id(LIBRARY_PLAYLIST, library_playlist, source_ref());
    for pid in tracks {
        let found = build::whose(TRACK, library.clone(), PERSISTENT_ID, Desc::Text(hex(*pid)));
        let id = one("track with that persistent ID", r.get(ID, found)?)?;
        facts.tracks.insert(id);
        ids.tracks.insert(*pid, id);
    }
    // Tracks in a ticked playlist may have their details set.
    for (pid, entries) in &ids.entries {
        if ticked.contains(pid) {
            facts.settable.extend(entries.iter().filter_map(|(_, track)| ids.tracks.get(track)));
        }
    }
    ids.tree = tree;
    ids.index();
    Ok((facts, ids))
}

/// One playlist of the library as an Apple Event read gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveNode {
    pub pid: u64,
    pub parent: Option<u64>,
    pub class: Code,
    pub special_kind: Code,
    /// A smart playlist: Music fills it by its rules.
    pub smart: bool,
}

/// Every playlist in the library, with its parent. Three reads list the
/// playlists' persistent IDs, classes and special kinds, and two more which
/// user playlists are smart. Then one read per playlist asks for its
/// parent's persistent ID: Music has no working `whose parent`, and answers
/// "no such object" for a playlist at the top. The list is counted before
/// and after, so the reads describe one state.
fn read_tree_with(r: &Reader<'_>, source: i64) -> AppResult<Vec<LiveNode>> {
    let source_ref = || build::by_id(SOURCE, source, Desc::Null);
    let every = || build::every(PLAYLIST, source_ref());
    let before = r.count(PLAYLIST, source_ref())?;
    let ids = ints("the playlists", r.get(ID, every())?)?;
    let pids = list(r.get(PERSISTENT_ID, every())?);
    let classes = list(r.get(CLASS, every())?);
    let kinds = list(r.get(SPECIAL_KIND, every())?);
    if [pids.len(), classes.len(), kinds.len()].iter().any(|n| *n != ids.len()) || i64::try_from(ids.len()).ok() != Some(before) {
        return Err(changed_while_read());
    }
    let smart = read_smart(r, source)?;
    let mut nodes = Vec::with_capacity(ids.len());
    for (((id, pid), class), kind) in ids.into_iter().zip(pids).zip(classes).zip(kinds) {
        let pid = pid_of("a persistent ID", &pid)?;
        let parent = read_parent(r, build::by_id(PLAYLIST, id, source_ref()))?;
        nodes.push(LiveNode {
            pid,
            parent,
            class: code_of("a playlist's class", class)?,
            special_kind: code_of("a special kind", kind)?,
            smart: smart.contains(&pid),
        });
    }
    if r.count(PLAYLIST, source_ref())? != before {
        return Err(changed_while_read());
    }
    Ok(nodes)
}

/// The persistent IDs of the smart user playlists. Music answers `smart`
/// only for user playlists, not for every playlist.
fn read_smart(r: &Reader<'_>, source: i64) -> AppResult<HashSet<u64>> {
    let every = || build::every(USER_PLAYLIST, build::by_id(SOURCE, source, Desc::Null));
    let pids = match r.get(PERSISTENT_ID, every()) {
        // Music's answer when the library has no user playlist at all.
        Err(e) if no_such_object(&e) => return Ok(HashSet::new()),
        read => list(read?),
    };
    let smart = list(r.get(SMART, every())?);
    if pids.len() != smart.len() {
        return Err(changed_while_read());
    }
    let mut out = HashSet::new();
    for (pid, smart) in pids.iter().zip(smart) {
        if boolean("smart", smart)? {
            out.insert(pid_of("a persistent ID", pid)?);
        }
    }
    Ok(out)
}

/// Every playlist in the library, with its parent, from `facts`' Music.
pub fn read_tree(music: &dyn Music, facts: &Facts) -> AppResult<Vec<LiveNode>> {
    read_tree_with(&Reader { music, process: facts.process }, facts.library_source)
}

/// A playlist's or folder's name and parent folder, by its `id`.
pub fn read_name_and_parent(music: &dyn Music, facts: &Facts, id: i64) -> AppResult<(String, Option<u64>)> {
    let r = Reader { music, process: facts.process };
    let at = || build::by_id(PLAYLIST, id, build::by_id(SOURCE, facts.library_source, Desc::Null));
    let name = match r.get(NAME, at())? {
        Desc::Text(text) => text,
        other => return Err(unexpected("a playlist's name", &other)),
    };
    Ok((name, read_parent(&r, at())?))
}

/// The persistent ID of `playlist`'s parent folder, or None at the top:
/// only Music's "no such object" for this very read means "no parent".
fn read_parent(r: &Reader<'_>, playlist: Desc) -> AppResult<Option<u64>> {
    match r.get(PERSISTENT_ID, build::property(PARENT, playlist)) {
        Ok(got) => pid_of("a parent's persistent ID", &got).map(Some),
        Err(e) if no_such_object(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

/// A library track's `cloud status`, by its `id`.
pub fn read_cloud_status(music: &dyn Music, facts: &Facts, track: i64) -> AppResult<Code> {
    let r = Reader { music, process: facts.process };
    code_of("a cloud status", r.get(CLOUD_STATUS, build::library_track(facts.library_playlist, track))?)
}

/// The library playlist the facts were read through.
fn library_ref(facts: &Facts) -> Desc {
    build::by_id(LIBRARY_PLAYLIST, facts.library_playlist, build::by_id(SOURCE, facts.library_source, Desc::Null))
}

/// How many tracks the library holds: what no playlist read can show is a
/// track gone from the library itself (the hard rule's runtime check, §9.13).
pub fn read_library_count(music: &dyn Music, facts: &Facts) -> AppResult<u64> {
    let r = Reader { music, process: facts.process };
    let library = library_ref(facts);
    let n = r.count(TRACK, library)?;
    u64::try_from(n).map_err(|_| unexpected("the library's size", &Desc::Int(n)))
}

/// Whether the library holds a track with this persistent ID.
pub fn in_library(music: &dyn Music, facts: &Facts, track: u64) -> AppResult<bool> {
    let r = Reader { music, process: facts.process };
    let library = library_ref(facts);
    match r.get(ID, build::whose(TRACK, library, PERSISTENT_ID, Desc::Text(hex(track)))) {
        // Music may answer "no such object" for a `whose` that matches none.
        Err(e) if no_such_object(&e) => Ok(false),
        found => Ok(!ints("a track's id", found?)?.is_empty()),
    }
}

/// The library's tracks by `artist`: each one's persistent ID and title, in
/// Music's order. Two reads of one `whose`, counted to agree.
pub fn tracks_by(music: &dyn Music, facts: &Facts, artist: &str) -> AppResult<Vec<(u64, String)>> {
    let r = Reader { music, process: facts.process };
    let found = || build::whose(TRACK, library_ref(facts), ARTIST, Desc::Text(artist.to_owned()));
    let pids = match r.get(PERSISTENT_ID, found()) {
        // Music may answer "no such object" for a `whose` that matches none.
        Err(e) if no_such_object(&e) => return Ok(Vec::new()),
        read => list(read?),
    };
    let names = list(r.get(NAME, found())?);
    if names.len() != pids.len() {
        return Err(AppError::new(ErrorKind::Conflict, "Music's tracks changed while they were read."));
    }
    pids.iter()
        .zip(names)
        .map(|(pid, name)| match name {
            Desc::Text(name) => Ok((pid_of("a persistent ID", pid)?, name)),
            other => Err(unexpected("a track's name", &other)),
        })
        .collect()
}

/// A library track's artist, by its `id`.
pub fn read_artist(music: &dyn Music, facts: &Facts, track: i64) -> AppResult<String> {
    let r = Reader { music, process: facts.process };
    match r.get(ARTIST, build::library_track(facts.library_playlist, track))? {
        Desc::Text(artist) => Ok(artist),
        other => Err(unexpected("a track's artist", &other)),
    }
}

/// The persistent ID and name of what a `make` answered (a reference such
/// as `user playlist id N of source id S`).
/// What Music made, read from its own answer to `make`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    pub pid: u64,
    pub name: String,
    pub parent: Option<u64>,
    pub class: Code,
}

pub fn read_made(music: &dyn Music, facts: &Facts, made: &Desc) -> AppResult<Made> {
    let r = Reader { music, process: facts.process };
    let pid = pid_of("a new playlist's persistent ID", &r.get(PERSISTENT_ID, made.clone())?)?;
    let parent = read_parent(&r, made.clone())?;
    let class = code_of("a new playlist's class", r.get(CLASS, made.clone())?)?;
    match r.get(NAME, made.clone())? {
        Desc::Text(name) => Ok(Made { pid, name, parent, class }),
        other => Err(unexpected("a new playlist's name", &other)),
    }
}

/// Every playlist's persistent ID and class, in two bulk reads between two
/// counts: what a Create or a delete is read back by. Unlike [`read_tree`],
/// no playlist's parent is read (one Apple Event each), as neither event
/// can move a playlist; the new one's parent is read by [`read_made`].
pub fn read_pids(music: &dyn Music, facts: &Facts) -> AppResult<Vec<(u64, Code)>> {
    let r = Reader { music, process: facts.process };
    let source_ref = || build::by_id(SOURCE, facts.library_source, Desc::Null);
    let every = || build::every(PLAYLIST, source_ref());
    let before = r.count(PLAYLIST, source_ref())?;
    let pids = list(r.get(PERSISTENT_ID, every())?);
    let classes = list(r.get(CLASS, every())?);
    if pids.len() != classes.len() || i64::try_from(pids.len()).ok() != Some(before) || r.count(PLAYLIST, source_ref())? != before {
        return Err(changed_while_read());
    }
    pids.iter().zip(classes).map(|(pid, class)| Ok((pid_of("a persistent ID", pid)?, code_of("a playlist's class", class)?))).collect()
}

/// The library source's persistent ID: the library's identity (§8c item 5).
pub fn read_library_identity(music: &dyn Music) -> AppResult<u64> {
    let process = music.process().ok_or_else(|| AppError::new(ErrorKind::NotFound, "Music is not open."))?;
    let r = Reader { music, process };
    let found = r.get(PERSISTENT_ID, build::whose(SOURCE, Desc::Null, KIND, Desc::Enum(LIBRARY_SOURCE)))?;
    match list(found).as_slice() {
        [Desc::Text(text)] => parse_hex(text).ok_or_else(|| unexpected("the library's persistent ID", &Desc::Text(text.clone()))),
        other => Err(AppError::new(ErrorKind::Conflict, "Music answered the library's persistent ID unexpectedly.").with_detail(format!("{other:?}"))),
    }
}

/// One reference a change names, and what Music says it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    pub reference: String,
    /// It names a track or a playlist's entry, so `name` is a song's title.
    pub track: bool,
    /// It is the library playlist, named as where a track to add comes
    /// from: rbxport has no persistent ID to expect of it.
    pub library: bool,
    pub expected: Option<u64>,
    pub persistent_id: Result<String, String>,
    pub class: Result<String, String>,
    pub name: Result<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Music's answer is the persistent ID rbxport expected.
    Matched,
    /// Music answered something else, or nothing.
    Mismatch,
    /// rbxport had nothing to compare with, such as the library playlist a
    /// track is named through.
    Unverified,
}

impl Probe {
    /// The song's title, when this reference is a track or a playlist's
    /// entry and Music named it.
    #[must_use]
    pub fn title(&self) -> Option<&str> {
        if self.track { self.name.as_deref().ok() } else { None }
    }

    pub fn outcome(&self) -> Outcome {
        match (&self.expected, &self.persistent_id) {
            (Some(expected), Ok(found)) if parse_hex(found) == Some(*expected) => Outcome::Matched,
            (None, Ok(_)) => Outcome::Unverified,
            _ => Outcome::Mismatch,
        }
    }
}

/// Every object a change names by id: playlists, folders, entries, tracks.
fn references<'d>(desc: &'d Desc, out: &mut Vec<&'d Desc>) {
    match desc {
        Desc::Object(spec) if spec.form == FORM_ID => {
            out.push(desc);
            references(&spec.container, out);
        }
        Desc::Object(spec) if spec.class == PROPERTY => references(&spec.container, out),
        Desc::List(items) => items.iter().for_each(|item| references(item, out)),
        Desc::Insertion { object, .. } => references(object, out),
        _ => {}
    }
}

fn shown(desc: AppResult<Desc>) -> Result<String, String> {
    match desc {
        Ok(Desc::Text(text)) => Ok(text),
        Ok(Desc::Type(code) | Desc::Enum(code)) => Ok(crate::music_firewall::show(code)),
        Ok(other) => Ok(format!("{other:?}")),
        Err(e) => Err(format!("{}{}", e.message, e.detail.map(|d| format!(" ({d})")).unwrap_or_default())),
    }
}

/// Sends a read with each reference in `event`, and each of `also`, and
/// reports what it is. `also` is probed every time, never `seen`.
fn probe(music: &dyn Music, event: &AppleEvent, process: MusicProcess, ids: &Ids, seen: &mut HashSet<Desc>, also: &[Desc]) -> Vec<Probe> {
    let mut refs = Vec::new();
    if let Some(direct) = &event.direct {
        references(direct, &mut refs);
    }
    for (_, value) in &event.params {
        references(value, &mut refs);
    }
    refs.retain(|r| seen.insert((*r).clone()));
    refs.extend(also);
    let r = Reader { music, process };
    refs.into_iter()
        .filter(|desc| !matches!(desc, Desc::Object(spec) if spec.class == SOURCE))
        .map(|desc| Probe {
            reference: describe_ref(desc),
            track: matches!(desc, Desc::Object(spec) if spec.class == TRACK),
            library: matches!(desc, Desc::Object(spec) if spec.class == LIBRARY_PLAYLIST),
            expected: ids.expected(desc),
            persistent_id: shown(r.get(PERSISTENT_ID, desc.clone())),
            class: shown(r.get(CLASS, desc.clone())),
            name: shown(r.get(NAME, desc.clone())),
        })
        .collect()
}

/// A specifier as a person reads it: `cTrk id 5 of cUsP id 9`.
pub fn describe_ref(desc: &Desc) -> String {
    match desc {
        Desc::Null => "Music".into(),
        Desc::Object(spec) => {
            let class = crate::music_firewall::show(spec.class);
            let key = match &spec.key {
                Desc::Int(id) => format!("id {id}"),
                Desc::Type(property) => crate::music_firewall::show(*property),
                Desc::Other { kind: [b'a', b'b', b's', b'o'], .. } => "every".into(),
                Desc::Typed { fields, .. } => {
                    let named = fields.iter().map(|(k, v)| format!("{}={}", crate::music_firewall::show(*k), describe_ref(v)));
                    format!("whose {}", named.collect::<Vec<_>>().join(" "))
                }
                other => format!("{other:?}"),
            };
            match &spec.container {
                Desc::Null => format!("{class} {key}"),
                container => format!("{class} {key} of {}", describe_ref(container)),
            }
        }
        other => format!("{other:?}"),
    }
}

/// A planned change, as shadow mode reports it. It was not sent: nothing in
/// shadow mode can send a change.
#[derive(Debug)]
pub struct Planned {
    pub what: String,
    pub aeprint: String,
    pub check: Result<(), String>,
    pub probes: Vec<Probe>,
}

impl Planned {
    /// The change passed the firewall, no reference resolved to something
    /// else, and the objects it acts on resolved to what rbxport meant.
    pub fn sound(&self) -> bool {
        self.check.is_ok()
            && self.probes.iter().all(|p| p.outcome() != Outcome::Mismatch)
            // A change that names nothing (a new playlist at the top) has nothing to probe.
            && self.probes.first().is_none_or(|p| p.outcome() == Outcome::Matched)
    }
}

/// Checks and probes one planned change, logs it, and does not send it.
pub fn plan(music: &dyn Music, facts: &Facts, ids: &Ids, what: &str, event: &AppleEvent) -> Planned {
    plan_probing(music, facts, ids, what, event, &mut HashSet::new(), &[])
}

/// [`plan`], probing only references not in `seen`, and adding them: one
/// edit of many events probes each object once.
/// `also` is probed every time, never `seen`: a range move's boundaries,
/// by index.
pub fn plan_probing(music: &dyn Music, facts: &Facts, ids: &Ids, what: &str, event: &AppleEvent, seen: &mut HashSet<Desc>, also: &[Desc]) -> Planned {
    let context = Context { facts, target: facts.process, now: Instant::now() };
    let (check, aeprint) = match check_change(event, &context) {
        Ok(change) => (Ok(()), crate::music_sender::describe(&change)),
        Err(refusal) => (Err(refusal.to_string()), String::new()),
    };
    let probes = probe(music, event, facts.process, ids, seen, also);
    let planned = Planned { what: what.to_owned(), aeprint, check, probes };
    // Every event is planned and checked here, sent or not: whether it was
    // sent is the journal's to say, and the music_speed line's.
    tracing::info!(target: "music_shadow", what, check = ?planned.check, sound = planned.sound(), "checked by the firewall: {}", planned.aeprint);
    planned
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::music_firewall::code::{FORM_INDEX, FORM_TEST, GET, SPECIAL_FOLDER, SPECIAL_NONE};
    use crate::music_firewall::ObjectSpecifier;
    use std::cell::RefCell;

    /// A Music that answers reads from a small table and records every event
    /// it is sent. It can only be sent reads that passed the firewall.
    struct Fake {
        sent: RefCell<Vec<AppleEvent>>,
    }

    const SRC: i64 = 64;
    const LIB: i64 = 65;
    const HOUSE: i64 = 900;
    const DJ: i64 = 901;
    const EMPTY: i64 = 902;
    const EMPTY_PID: u64 = 0xCCCC;
    const HOUSE_PID: u64 = 0xAAAA;
    const DJ_PID: u64 = 0xBBBB;
    const SONG_PID: u64 = 0x1111;
    const SONG: i64 = 5000;

    fn spec_of(desc: &Desc) -> &ObjectSpecifier {
        match desc {
            Desc::Object(spec) => spec,
            other => panic!("not a specifier: {other:?}"),
        }
    }

    impl Music for Fake {
        fn process(&self) -> Option<MusicProcess> {
            Some(MusicProcess { pid: 9, launched_ms: 9 })
        }

        fn read(&self, read: &CheckedRead<'_>, _to: MusicProcess) -> AppResult<Desc> {
            let event = read.event();
            self.sent.borrow_mut().push(event.clone());
            let direct = event.direct.as_ref().unwrap();
            if event.id != GET {
                let empty = matches!(direct, Desc::Object(spec) if spec.key == Desc::Int(EMPTY));
                return Ok(Desc::Int(if empty { 0 } else { 2 }));
            }
            let prop = spec_of(direct);
            let Desc::Type(property) = prop.key else { panic!() };
            let of = spec_of(&prop.container);
            let key = match &of.key {
                Desc::Int(i) => Some(*i),
                _ => None,
            };
            let text = |t: &str| Ok(Desc::Text(t.to_owned()));
            // `persistent ID of parent of playlist id N`: HOUSE is in DJ; DJ is at the top.
            if property == PERSISTENT_ID && of.class == PROPERTY {
                let owner = spec_of(&of.container);
                return match owner.key {
                    Desc::Int(HOUSE) => text(&hex(DJ_PID)),
                    _ => Err(AppError::new(ErrorKind::NotFound, "no parent").with_detail("error -1728")),
                };
            }
            Ok(match (property, of.class, of.form, key) {
                (ID, SOURCE, FORM_TEST, _) => Desc::List(vec![Desc::Int(SRC)]),
                (ID, PLAYLIST, FORM_INDEX, _) => Desc::List(vec![Desc::Int(HOUSE), Desc::Int(DJ)]),
                (PERSISTENT_ID, PLAYLIST, FORM_INDEX, _) => Desc::List(vec![Desc::Text(hex(HOUSE_PID)), Desc::Text(hex(DJ_PID))]),
                (CLASS, PLAYLIST, FORM_INDEX, _) => Desc::List(vec![Desc::Type(USER_PLAYLIST), Desc::Type(FOLDER_PLAYLIST)]),
                (SPECIAL_KIND, PLAYLIST, FORM_INDEX, _) => Desc::List(vec![Desc::Enum(SPECIAL_NONE), Desc::Enum(SPECIAL_FOLDER)]),
                (ID, LIBRARY_PLAYLIST, FORM_INDEX, _) => Desc::List(vec![Desc::Int(LIB)]),
                (ID, PLAYLIST, FORM_TEST, _) => {
                    let Desc::Typed { fields, .. } = &of.key else { panic!() };
                    match &fields[2].1 {
                        Desc::Text(t) if *t == hex(HOUSE_PID) => Desc::List(vec![Desc::Int(HOUSE)]),
                        Desc::Text(t) if *t == hex(DJ_PID) => Desc::List(vec![Desc::Int(DJ)]),
                        Desc::Text(t) if *t == hex(EMPTY_PID) => Desc::List(vec![Desc::Int(EMPTY)]),
                        _ => Desc::List(vec![]),
                    }
                }
                (ID, TRACK, FORM_TEST, _) => Desc::List(vec![Desc::Int(SONG)]),
                (CLASS, PLAYLIST, _, Some(DJ)) => Desc::Type(FOLDER_PLAYLIST),
                (SPECIAL_KIND, _, _, Some(HOUSE | EMPTY)) => Desc::Enum(SPECIAL_NONE),
                (SPECIAL_KIND, _, _, Some(DJ)) => Desc::Enum(SPECIAL_FOLDER),
                (PERSISTENT_ID, USER_PLAYLIST, FORM_INDEX, _) => Desc::List(vec![Desc::Text(hex(HOUSE_PID))]),
                (SMART, USER_PLAYLIST, FORM_INDEX, _) => Desc::List(vec![Desc::Bool(false)]),
                (SMART | GENIUS, _, _, _) => Desc::Bool(false),
                // Music's answer for every track of an empty playlist.
                (ID | PERSISTENT_ID, TRACK, FORM_INDEX, _) if matches!(&of.container, Desc::Object(c) if c.key == Desc::Int(EMPTY)) => {
                    return Err(AppError::new(ErrorKind::NotFound, "Music refused a read.").with_detail("error -1728"));
                }
                (ID, TRACK, FORM_INDEX, _) => Desc::List(vec![Desc::Int(70), Desc::Int(71)]),
                (PERSISTENT_ID, TRACK, FORM_INDEX, _) => Desc::List(vec![Desc::Text(hex(SONG_PID)), Desc::Text(hex(SONG_PID))]),
                (PERSISTENT_ID, TRACK, FORM_ID, Some(70 | 71 | SONG)) => return text(&hex(SONG_PID)),
                (PERSISTENT_ID, _, FORM_ID, Some(HOUSE)) => return text(&hex(HOUSE_PID)),
                (PERSISTENT_ID, _, FORM_ID, Some(DJ)) => return text(&hex(DJ_PID)),
                (CLASS, TRACK, _, _) => Desc::Type(*b"cFlT"),
                (CLASS, _, _, _) => Desc::Type(USER_PLAYLIST),
                (NAME, _, _, _) => return text("x"),
                _ => return Err(AppError::new(ErrorKind::NotFound, "no such object")),
            })
        }
    }

    #[test]
    fn facts_come_from_reads_and_a_planned_change_is_probed_but_never_sent() {
        let music = Fake { sent: RefCell::new(Vec::new()) };
        let ticked: HashSet<u64> = [HOUSE_PID, DJ_PID].into_iter().collect();
        let known = Known { ticked, children: [(DJ_PID, 1)].into_iter().collect(), entries: HashMap::new(), ..Known::default() };
        let (facts, ids) = read_facts(&music, &[HOUSE_PID, DJ_PID], &[SONG_PID], &known).unwrap();
        assert_eq!(facts.library_source, SRC);
        assert_eq!(facts.library_playlist, LIB);
        let house = &facts.playlists[&HOUSE];
        assert_eq!((house.class, house.track_count, house.entries.len()), (USER_PLAYLIST, 2, 2));
        assert_eq!(facts.playlists[&DJ].child_count, 1);
        assert_eq!(ids.entries[&HOUSE_PID], vec![(70, SONG_PID), (71, SONG_PID)]);
        assert!(facts.settable.contains(&SONG));

        // Remove one of the two copies: allowed, and its reference resolves to the song.
        let remove = plan(&music, &facts, &ids, "remove", &build::remove_entry(HOUSE, 71));
        assert!(remove.sound(), "{remove:?}");
        assert!(remove.aeprint.contains("delo"), "{}", remove.aeprint);
        // Deleting the folder: refused, since a playlist is in it.
        let delete = plan(&music, &facts, &ids, "delete DJ", &build::delete_empty_folder(DJ));
        assert!(delete.check.is_err());
        // Only reads, each through the firewall, ever reached Music.
        assert!(music.sent.borrow().iter().all(|e| check_read(e).is_ok()));
    }

    /// A `whose parent` read that comes back empty for a folder rbxport knows
    /// holds playlists is refused, never taken as an empty folder.
    #[test]
    fn a_folder_the_two_reads_disagree_about_is_refused() {
        let music = Fake { sent: RefCell::new(Vec::new()) };
        let ticked: HashSet<u64> = [DJ_PID].into_iter().collect();
        let known = Known { ticked: ticked.clone(), children: [(DJ_PID, 3)].into_iter().collect(), entries: HashMap::new(), ..Known::default() };
        assert!(read_facts(&music, &[DJ_PID], &[], &known).is_err());
        let unknown = Known { ticked, children: HashMap::new(), entries: HashMap::new(), ..Known::default() };
        assert!(read_facts(&music, &[DJ_PID], &[], &unknown).is_err());
    }

    #[test]
    fn an_empty_playlist_reads_as_empty() {
        let music = Fake { sent: RefCell::new(Vec::new()) };
        let known = Known { ticked: [EMPTY_PID].into_iter().collect(), children: HashMap::new(), entries: [(EMPTY_PID, 0)].into_iter().collect(), ..Known::default() };
        let (facts, ids) = read_facts(&music, &[EMPTY_PID], &[], &known).unwrap();
        let empty = &facts.playlists[&EMPTY];
        assert_eq!((empty.track_count, empty.entries.len()), (0, 0));
        assert_eq!(ids.entries[&EMPTY_PID], vec![]);
        // Counted empty by Apple Event, listed with entries by iTunesLibrary:
        // refused for a delete, which relies on it being empty.
        let disagree = Known { entries: [(EMPTY_PID, 4)].into_iter().collect(), reads: Reads::Delete, ..known };
        assert!(read_facts(&music, &[EMPTY_PID], &[], &disagree).is_err());
        // Any other edit (an Append after removing every entry, say) reads
        // Music's empty playlist: iTunesLibrary lags.
        let (facts, _) = read_facts(&music, &[EMPTY_PID], &[], &Known { reads: Reads::Contents, ..disagree }).unwrap();
        assert_eq!(facts.playlists[&EMPTY].track_count, 0);
    }

    #[test]
    fn an_index_reference_is_the_entry_at_that_place_and_an_id_one_the_entry_with_that_id() {
        let mut ids = Ids::default();
        ids.playlists.insert(HOUSE_PID, HOUSE);
        ids.entries.insert(HOUSE_PID, vec![(3, 0xA), (1, 0xB), (2, 0xC)]);
        ids.index();
        // `track 3 of P` is the third in play order, not entry id 3.
        assert_eq!(ids.expected(&build::entry_at_index(HOUSE, 3)), Some(0xC));
        assert_eq!(ids.expected(&build::entry_at_index(HOUSE, 1)), Some(0xA));
        assert_eq!(ids.expected(&build::entry(HOUSE, 3)), Some(0xA));
        // Out of range, of another playlist, or of another form: nothing.
        for desc in [build::entry_at_index(HOUSE, 0), build::entry_at_index(HOUSE, 4), build::entry_at_index(DJ, 1), build::entry_range(HOUSE, 1, 2)] {
            assert_eq!(ids.expected(&desc), None, "{desc:?}");
        }
    }

    #[test]
    fn a_reference_that_resolves_to_something_else_is_flagged() {
        let probe = Probe {
            reference: "track id 70 of user playlist id 900".into(),
            track: true,
            library: false,
            expected: Some(SONG_PID),
            persistent_id: Ok("0000000000002222".into()),
            class: Ok("cFlT".into()),
            name: Ok("x".into()),
        };
        assert_eq!(probe.outcome(), Outcome::Mismatch);
        let failed = Probe { persistent_id: Err("no such object".into()), ..probe.clone() };
        assert_eq!(failed.outcome(), Outcome::Mismatch);
        let unknown = Probe { expected: None, ..probe };
        assert_eq!(unknown.outcome(), Outcome::Unverified);
    }

    /// Plans changes to one real playlist and probes them; sends only reads.
    /// `RBXPORT_SHADOW_PLAYLIST=<persistent ID> cargo test --lib real_shadow -- --ignored --nocapture`.
    /// Music must be open; the first run asks for Automation access.
    #[test]
    #[ignore = "reads the real Music library through Apple Events"]
    fn real_shadow() {
        let Ok(pid) = std::env::var("RBXPORT_SHADOW_PLAYLIST") else { return };
        let pid = parse_hex(pid.trim()).unwrap();
        let export = crate::itunes_link::read_export(crate::itunes_link::Detail::Entries).unwrap();
        let playlist = export.playlists.iter().find(|p| p.id == pid).expect("no such playlist");
        let tracks: Vec<u64> = playlist.items.iter().copied().take(2).collect();
        let known = Known::from_playlists(&export.playlists, [pid].into_iter().collect());
        let music = RealMusic;
        let started = Instant::now();
        let (facts, ids) = read_facts(&music, &[pid], &tracks, &known).unwrap();
        eprintln!("facts read in {:?}", started.elapsed());
        let id = ids.playlists[&pid];
        let entries = &ids.entries[&pid];
        let mut planned = Vec::new();
        if let Some((entry, _)) = entries.first() {
            planned.push(plan(&music, &facts, &ids, "remove the first entry", &build::remove_entry(id, *entry)));
        }
        if let Some(track) = tracks.first() {
            let track = ids.tracks[track];
            planned.push(plan(&music, &facts, &ids, "append its first track again", &build::append(facts.library_playlist, track, id)));
            planned.push(plan(
                &music,
                &facts,
                &ids,
                "set that track's rating to 60",
                &build::set_track_field(facts.library_playlist, track, crate::music_firewall::code::RATING, Desc::Int(60)),
            ));
        }
        planned.push(plan(&music, &facts, &ids, "rename it", &build::rename(build::user_playlist(id), &format!("{} (shadow)", playlist.name))));
        planned.push(plan(&music, &facts, &ids, "delete it while it has entries (must be refused)", &build::delete_empty_playlist(id)));
        // Emptying a playlist is one remove per entry.
        for (entry, _) in entries {
            planned.push(plan(&music, &facts, &ids, "remove an entry (emptying it, before a delete)", &build::remove_entry(id, *entry)));
        }
        let mut sound = true;
        for p in &planned {
            sound &= p.check.is_err() || p.sound();
            eprintln!("\n== {} ==\ncheck: {:?}\nnot sent\n{}", p.what, p.check, p.aeprint);
            for probe in &p.probes {
                eprintln!(
                    "  {} -> {:?} {:?} {:?} expected {:?} {:?}",
                    probe.reference,
                    probe.persistent_id,
                    probe.class,
                    probe.name,
                    probe.expected.map(hex),
                    probe.outcome()
                );
            }
        }
        assert!(sound, "a reference did not resolve to what was meant");
    }
}
