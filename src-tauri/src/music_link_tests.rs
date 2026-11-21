#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::cast_possible_wrap, clippy::cast_possible_truncation, reason = "test fixtures with small numbers")]

use super::*;
use crate::music_link::Removal;
use crate::music_firewall::code::{
    ARTIST, CLASS, CLOUD_STATUS, COUNT, DATA, DELETE, DUPLICATE, FORM_ID, FORM_INDEX, FORM_RANGE, FORM_TEST, GENIUS, GET, ID, LIBRARY_PLAYLIST, MAKE,
    MOVE, NAME, NEW, PERSISTENT_ID, PLAYLIST, PROPERTIES, PROPERTY, SET, SMART, SOURCE, SPECIAL_KIND, TO, TRACK,
};
use crate::music_firewall::{CheckedRead, Desc, MusicProcess, ObjectSpecifier};
use std::cell::{Cell, RefCell};
use std::sync::Arc;

const SRC: i64 = 61;
const SRC_PID: u64 = 0xC5B5;
const LIB: i64 = 62;

#[derive(Clone)]
struct P {
    id: i64,
    pid: u64,
    name: String,
    parent: Option<u64>,
    class: Code,
    special: Code,
    smart: bool,
    entries: Vec<(i64, u64)>,
}

#[derive(Clone)]
struct T {
    id: i64,
    pid: u64,
    cloud: Code,
    artist: &'static str,
}

/// What the Fake does wrong when sent an event, to test the read-backs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// A Remove takes the entry after the one named.
    WrongEntry,
    /// A Remove takes the first entry too.
    TwoRemoved,
    /// A Remove takes another copy of the same track instead.
    OtherCopy,
    /// An Append goes to Loose instead.
    AppendElsewhere,
    /// An Append answers an entry id one past the one it made.
    WrongAnswer,
    /// An Append is made where meant, but answered as an entry of Loose.
    AnswersElsewhere,
    /// A Create in a folder lands at the top level.
    CreateAtTop,
    /// A Create makes two.
    CreateTwice,
    /// While the event is sent, another playlist (Loose) goes elsewhere.
    PlaylistGone,
    /// While the event is sent, a playlist is made elsewhere.
    PlaylistAdded,
    /// A Rename renames Disco instead.
    RenameOther,
    /// The change is applied, then answered with an error.
    ErrorAfter,
    /// The send times out, the change applied or not.
    Timeout { applied: bool },
    /// A Remove deletes the track from the library too.
    DeletesLibraryTrack,
    /// A Remove deletes the library track while iCloud adds another: the
    /// library's size stays the same.
    SwapsLibraryTrack,
    /// iCloud adds a track to the library as the event is sent.
    ICloudAdd,
    /// Another device deletes an unrelated track from the library as the
    /// event is sent.
    OtherDeviceDelete,
    /// Music quits and opens again right after the change: the read-back
    /// goes to a process that is gone.
    Relaunch,
    /// A range move lands reversed.
    Reversed,
    /// A range move is answered and does nothing.
    Ignored,
    /// A range move moves only its first entry.
    Single,
    /// A range move drops its last entry.
    DropsEntry,
    /// A range move deletes its first track from the library too.
    MoveDeletesLibraryTrack,
    /// The event is refused with an error, and nothing changes.
    Refuses,
}

/// A Music library in memory, answering the reads rbxport sends the way
/// Music 1.5.6 does, with its quirks: "no such object" for every track of
/// an empty playlist, and no `whose parent`. Changes reach it only through
/// [`TestEnv::send`], one checked event at a time, and it applies them.
struct Fake {
    playlists: RefCell<Vec<P>>,
    tracks: RefCell<Vec<T>>,
    /// How far the test clock moves per read.
    per_read: Duration,
    clock: Cell<Duration>,
    reads: Cell<usize>,
    /// Count reads of every track of a playlist: one per fresh facts read.
    facts_reads: Cell<usize>,
    /// The journal must exist before the first probe.
    journal: RefCell<Option<PathBuf>>,
    probed_before_journal: Cell<bool>,
    /// After this many reads, a track is added to the playlist with this id:
    /// a change made on the phone mid-edit.
    change_after: RefCell<Option<(usize, i64)>>,
    /// The link reads as paused once this many reads have been made.
    pause_after: Cell<Option<usize>>,
    /// Changes applied so far.
    sends: Cell<usize>,
    /// The fault on the send with this number (1-based).
    fault: Cell<Option<(usize, Fault)>>,
    /// The next id Music gives a new entry or playlist.
    next_id: Cell<i64>,
    /// A change arrived with no journal line before it saying it was about
    /// to be sent.
    sent_unjournalled: Cell<bool>,
    /// The running Music: a read for any other is refused, as the sender does.
    process: Cell<MusicProcess>,
    /// Music's own renumbering (reorder spikes R6, R7): every read of a
    /// playlist's entry ids finds them moved on by one among the copies of
    /// each track, as if they had swapped since the last read.
    swap_copies: Cell<bool>,
}

const HOUSE: u64 = 0xA1;
const DJ: u64 = 0xD1;
const DISCO: u64 = 0xA2;
const SMARTLIST: u64 = 0xA3;
const LOOSE: u64 = 0xA4;
const EMPTYDIR: u64 = 0xD2;
const BIG: u64 = 0xA5;

fn track_pid(n: u64) -> u64 {
    0x7000 + n
}

fn library() -> Fake {
    let p = |id, pid, name: &str, parent, class, special, entries: Vec<(i64, u64)>| P {
        id,
        pid,
        name: name.into(),
        parent,
        class,
        special,
        smart: false,
        entries,
    };
    let entries = |first: i64, tracks: &[u64]| tracks.iter().enumerate().map(|(i, t)| (first + i as i64, track_pid(*t))).collect();
    let mut playlists = vec![
        p(100, DJ, "DJ", None, FOLDER_PLAYLIST, SPECIAL_FOLDER, vec![]),
        // HOUSE holds track 2 twice.
        p(101, HOUSE, "HOUSE", Some(DJ), USER_PLAYLIST, SPECIAL_NONE, entries(1000, &[1, 2, 3, 2])),
        p(102, DISCO, "Disco", Some(DJ), USER_PLAYLIST, SPECIAL_NONE, entries(2000, &[4])),
        p(103, SMARTLIST, "Smart", Some(DJ), USER_PLAYLIST, SPECIAL_NONE, vec![]),
        p(104, LOOSE, "Loose", None, USER_PLAYLIST, SPECIAL_NONE, entries(3000, &[5])),
        p(105, EMPTYDIR, "Empty", Some(DJ), FOLDER_PLAYLIST, SPECIAL_FOLDER, vec![]),
        p(106, BIG, "Big", Some(DJ), USER_PLAYLIST, SPECIAL_NONE, entries(4000, &(1..=60).map(|n| n % 5 + 1).collect::<Vec<_>>())),
    ];
    playlists[3].smart = true;
    let tracks = (1..=9).map(|n| T { id: 5000 + n as i64, pid: track_pid(n), cloud: *b"kUpl", artist: "A" }).collect();
    Fake {
        playlists: RefCell::new(playlists),
        tracks: RefCell::new(tracks),
        per_read: Duration::ZERO,
        clock: Cell::new(Duration::ZERO),
        reads: Cell::new(0),
        facts_reads: Cell::new(0),
        journal: RefCell::new(None),
        probed_before_journal: Cell::new(false),
        change_after: RefCell::new(None),
        pause_after: Cell::new(None),
        sends: Cell::new(0),
        fault: Cell::new(None),
        next_id: Cell::new(8000),
        sent_unjournalled: Cell::new(false),
        process: Cell::new(MusicProcess { pid: 7, launched_ms: 7 }),
        swap_copies: Cell::new(false),
    }
}

fn spec(desc: &Desc) -> &ObjectSpecifier {
    match desc {
        Desc::Object(s) => s,
        other => panic!("not a specifier: {other:?}"),
    }
}

fn whose_text(s: &ObjectSpecifier) -> String {
    let Desc::Typed { fields, .. } = &s.key else { panic!("not a whose") };
    match &fields[2].1 {
        Desc::Text(t) => t.clone(),
        Desc::Enum(c) => crate::music_firewall::show(*c),
        other => panic!("{other:?}"),
    }
}

fn not_found() -> AppError {
    AppError::new(ErrorKind::NotFound, "no such object").with_detail("error -1728")
}

impl Fake {
    fn playlist(&self, id: i64) -> Option<P> {
        self.playlists.borrow().iter().find(|p| p.id == id).cloned()
    }

    fn tick(&self) {
        self.reads.set(self.reads.get() + 1);
        self.clock.set(self.clock.get() + self.per_read);
        let due = self.change_after.borrow().filter(|(at, _)| self.reads.get() >= *at);
        if let Some((_, id)) = due {
            *self.change_after.borrow_mut() = None;
            if let Some(p) = self.playlists.borrow_mut().iter_mut().find(|p| p.id == id) {
                p.entries.push((9999, track_pid(9)));
            }
        }
    }

    fn snapshot(&self) -> MusicSnapshot {
        let playlists = self
            .playlists
            .borrow()
            .iter()
            .map(|p| MusicPlaylist {
                id: p.pid,
                parent: p.parent,
                name: p.name.clone(),
                kind: if p.class == FOLDER_PLAYLIST {
                    MusicPlaylistKind::Folder
                } else if p.smart {
                    MusicPlaylistKind::Smart
                } else {
                    MusicPlaylistKind::Playlist
                },
                items: p.entries.iter().map(|(_, t)| *t).collect(),
            })
            .collect();
        // Every track has a file here, unless a test says otherwise.
        let files = self.playlists.borrow().iter().flat_map(|p| p.entries.iter().map(|(_, t)| (*t, Some(PathBuf::from(format!("/m/{t:X}.mp3")))))).collect();
        MusicSnapshot { playlists, files }
    }

    fn answer(&self, event: &AppleEvent) -> AppResult<Desc> {
        let direct = event.direct.as_ref().unwrap();
        if event.id == COUNT {
            let of = spec(direct);
            let class = event.params.iter().find(|(k, _)| *k == NEW).map(|(_, v)| v.clone());
            return Ok(Desc::Int(match (of.class, class) {
                (SOURCE, Some(Desc::Type(PLAYLIST))) => self.playlists.borrow().len() as i64,
                (PLAYLIST, Some(Desc::Type(TRACK))) => {
                    let Desc::Int(id) = of.key else { panic!() };
                    self.playlist(id).map_or(0, |p| p.entries.len() as i64)
                }
                (LIBRARY_PLAYLIST, Some(Desc::Type(TRACK))) => self.tracks.borrow().len() as i64,
                other => panic!("count {other:?}"),
            }));
        }
        assert_eq!(event.id, GET);
        let prop = spec(direct);
        assert_eq!(prop.class, PROPERTY);
        let Desc::Type(property) = prop.key else { panic!() };
        let of = spec(&prop.container);
        let text = |s: String| Ok(Desc::Text(s));
        let hexed = |pid: u64| Desc::Text(hex(pid));
        let list = |v: Vec<Desc>| Ok(Desc::List(v));
        match (of.class, of.form) {
            (SOURCE, FORM_TEST) => match property {
                ID => list(vec![Desc::Int(SRC)]),
                PERSISTENT_ID => list(vec![hexed(SRC_PID)]),
                _ => panic!(),
            },
            (LIBRARY_PLAYLIST, FORM_INDEX) => list(vec![Desc::Int(LIB)]),
            (PLAYLIST, FORM_TEST) => {
                let wanted = whose_text(of);
                list(self.playlists.borrow().iter().filter(|p| hex(p.pid) == wanted).map(|p| Desc::Int(p.id)).collect())
            }
            (PLAYLIST, FORM_INDEX) => {
                let all = self.playlists.borrow();
                list(match property {
                    ID => all.iter().map(|p| Desc::Int(p.id)).collect(),
                    PERSISTENT_ID => all.iter().map(|p| hexed(p.pid)).collect(),
                    CLASS => all.iter().map(|p| Desc::Type(p.class)).collect(),
                    SPECIAL_KIND => all.iter().map(|p| Desc::Enum(p.special)).collect(),
                    other => panic!("every playlist {other:?}"),
                })
            }
            (USER_PLAYLIST, FORM_INDEX) => {
                let all = self.playlists.borrow();
                let users = all.iter().filter(|p| p.class == USER_PLAYLIST);
                list(match property {
                    PERSISTENT_ID => users.map(|p| hexed(p.pid)).collect(),
                    SMART => users.map(|p| Desc::Bool(p.smart)).collect(),
                    other => panic!("every user playlist {other:?}"),
                })
            }
            (TRACK, FORM_TEST) => self.tracks_whose(of, property),
            (TRACK, FORM_INDEX) => {
                let Desc::Int(id) = spec(&of.container).key else { panic!() };
                if property == ID && self.swap_copies.get() {
                    self.swap_copies_of(id);
                }
                let p = self.playlist(id).ok_or_else(not_found)?;
                if p.entries.is_empty() {
                    return Err(not_found());
                }
                if let Desc::Int(k) = of.key {
                    return entry_at_place(&p, k, property);
                }
                if property == ID {
                    self.facts_reads.set(self.facts_reads.get() + 1);
                }
                list(match property {
                    ID => p.entries.iter().map(|(e, _)| Desc::Int(*e)).collect(),
                    PERSISTENT_ID => p.entries.iter().map(|(_, t)| hexed(*t)).collect(),
                    other => panic!("every track {other:?}"),
                })
            }
            (PROPERTY, _) => {
                // `persistent ID of parent of playlist id N`.
                let Desc::Int(id) = spec(&of.container).key else { panic!() };
                match self.playlist(id).and_then(|p| p.parent) {
                    Some(parent) => text(hex(parent)),
                    None => Err(not_found()),
                }
            }
            (_, FORM_ID) => {
                let Desc::Int(id) = of.key else { panic!() };
                // A probe names its object with no source in its chain; every
                // facts read goes through the library source.
                if property == PERSISTENT_ID && !through_source(&of.container) && self.journal.borrow().as_ref().is_some_and(|j| !j.exists()) {
                    self.probed_before_journal.set(true);
                }
                match of.class {
                    TRACK => {
                        let container = spec(&of.container);
                        let Desc::Int(cid) = container.key else { panic!() };
                        let pid = if container.class == LIBRARY_PLAYLIST {
                            let t = self.tracks.borrow().iter().find(|t| t.id == id).cloned().ok_or_else(not_found)?;
                            if property == CLOUD_STATUS {
                                return Ok(Desc::Enum(t.cloud));
                            }
                            if property == ARTIST {
                                return Ok(Desc::Text(t.artist.into()));
                            }
                            t.pid
                        } else {
                            let p = self.playlist(cid).ok_or_else(not_found)?;
                            p.entries.iter().find(|(e, _)| *e == id).map(|(_, t)| *t).ok_or_else(not_found)?
                        };
                        match property {
                            PERSISTENT_ID => text(hex(pid)),
                            CLASS => Ok(Desc::Type(*b"cFlT")),
                            NAME => text(format!("track {pid:X}")),
                            other => panic!("track {other:?}"),
                        }
                    }
                    LIBRARY_PLAYLIST => match property {
                        PERSISTENT_ID => text(hex(5)),
                        CLASS => Ok(Desc::Type(LIBRARY_PLAYLIST)),
                        NAME => text("Library".into()),
                        other => panic!("library {other:?}"),
                    },
                    _ => {
                        let p = self.playlist(id).ok_or_else(not_found)?;
                        if of.class != PLAYLIST && of.class != p.class {
                            return Err(not_found());
                        }
                        match property {
                            PERSISTENT_ID => text(hex(p.pid)),
                            CLASS => Ok(Desc::Type(p.class)),
                            SPECIAL_KIND => Ok(Desc::Enum(p.special)),
                            SMART => Ok(Desc::Bool(p.smart)),
                            GENIUS => Ok(Desc::Bool(false)),
                            NAME => text(p.name.clone()),
                            other => panic!("playlist {other:?}"),
                        }
                    }
                }
            }
            other => panic!("read of {other:?} {}", crate::music_firewall::show(property)),
        }
    }
}

impl Fake {
    /// `every track of library playlist whose persistent ID (or artist) is …`.
    fn tracks_whose(&self, of: &ObjectSpecifier, property: Code) -> AppResult<Desc> {
        let wanted = whose_text(of);
        let Desc::Typed { fields, .. } = &of.key else { panic!() };
        let by_artist = matches!(&fields[1].1, Desc::Object(p) if p.key == Desc::Type(ARTIST));
        let tracks = self.tracks.borrow();
        let found: Vec<Desc> = tracks
            .iter()
            .filter(|t| if by_artist { t.artist == wanted } else { hex(t.pid) == wanted })
            .map(|t| match property {
                PERSISTENT_ID => Desc::Text(hex(t.pid)),
                NAME => Desc::Text(format!("track {:X}", t.pid)),
                _ => Desc::Int(t.id),
            })
            .collect();
        // As Music may: "no such object" for a `whose` that matches none.
        if found.is_empty() {
            return Err(not_found());
        }
        Ok(Desc::List(found))
    }
}

/// `track k of P`: one entry, by its place in play order.
fn entry_at_place(p: &P, k: i64, property: Code) -> AppResult<Desc> {
    let (_, pid) = usize::try_from(k - 1).ok().and_then(|at| p.entries.get(at).copied()).ok_or_else(not_found)?;
    match property {
        PERSISTENT_ID => Ok(Desc::Text(hex(pid))),
        CLASS => Ok(Desc::Type(*b"cFlT")),
        NAME => Ok(Desc::Text(format!("track {pid:X}"))),
        other => panic!("track {other:?}"),
    }
}

fn id_of(desc: &Desc) -> i64 {
    match spec(desc).key {
        Desc::Int(id) => id,
        ref other => panic!("not by id: {other:?}"),
    }
}

impl Fake {
    /// Moves each entry id of playlist `id` on to the next copy of its
    /// track (the last copy's to the first).
    fn swap_copies_of(&self, id: i64) {
        let mut all = self.playlists.borrow_mut();
        let Some(p) = all.iter_mut().find(|p| p.id == id) else { return };
        let mut by_track: HashMap<u64, Vec<usize>> = HashMap::new();
        for (i, (_, t)) in p.entries.iter().enumerate() {
            by_track.entry(*t).or_default().push(i);
        }
        for at in by_track.values().filter(|at| at.len() > 1) {
            let ids: Vec<i64> = at.iter().map(|i| p.entries[*i].0).collect();
            for (k, i) in at.iter().enumerate() {
                p.entries[*i].0 = ids[(k + 1) % ids.len()];
            }
        }
    }

    /// Gives every entry of playlist `id` a new id, in order: Music
    /// renumbering by itself (reorder spikes, between R1 and R2).
    fn renumber(&self, id: i64) {
        for (e, _) in &mut self.playlists.borrow_mut().iter_mut().find(|p| p.id == id).unwrap().entries {
            *e += 500;
        }
    }

    fn new_id(&self) -> i64 {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        id
    }

    fn pid_of_playlist(&self, id: i64) -> u64 {
        self.playlist(id).unwrap().pid
    }

    /// One change event, as Music would apply it (with this send's fault).
    fn apply(&self, event: &AppleEvent) -> AppResult<Desc> {
        self.tick();
        let n = self.sends.get() + 1;
        self.sends.set(n);
        // The journal says this event is about to be sent before it is.
        if let Some(path) = self.journal.borrow().as_ref() {
            let pending = std::fs::read_to_string(path).ok().and_then(|t| t.lines().last().map(str::to_owned)).and_then(|l| serde_json::from_str::<JournalLine>(&l).ok());
            if !matches!(pending, Some(JournalLine::Event { sent: Some(Pending::Pending), .. })) {
                self.sent_unjournalled.set(true);
            }
        }
        let fault = self.fault.get().filter(|(at, _)| *at == n).map(|(_, f)| f);
        let timeout = || AppError::new(ErrorKind::Conflict, "Music did not answer a change.").with_detail("AppleEvent timed out. (-1712)");
        if fault == Some(Fault::Timeout { applied: false }) {
            return Err(timeout());
        }
        if fault == Some(Fault::Refuses) {
            return Err(AppError::new(ErrorKind::Conflict, format!("{} change.", crate::music_sender::REFUSED)).with_detail("error -1708"));
        }
        let answer = self.change(event, fault)?;
        if fault == Some(Fault::Relaunch) {
            self.process.set(MusicProcess { pid: 8, launched_ms: 8 });
        }
        if fault == Some(Fault::ICloudAdd) {
            self.tracks.borrow_mut().push(T { id: 5999, pid: track_pid(99), cloud: *b"kMat", artist: "A" });
        }
        if fault == Some(Fault::PlaylistGone) {
            self.playlists.borrow_mut().retain(|p| p.pid != LOOSE);
        }
        if fault == Some(Fault::PlaylistAdded) {
            self.playlists.borrow_mut().push(P { id: 299, pid: 0x2999, name: "Phone".into(), parent: None, class: USER_PLAYLIST, special: SPECIAL_NONE, smart: false, entries: vec![] });
        }
        if fault == Some(Fault::OtherDeviceDelete) {
            self.tracks.borrow_mut().retain(|t| t.pid != track_pid(97));
        }
        match fault {
            Some(Fault::ErrorAfter) => Err(AppError::new(ErrorKind::Conflict, format!("{} change.", crate::music_sender::REFUSED)).with_detail("error -10000")),
            Some(Fault::Timeout { .. }) => Err(timeout()),
            _ => Ok(answer),
        }
    }

    fn change(&self, event: &AppleEvent, fault: Option<Fault>) -> AppResult<Desc> {
        let param = |key: Code| event.params.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone());
        let direct = event.direct.clone();
        let source = || Desc::Object(Box::new(ObjectSpecifier { class: SOURCE, form: FORM_ID, key: Desc::Int(SRC), container: Desc::Null }));
        match event.id {
            DELETE => {
                let target = direct.unwrap();
                let s = spec(&target);
                let id = id_of(&target);
                if s.class != TRACK {
                    // A Music that took a deleted playlist's songs with it.
                    if fault == Some(Fault::DeletesLibraryTrack) {
                        let gone: Vec<u64> = self.playlists.borrow().iter().filter(|p| p.id == id).flat_map(|p| p.entries.iter().map(|(_, t)| *t)).collect();
                        self.tracks.borrow_mut().retain(|t| !gone.contains(&t.pid));
                    }
                    self.playlists.borrow_mut().retain(|p| p.id != id);
                    return Ok(Desc::Null);
                }
                let mut all = self.playlists.borrow_mut();
                let p = all.iter_mut().find(|p| p.id == id_of(&s.container)).ok_or_else(not_found)?;
                let mut at = p.entries.iter().position(|(e, _)| *e == id).ok_or_else(not_found)?;
                if fault == Some(Fault::WrongEntry) {
                    at = (at + 1) % p.entries.len();
                }
                if fault == Some(Fault::OtherCopy) {
                    let track = p.entries[at].1;
                    at = (0..p.entries.len()).find(|&i| i != at && p.entries[i].1 == track).unwrap();
                }
                let (_, track) = p.entries.remove(at);
                if fault == Some(Fault::TwoRemoved) && !p.entries.is_empty() {
                    p.entries.remove(0);
                }
                if matches!(fault, Some(Fault::DeletesLibraryTrack | Fault::SwapsLibraryTrack)) {
                    self.tracks.borrow_mut().retain(|t| t.pid != track);
                }
                if fault == Some(Fault::SwapsLibraryTrack) {
                    self.tracks.borrow_mut().push(T { id: 5998, pid: track_pid(98), cloud: *b"kMat", artist: "A" });
                }
                Ok(Desc::Null)
            }
            DUPLICATE => {
                let track = self.tracks.borrow().iter().find(|t| t.id == id_of(direct.as_ref().unwrap())).unwrap().pid;
                let meant = id_of(&param(TO).unwrap());
                let to = if fault == Some(Fault::AppendElsewhere) { 104 } else { meant };
                let entry = self.new_id();
                self.playlists.borrow_mut().iter_mut().find(|p| p.id == to).ok_or_else(not_found)?.entries.push((entry, track));
                let answered = if fault == Some(Fault::WrongAnswer) { entry + 1 } else { entry };
                let named = if fault == Some(Fault::AnswersElsewhere) { 104 } else { meant };
                Ok(build::by_id(*b"cFlT", answered, build::by_id(USER_PLAYLIST, named, source())))
            }
            MAKE => {
                let Some(Desc::Type(class)) = param(NEW) else { panic!() };
                let Some(Desc::Record(fields)) = param(PROPERTIES) else { panic!() };
                let Desc::Text(name) = fields[0].1.clone() else { panic!() };
                let parent = param(TO).map(|f| self.pid_of_playlist(id_of(&f))).filter(|_| fault != Some(Fault::CreateAtTop));
                let special = if class == FOLDER_PLAYLIST { SPECIAL_FOLDER } else { SPECIAL_NONE };
                let copies = if fault == Some(Fault::CreateTwice) { 2 } else { 1 };
                let mut made = 0;
                for _ in 0..copies {
                    made = self.new_id();
                    let pid = 0xE000 + made.cast_unsigned();
                    self.playlists.borrow_mut().push(P { id: made, pid, name: name.clone(), parent, class, special, smart: false, entries: vec![] });
                }
                Ok(build::by_id(class, made, source()))
            }
            SET => {
                let Some(Desc::Text(name)) = param(DATA) else { panic!() };
                let id = if fault == Some(Fault::RenameOther) { 102 } else { id_of(&spec(direct.as_ref().unwrap()).container) };
                self.playlists.borrow_mut().iter_mut().find(|p| p.id == id).ok_or_else(not_found)?.name = name;
                Ok(Desc::Null)
            }
            MOVE if matches!(&direct, Some(Desc::Object(spec)) if spec.form == FORM_RANGE) => {
                let range = direct.unwrap();
                let spec = spec(&range);
                let Desc::Typed { fields, .. } = &spec.key else { panic!() };
                let bound = |d: &Desc| match self::spec(d).key {
                    Desc::Int(i) => usize::try_from(i - 1).unwrap(),
                    ref other => panic!("{other:?}"),
                };
                let (first, last) = (bound(&fields[0].1), bound(&fields[1].1));
                let id = id_of(&spec.container);
                let mut all = self.playlists.borrow_mut();
                let p = all.iter_mut().find(|p| p.id == id).ok_or_else(not_found)?;
                if fault == Some(Fault::Ignored) {
                    return Ok(Desc::Null);
                }
                let last = if fault == Some(Fault::Single) { first } else { last };
                let mut moved: Vec<(i64, u64)> = p.entries.drain(first..=last).collect();
                if fault == Some(Fault::Reversed) {
                    moved.reverse();
                }
                if fault == Some(Fault::DropsEntry) {
                    moved.pop();
                }
                if fault == Some(Fault::MoveDeletesLibraryTrack) {
                    let gone = moved[0].1;
                    self.tracks.borrow_mut().retain(|t| t.pid != gone);
                }
                // Moved entries get new ids (spike R1).
                for (entry, _) in &mut moved {
                    *entry = self.new_id();
                }
                p.entries.extend(moved);
                Ok(Desc::Null)
            }
            MOVE => {
                let folder = self.pid_of_playlist(id_of(&param(TO).unwrap()));
                let id = id_of(direct.as_ref().unwrap());
                self.playlists.borrow_mut().iter_mut().find(|p| p.id == id).ok_or_else(not_found)?.parent = Some(folder);
                Ok(Desc::Null)
            }
            other => panic!("the Fake was sent {}", crate::music_firewall::show(other)),
        }
    }
}

impl Music for Fake {
    fn process(&self) -> Option<MusicProcess> {
        Some(self.process.get())
    }

    fn read(&self, read: &CheckedRead<'_>, to: MusicProcess) -> AppResult<Desc> {
        if to != self.process.get() {
            return Err(AppError::new(ErrorKind::Conflict, "Music was quit or relaunched since it was read."));
        }
        self.tick();
        self.answer(read.event())
    }
}

/// What happens in Music between two events of an edit.
type Between = Box<dyn Fn(&Fake)>;

struct TestEnv {
    music: Fake,
    snapshot: Arc<MusicSnapshot>,
    /// The Fake read again by [`Env::refresh`], once it was asked to be.
    fresh: RefCell<Option<Arc<MusicSnapshot>>>,
    start: Instant,
    gate: Result<(), String>,
    backup: Result<Duration, String>,
    backups_asked: RefCell<Vec<Duration>>,
    paused: bool,
    ages: RefCell<Vec<Duration>>,
    version: Option<MusicVersion>,
    /// Stop is pressed once this many events have been sent.
    stop_after: Option<usize>,
    /// What the pipeline saved at once (holds, a suspension).
    persisted: RefCell<Vec<LinkStore>>,
    /// Each `sent` call: done, total, the expectation.
    progress: RefCell<Vec<(usize, usize, Option<Expectation>)>>,
    /// Runs after event `.0` was sent and read back: the world moving on
    /// between events.
    between: Option<(usize, Between)>,
    /// What Music confirmed that the library read (`snapshot`) doesn't
    /// show yet (b2).
    pending: RefCell<Vec<crate::music_pending::Awaited>>,
}

impl Env for TestEnv {
    fn music(&self) -> &dyn Music {
        &self.music
    }
    fn snapshot(&self) -> Arc<MusicSnapshot> {
        self.fresh.borrow().clone().unwrap_or_else(|| Arc::clone(&self.snapshot))
    }
    fn refresh(&self) -> Result<(), String> {
        *self.fresh.borrow_mut() = Some(Arc::new(self.music.snapshot()));
        Ok(())
    }
    fn wait(&self, how_long: Duration) {
        self.music.clock.set(self.music.clock.get() + how_long);
    }
    fn gate(&self, _identity: Option<&Identity>) -> Result<(), String> {
        self.gate.clone()
    }
    fn backup(&self, within: Duration, _identity: &Identity) -> Result<Duration, String> {
        self.backups_asked.borrow_mut().push(within);
        self.backup.clone()
    }
    fn paused(&self) -> bool {
        self.paused || self.music.pause_after.get().is_some_and(|n| self.music.reads.get() >= n)
    }
    fn now(&self) -> Instant {
        self.start + self.music.clock.get()
    }
    fn checked_at(&self, age: Duration) {
        self.ages.borrow_mut().push(age);
    }
    fn version(&self) -> Option<MusicVersion> {
        self.version.clone()
    }
    fn send(&self, change: &CheckedChange<'_>) -> AppResult<Desc> {
        self.music.apply(change.event())
    }
    fn stop_requested(&self) -> bool {
        self.stop_after.is_some_and(|n| self.music.sends.get() >= n)
    }
    fn persist(&self, link: &LinkStore) -> Result<(), String> {
        self.persisted.borrow_mut().push(link.clone());
        Ok(())
    }
    fn pending(&self) -> Vec<crate::music_pending::Awaited> {
        self.pending.borrow().clone()
    }
    fn sent(&self, done: usize, total: usize, expect: Option<Expectation>) {
        self.progress.borrow_mut().push((done, total, expect));
        if let Some((at, between)) = &self.between {
            if *at == done {
                between(&self.music);
            }
        }
    }
    fn newest_backup(&self) -> Option<String> {
        Some("/Backups/Music backups/202611141200".into())
    }
}

fn env() -> TestEnv {
    env_with(library())
}

fn env_with(music: Fake) -> TestEnv {
    let snapshot = Arc::new(music.snapshot());
    TestEnv {
        music,
        snapshot,
        fresh: RefCell::new(None),
        start: Instant::now(),
        gate: Ok(()),
        backup: Ok(Duration::ZERO),
        backups_asked: RefCell::new(Vec::new()),
        paused: false,
        ages: RefCell::new(Vec::new()),
        version: Passed::default().0.into_iter().next(),
        stop_after: None,
        persisted: RefCell::new(Vec::new()),
        progress: RefCell::new(Vec::new()),
        between: None,
        pending: RefCell::new(Vec::new()),
    }
}

/// Editing on, DJ and Loose ticked, and this Music's version not yet
/// checked: every edit is checked and kept in shadow, never sent.
fn link() -> LinkStore {
    let identity = Identity { source: 1, library_url: "/Music/Library.musiclibrary".into() };
    LinkStore { mode: Mode::Shadow, ticks: vec![DJ, LOOSE], identity: Some(identity), passed: Passed(Vec::new()), ..LinkStore::default() }
}

fn journal() -> (tempfile::TempDir, Journal) {
    let dir = tempfile::tempdir().unwrap();
    let journal = Journal::at(dir.path());
    (dir, journal)
}

fn lines(journal: &Journal) -> Vec<JournalLine> {
    std::fs::read_to_string(journal.path())
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// Nothing past the checks was journalled: no begin, no event.
fn nothing_begun(journal: &Journal) -> bool {
    lines(journal).iter().all(|l| matches!(l, JournalLine::Refused { .. }))
}

fn request(env: &TestEnv, edit: MusicEdit) -> EditRequest {
    let expected = match &edit {
        MusicEdit::CreatePlaylist { parent, .. } | MusicEdit::CreateFolder { parent, .. } => vec![Expected::of(&env.snapshot, *parent).unwrap()],
        other => other.touched().into_iter().map(|id| Expected::of(&env.snapshot, Some(id)).unwrap()).collect(),
    };
    EditRequest { request: uuid::Uuid::new_v4().to_string(), edit, expected, confirmed: None, purpose: Purpose::Window }
}

fn confirmed(mut request: EditRequest, count: u64) -> EditRequest {
    request.confirmed = Some(Confirmation { count });
    request
}

fn refused(report: &Report) -> &str {
    match &report.verdict {
        Verdict::Refused { reason } => reason,
        other => panic!("not refused: {other:?} {:?}", report.checks),
    }
}

fn sound(report: &Report) -> bool {
    match report.verdict {
        Verdict::Checked { sound, .. } => sound,
        ref other => panic!("not checked: {other:?} {:?}", report.checks),
    }
}

#[test]
fn an_append_is_checked_probed_and_journalled_and_nothing_changes() {
    let env = env();
    let (_dir, journal) = journal();
    *env.music.journal.borrow_mut() = Some(journal.path().to_path_buf());
    let before = env.music.snapshot();
    let request = request(&env, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7), track_pid(8)] });
    let report = run(&env, &mut link(), &journal, &request);
    assert!(sound(&report), "{report:?}");
    assert_eq!(report.events.len(), 2);
    assert!(report.events.iter().all(|e| e.check.is_ok()));
    assert_eq!(env.music.snapshot(), before, "shadow mode changes nothing");
    let lines = lines(&journal);
    assert!(matches!(lines.first(), Some(JournalLine::Begin { .. })));
    assert!(matches!(lines.last(), Some(JournalLine::End { .. })));
    assert_eq!(lines.len(), 4);
    assert!(!env.music.probed_before_journal.get(), "the begin line is written before any probe");
    assert_eq!(env.backups_asked.borrow().as_slice(), &[Duration::from_secs(24 * 3600)]);
}

#[test]
fn read_only_refuses_before_anything_is_read_or_journalled() {
    let env = env();
    let (_dir, journal) = journal();
    let mut store = link();
    store.mode = Mode::ReadOnly;
    let request = request(&env, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7)] });
    let report = run(&env, &mut store, &journal, &request);
    assert!(refused(&report).contains("Send edits to Music is off"));
    assert_eq!(env.music.reads.get(), 0);
    assert!(!journal.path().exists());
}

#[test]
fn a_paused_link_and_a_repeated_request_are_refused() {
    let mut env = env();
    let (_dir, journal) = journal();
    let mut store = link();
    let request = request(&env, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7)] });
    env.paused = true;
    assert!(refused(&run(&env, &mut store, &journal, &request)).contains("paused"));
    env.paused = false;
    assert!(sound(&run(&env, &mut store, &journal, &request)));
    assert!(refused(&run(&env, &mut store, &journal, &request)).contains("already"));
}

#[test]
fn only_ticked_plain_playlists_and_folders_are_targets() {
    let env = env();
    let (_dir, journal) = journal();
    let mut store = LinkStore { mode: Mode::Shadow, ticks: vec![HOUSE, SMARTLIST, EMPTYDIR], ..LinkStore::default() };
    let r = |edit| request(&env, edit);
    assert!(refused(&run(&env, &mut store, &journal, &r(MusicEdit::Append { playlist: DISCO, tracks: vec![track_pid(1)] }))).contains("ticked"));
    assert!(refused(&run(&env, &mut store, &journal, &r(MusicEdit::Append { playlist: SMARTLIST, tracks: vec![track_pid(1)] }))).contains("Smart"));
    let mut store = link();
    assert!(refused(&run(&env, &mut store, &journal, &r(MusicEdit::Move { id: EMPTYDIR, into: DJ }))).contains("Only playlists"));
    assert!(refused(&run(&env, &mut store, &journal, &r(MusicEdit::Append { playlist: DJ, tracks: vec![track_pid(1)] }))).contains("folder"));
    assert!(nothing_begun(&journal));
    // Each refusal past the version and library gate is journalled.
    assert_eq!(lines(&journal).len(), 4);
}

#[test]
fn a_playlist_that_changed_in_music_is_refused_before_the_journal() {
    let env = env();
    let (_dir, journal) = journal();
    let request = request(&env, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7)] });
    // The phone adds a track after the window drew HOUSE.
    env.music.playlists.borrow_mut()[1].entries.push((1999, track_pid(9)));
    let report = run(&env, &mut link(), &journal, &request);
    assert!(refused(&report).contains("changed in Music"));
    assert_eq!(report.events, Vec::new());
    assert!(nothing_begun(&journal));
}

#[test]
fn a_renamed_playlist_is_refused() {
    let env = env();
    let (_dir, journal) = journal();
    let request = request(&env, MusicEdit::Rename { id: HOUSE, name: "HOUSE 2".into() });
    env.music.playlists.borrow_mut()[1].name = "House".into();
    assert!(refused(&run(&env, &mut link(), &journal, &request)).contains("renamed"));
}

#[test]
fn a_name_in_another_unicode_form_is_the_same_name() {
    let mut music = library();
    music.playlists.get_mut()[1].name = "Cafe\u{301}".into();
    let mut env = env_with(music);
    let mut snapshot = (*env.snapshot).clone_for_test();
    snapshot.playlists[1].name = "Caf\u{e9}".into();
    env.snapshot = Arc::new(snapshot);
    let (_dir, journal) = journal();
    let request = request(&env, MusicEdit::Rename { id: HOUSE, name: "x".into() });
    assert!(sound(&run(&env, &mut link(), &journal, &request)));
}

#[test]
fn removing_the_second_copy_of_a_track_names_that_entry_and_goes_last_first() {
    let env = env();
    let (_dir, journal) = journal();
    // HOUSE is 1, 2, 3, 2: remove the second 2 (position 3) and the 1.
    let edit = MusicEdit::Remove {
        playlist: HOUSE,
        entries: vec![Entry { position: 0, track: track_pid(1) }, Entry { position: 3, track: track_pid(2) }],
    };
    let report = run(&env, &mut link(), &journal, &request(&env, edit));
    assert!(sound(&report), "{report:?}");
    assert!(report.events[0].aeprint.contains("1003"), "{}", report.events[0].aeprint);
    assert!(report.events[1].aeprint.contains("1000"), "{}", report.events[1].aeprint);
    assert_eq!(report.events[1].outcome, EventOutcome::DependsOnEarlier);
}

#[test]
fn a_position_that_holds_another_track_is_refused() {
    let env = env();
    let (_dir, journal) = journal();
    let edit = MusicEdit::Remove { playlist: HOUSE, entries: vec![Entry { position: 1, track: track_pid(3) }] };
    assert!(refused(&run(&env, &mut link(), &journal, &request(&env, edit))).contains("no longer where"));
}

#[test]
fn a_large_removal_asks_once_with_its_count() {
    let env = env();
    let (_dir, journal) = journal();
    // Big holds n % 5 + 1 for n in 1..=60: position i holds (i + 1) % 5 + 1.
    let entries: Vec<Entry> = (0..25).map(|i| Entry { position: i, track: track_pid(u64::from(i + 1) % 5 + 1) }).collect();
    let ask = request(&env, MusicEdit::Remove { playlist: BIG, entries });
    let report = run(&env, &mut link(), &journal, &ask);
    assert!(matches!(report.verdict, Verdict::NeedsConfirmation { count: 25, .. }), "{report:?}");
    assert_eq!(env.music.reads.get(), 0, "asked before Music is read");
    let mut again = confirmed(ask, 25);
    again.request = "another".into();
    assert!(sound(&run(&env, &mut link(), &journal, &again)));
}

#[test]
fn deleting_a_playlist_is_one_event_whatever_it_holds() {
    let env = env();
    let (_dir, journal) = journal();
    let ask = request(&env, MusicEdit::DeletePlaylist { id: BIG });
    let report = run(&env, &mut link(), &journal, &ask);
    assert!(matches!(report.verdict, Verdict::NeedsConfirmation { count: 60, .. }));
    let report = run(&env, &mut link(), &journal, &confirmed(ask, 60));
    assert!(sound(&report), "{report:?}");
    assert_eq!(report.events.len(), 1);
    assert!(report.events[0].aeprint.contains("delo") && report.events[0].aeprint.contains("cUsP"), "{}", report.events[0].aeprint);
}

#[test]
fn no_event_is_checked_against_facts_older_than_five_seconds() {
    // Every event is checked by the firewall against `MAX_FACT_AGE`; this
    // checks the pipeline's own, tighter bound by its clock.
    let mut music = library();
    music.per_read = Duration::from_millis(250);
    let env = env_with(music);
    let (_dir, journal) = journal();
    let entries: Vec<Entry> = (0..20).map(|i| Entry { position: i, track: track_pid(u64::from(i + 1) % 5 + 1) }).collect();
    let report = run(&env, &mut link(), &journal, &request(&env, MusicEdit::Remove { playlist: BIG, entries }));
    assert!(sound(&report), "{report:?}");
    assert_eq!(report.events.len(), 20);
}

#[test]
fn every_delete_asks_once_with_its_count_and_needs_a_backup_from_the_last_day() {
    let env = env();
    let (_dir, journal) = journal();
    let mut store = link();
    let ask = request(&env, MusicEdit::DeletePlaylist { id: DISCO });
    let report = run(&env, &mut store, &journal, &ask);
    // It says the playlist's song stays in the library: no delete reads as losing music.
    assert!(matches!(&report.verdict, Verdict::NeedsConfirmation { count: 1, text } if text.contains("(1 song)? The song stays in your library.")), "{report:?}");
    let mut yes = confirmed(ask, 1);
    yes.request = "b".into();
    assert!(sound(&run(&env, &mut store, &journal, &yes)));
    assert_eq!(env.backups_asked.borrow().last(), Some(&Duration::from_secs(24 * 3600)));
}

#[test]
fn a_playlist_delete_says_its_songs_stay_and_names_none_of_them() {
    let env = env();
    let (_dir, journal) = journal();
    let report = run(&env, &mut link(), &journal, &confirmed(request(&env, MusicEdit::DeletePlaylist { id: DISCO }), 1));
    assert!(sound(&report), "{report:?}");
    assert!(report.what.contains("its songs stay in your library"), "{}", report.what);
    assert!(report.events.iter().all(|e| e.tracks.is_empty()), "{:?}", report.events);
}

#[test]
fn settings_and_requests_from_before_the_typed_confirmation_was_dropped_still_load() {
    let store: LinkStore = serde_json::from_str(r#"{"mode":"shadow","ticks":["A1"],"deletes":[1,2],"requests":[]}"#).unwrap();
    assert_eq!(store.ticks, vec![0xA1]);
    let request: EditRequest = serde_json::from_str(
        r#"{"request":"r","edit":{"kind":"deletePlaylist","id":"A2"},"expected":[],"confirmed":{"count":1,"typedName":"Disco"}}"#,
    )
    .unwrap();
    assert_eq!(request.confirmed, Some(Confirmation { count: 1 }));
}

#[test]
fn no_backup_no_edit() {
    let mut env = env();
    env.backup = Err("the disk is full".into());
    let (_dir, journal) = journal();
    let report = run(&env, &mut link(), &journal, &request(&env, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7)] }));
    assert!(refused(&report).contains("disk is full"));
    assert!(nothing_begun(&journal));
    // The shadow log keeps why: a backup that failed is the reason given.
    match lines(&journal).as_slice() {
        [JournalLine::Refused { reason, checks, edit, expected, .. }] => {
            assert!(reason.contains("disk is full"));
            assert!(checks.iter().any(|c| c.name == "backup" && !c.passed));
            // What was asked, and against what, so a refusal can be told from the journal.
            assert!(matches!(edit, Some(MusicEdit::Append { playlist: HOUSE, .. })), "{edit:?}");
            assert_eq!(expected.len(), 1);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_track_icloud_does_not_know_yet_is_not_added() {
    let mut music = library();
    music.tracks.get_mut()[6].cloud = *b"kUnk";
    let env = env_with(music);
    let (_dir, journal) = journal();
    let report = run(&env, &mut link(), &journal, &request(&env, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7)] }));
    assert!(refused(&report).contains("iCloud"));
}

#[test]
fn a_playlist_held_by_a_shrink_alert_is_read_only() {
    let env = env();
    let mut store = link();
    let alert = ShrinkAlert { id: HOUSE, name: "HOUSE".into(), before: 40, after: Some(3), sent_edit: false };
    store.hold_shrink(HOUSE, "HOUSE", &alert_reason(&alert), 40);
    assert!(store.suspended.is_none(), "a shrink by no edit rbxport sent holds the playlist only");
    let (_dir, journal) = journal();
    let report = run(&env, &mut store, &journal, &request(&env, MusicEdit::Rename { id: HOUSE, name: "x".into() }));
    assert!(refused(&report).contains("lost 37 entries"), "{report:?}");
}

#[test]
fn a_failed_version_or_library_check_is_reported_and_the_rest_still_runs_in_shadow() {
    let mut env = env();
    env.gate = Err("Music 1.6 has not been tested".into());
    let (_dir, journal) = journal();
    let report = run(&env, &mut link(), &journal, &request(&env, MusicEdit::Rename { id: HOUSE, name: "x".into() }));
    assert!(!sound(&report));
    assert_eq!(report.events.len(), 1);
    assert!(report.checks.iter().any(|c| c.name == "music" && !c.passed));
}

#[test]
fn a_create_goes_ahead_beside_a_sibling_made_since_but_not_in_a_folder_moved_or_renamed() {
    let env = env();
    let (_dir, journal) = journal();
    let report = run(&env, &mut link(), &journal, &request(&env, MusicEdit::CreatePlaylist { parent: None, name: "New".into() }));
    assert!(sound(&report), "{report:?}");
    let report = run(&env, &mut link(), &journal, &request(&env, MusicEdit::CreateFolder { parent: Some(DJ), name: "Sub".into() }));
    assert!(sound(&report), "{report:?}");
    // A playlist appears at the top, or in the folder, after the window drew
    // it (a Create just sent, iTunesLibrary not caught up): a Create only
    // adds, so it goes ahead.
    let at_top = request(&env, MusicEdit::CreatePlaylist { parent: None, name: "New 2".into() });
    let in_dj = request(&env, MusicEdit::CreatePlaylist { parent: Some(DJ), name: "Sub 2".into() });
    env.music.playlists.borrow_mut().push(P { id: 200, pid: 0xEE, name: "Phone".into(), parent: None, class: USER_PLAYLIST, special: SPECIAL_NONE, smart: false, entries: vec![] });
    env.music.playlists.borrow_mut().push(P { id: 203, pid: 0xED, name: "Made".into(), parent: Some(DJ), class: USER_PLAYLIST, special: SPECIAL_NONE, smart: false, entries: vec![] });
    assert!(sound(&run(&env, &mut link(), &journal, &at_top)));
    assert!(sound(&run(&env, &mut link(), &journal, &in_dj)));
    // The folder renamed since: refused, as its state isn't what was shown.
    let renamed = request(&env, MusicEdit::CreatePlaylist { parent: Some(DJ), name: "Sub 3".into() });
    env.music.playlists.borrow_mut().iter_mut().find(|p| p.pid == DJ).unwrap().name = "DJ 2".into();
    assert!(refused(&run(&env, &mut link(), &journal, &renamed)).contains("renamed or moved"));
}

#[test]
fn a_top_level_create_goes_ahead_whatever_itunes_library_lists_at_the_top() {
    // As on the real library: iTunesLibrary lists a playlist Music no longer
    // has, and hides a built-in smart playlist Music lists.
    let mut env = env();
    let mut snapshot = env.music.snapshot();
    snapshot.playlists.push(MusicPlaylist { id: 0xEF, parent: None, name: "Spoken Text".into(), kind: MusicPlaylistKind::Playlist, items: vec![] });
    env.snapshot = Arc::new(snapshot);
    let smart = P { id: 201, pid: 0xF0, name: "Favourite Songs".into(), parent: None, class: USER_PLAYLIST, special: SPECIAL_NONE, smart: true, entries: vec![] };
    env.music.playlists.borrow_mut().push(smart);
    let (_dir, journal) = journal();
    let report = run(&env, &mut link(), &journal, &request(&env, MusicEdit::CreatePlaylist { parent: None, name: "New".into() }));
    assert!(sound(&report), "{report:?}");
    // A top-level playlist moved into a folder since: a Move to the top
    // level isn't sent, so the top's check is a Create's, which goes ahead.
    let ask = request(&env, MusicEdit::CreatePlaylist { parent: None, name: "New".into() });
    env.music.playlists.borrow_mut().iter_mut().find(|p| p.pid == LOOSE).unwrap().parent = Some(DJ);
    assert!(sound(&run(&env, &mut link(), &journal, &ask)));
}

#[test]
fn a_move_or_rename_reads_a_folder_by_identity_and_only_a_delete_counts_what_it_holds() {
    // A playlist made in DJ since the window's read (one iTunesLibrary
    // hasn't listed yet, say): a Move into DJ and a Rename of DJ go ahead,
    // since what DJ holds is not what they change.
    let made_since = |env: &TestEnv| env.music.playlists.borrow_mut().push(P { id: 202, pid: 0xF1, name: "New".into(), parent: Some(DJ), class: USER_PLAYLIST, special: SPECIAL_NONE, smart: false, entries: vec![] });
    for edit in [MusicEdit::Move { id: LOOSE, into: DJ }, MusicEdit::Rename { id: DJ, name: "Sets".into() }] {
        let env = self::env();
        let (_dir, journal) = self::journal();
        let ask = request(&env, edit);
        made_since(&env);
        assert!(sound(&run(&env, &mut link(), &journal, &ask)));
    }
    // DJ renamed or moved since still refuses them.
    let env = self::env();
    let (_dir, journal) = self::journal();
    let ask = request(&env, MusicEdit::Move { id: LOOSE, into: DJ });
    env.music.playlists.borrow_mut().iter_mut().find(|p| p.pid == DJ).unwrap().name = "Elsewhere".into();
    assert!(refused(&run(&env, &mut link(), &journal, &ask)).contains("renamed or moved"));
    // Deleting a folder still counts what it holds, by two reads.
    let env = self::env();
    let (_dir, journal) = self::journal();
    let ask = confirmed(request(&env, MusicEdit::DeleteFolder { id: DJ }), 0);
    made_since(&env);
    let report = run(&env, &mut link(), &journal, &ask);
    assert!(refused(&report).contains("disagree"), "{report:?}");
}

#[test]
fn each_event_names_the_tracks_it_acts_on() {
    let env = env();
    let (_dir, journal) = journal();
    let report = run(&env, &mut link(), &journal, &request(&env, MusicEdit::Remove { playlist: HOUSE, entries: vec![Entry { position: 1, track: track_pid(2) }] }));
    assert!(sound(&report), "{report:?}");
    let title = format!("track {:X}", track_pid(2));
    assert_eq!(report.events[0].tracks, vec![title.clone()]);
    let journalled = lines(&journal).into_iter().find_map(|l| match l {
        JournalLine::Event { tracks, .. } => Some(tracks),
        _ => None,
    });
    assert_eq!(journalled, Some(vec![title]));
    // A line journalled before titles were is still read.
    let old = r#"{"line":"event","request":"r","n":1,"what":"x","aeprint":"","check":{"Ok":null},"outcome":"matched"}"#;
    assert!(matches!(serde_json::from_str::<JournalLine>(old), Ok(JournalLine::Event { tracks, .. }) if tracks.is_empty()));
}

#[test]
fn moving_a_playlist_into_a_folder_and_renaming_a_folder_are_checked() {
    let env = env();
    let (_dir, journal) = journal();
    let report = run(&env, &mut link(), &journal, &request(&env, MusicEdit::Move { id: LOOSE, into: EMPTYDIR }));
    assert!(sound(&report), "{report:?}");
    let report = run(&env, &mut link(), &journal, &request(&env, MusicEdit::Rename { id: DJ, name: "Sets".into() }));
    assert!(sound(&report), "{report:?}");
    assert!(report.events[0].aeprint.contains("cFoP"));
}

#[test]
fn only_an_empty_folder_can_be_deleted() {
    let env = env();
    let (_dir, journal) = journal();
    let report = run(&env, &mut link(), &journal, &confirmed(request(&env, MusicEdit::DeleteFolder { id: EMPTYDIR }), 0));
    assert!(sound(&report), "{report:?}");
    let report = run(&env, &mut link(), &journal, &confirmed(request(&env, MusicEdit::DeleteFolder { id: DJ }), 0));
    assert!(refused(&report).contains("firewall"), "{report:?}");
}

#[test]
fn a_shadow_begin_with_no_end_leaves_nothing_indeterminate() {
    let (_dir, journal) = journal();
    let env = env();
    journal
        .write(&begin(&env, "r", false))
        .unwrap();
    // A torn line from a crash mid-write is skipped.
    std::fs::OpenOptions::new().append(true).open(journal.path()).unwrap().write_all(b"{\"line\":\"ev").unwrap();
    assert_eq!(journal.unfinished_sends().unwrap(), Vec::new());
}

fn end(request: &str) -> JournalLine {
    JournalLine::End { request: request.into(), outcome: EndOutcome::Completed, ended_at: String::new(), ms: 0, reads: 0, version_off: None, reorder_off: None }
}

fn begin(env: &TestEnv, request: &str, sends: bool) -> JournalLine {
    JournalLine::Begin {
        v: JOURNAL_VERSION,
        request: request.into(),
        mode: Mode::Shadow,
        sends,
        not_sent: None,
        at: String::new(),
        what: String::new(),
        edit: MusicEdit::DeletePlaylist { id: HOUSE },
        expected: vec![Expected::of(&env.snapshot, Some(HOUSE)).unwrap()],
        state: vec![],
        checks: vec![],
        plan: None,
    }
}

#[test]
fn a_sending_begin_with_no_end_leaves_its_playlist_indeterminate_even_after_a_torn_line() {
    let (_dir, journal) = journal();
    let env = env();
    journal.write(&begin(&env, "done", true)).unwrap();
    journal.write(&end("done")).unwrap();
    journal.write(&begin(&env, "cut", true)).unwrap();
    // A crash tore the next line; the line written after it is still read.
    std::fs::OpenOptions::new().append(true).open(journal.path()).unwrap().write_all(b"{\"line\":\"ev").unwrap();
    journal.write(&begin(&env, "after", true)).unwrap();
    let open = journal.unfinished_sends().unwrap();
    assert_eq!(open.iter().map(|(r, _)| r.as_str()).collect::<Vec<_>>(), ["cut", "after"]);
    assert_eq!(open[0].1, vec![HOUSE]);
    // A line that is whole but unreadable, not the torn last one, is an error.
    std::fs::OpenOptions::new().append(true).open(journal.path()).unwrap().write_all(b"{\"line\":\"what\"}\n").unwrap();
    journal.write(&end("after")).unwrap();
    assert!(journal.unfinished_sends().is_err());
}

#[test]
fn every_event_is_checked_against_facts_at_most_five_seconds_old() {
    for per_read in [50, 150, 300] {
        let mut music = library();
        music.per_read = Duration::from_millis(per_read);
        let env = env_with(music);
        let (_dir, journal) = journal();
        let report = run(&env, &mut link(), &journal, &empty_big(&env));
        assert!(sound(&report), "{per_read} ms: {report:?}");
        assert_eq!(report.events.len(), 60);
        let ages = env.ages.borrow();
        assert_eq!(ages.len(), 60);
        assert!(ages.iter().all(|a| *a <= FRESH), "{per_read} ms: {:?}", ages.iter().max());
    }
}

#[test]
fn music_too_slow_to_check_one_event_on_fresh_facts_is_refused_not_retried_for_ever() {
    let mut music = library();
    // Reading the facts alone takes longer than they stay fresh.
    music.per_read = Duration::from_secs(2);
    let env = env_with(music);
    let (_dir, journal) = journal();
    let report = run(&env, &mut link(), &journal, &empty_big(&env));
    assert!(refused(&report).contains("too slowly"), "{report:?}");
    assert!(matches!(lines(&journal).last(), Some(JournalLine::End { outcome: EndOutcome::Refused { .. }, .. })));
}

#[test]
fn in_shadow_a_later_chunk_is_compared_with_the_state_first_shown() {
    let mut music = library();
    music.per_read = Duration::from_millis(250);
    let env = env_with(music);
    let (_dir, journal) = journal();
    let ask = empty_big(&env);
    // The phone adds to Big once the first chunk has been checked.
    *env.music.change_after.borrow_mut() = Some((env.music.reads.get() + 60, 106));
    let report = run(&env, &mut link(), &journal, &ask);
    assert!(refused(&report).contains("during the edit"), "{report:?}");
    assert!(!report.events.is_empty() && report.events.len() < 60);
}

#[test]
fn a_paused_link_stops_between_events() {
    let mut music = library();
    music.pause_after = Cell::new(Some(5));
    let env = env_with(music);
    let (_dir, journal) = journal();
    let report = run(&env, &mut link(), &journal, &confirmed(request(&env, MusicEdit::DeletePlaylist { id: BIG }), 60));
    assert!(refused(&report).contains("paused"), "{report:?}");
}

#[test]
fn the_expected_state_comes_from_the_snapshot() {
    let env = env();
    match Expected::of(&env.snapshot, Some(HOUSE)).unwrap() {
        Expected::Playlist { count, order, parent, .. } => {
            assert_eq!((count, parent), (4, Some(DJ)));
            assert_eq!(order, order_hash([1, 2, 3, 2].map(track_pid)));
            assert_ne!(order, order_hash([1, 2, 2, 3].map(track_pid)));
        }
        other => panic!("{other:?}"),
    }
    match Expected::of(&env.snapshot, Some(DJ)).unwrap() {
        Expected::Folder { children, .. } => assert_eq!(children.len(), 5),
        other => panic!("{other:?}"),
    }
    let ticked = link().ticked(&env.snapshot);
    assert!(ticked.contains(&HOUSE) && ticked.contains(&BIG) && ticked.contains(&LOOSE) && ticked.contains(&DJ));
}

#[test]
fn the_link_store_round_trips_and_is_absent_until_saved() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(LinkStore::load(dir.path()).unwrap(), None);
    let mut store = link();
    store.remember("x");
    store.save(dir.path()).unwrap();
    assert_eq!(LinkStore::load(dir.path()).unwrap(), Some(store));
}

/// `send_change` is named only by the sender, the sandbox, and one call in
/// `music_link.rs`: `RealEnv::send`, which every sent event goes through
/// (§9.13 item 2).
#[test]
fn nothing_else_names_send_change() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut offenders = Vec::new();
    for entry in walk(&dir) {
        let name = entry.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
        if name == "music_sender.rs" || name == "music_sandbox.rs" || name == "music_link_tests.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&entry).unwrap_or_default();
        let allowed = usize::from(name == "music_link.rs");
        if text.matches("send_change").count() != allowed {
            offenders.push(entry);
        }
    }
    assert_eq!(offenders, Vec::<PathBuf>::new());
    let link = std::fs::read_to_string(dir.join("music_link.rs")).unwrap();
    let call: Vec<&str> = link.lines().filter(|l| l.contains("send_change")).map(str::trim).collect();
    assert_eq!(call, ["crate::music_sender::send_change(change)"], "the one call is RealEnv::send's");
    let before = &link[..link.find("crate::music_sender::send_change(change)").unwrap()];
    let send = before.rfind("fn send(&self, change: &CheckedChange<'_>)").unwrap();
    assert!(before.rfind("impl<R: tauri::Runtime> Env for RealEnv<R>").unwrap() < send && !before[send..].contains("\n    }\n"), "it is inside RealEnv::send");
}

/// The sender sends through one `send`, which checks the process first.
#[test]
fn the_sender_sends_reads_and_changes_through_one_checked_send() {
    let sender = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/music_sender.rs")).unwrap();
    let lines: Vec<&str> = sender.lines().map(str::trim).collect();
    // `send(` is defined once and called from send_read and send_change only.
    let calls: Vec<&&str> = lines.iter().filter(|l| l.starts_with("send(")).collect();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls.iter().any(|l| l.starts_with("send(read.event()")));
    assert!(calls.iter().any(|l| l.starts_with("send(change.event()")));
    assert_eq!(sender.matches("fn send(").count(), 1);
    let body = &sender[sender.find("fn send(").unwrap()..];
    assert!(body.find("music_process() != Some(to)").unwrap() < body.find("build(event, to)").unwrap(), "the process is checked before the event is built");
}

/// Tests that talk to the real Music are ignored unless asked for, and ask
/// for an environment variable naming what they may touch: each test whose
/// own text reaches `RealMusic` (or the sandbox's runner over it).
#[test]
fn real_music_tests_are_ignored_and_need_a_variable() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut seen = 0;
    for name in ["music_shadow.rs", "music_sandbox.rs"] {
        let text = std::fs::read_to_string(dir.join(name)).unwrap();
        for block in text.split("#[test]").skip(1) {
            // The test's own attributes and body: up to the next item at the left margin.
            let end = block.find("\n}\n").map_or(block.len(), |at| at + 3);
            let body = &block[..end];
            if !(body.contains("RealMusic") || body.contains("Run {") || body.contains("sandbox_folder")) {
                continue;
            }
            seen += 1;
            assert!(body.contains("#[ignore"), "{name}: a test reaching the real Music is not #[ignore]: {}", &body[..body.len().min(200)]);
            assert!(body.contains("env::var"), "{name}: a test reaching the real Music reads no variable: {}", &body[..body.len().min(200)]);
        }
    }
    assert!(seen >= 2, "the rule checked no test: {seen}");
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().filter_map(Result::ok) {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
    out
}

trait CloneForTest {
    fn clone_for_test(&self) -> MusicSnapshot;
}

impl CloneForTest for MusicSnapshot {
    fn clone_for_test(&self) -> MusicSnapshot {
        MusicSnapshot { playlists: self.playlists.clone(), files: self.files.clone() }
    }
}

fn through_source(desc: &Desc) -> bool {
    match desc {
        Desc::Object(s) => s.class == SOURCE || through_source(&s.container),
        _ => false,
    }
}

#[test]
fn a_ticked_playlist_that_shrinks_or_vanishes_raises_an_alert_held_until_checked() {
    let before = library().snapshot();
    let mut after = before.clone_for_test();
    // Big loses 30 of 60; HOUSE (4) loses 1; Disco vanishes; Loose is not ticked here.
    after.playlists[6].items.truncate(30);
    after.playlists[1].items.pop();
    after.playlists.remove(2);
    let ticked: HashSet<u64> = [BIG, HOUSE, DISCO].into_iter().collect();
    let raised = shrink_alerts(&before, &after, &ticked, &mut Vec::new(), Instant::now());
    let ids: Vec<u64> = raised.iter().map(|a| a.id).collect();
    assert_eq!(ids, [DISCO, BIG]);
    assert_eq!(raised[0].after, None);
    assert_eq!(alert_reason(&raised[0]), "it is gone from Music.");
    assert_eq!(alert_reason(&raised[1]), "it lost 30 entries in Music (60 before).");
    // A small playlist losing more than half alerts too.
    assert!(shrank(4, 1) && !shrank(4, 2) && !shrank(100, 80) && shrank(100, 79) && shrank(1000, 899));
}

#[test]
fn the_journal_times_each_check_and_event_and_counts_every_apple_event() {
    let mut music = library();
    music.per_read = Duration::from_millis(10);
    let env = env_with(music);
    let (_dir, journal) = journal();
    let report = run(&env, &mut link(), &journal, &request(&env, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7), track_pid(8)] }));
    assert!(sound(&report), "{report:?}");
    let lines = lines(&journal);
    let (ended_at, total, reads) = match lines.last() {
        Some(JournalLine::End { ended_at, ms, reads, .. }) => (ended_at.clone(), *ms, *reads),
        other => panic!("{other:?}"),
    };
    assert_ne!(ended_at, "");
    assert_eq!(reads, env.music.reads.get() as u64, "every read the edit sent is counted");
    assert_eq!(total, 10 * reads, "the whole edit is timed on the edit's clock");
    let events: Vec<(String, u64, u64)> = lines
        .iter()
        .filter_map(|l| match l {
            JournalLine::Event { at, ms, reads, .. } => Some((at.clone(), *ms, *reads)),
            _ => None,
        })
        .collect();
    assert_eq!(events.len(), 2);
    assert!(events.iter().all(|(at, ms, reads)| !at.is_empty() && *reads > 0 && *ms == 10 * reads), "{events:?}");
    let checks: u64 = report.checks.iter().map(|c| c.ms).sum();
    assert!(report.checks.iter().any(|c| c.name == "music state" && c.ms > 0), "{:?}", report.checks);
    assert!(checks <= total);
}

#[test]
fn journal_lines_written_before_timing_still_read() {
    let (_dir, journal) = journal();
    let old = concat!(
        r#"{"line":"begin","v":1,"request":"old","mode":"shadow","sends":true,"at":"","what":"","edit":{"kind":"deletePlaylist","id":"0000000000000001"},"expected":[],"state":[],"checks":[{"name":"mode","passed":true,"detail":""}]}"#,
        "\n",
        r#"{"line":"event","request":"old","n":1,"what":"x","aeprint":"","check":{"Ok":null},"outcome":"matched"}"#,
        "\n",
        r#"{"line":"end","request":"old","outcome":{"kind":"completed"}}"#,
        "\n",
    );
    std::fs::write(journal.path(), old).unwrap();
    journal.write(&end("later")).unwrap();
    assert_eq!(journal.unfinished_sends().unwrap(), Vec::new());
}

#[test]
fn an_edit_with_no_recorded_library_takes_no_backup_and_is_refused() {
    let env = env();
    let (_dir, journal) = journal();
    let mut link = LinkStore { identity: None, ..link() };
    let report = run(&env, &mut link, &journal, &request(&env, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7)] }));
    assert!(refused(&report).contains("No library was recorded"), "{report:?}");
    assert!(env.backups_asked.borrow().is_empty());
}

#[test]
fn an_edit_that_waited_for_a_backup_says_so() {
    let mut env = env();
    env.backup = Ok(Duration::from_secs(14));
    let (_dir, journal) = journal();
    let report = run(&env, &mut link(), &journal, &request(&env, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7)] }));
    let backup = report.checks.iter().find(|c| c.name == "backup").unwrap();
    assert!(backup.detail.contains("waited 14 s"), "{backup:?}");
}

#[test]
fn a_background_job_runs_once_at_a_time_and_its_flag_clears_even_after_a_panic() {
    static FLAG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let first = app::once(&FLAG, move || {
        let _ = wait.recv();
        panic!("the job failed");
    })
    .unwrap();
    assert!(app::once(&FLAG, || {}).is_none(), "a second job does not start while the first runs");
    go.send(()).unwrap();
    assert!(first.join().is_err());
    assert!(app::once(&FLAG, || {}).unwrap().join().is_ok(), "the flag was cleared by the panic");
}

fn taken(name: &str, matched: bool, library: Option<&str>) -> crate::music_backup::Taken {
    use crate::music_backup::{BundleOutcome, Manifest, Verification};
    let verified = if matched { Verification::Matched } else { Verification::ChangedDuringBackup { playlists: vec![] } };
    let manifest = Manifest {
        format: 1,
        created_at: rbl_core::time::now(),
        library_id: String::new(),
        playlists: 0,
        entries: 0,
        tracks: 0,
        without_file: 0,
        m3u8_files: 0,
        bundle: BundleOutcome::Skipped { reason: String::new() },
        verified,
    };
    crate::music_backup::Taken { path: PathBuf::from(name), manifest, library: library.map(PathBuf::from) }
}

const BUNDLE: &str = "/Music/Library.musiclibrary";

#[test]
fn s7_takes_a_set_once_then_passes_on_it_for_that_library_only() {
    let session = Session::new();
    let takes = Cell::new(0);
    let take = |needed: &dyn Fn() -> bool| {
        assert!(needed());
        takes.set(takes.get() + 1);
        Ok(Some(taken("a", true, Some(BUNDLE))))
    };
    let lib = Path::new(BUNDLE);
    assert_eq!(session.ensure(BACKUP_WITHIN, lib, &take), Ok(Duration::ZERO));
    assert_eq!(session.ensure(BACKUP_WITHIN, lib, &take), Ok(Duration::ZERO));
    assert_eq!(takes.get(), 1);
    // A set of one library does not count for another: a new one is taken,
    // and refused, being of the library Music has open.
    assert!(session.ensure(BACKUP_WITHIN, Path::new("/Other.musiclibrary"), &take).is_err());
    assert_eq!(takes.get(), 2);
    // Nor once it is too old.
    assert!(session.ensure(Duration::ZERO, lib, &take).is_ok());
    assert_eq!(takes.get(), 3);
}

#[test]
fn s7_refuses_a_set_music_changed_during_or_of_an_unknown_library() {
    let session = Session::new();
    let lib = Path::new(BUNDLE);
    assert_eq!(session.ensure(BACKUP_WITHIN, lib, &|_| Ok(Some(taken("a", false, Some(BUNDLE))))), Err(Refusal::Changed));
    // The bundle Music named moved during the take.
    assert!(matches!(session.ensure(BACKUP_WITHIN, lib, &|_| Ok(Some(taken("b", true, None)))), Err(Refusal::Other(_))));
    assert!(matches!(session.ensure(BACKUP_WITHIN, lib, &|_| Ok(Some(taken("c", true, Some("/Other")))) ), Err(Refusal::Other(_))));
    let failed = |_: &dyn Fn() -> bool| Err(AppError::new(ErrorKind::Internal, "disk full"));
    assert_eq!(session.ensure(BACKUP_WITHIN, lib, &failed), Err(Refusal::Other("disk full".into())));
    // Nothing counted: the next edit takes a set.
    let took = Cell::new(false);
    let take = |_: &dyn Fn() -> bool| {
        took.set(true);
        Ok(Some(taken("d", true, Some(BUNDLE))))
    };
    assert!(session.ensure(BACKUP_WITHIN, lib, &take).is_ok());
    assert!(took.get());
}

#[test]
fn s7_passes_on_a_set_another_backup_made_while_it_waited() {
    let session = Session::new();
    let lib = Path::new(BUNDLE);
    // The background backup, or Back Up Now, finished while this one waited.
    let take = |needed: &dyn Fn() -> bool| {
        std::thread::sleep(Duration::from_millis(20));
        session.record(&taken("background", true, Some(BUNDLE)));
        assert!(!needed());
        Ok(None)
    };
    let waited = session.ensure(BACKUP_WITHIN, lib, &take).unwrap();
    assert!(waited >= Duration::from_millis(20), "{waited:?}");
    // With nothing made meanwhile, no set is a refusal.
    assert!(Session::new().ensure(BACKUP_WITHIN, lib, &|_| Ok(None)).is_err());
}

// ---------------------------------------------------------------- sending (§9.13, P4b-1)

/// Removing all 60 entries of Big, last first: a long edit of 60 events.
fn empty_big(env: &TestEnv) -> EditRequest {
    let entries = env.music.playlist(106).unwrap().entries.iter().enumerate()
        .map(|(i, (_, track))| Entry { position: u32::try_from(i).unwrap(), track: *track }).collect();
    confirmed(request(env, MusicEdit::Remove { playlist: BIG, entries }), 60)
}

/// A link that sends: [`link`] with this Music's version checked.
fn sending_link() -> LinkStore {
    LinkStore { passed: Passed::default(), ..link() }
}

/// Runs `edit` on a sending link with the journal watched by the Fake.
fn send(env: &TestEnv, store: &mut LinkStore, edit: MusicEdit) -> (Report, tempfile::TempDir, Journal) {
    let (dir, journal) = self::journal();
    *env.music.journal.borrow_mut() = Some(journal.path().to_path_buf());
    let report = run(env, store, &journal, &request(env, edit));
    assert!(!env.music.sent_unjournalled.get(), "an event reached Music before its journal line");
    (report, dir, journal)
}

fn begin_of(journal: &Journal) -> (bool, Option<String>) {
    lines(journal)
        .into_iter()
        .find_map(|l| match l {
            JournalLine::Begin { sends, not_sent, .. } => Some((sends, not_sent)),
            _ => None,
        })
        .expect("a begin line")
}

fn entries_of(env: &TestEnv, id: i64) -> Vec<u64> {
    env.music.playlist(id).unwrap().entries.iter().map(|(_, t)| *t).collect()
}

fn not_sent_for(store: &LinkStore, edit: &MusicEdit) -> Option<String> {
    let env = self::env();
    let version = env.version.clone();
    not_sent(edit, store, &env.snapshot, version.as_ref(), true, &Purpose::Window, false, &|id| hex(id)).map(|n| n.reason)
}

#[test]
fn a_store_saved_before_the_one_switch_turns_editing_off_once() {
    // Checking only (before sending existed), sending to some playlists, or
    // to all: off either way, turned on again in Settings.
    for old in [
        r#"{"mode":"shadow","ticks":["00000000000000A1"]}"#,
        r#"{"mode":"shadow","ticks":["00000000000000D1"],"send":["00000000000000D1"],"sendTop":true}"#,
        r#"{"mode":"shadow","ticks":["00000000000000D1"],"send":[],"sendTop":false}"#,
    ] {
        let mut store: LinkStore = serde_json::from_str(old).unwrap();
        assert!(store.move_to_one_switch(), "{old}");
        assert_eq!(store.mode, Mode::ReadOnly, "{old}");
        assert!(!store.move_to_one_switch(), "once");
        let saved = serde_json::to_string(&store).unwrap();
        assert!(saved.contains("\"sendsTicked\":true") && !saved.contains("\"send\""), "{saved}");
    }
    // Read-only already: only marked.
    let mut off: LinkStore = serde_json::from_str(r#"{"mode":"readOnly","ticks":[]}"#).unwrap();
    assert!(off.move_to_one_switch());
    assert_eq!(off.mode, Mode::ReadOnly);
    // Saved by this build with sending on: it stays on.
    let saved = serde_json::to_string(&LinkStore { sends_ticked: true, ..link() }).unwrap();
    let mut new: LinkStore = serde_json::from_str(&saved).unwrap();
    assert!(!new.move_to_one_switch());
    assert_eq!(new.mode, Mode::Shadow);
}

#[test]
fn the_send_decision_table() {
    let append = |playlist| MusicEdit::Append { playlist, tracks: vec![track_pid(7)] };
    let remove = |playlist| MusicEdit::Remove { playlist, entries: vec![Entry { position: 0, track: track_pid(1) }] };
    // Under iTunes: ticked, or in a ticked folder.
    let on = |ids: &[u64]| LinkStore { ticks: ids.to_vec(), ..sending_link() };
    let sends = |store: &LinkStore, edit: MusicEdit| not_sent_for(store, &edit).is_none();
    // (iii) Append and Remove: the target, ticked itself or through its folder.
    for edit in [append(HOUSE), remove(HOUSE)] {
        assert!(sends(&on(&[DJ]), edit.clone()), "inherited from the folder");
        assert!(sends(&on(&[HOUSE]), edit.clone()));
        assert!(!sends(&on(&[DISCO, LOOSE]), edit.clone()));
        assert!(not_sent_for(&on(&[]), &edit).unwrap().contains("isn't under iTunes"));
    }
    // Rename: the object itself; a folder's tick does not climb up.
    let rename = |id| MusicEdit::Rename { id, name: "x".into() };
    assert!(sends(&on(&[DJ]), rename(DJ)));
    assert!(sends(&on(&[DJ]), rename(EMPTYDIR)));
    assert!(!sends(&on(&[HOUSE]), rename(DJ)));
    // Move: the playlist and the destination.
    let mv = MusicEdit::Move { id: LOOSE, into: EMPTYDIR };
    assert!(!sends(&on(&[LOOSE]), mv.clone()));
    assert!(!sends(&on(&[EMPTYDIR]), mv.clone()));
    assert!(sends(&on(&[LOOSE, EMPTYDIR]), mv.clone()));
    assert!(sends(&on(&[LOOSE, DJ]), mv));
    // Create: in a folder under iTunes, or at the top level, always.
    let make = |parent| MusicEdit::CreatePlaylist { parent, name: "New".into() };
    let make_folder = |parent| MusicEdit::CreateFolder { parent, name: "New".into() };
    assert!(sends(&on(&[]), make(None)));
    assert!(sends(&on(&[DJ]), make_folder(Some(DJ))));
    assert!(!sends(&on(&[LOOSE]), make_folder(Some(DJ))));
    // (ii) Deletes only with their own switch.
    let all = on(&[DJ, LOOSE]);
    let deleting = LinkStore { send_deletes: true, ..all.clone() };
    for edit in [MusicEdit::DeletePlaylist { id: DISCO }, MusicEdit::DeleteFolder { id: EMPTYDIR }] {
        assert!(not_sent_for(&all, &edit).unwrap().contains("Delete playlists and folders is off"));
        assert!(sends(&deleting, edit));
    }
    // (iv) The version, (v) the library, (vi) the suspension.
    let env = self::env();
    let edit = append(HOUSE);
    let decide = |store: &LinkStore, version: Option<MusicVersion>, gate: bool| not_sent(&edit, store, &env.snapshot, version.as_ref(), gate, &Purpose::Window, false, &|id| hex(id)).map(|n| n.reason);
    let passed = env.version.clone();
    assert_eq!(decide(&all, passed.clone(), true), None);
    let newer = Some(MusicVersion { music: "1.6".into(), os: "25A1".into() });
    assert!(decide(&all, newer, true).unwrap().contains("check first"));
    assert!(decide(&all, None, true).unwrap().contains("check first"));
    assert!(decide(&all, passed.clone(), false).unwrap().contains("library"));
    let suspended = LinkStore { suspended: Some(Suspension { reason: "an edit was cut off".into(), at: String::new() }), ..all.clone() };
    assert!(decide(&suspended, passed.clone(), true).unwrap().contains("suspended: an edit was cut off"));
    let unpassed = LinkStore { passed: Passed(vec![]), ..all };
    assert!(decide(&unpassed, passed, true).unwrap().contains("check first"));
}

#[test]
fn an_edit_sends_only_when_decided_and_says_why_not_otherwise() {
    let env = self::env();
    let (report, _dir, journal) = send(&env, &mut link(), MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7)] });
    let reason = match &report.verdict {
        Verdict::Checked { sound: true, not_sent, check_first: true } if not_sent.starts_with("check first") => not_sent.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(env.music.sends.get(), 0);
    assert_eq!(begin_of(&journal), (false, Some(reason)));
    let (report, _dir, journal) = send(&env, &mut sending_link(), MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7)] });
    assert_eq!(report.verdict, Verdict::Sent { events: 1 });
    assert_eq!(begin_of(&journal), (true, None));
    assert_eq!(entries_of(&env, 101), [1, 2, 3, 2, 7].map(track_pid));
}

/// The decision is the one made at Begin: a switch turned off in the window
/// while the edit runs (the app's store, not the edit's copy) neither stops
/// it nor comes back on when the edit's changes are merged.
#[test]
fn sending_turned_off_while_an_edit_runs_neither_stops_it_nor_comes_back_on() {
    let env = self::env();
    let mut held = sending_link();
    let before = held.clone();
    let mut copy = before.clone();
    held.mode = Mode::ReadOnly;
    let (report, _dir, _journal) = send(&env, &mut copy, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7), track_pid(8), track_pid(9)] });
    assert_eq!(report.verdict, Verdict::Sent { events: 3 });
    held.merge_edit(&before, &copy);
    assert_eq!(held.mode, Mode::ReadOnly);
    assert_eq!(held.requests.len(), 1);
}

#[test]
fn a_move_into_a_folder_not_under_itunes_is_refused() {
    let env = self::env();
    let mut store = LinkStore { ticks: vec![LOOSE], ..sending_link() };
    let (report, _dir, _journal) = send(&env, &mut store, MusicEdit::Move { id: LOOSE, into: EMPTYDIR });
    assert!(refused(&report).contains("Only ticked playlists"), "{report:?}");
    assert_eq!(env.music.sends.get(), 0);
    assert_eq!(env.music.playlist(104).unwrap().parent, None);
}

#[test]
fn a_non_canary_edit_never_sends_while_the_version_is_unpassed() {
    for version in [Some(MusicVersion { music: "1.6".into(), os: "25A1".into() }), None] {
        let mut env = self::env();
        env.version = version;
        let (report, _dir, _journal) = send(&env, &mut sending_link(), MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7)] });
        assert!(matches!(&report.verdict, Verdict::Checked { not_sent, .. } if not_sent.starts_with("check first")), "{report:?}");
        assert_eq!(env.music.sends.get(), 0);
    }
}

#[test]
fn deletes_are_sent_only_with_their_own_switch_and_keep_every_song() {
    let env = self::env();
    let songs = env.music.tracks.borrow().len();
    // Sending on, deleting off: checked, not sent.
    let mut store = sending_link();
    for (edit, count) in [(MusicEdit::DeletePlaylist { id: DISCO }, 1), (MusicEdit::DeleteFolder { id: EMPTYDIR }, 0)] {
        let (dir, journal) = self::journal();
        let report = run(&env, &mut store, &journal, &confirmed(request(&env, edit), count));
        drop(dir);
        assert!(matches!(&report.verdict, Verdict::Checked { not_sent, .. } if not_sent.contains("Delete playlists and folders is off")), "{report:?}");
    }
    assert_eq!(env.music.sends.get(), 0);
    // On: a playlist with its songs goes in one event, an empty folder too;
    // every song is still in the library.
    store.send_deletes = true;
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::DeletePlaylist { id: DISCO });
    assert!(matches!(report.verdict, Verdict::NeedsConfirmation { count: 1, .. }), "asked first: {report:?}");
    let (dir, journal) = self::journal();
    let report = run(&env, &mut store, &journal, &confirmed(request(&env, MusicEdit::DeletePlaylist { id: DISCO }), 1));
    drop(dir);
    assert_eq!(report.verdict, Verdict::Sent { events: 1 }, "{report:?}");
    assert!(env.music.playlist(102).is_none());
    env.refresh().unwrap();
    let (dir, journal) = self::journal();
    let report = run(&env, &mut store, &journal, &confirmed(request(&env, MusicEdit::DeleteFolder { id: EMPTYDIR }), 0));
    drop(dir);
    assert_eq!(report.verdict, Verdict::Sent { events: 1 }, "{report:?}");
    assert!(env.music.playlist(105).is_none());
    assert_eq!(env.music.tracks.borrow().len(), songs, "no song left the library");
    // A folder with playlists in it is not deleted whole: the window deletes
    // what is in it first.
    env.refresh().unwrap();
    let (dir, journal) = self::journal();
    let report = run(&env, &mut store, &journal, &confirmed(request(&env, MusicEdit::DeleteFolder { id: DJ }), 0));
    drop(dir);
    assert!(!matches!(report.verdict, Verdict::Sent { .. }), "{report:?}");
    assert!(env.music.playlist(100).is_some());
}

// -------- read-backs that must pass

#[test]
fn a_remove_that_empties_a_playlist_passes_its_read_backs() {
    let env = self::env();
    let mut store = sending_link();
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::Remove { playlist: DISCO, entries: vec![Entry { position: 0, track: track_pid(4) }] });
    assert_eq!(report.verdict, Verdict::Sent { events: 1 });
    assert_eq!(entries_of(&env, 102), Vec::<u64>::new());
    // Every entry of HOUSE, one event each, last first: each read back
    // continues from the one before, down to the empty playlist Music
    // answers "no such object" for.
    let env = self::env();
    let entries: Vec<Entry> = [1, 2, 3, 2].iter().enumerate().map(|(i, t)| Entry { position: i as u32, track: track_pid(*t) }).collect();
    let (report, _dir, journal) = send(&env, &mut store, MusicEdit::Remove { playlist: HOUSE, entries });
    assert_eq!(report.verdict, Verdict::Sent { events: 4 });
    assert_eq!(entries_of(&env, 101), Vec::<u64>::new());
    assert!(env.persisted.borrow().is_empty() && store.holds.is_empty() && store.suspended.is_none());
    let read_back: Vec<(Option<bool>, bool)> = lines(&journal).into_iter().filter_map(|l| match l {
        JournalLine::Sent { applied, read_back, .. } => Some((applied, read_back.is_ok())),
        _ => None,
    }).collect();
    assert_eq!(read_back, vec![(Some(true), true); 4]);
    assert!(matches!(lines(&journal).last(), Some(JournalLine::End { outcome: EndOutcome::Completed, .. })));
}

#[test]
fn a_create_in_a_folder_passes_and_joins_the_ticks() {
    let env = self::env();
    let mut store = sending_link();
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::CreatePlaylist { parent: Some(DJ), name: "New".into() });
    assert_eq!(report.verdict, Verdict::Sent { events: 1 });
    let made = env.music.playlists.borrow().iter().find(|p| p.name == "New").map(|p| (p.pid, p.parent)).unwrap();
    assert_eq!(made.1, Some(DJ));
    assert_eq!(store.created, vec![made.0]);
    // In a folder it is ticked through the folder, so unticking the folder
    // takes it out too.
    assert!(!store.ticks.contains(&made.0));
    assert!(store.ticked(&env.music.snapshot()).contains(&made.0));
    // At the top level it gets its own tick.
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::CreateFolder { parent: None, name: "Top".into() });
    assert_eq!(report.verdict, Verdict::Sent { events: 1 });
    let top = *store.created.last().unwrap();
    assert_eq!(store.created.len(), 2);
    assert!(store.ticks.contains(&top));
}

#[test]
fn a_move_into_a_folder_a_rename_and_an_append_pass() {
    let env = self::env();
    let mut store = sending_link();
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::Move { id: LOOSE, into: EMPTYDIR });
    assert_eq!(report.verdict, Verdict::Sent { events: 1 });
    assert_eq!(env.music.playlist(104).unwrap().parent, Some(EMPTYDIR));
    let env = env_with(library());
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::Rename { id: DJ, name: "Sets".into() });
    assert_eq!(report.verdict, Verdict::Sent { events: 1 });
    assert_eq!(env.music.playlist(100).unwrap().name, "Sets");
    let env = env_with(library());
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::Append { playlist: DISCO, tracks: vec![track_pid(1), track_pid(1)] });
    assert_eq!(report.verdict, Verdict::Sent { events: 2 });
    assert_eq!(entries_of(&env, 102), [4, 1, 1].map(track_pid));
    // Progress, and what the shrink detector is told to expect.
    let progress = env.progress.borrow();
    assert_eq!(progress.iter().map(|(d, t, _)| (*d, *t)).collect::<Vec<_>>(), [(1, 2), (2, 2)]);
    let expect = progress[1].2.clone().unwrap();
    assert_eq!((expect.playlist, expect.before, expect.after), (DISCO, 1, 3));
}

// -------- injected faults: each is indeterminate (§9.13 item 4c)

/// The edit stopped right after the faulty event: nothing more was sent,
/// what it touched is held, and sending is suspended, all saved at once.
fn assert_indeterminate(env: &TestEnv, report: &Report, store: &LinkStore, held: &[u64], sends: usize) -> String {
    let Verdict::Indeterminate { done, reason, .. } = &report.verdict else { panic!("not indeterminate: {report:?}") };
    assert_eq!(*done, sends);
    assert_eq!(env.music.sends.get(), sends, "no further event");
    assert_eq!(store.holds.iter().map(|h| h.id).collect::<Vec<_>>(), held);
    assert!(store.suspended.is_some());
    let saved = env.persisted.borrow();
    assert!(saved.last().is_some_and(|s| s.holds == store.holds && s.suspended == store.suspended), "saved at the moment of failure");
    reason.clone()
}

fn faulty(fault: Fault, at: usize) -> TestEnv {
    let env = self::env();
    env.music.fault.set(Some((at, fault)));
    env
}

#[test]
fn a_remove_of_the_wrong_entry_or_of_two_is_indeterminate() {
    for fault in [Fault::WrongEntry, Fault::TwoRemoved] {
        let env = faulty(fault, 1);
        let mut store = sending_link();
        let edit = MusicEdit::Remove { playlist: HOUSE, entries: vec![Entry { position: 1, track: track_pid(2) }, Entry { position: 2, track: track_pid(3) }] };
        let (report, _dir, journal) = send(&env, &mut store, edit);
        assert_indeterminate(&env, &report, &store, &[HOUSE], 1);
        assert!(matches!(lines(&journal).last(), Some(JournalLine::End { outcome: EndOutcome::Indeterminate { at: 1, .. }, .. })));
    }
}

#[test]
fn an_append_elsewhere_is_indeterminate_and_another_answer_alone_is_only_logged() {
    let env = faulty(Fault::AppendElsewhere, 1);
    let mut store = sending_link();
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7), track_pid(8)] });
    assert_indeterminate(&env, &report, &store, &[HOUSE], 1);
    // The read-back by tracks shows the song added at the end: an answer
    // naming another entry (renumbered since, say) holds nothing.
    let env = faulty(Fault::WrongAnswer, 1);
    let mut store = sending_link();
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7), track_pid(8)] });
    assert_eq!(report.verdict, Verdict::Sent { events: 2 }, "{report:?}");
    assert!(store.holds.is_empty() && store.suspended.is_none());
    // An answer naming another playlist is an append there: held.
    let env = faulty(Fault::AnswersElsewhere, 1);
    let mut store = sending_link();
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7), track_pid(8)] });
    assert_indeterminate(&env, &report, &store, &[HOUSE], 1);
}

#[test]
fn undoing_a_create_while_a_playlist_is_made_elsewhere_is_indeterminate() {
    let env = self::env();
    let mut store = sending_link();
    let done = sent(&env, &mut store, MusicEdit::CreatePlaylist { parent: Some(DJ), name: "New".into() });
    env.music.fault.set(Some((env.music.sends.get() + 1, Fault::PlaylistAdded)));
    let (report, _d) = undo(&env, &mut store, &done);
    assert!(matches!(report.verdict, Verdict::Indeterminate { .. }), "{report:?}");
}

#[test]
fn a_create_at_the_top_instead_or_two_made_or_one_gone_meanwhile_is_indeterminate() {
    // Read back by every playlist's persistent ID: exactly one more, none
    // gone, and the new one where it was meant.
    for fault in [Fault::CreateAtTop, Fault::CreateTwice, Fault::PlaylistGone] {
        let env = faulty(fault, 1);
        let mut store = sending_link();
        let (report, _dir, _j) = send(&env, &mut store, MusicEdit::CreatePlaylist { parent: Some(DJ), name: "New".into() });
        assert_indeterminate(&env, &report, &store, &[DJ], 1);
        assert!(store.created.is_empty(), "nothing is recorded as rbxport's own");
    }
}

#[test]
fn a_rename_of_another_playlist_is_indeterminate() {
    let env = faulty(Fault::RenameOther, 1);
    let mut store = sending_link();
    let (report, _dir, journal) = send(&env, &mut store, MusicEdit::Rename { id: HOUSE, name: "Deep".into() });
    assert_indeterminate(&env, &report, &store, &[HOUSE], 1);
    let applied = lines(&journal).into_iter().find_map(|l| match l {
        JournalLine::Sent { applied, .. } => Some(applied),
        _ => None,
    });
    assert_eq!(applied, Some(Some(false)), "Music shows HOUSE unrenamed");
}

#[test]
fn an_error_after_the_change_or_a_timeout_is_indeterminate_and_journals_whether_it_applied() {
    for (fault, applied) in [(Fault::ErrorAfter, true), (Fault::Timeout { applied: true }, true), (Fault::Timeout { applied: false }, false)] {
        let env = faulty(fault, 2);
        let mut store = sending_link();
        let (report, _dir, journal) = send(&env, &mut store, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7), track_pid(8), track_pid(9)] });
        assert_indeterminate(&env, &report, &store, &[HOUSE], 2);
        let sent: Vec<(usize, Option<bool>, bool)> = lines(&journal).into_iter().filter_map(|l| match l {
            JournalLine::Sent { n, applied, answer, .. } => Some((n, applied, answer.is_ok())),
            _ => None,
        }).collect();
        assert_eq!(sent, [(1, Some(true), true), (2, Some(applied), false)], "{fault:?}");
    }
}

#[test]
fn a_held_playlist_takes_no_edit_and_a_top_level_create_holds_nothing() {
    let env = faulty(Fault::CreateTwice, 1);
    let mut store = sending_link();
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::CreatePlaylist { parent: None, name: "New".into() });
    assert_indeterminate(&env, &report, &store, &[], 1);
    // A held playlist refuses even an edit in shadow.
    let env = self::env();
    let mut store = LinkStore { holds: vec![Hold { id: HOUSE, name: "HOUSE".into(), reason: "Checked wrong.".into(), at: String::new(), shrank_from: None }], ..sending_link() };
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::Rename { id: HOUSE, name: "x".into() });
    assert!(refused(&report).contains("on hold"), "{report:?}");
}

// -------- the hard rule

#[test]
fn a_playlist_delete_that_takes_songs_from_the_library_is_caught() {
    let env = faulty(Fault::DeletesLibraryTrack, 1);
    let mut store = LinkStore { send_deletes: true, ..sending_link() };
    let (dir, journal) = self::journal();
    *env.music.journal.borrow_mut() = Some(journal.path().to_path_buf());
    let report = run(&env, &mut store, &journal, &confirmed(request(&env, MusicEdit::DeletePlaylist { id: HOUSE }), 4));
    drop(dir);
    assert!(!matches!(report.verdict, Verdict::Sent { .. }), "{report:?}");
    assert!(store.suspended.is_some(), "sending stops");
    assert!(store.holds.iter().any(|h| h.id == HOUSE), "{:?}", store.holds);
    assert_eq!(store.passed.0, [], "this Music version is not trusted again until it passes");
}

#[test]
fn a_playlist_rbxport_deleted_is_not_held_when_it_goes_from_music() {
    let env = self::env();
    let mut store = LinkStore { send_deletes: true, ..sending_link() };
    let before = env.snapshot();
    let (dir, journal) = self::journal();
    let report = run(&env, &mut store, &journal, &confirmed(request(&env, MusicEdit::DeletePlaylist { id: DISCO }), 1));
    drop(dir);
    assert_eq!(report.verdict, Verdict::Sent { events: 1 }, "{report:?}");
    assert_eq!(store.deleted, [DISCO]);
    env.refresh().unwrap();
    let after = env.snapshot();
    let (raised, _) = judge_read(&mut store, &mut Vec::new(), Some(&before), &after, Instant::now());
    assert!(raised.is_empty() && store.holds.is_empty(), "{raised:?}");
    // From the saved counts after a restart too.
    let mut restarted = LinkStore { counts: [(DISCO, 1)].into_iter().collect(), ..store.clone() };
    let (raised, _) = judge_read(&mut restarted, &mut Vec::new(), None, &after, Instant::now());
    assert!(raised.is_empty(), "{raised:?}");
    // A playlist gone that rbxport did not delete is still held.
    let mut other = LinkStore { deleted: Vec::new(), counts: [(DISCO, 1)].into_iter().collect(), ..store.clone() };
    let (raised, _) = judge_read(&mut other, &mut Vec::new(), None, &after, Instant::now());
    assert_eq!(raised.len(), 1);
    // The newest are kept.
    let mut many = sending_link();
    for id in 0..=DELETED_KEPT as u64 {
        many.record_delete(id);
    }
    assert_eq!((many.deleted.len(), many.deleted.first().copied()), (DELETED_KEPT, Some(1)));
}

#[test]
fn a_delete_has_no_undo_and_deleting_is_asked_about_each_time_sending_goes_on() {
    let deleted = Recorded::Deleted { id: DISCO, parent: Some(DJ), name: "Disco".into(), folder: false };
    assert!(!on_undo(&deleted));
    assert!(on_undo(&Recorded::Renamed { id: DISCO, from: "a".into(), to: "b".into() }));
    let mut store = sending_link();
    store.set_deletes(true).unwrap();
    store.set_mode(Mode::ReadOnly);
    assert!(!store.send_deletes, "off with sending");
    assert!(store.set_deletes(true).is_err(), "not while edits are not sent");
    store.set_mode(Mode::Shadow);
    assert!(!store.send_deletes, "sending back on does not turn deleting back on");
}

#[test]
fn a_remove_that_deletes_the_library_track_is_caught_after_the_first_event() {
    for fault in [Fault::DeletesLibraryTrack, Fault::SwapsLibraryTrack] {
        let env = faulty(fault, 1);
        let mut store = sending_link();
        let edit = MusicEdit::Remove { playlist: HOUSE, entries: vec![Entry { position: 1, track: track_pid(2) }, Entry { position: 2, track: track_pid(3) }] };
        let (report, _dir, _j) = send(&env, &mut store, edit);
        let reason = assert_indeterminate(&env, &report, &store, &[HOUSE], 1);
        assert!(reason.contains("202611141200"), "{reason}");
        // The removed track is gone, whether or not the count shows it:
        // this Music version must pass the canary again.
        assert!(reason.contains("no longer in your library"), "{reason}");
        assert_eq!(store.passed.0, []);
    }
    // Fewer tracks alone could be another device's delete: held, and
    // suspended, but the version stays.
    let env = self::env();
    let mut store = sending_link();
    env.music.tracks.borrow_mut().push(T { id: 5997, pid: track_pid(97), cloud: *b"kMat", artist: "A" });
    let edit = MusicEdit::Remove { playlist: HOUSE, entries: vec![Entry { position: 1, track: track_pid(2) }] };
    env.music.fault.set(Some((1, Fault::OtherDeviceDelete)));
    let (report, _dir, _j) = send(&env, &mut store, edit);
    let reason = assert_indeterminate(&env, &report, &store, &[HOUSE], 1);
    assert!(reason.contains("1 track fewer"), "{reason}");
    assert_eq!(store.passed, Passed::default());
}

#[test]
fn an_icloud_add_mid_edit_does_not_trip_the_hard_rule() {
    let env = faulty(Fault::ICloudAdd, 1);
    let mut store = sending_link();
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::Remove { playlist: HOUSE, entries: vec![Entry { position: 0, track: track_pid(1) }, Entry { position: 2, track: track_pid(3) }] });
    assert_eq!(report.verdict, Verdict::Sent { events: 2 });
}

#[test]
fn an_entry_that_is_no_library_track_does_not_trip_the_hard_rule() {
    // An Apple Music song in a playlist, never added to the library.
    let mut music = library();
    music.playlists.get_mut()[4].entries.push((3001, 0x9999));
    let env = env_with(music);
    let mut store = sending_link();
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::Remove { playlist: LOOSE, entries: vec![Entry { position: 1, track: 0x9999 }] });
    assert_eq!(report.verdict, Verdict::Sent { events: 1 });
    assert_eq!(entries_of(&env, 104), [track_pid(5)]);
}

// -------- clean stops (§9.13 item 4b)

#[test]
fn stop_pressed_mid_edit_is_a_clean_stop() {
    let mut env = self::env();
    env.stop_after = Some(2);
    let mut store = sending_link();
    let (report, _dir, journal) = send(&env, &mut store, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(6), track_pid(7), track_pid(8), track_pid(9)] });
    assert!(matches!(&report.verdict, Verdict::Stopped { done: 2, total: 4, by_you: true, .. }), "{report:?}");
    assert_eq!(env.music.sends.get(), 2);
    assert!(store.holds.is_empty() && store.suspended.is_none() && env.persisted.borrow().is_empty());
    assert!(matches!(lines(&journal).last(), Some(JournalLine::End { outcome: EndOutcome::Stopped { at: 3, .. }, .. })));
}

#[test]
fn an_iphone_edit_between_events_is_a_clean_stop() {
    let mut env = self::env();
    // After event 1, time passes and the phone adds to HOUSE: event 2's
    // facts are read again, and Music no longer holds what event 1 left.
    env.between = Some((1, Box::new(|music: &Fake| {
        music.clock.set(music.clock.get() + Duration::from_secs(10));
        music.playlists.borrow_mut()[1].entries.push((1999, track_pid(9)));
    })));
    let mut store = sending_link();
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7), track_pid(8)] });
    assert!(matches!(&report.verdict, Verdict::Stopped { done: 1, total: 2, reason, by_you: false } if reason.contains("changed in Music during the edit")), "{report:?}");
    assert_eq!(env.music.sends.get(), 1);
    assert!(store.holds.is_empty() && store.suspended.is_none());
    // Unchanged, the same pause only reads Music again and goes on.
    let mut env = self::env();
    env.between = Some((1, Box::new(|music: &Fake| music.clock.set(music.clock.get() + Duration::from_secs(10)))));
    let (report, _dir, _j) = send(&env, &mut sending_link(), MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7), track_pid(8)] });
    assert_eq!(report.verdict, Verdict::Sent { events: 2 });
}

#[test]
fn a_pause_after_an_event_stops_cleanly() {
    let mut env = env();
    // Paused once event 1 has been sent and read back.
    env.music.pause_after.set(Some(usize::MAX));
    env.between = Some((1, Box::new(|music: &Fake| music.pause_after.set(Some(music.reads.get())))));
    let mut store = sending_link();
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7), track_pid(8)] });
    assert!(matches!(&report.verdict, Verdict::Stopped { done: 1, reason, .. } if reason.contains("paused")), "{report:?}");
    assert!(store.holds.is_empty() && store.suspended.is_none());
}

// -------- the journal and persistence

#[test]
fn a_journal_that_cannot_be_written_blocks_the_send() {
    // The begin line: nothing is sent.
    let env = self::env();
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(Journal::FILE)).unwrap();
    let journal = Journal::at(dir.path());
    let report = run(&env, &mut sending_link(), &journal, &request(&env, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7)] }));
    assert!(refused(&report).contains("journal"), "{report:?}");
    assert_eq!(env.music.sends.get(), 0);
    // An event line, after one event: no second event.
    let mut env = self::env();
    let (dir, journal) = self::journal();
    let path = journal.path().to_path_buf();
    env.between = Some((1, Box::new(move |_: &Fake| {
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
    })));
    let report = run(&env, &mut sending_link(), &journal, &request(&env, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7), track_pid(8)] }));
    drop(dir);
    assert!(matches!(&report.verdict, Verdict::Stopped { done: 1, .. }), "{report:?}");
    assert_eq!(env.music.sends.get(), 1);
}

#[test]
fn each_event_line_is_written_before_its_event_is_sent() {
    let env = self::env();
    let (report, _dir, journal) = send(&env, &mut sending_link(), MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7), track_pid(8)] });
    assert_eq!(report.verdict, Verdict::Sent { events: 2 });
    // `send` checks it as each event arrives; and in order on disk:
    let kinds: Vec<&str> = lines(&journal).iter().map(|l| match l {
        JournalLine::Begin { .. } => "begin",
        JournalLine::Event { sent: Some(Pending::Pending), .. } => "pending",
        JournalLine::Sent { .. } => "sent",
        JournalLine::End { .. } => "end",
        _ => "other",
    }).collect();
    assert_eq!(kinds, ["begin", "pending", "sent", "pending", "sent", "end"]);
}

#[test]
fn an_unfinished_or_unreadable_journal_suspends_sending_at_start() {
    let env = self::env();
    // Finished: nothing changes.
    let (_dir, journal) = self::journal();
    journal.write(&begin(&env, "done", true)).unwrap();
    journal.write(&end("done")).unwrap();
    let mut store = sending_link();
    assert!(!app::suspend_at_start(&mut store, &journal));
    // Cut off: what it touched is held, and sending suspended.
    journal.write(&begin(&env, "cut", true)).unwrap();
    assert!(app::suspend_at_start(&mut store, &journal));
    assert_eq!(store.holds.iter().map(|h| h.id).collect::<Vec<_>>(), [HOUSE]);
    assert!(store.suspended.as_ref().unwrap().reason.contains("cut off"));
    assert!(not_sent_for(&store, &MusicEdit::Append { playlist: DISCO, tracks: vec![track_pid(1)] }).unwrap().contains("suspended"));
    // Unreadable: suspended.
    let (_dir, journal) = self::journal();
    std::fs::write(journal.path(), "{\"line\":\"what\"}\n{\"line\":\"end\",\"request\":\"x\",\"outcome\":{\"kind\":\"completed\"}}\n").unwrap();
    let mut store = sending_link();
    assert!(app::suspend_at_start(&mut store, &journal));
    assert!(store.holds.is_empty() && store.suspended.as_ref().unwrap().reason.contains("can't be read"));
    // A cut-off edit closed when the person checked Music holds no more.
    let (_dir, journal) = self::journal();
    journal.write(&begin(&env, "cut", true)).unwrap();
    journal.write(&JournalLine::End { request: "cut".into(), outcome: EndOutcome::CutOff, ended_at: String::new(), ms: 0, reads: 0, version_off: None, reorder_off: None }).unwrap();
    assert!(!app::suspend_at_start(&mut sending_link(), &journal));
}

#[test]
fn holds_and_the_suspension_survive_a_restart() {
    let env = faulty(Fault::WrongEntry, 1);
    let held = sending_link();
    let mut copy = held.clone();
    let (report, _dir, _j) = send(&env, &mut copy, MusicEdit::Remove { playlist: HOUSE, entries: vec![Entry { position: 0, track: track_pid(1) }] });
    assert!(matches!(report.verdict, Verdict::Indeterminate { .. }));
    // What the pipeline saved at once, merged into the app's store and saved.
    let mut store = held.clone();
    store.merge_edit(&held, &env.persisted.borrow()[0]);
    let dir = tempfile::tempdir().unwrap();
    store.save(dir.path()).unwrap();
    let loaded = LinkStore::load(dir.path()).unwrap().unwrap();
    assert_eq!(loaded.holds.len(), 1);
    assert!(loaded.suspended.is_some());
    assert!(not_sent_for(&loaded, &MusicEdit::Append { playlist: DISCO, tracks: vec![track_pid(1)] }).unwrap().contains("suspended"));
}

// -------- other backend

#[test]
fn the_store_merges_an_edit_field_by_field() {
    let version = Passed::default().0[0].clone();
    let before = LinkStore { ticks: vec![DJ], ..link() };
    // The app's store moved on while the edit ran: a tick added, sending
    // turned off, another request handled.
    let mut held = before.clone();
    held.ticks.push(LOOSE);
    held.mode = Mode::ReadOnly;
    held.remember("meanwhile");
    // The edit made a playlist, remembered its request, held HOUSE, and
    // took its version off after a hard-rule trip.
    let mut after = before.clone();
    after.remember("edit");
    after.ticks.push(0xE1);
    after.created.push(0xE1);
    after.holds.push(Hold { id: HOUSE, name: "HOUSE".into(), reason: "r".into(), at: String::new(), shrank_from: None });
    after.suspended = Some(Suspension { reason: "r".into(), at: String::new() });
    after.passed.0.retain(|v| *v != version);
    held.merge_edit(&before, &after);
    assert_eq!(held.ticks, [DJ, LOOSE, 0xE1]);
    assert_eq!(held.mode, Mode::ReadOnly);
    assert_eq!(held.created, [0xE1]);
    assert_eq!(held.requests, ["meanwhile", "edit"]);
    assert_eq!(held.holds.len(), 1);
    assert!(held.suspended.is_some());
    assert_eq!(held.passed.0, []);
    // Merging the same edit twice (saved at once, then at the end) changes nothing more.
    let once = held.clone();
    held.merge_edit(&before, &after);
    assert_eq!(held, once);
    // A store from before sending loads with nothing switched on and the
    // seeded version.
    let old: LinkStore = serde_json::from_str(r#"{"mode":"shadow","ticks":["A1"]}"#).unwrap();
    assert!(old.holds.is_empty() && old.suspended.is_none());
    assert_eq!(old.passed, Passed::default());
}

#[test]
fn s14_lets_only_settled_tracks_be_added() {
    for settled in [*b"kPur", *b"kMat", *b"kUpl", *b"kSub"] {
        assert!(may_add(settled).is_ok());
    }
    for pending in [*b"kUnk", *b"kUpP"] {
        assert!(may_add(pending).unwrap_err().starts_with("Waiting for iCloud"));
    }
    for (code, name) in [(*b"kRej", "ineligible"), (*b"kRem", "removed"), (*b"kErr", "error"), (*b"kDup", "duplicate"), (*b"kRev", "no longer available"), (*b"kPrR", "prerelease")] {
        assert_eq!(may_add(code).unwrap_err(), format!("This track can't be added: iCloud lists it as {name}, and might drop it from the playlist."));
    }
    assert!(may_add(*b"kZZZ").unwrap_err().contains("\"kZZZ\""));
    let mut music = library();
    music.tracks.get_mut()[6].cloud = *b"kDup";
    let env = env_with(music);
    let (report, _dir, _j) = send(&env, &mut sending_link(), MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7)] });
    assert!(refused(&report).contains("duplicate"));
}

// -------- shrink expectations (§9.13 item 5)

fn counts(sizes: &[(u64, usize)]) -> MusicSnapshot {
    MusicSnapshot {
        playlists: sizes.iter().map(|(id, n)| MusicPlaylist { id: *id, parent: None, name: hex(*id), kind: MusicPlaylistKind::Playlist, items: vec![track_pid(1); *n] }).collect(),
        files: HashMap::new(),
    }
}

fn expecting(before: u64, after: u64, at: Instant) -> Vec<Expectation> {
    vec![Expectation::new(HOUSE, before, after, at)]
}

#[test]
fn an_empty_playlist_gone_raises_nothing_and_a_full_one_still_does() {
    let ticked: HashSet<u64> = [HOUSE, LOOSE].into_iter().collect();
    let now = Instant::now();
    // HOUSE held nothing (rbxport's own Create, undone, say); LOOSE held 9.
    let before = counts(&[(HOUSE, 0), (LOOSE, 9)]);
    assert_eq!(shrink_alerts(&before, &counts(&[(LOOSE, 9)]), &ticked, &mut Vec::new(), now), []);
    let raised = shrink_alerts(&before, &counts(&[]), &ticked, &mut Vec::new(), now);
    assert_eq!(raised.iter().map(|a| (a.id, a.after)).collect::<Vec<_>>(), [(LOOSE, None)]);
    // The same at the first read after a restart, against the saved counts.
    let saved: std::collections::BTreeMap<u64, u64> = [(HOUSE, 0), (LOOSE, 9)].into_iter().collect();
    assert_eq!(baseline_alerts(&saved, &counts(&[(LOOSE, 9)])), []);
    let raised = baseline_alerts(&saved, &counts(&[]));
    assert_eq!(raised.iter().map(|a| (a.id, a.after)).collect::<Vec<_>>(), [(LOOSE, None)]);    // Emptied by an edit rbxport sent, then gone within its window: still
    // a sent edit's hold.
    let mut open = expecting(3, 0, now);
    let raised = shrink_alerts(&counts(&[(HOUSE, 0)]), &counts(&[]), &ticked, &mut open, now);
    assert!(raised.len() == 1 && raised[0].sent_edit && raised[0].after.is_none(), "{raised:?}");
}

#[test]
fn an_append_to_an_empty_playlist_then_cut_to_three_alerts() {
    let ticked: HashSet<u64> = [HOUSE].into_iter().collect();
    let now = Instant::now();
    // Shown, then cut: the read after it closed alerts by `shrank`.
    let mut open = expecting(0, 15, now);
    assert_eq!(shrink_alerts(&counts(&[(HOUSE, 0)]), &counts(&[(HOUSE, 15)]), &ticked, &mut open, now), []);
    assert_eq!(open, []);
    let raised = shrink_alerts(&counts(&[(HOUSE, 15)]), &counts(&[(HOUSE, 3)]), &ticked, &mut open, now);
    assert_eq!(raised.iter().map(|a| (a.before, a.after)).collect::<Vec<_>>(), [(15, Some(3))]);
    // Cut to 3 before it was ever shown: it reads as the edit part-way
    // shown, until the window ends, when it alerts as never shown.
    let mut open = expecting(0, 15, now);
    assert_eq!(shrink_alerts(&counts(&[(HOUSE, 0)]), &counts(&[(HOUSE, 3)]), &ticked, &mut open, now), []);
    let raised = shrink_alerts(&counts(&[(HOUSE, 3)]), &counts(&[(HOUSE, 3)]), &ticked, &mut open, now + EXPECT_FOR);
    assert!(raised.len() == 1 && raised[0].sent_edit && raised[0].after == Some(3));
    // A cut below the count before alerts at once.
    let mut open = expecting(10, 25, now);
    let raised = shrink_alerts(&counts(&[(HOUSE, 10)]), &counts(&[(HOUSE, 2)]), &ticked, &mut open, now);
    assert_eq!(raised.iter().map(|a| (a.before, a.after)).collect::<Vec<_>>(), [(25, Some(2))]);
}

#[test]
fn edits_that_go_on_from_each_other_while_the_library_lags_join_and_a_read_between_them_is_part_way() {
    let ticked: HashSet<u64> = [HOUSE].into_iter().collect();
    let now = Instant::now();
    // Two batches, 0 to 25 then 25 to 50: one expectation from 0.
    let mut open = Vec::new();
    expect(&mut open, Expectation::new(HOUSE, 0, 25, now));
    expect(&mut open, Expectation::new(HOUSE, 25, 50, now));
    assert_eq!((open.len(), open[0].before, open[0].after, open[0].low, open[0].high), (1, 0, 50, 0, 50));
    // A read still at 0 is the library behind, not a cut.
    assert_eq!(shrink_alerts(&counts(&[(HOUSE, 0)]), &counts(&[(HOUSE, 0)]), &ticked, &mut open, now), []);
    assert_eq!(shrink_alerts(&counts(&[(HOUSE, 0)]), &counts(&[(HOUSE, 25)]), &ticked, &mut open, now), []);
    assert_eq!(shrink_alerts(&counts(&[(HOUSE, 25)]), &counts(&[(HOUSE, 50)]), &ticked, &mut open, now), []);
    assert_eq!(open, [], "shown");
    // An Append of 50 then a Remove of 45: a read at 50 is between them, not done.
    let mut open = Vec::new();
    expect(&mut open, Expectation::new(HOUSE, 0, 50, now));
    expect(&mut open, Expectation::new(HOUSE, 50, 5, now));
    assert_eq!(shrink_alerts(&counts(&[(HOUSE, 0)]), &counts(&[(HOUSE, 50)]), &ticked, &mut open, now), []);
    assert_eq!(open.len(), 1, "still open at 50");
    assert_eq!(shrink_alerts(&counts(&[(HOUSE, 50)]), &counts(&[(HOUSE, 5)]), &ticked, &mut open, now), []);
    assert_eq!(open, []);
    // One that doesn't go on from it replaces it, as before.
    let mut open = Vec::new();
    expect(&mut open, Expectation::new(HOUSE, 0, 25, now));
    expect(&mut open, Expectation::new(HOUSE, 30, 40, now));
    assert_eq!((open[0].before, open[0].low), (30, 30));
    // As each event tells it: from where its edit began, the count so far.
    // Two 3-song batches, the library still at 0 throughout: no alert.
    let mut open = Vec::new();
    for (from, to) in [(0, 1), (0, 2), (0, 3), (3, 4), (3, 5), (3, 6)] {
        expect(&mut open, Expectation::new(HOUSE, from, to, now));
    }
    assert_eq!((open.len(), open[0].before, open[0].after, open[0].low), (1, 0, 6, 0));
    assert_eq!(shrink_alerts(&counts(&[(HOUSE, 0)]), &counts(&[(HOUSE, 0)]), &ticked, &mut open, now), []);
    // Appended, then undone before the library showed it: still no alert at 0.
    let mut open = Vec::new();
    for (from, to) in [(0, 1), (0, 2), (2, 1), (2, 0)] {
        expect(&mut open, Expectation::new(HOUSE, from, to, now));
    }
    assert_eq!((open[0].before, open[0].after, open[0].high), (0, 0, 2));
    assert_eq!(shrink_alerts(&counts(&[(HOUSE, 0)]), &counts(&[(HOUSE, 2)]), &ticked, &mut open, now), []);
    // Nor does one after the first's window joined it.
    let mut open = vec![Expectation::new(HOUSE, 0, 25, now)];
    expect(&mut open, Expectation::new(HOUSE, 25, 50, now + EXPECT_FOR));
    assert_eq!(open[0].before, 25);
}

#[test]
fn a_read_that_lags_part_way_through_a_long_append_does_not_alert() {
    // A 25-song Append to an empty playlist: the read shows 5 while Music's
    // read-back is at 12.
    let ticked: HashSet<u64> = [HOUSE].into_iter().collect();
    let now = Instant::now();
    let mut open = expecting(0, 12, now);
    assert_eq!(shrink_alerts(&counts(&[(HOUSE, 0)]), &counts(&[(HOUSE, 5)]), &ticked, &mut open, now), []);
    assert_eq!(open.len(), 1);
}

#[test]
fn a_remove_still_showing_more_than_it_should_closes_quietly_when_its_window_ends() {
    // The phone added to the playlist meanwhile: nothing was lost.
    let ticked: HashSet<u64> = [HOUSE].into_iter().collect();
    let now = Instant::now();
    let mut open = expecting(20, 5, now);
    assert_eq!(shrink_alerts(&counts(&[(HOUSE, 20)]), &counts(&[(HOUSE, 6)]), &ticked, &mut open, now + EXPECT_FOR), []);
    assert_eq!(open, []);
}

#[test]
fn an_append_to_a_non_empty_playlist_cut_below_the_threshold_is_left_to_the_re_read() {
    // 10 → 25, then a cut to 13: below `shrank`'s threshold for a read, so
    // no alert from it (the entry-id re-read in P4b-2 catches it).
    let ticked: HashSet<u64> = [HOUSE].into_iter().collect();
    let now = Instant::now();
    let mut open = expecting(10, 25, now);
    assert_eq!(shrink_alerts(&counts(&[(HOUSE, 10)]), &counts(&[(HOUSE, 13)]), &ticked, &mut open, now), []);
    assert_eq!(open.len(), 1, "still open, never closed silently");
}

#[test]
fn an_iphone_add_within_the_window_closes_the_expectation() {
    let ticked: HashSet<u64> = [HOUSE].into_iter().collect();
    let now = Instant::now();
    let mut open = expecting(10, 25, now);
    assert_eq!(shrink_alerts(&counts(&[(HOUSE, 10)]), &counts(&[(HOUSE, 26)]), &ticked, &mut open, now), []);
    assert_eq!(open, []);
}

#[test]
fn an_expectation_that_only_ever_shows_the_count_before_alerts_when_it_times_out() {
    let ticked: HashSet<u64> = [HOUSE].into_iter().collect();
    let now = Instant::now();
    let mut open = expecting(10, 25, now);
    // Lagging at the count before, inside the window: no alert.
    assert_eq!(shrink_alerts(&counts(&[(HOUSE, 10)]), &counts(&[(HOUSE, 10)]), &ticked, &mut open, now + Duration::from_secs(60)), []);
    assert_eq!(open.len(), 1);
    // Past the window.
    let raised = shrink_alerts(&counts(&[(HOUSE, 10)]), &counts(&[(HOUSE, 10)]), &ticked, &mut open, now + EXPECT_FOR);
    assert_eq!(raised.len(), 1);
    assert!(raised[0].sent_edit && raised[0].before == 25 && raised[0].after == Some(10));
    assert_eq!(open, []);
    // A Remove (20 → 5) lagging at 20 is tolerated in the window too, where
    // without an expectation that read would have alerted.
    let mut open = expecting(20, 5, now);
    assert_eq!(shrink_alerts(&counts(&[(HOUSE, 20)]), &counts(&[(HOUSE, 20)]), &ticked, &mut open, now), []);
    assert!(shrink_alerts(&counts(&[(HOUSE, 20)]), &counts(&[(HOUSE, 12)]), &ticked, &mut open, now).is_empty(), "part-way there");
    assert_eq!(open.len(), 1);
    assert_eq!(shrink_alerts(&counts(&[(HOUSE, 12)]), &counts(&[(HOUSE, 5)]), &ticked, &mut open, now), []);
    assert_eq!(open, []);
    assert_eq!(shrink_alerts(&counts(&[(HOUSE, 20)]), &counts(&[(HOUSE, 5)]), &ticked, &mut Vec::new(), now).len(), 1);
}

#[test]
fn music_relaunched_between_send_and_read_back_is_indeterminate() {
    let env = faulty(Fault::Relaunch, 1);
    let mut store = sending_link();
    let (report, _dir, journal) = send(&env, &mut store, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7), track_pid(8)] });
    let reason = assert_indeterminate(&env, &report, &store, &[HOUSE], 1);
    assert!(reason.contains("relaunched"), "{reason}");
    let applied = lines(&journal).into_iter().find_map(|l| match l {
        JournalLine::Sent { applied, .. } => Some(applied),
        _ => None,
    });
    // The read-back asks the Music running now, and journals what it shows;
    // the hard rule's read, bound to the process the event went to, fails.
    assert_eq!(applied, Some(Some(true)));
}

/// The journal is the durable record of a hold: if the settings could not
/// be saved when an edit ended indeterminate, the next start holds again,
/// until the person has checked Music.
#[test]
fn an_indeterminate_edit_holds_again_at_start_until_checked() {
    let env = faulty(Fault::WrongEntry, 1);
    let mut copy = sending_link();
    let (report, _dir, journal) = send(&env, &mut copy, MusicEdit::Remove { playlist: HOUSE, entries: vec![Entry { position: 0, track: track_pid(1) }] });
    assert!(matches!(report.verdict, Verdict::Indeterminate { .. }));
    // The store as on disk, with nothing saved.
    let mut store = sending_link();
    assert!(app::suspend_at_start(&mut store, &journal));
    assert_eq!(store.holds.iter().map(|h| (h.id, h.name.as_str())).collect::<Vec<_>>(), [(HOUSE, "HOUSE")]);
    assert!(store.suspended.is_some());
    journal.write(&JournalLine::Checked { at: String::new() }).unwrap();
    let mut store = sending_link();
    assert!(!app::suspend_at_start(&mut store, &journal));
}

// ---------------------------------------------------------------- undo (§9.3, P4b-2)

/// Sends `edit` and answers what it did, for Undo.
fn sent(env: &TestEnv, store: &mut LinkStore, edit: MusicEdit) -> Recorded {
    let (report, _dir, _j) = send(env, store, edit);
    assert!(matches!(report.verdict, Verdict::Sent { .. }), "{report:?}");
    report.applied.expect("a sent edit records what it did")
}

/// Runs the inverse of `done` against Music as it is now.
fn undo(env: &TestEnv, store: &mut LinkStore, done: &Recorded) -> (Report, tempfile::TempDir) {
    env.refresh().unwrap();
    let request = done.inverse(&env.snapshot()).expect("an inverse");
    let (dir, journal) = self::journal();
    *env.music.journal.borrow_mut() = Some(journal.path().to_path_buf());
    let report = run(env, store, &journal, &request);
    assert!(!env.music.sent_unjournalled.get(), "an event reached Music before its journal line");
    (report, dir)
}

fn refused_check(report: &Report) -> &str {
    report.checks.last().map_or("", |c| c.name.as_ref())
}

#[test]
fn undo_of_an_append_removes_exactly_the_entries_it_added_and_redo_adds_them_again() {
    let env = self::env();
    let mut store = sending_link();
    let done = sent(&env, &mut store, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7), track_pid(2)] });
    let Recorded::Added { added, entries, .. } = &done else { panic!("{done:?}") };
    assert_eq!((added.len(), entries.len()), (2, 6));
    let (report, _d) = undo(&env, &mut store, &done);
    assert_eq!(report.verdict, Verdict::Sent { events: 2 }, "{report:?}");
    assert_eq!(entries_of(&env, 101), [1, 2, 3, 2].map(track_pid));
    // The undo's own record is what Redo undoes: it appends them again.
    let undone = report.applied.unwrap();
    assert!(matches!(&undone, Recorded::Removed { removed, .. } if removed.iter().map(|r| r.track).eq([track_pid(7), track_pid(2)])));
    let (report, _d) = undo(&env, &mut store, &undone);
    assert_eq!(report.verdict, Verdict::Sent { events: 2 }, "{report:?}");
    assert_eq!(entries_of(&env, 101), [1, 2, 3, 2, 7, 2].map(track_pid));
}

#[test]
fn undo_of_an_append_is_refused_and_dropped_once_the_playlist_changed() {
    let env = self::env();
    let mut store = sending_link();
    let done = sent(&env, &mut store, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7)] });
    // An iPhone add since, even one that keeps the added entry last but one.
    env.music.playlists.borrow_mut()[1].entries.push((9999, track_pid(9)));
    let (report, _d) = undo(&env, &mut store, &done);
    assert!(refused(&report).contains("changed"), "{report:?}");
    assert!(report.stale, "Music no longer holds what it undoes");
    assert_eq!(env.music.sends.get(), 1, "nothing more was sent");
    // The same tracks under other ids (Music renumbered, or iCloud rewrote
    // the playlist): the undo goes by position, and removes that entry.
    let env = self::env();
    let done = sent(&env, &mut store, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7)] });
    env.music.playlists.borrow_mut()[1].entries.last_mut().unwrap().0 = 4242;
    let (report, _d) = undo(&env, &mut store, &done);
    assert_eq!(report.verdict, Verdict::Sent { events: 1 }, "{report:?}");
    assert!(report.events[0].aeprint.contains("4242"), "{}", report.events[0].aeprint);
    assert_eq!(entries_of(&env, 101), [1, 2, 3, 2].map(track_pid));
}

#[test]
fn undo_of_a_remove_puts_the_tracks_back_in_place_once_range_moves_passed() {
    let env = self::env();
    let mut store = sending_link();
    let entries = vec![Entry { position: 0, track: track_pid(1) }, Entry { position: 2, track: track_pid(3) }];
    let done = sent(&env, &mut store, MusicEdit::Remove { playlist: HOUSE, entries });
    assert_eq!(entries_of(&env, 101), [2, 2].map(track_pid));
    // Not yet passed on this version: nothing is sent, and it stays undoable.
    let sends = env.music.sends.get();
    let (report, _d) = undo(&env, &mut store, &done);
    assert!(matches!(&report.verdict, Verdict::Refused { reason } if reason.contains("check first")), "{report:?}");
    assert_eq!(env.music.sends.get(), sends);
    store.reorder_passed = env.version.clone().into_iter().collect();
    let (report, _d) = undo(&env, &mut store, &done);
    assert!(matches!(report.verdict, Verdict::Sent { .. }), "{report:?}");
    assert_eq!(entries_of(&env, 101), [1, 2, 3, 2].map(track_pid), "put back where they were");
    // The old behaviour, behind the switch: re-added at the end (Q2).
    let env = self::env();
    let mut store = sending_link();
    let entries = vec![Entry { position: 0, track: track_pid(1) }, Entry { position: 2, track: track_pid(3) }];
    let done = sent(&env, &mut store, MusicEdit::Remove { playlist: HOUSE, entries });
    env.refresh().unwrap();
    let (_d, journal) = self::journal();
    let report = run(&env, &mut store, &journal, &done.inverse_with(&env.snapshot(), false).unwrap());
    assert_eq!(report.verdict, Verdict::Sent { events: 2 }, "{report:?}");
    assert_eq!(entries_of(&env, 101), [2, 2, 1, 3].map(track_pid), "re-added at the end (Q2), in the playlist's old order");
    // Refused once the playlist changed meanwhile.
    let env = self::env();
    let done = sent(&env, &mut store, MusicEdit::Remove { playlist: HOUSE, entries: vec![Entry { position: 0, track: track_pid(1) }] });
    env.music.playlists.borrow_mut()[1].entries.remove(0);
    let (report, _d) = undo(&env, &mut store, &done);
    assert!(report.stale && env.music.sends.get() == 1, "{report:?}");
}

#[test]
fn undo_of_a_rename_and_a_move_puts_them_back_and_is_refused_when_changed_since() {
    let env = self::env();
    let mut store = sending_link();
    let renamed = sent(&env, &mut store, MusicEdit::Rename { id: DISCO, name: "Funk".into() });
    let moved = sent(&env, &mut store, MusicEdit::Move { id: HOUSE, into: EMPTYDIR });
    let (report, _d) = undo(&env, &mut store, &moved);
    assert_eq!(report.verdict, Verdict::Sent { events: 1 }, "{report:?}");
    assert_eq!(env.music.playlist(101).unwrap().parent, Some(DJ));
    let (report, _d) = undo(&env, &mut store, &renamed);
    assert_eq!(report.verdict, Verdict::Sent { events: 1 }, "{report:?}");
    assert_eq!(env.music.playlist(102).unwrap().name, "Disco");
    // Renamed again in Music since: the undo waits for nothing and is dropped.
    let env = self::env();
    let renamed = sent(&env, &mut store, MusicEdit::Rename { id: DISCO, name: "Funk".into() });
    env.refresh().unwrap();
    let request = renamed.inverse(&env.snapshot()).unwrap();
    env.music.playlists.borrow_mut()[2].name = "Soul".into();
    let (_d, journal) = self::journal();
    let report = run(&env, &mut store, &journal, &request);
    assert!(report.stale, "{report:?}");
    // A read that does not show the edit cannot build its inverse (the app
    // reads again first, so it is no longer there).
    let env = self::env();
    let renamed = sent(&env, &mut store, MusicEdit::Rename { id: DISCO, name: "Funk".into() });
    assert!(renamed.inverse(&env.snapshot).unwrap_err().contains("no longer shows"));
    // A move from the top level is not undoable yet: not recorded.
    let env = self::env();
    let (report, _d, _j) = send(&env, &mut store, MusicEdit::Move { id: LOOSE, into: EMPTYDIR });
    assert!(matches!(report.verdict, Verdict::Sent { .. }) && report.applied.is_none());
}

#[test]
fn undo_of_a_create_deletes_only_that_empty_playlist_and_redo_makes_it_again() {
    let env = self::env();
    let mut store = sending_link();
    let done = sent(&env, &mut store, MusicEdit::CreatePlaylist { parent: Some(DJ), name: "New".into() });
    let Recorded::Created { id: made, .. } = done else { panic!() };
    let (report, _d) = undo(&env, &mut store, &done);
    assert_eq!(report.verdict, Verdict::Sent { events: 1 }, "{report:?}");
    assert!(env.music.playlists.borrow().iter().all(|p| p.pid != made), "deleted");
    assert_eq!(env.music.playlists.borrow().len(), 7, "nothing else went");
    // Redo makes it again, under a new persistent ID the history remaps to.
    let undone = report.applied.unwrap();
    let (report, _d) = undo(&env, &mut store, &undone);
    let again = report.applied.unwrap();
    let (old, new) = again.remade(&undone).unwrap();
    assert_eq!(old, made);
    assert!(store.created.contains(&new));
    let mut appended = Recorded::Added { playlist: made, added: vec![1], entries: vec![(1, track_pid(1))] };
    appended.remap(old, new);
    assert!(matches!(appended, Recorded::Added { playlist, .. } if playlist == new));
}

#[test]
fn undo_of_a_create_is_refused_once_it_holds_anything_or_was_not_rbxports() {
    let env = self::env();
    let mut store = sending_link();
    let done = sent(&env, &mut store, MusicEdit::CreatePlaylist { parent: Some(DJ), name: "New".into() });
    let Recorded::Created { id: made, .. } = done.clone() else { panic!() };
    env.refresh().unwrap();
    let request = done.inverse(&env.snapshot()).unwrap();
    // A song added to it in Music since.
    env.music.playlists.borrow_mut().iter_mut().find(|p| p.pid == made).unwrap().entries.push((7777, track_pid(1)));
    let (_d, journal) = self::journal();
    let report = run(&env, &mut store, &journal, &request);
    assert!(report.stale, "{report:?}");
    assert!(env.music.playlists.borrow().iter().any(|p| p.pid == made), "never deleted");
    assert_eq!(env.music.sends.get(), 1);
    // A history entry naming a playlist rbxport did not make (stale or
    // forged): Empty is empty, but never deleted.
    let forged = Recorded::Created { id: EMPTYDIR, parent: Some(DJ), name: "Empty".into(), folder: true };
    let request = forged.inverse(&env.snapshot()).unwrap();
    let report = run(&env, &mut store, &journal, &request);
    assert_eq!(refused_check(&report), "precondition", "{report:?}");
    assert!(env.music.playlist(105).is_some());
    // A window request can never claim to be an undo: the purpose is not read.
    let json = serde_json::json!({"request": "r", "edit": {"kind": "deleteFolder", "id": "00000000000000D2"}, "expected": [], "purpose": "undo"});
    assert_eq!(serde_json::from_value::<EditRequest>(json).unwrap().purpose, Purpose::Window);
    // Deleting from the window runs in shadow while its switch is off.
    let mut request = request;
    request.purpose = Purpose::Window;
    let report = run(&env, &mut store, &journal, &request);
    assert!(matches!(&report.verdict, Verdict::Checked { not_sent, .. } if not_sent.contains("Delete playlists and folders is off")), "{report:?}");
}

#[test]
fn an_undo_is_sent_or_refused_never_run_in_shadow_and_its_entry_is_kept() {
    let env = self::env();
    let mut store = sending_link();
    let done = sent(&env, &mut store, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7)] });
    // Sending turned off since.
    let mut off = LinkStore { mode: Mode::ReadOnly, ..store.clone() };
    let (report, _d) = undo(&env, &mut off, &done);
    assert!(refused(&report).contains("Send edits to Music is off"), "{report:?}");
    assert!(!report.stale);
    // On hold.
    let mut held = store.clone();
    held.hold([HOUSE], |_| "HOUSE".into(), "r");
    let (report, _d) = undo(&env, &mut held, &done);
    assert!(refused(&report).contains("on hold") && !report.stale, "{report:?}");
    assert_eq!(env.music.sends.get(), 1, "nothing sent");
}

#[test]
fn undo_of_a_partial_edit_takes_back_what_was_applied() {
    let mut env = self::env();
    env.stop_after = Some(2);
    let mut store = sending_link();
    let tracks = [6, 7, 8, 9].map(track_pid).to_vec();
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::Append { playlist: DISCO, tracks });
    assert!(matches!(report.verdict, Verdict::Stopped { done: 2, .. }), "{report:?}");
    let done = report.applied.unwrap();
    assert!(matches!(&done, Recorded::Added { added, .. } if added.len() == 2));
    env.stop_after = None;
    let (report, _d) = undo(&env, &mut store, &done);
    assert_eq!(report.verdict, Verdict::Sent { events: 2 }, "{report:?}");
    assert_eq!(entries_of(&env, 102), [track_pid(4)]);
    // An undo that itself stops partway leaves the rest to undo.
    let left = done.left_after(&Recorded::Removed {
        playlist: DISCO,
        before: [4, 6, 7].map(track_pid).to_vec(),
        removed: vec![Removal { entry: 8001, position: 2, track: track_pid(7) }],
        entries: vec![(2000, track_pid(4)), (8000, track_pid(6))],
    });
    assert_eq!(left, Some(Recorded::Added { playlist: DISCO, added: vec![8000], entries: vec![(2000, track_pid(4)), (8000, track_pid(6))] }));
    let gone = |entry, position, t| Removal { entry, position, track: track_pid(t) };
    let removed = Recorded::Removed { playlist: DISCO, before: [1, 2].map(track_pid).to_vec(), removed: vec![gone(1, 0, 1), gone(2, 1, 2)], entries: vec![] };
    let back_one = Recorded::Added { playlist: DISCO, added: vec![9], entries: vec![(9, track_pid(1))] };
    assert_eq!(
        removed.left_after(&back_one),
        Some(Recorded::Removed { playlist: DISCO, before: [1, 2].map(track_pid).to_vec(), removed: vec![gone(2, 1, 2)], entries: vec![(9, track_pid(1))] })
    );
}

#[test]
fn music_undo_and_redo_order_with_rekordbox_entries_and_neither_clears_the_other() {
    use crate::state::{EditHistory, LibraryEdit};
    let music = |n: u64| Recorded::Renamed { id: n, from: "a".into(), to: "b".into() };
    let mut history = EditHistory::default();
    history.record(LibraryEdit::Track(Vec::new()), "Track Edit");
    history.record_music("Rename (iTunes)".into(), music(1));
    // The Music edit is newer: Undo offers it first.
    assert_eq!(history.next_label(true).as_deref(), Some("Rename (iTunes)"));
    let entry = history.music_next(true).unwrap();
    history.take_music(true, entry.seq);
    history.push_music(false, entry.label.clone(), music(2));
    // Then the library's: the step_history path, re-stamped onto Redo.
    assert!(history.music_next(true).is_none());
    assert_eq!(history.next_label(true).as_deref(), Some("Track Edit"));
    let library = history.drop_next(true).unwrap();
    history.push_library(false, library);
    // Redo takes the last undone first: the library entry.
    assert!(history.music_next(false).is_none());
    assert_eq!(history.next_label(false).as_deref(), Some("Track Edit"));
    // A library edit ends the library's Redo only; a Music edit Music's only.
    history.record(LibraryEdit::Track(Vec::new()), "Track Edit");
    assert_eq!(history.redo.len(), 0);
    assert_eq!(history.music_redo.len(), 1);
    history.push_library(false, history.undo.last().cloned().unwrap());
    history.record_music("Rename (iTunes)".into(), music(3));
    assert_eq!((history.redo.len(), history.music_redo.len()), (1, 0));
    // Clearing the library's history (a reload, a permanent edit) keeps Music's.
    history.clear();
    assert!(history.can(true) && history.music_next(true).is_some());
    // A playlist made again is remapped in every Music entry.
    history.push_music(false, "x".into(), Recorded::Added { playlist: 7, added: vec![], entries: vec![] });
    history.remap_music(7, 8);
    assert!(matches!(history.music_redo[0].record, Recorded::Added { playlist: 8, .. }));
}

// ---------------------------------------------------------------- shrink detection (P4b-2 item 2)

#[test]
fn a_loss_while_rbxport_was_closed_alerts_at_the_first_read() {
    let ticked: HashSet<u64> = [HOUSE, BIG].into_iter().collect();
    let saved = counts_of(&counts(&[(HOUSE, 40), (BIG, 60), (LOOSE, 9)]), &ticked);
    assert_eq!(saved.len(), 2, "ticked plain playlists only");
    // Saved and loaded with the store, then judged at the next start.
    let dir = tempfile::tempdir().unwrap();
    LinkStore { counts: saved, ..link() }.save(dir.path()).unwrap();
    let loaded = LinkStore::load(dir.path()).unwrap().unwrap();
    let raised = baseline_alerts(&loaded.counts, &counts(&[(HOUSE, 3), (LOOSE, 9)]));
    assert_eq!(raised.iter().map(|a| (a.id, a.after)).collect::<Vec<_>>(), [(HOUSE, Some(3)), (BIG, None)]);
    // Nothing lost: nothing raised.
    assert_eq!(baseline_alerts(&loaded.counts, &counts(&[(HOUSE, 41), (BIG, 60)])), []);
    // A sent edit moves the saved count with it, so the next start does
    // not take an edit rbxport sent for a loss.
    let env = self::env();
    let mut store = LinkStore { counts: [(BIG, 60)].into_iter().collect(), ..sending_link() };
    let entries: Vec<Entry> = (0..40).map(|i| Entry { position: i, track: track_pid(u64::from((i + 1) % 5 + 1)) }).collect();
    let (_d, journal) = self::journal();
    *env.music.journal.borrow_mut() = Some(journal.path().to_path_buf());
    let report = run(&env, &mut store, &journal, &confirmed(request(&env, MusicEdit::Remove { playlist: BIG, entries }), 40));
    assert_eq!(report.verdict, Verdict::Sent { events: 40 }, "{report:?}");
    assert_eq!(store.counts.get(&BIG), Some(&20));
}

#[test]
fn a_forced_re_read_after_a_truncation_finds_the_entries_icloud_dropped() {
    let env = self::env();
    let mut store = sending_link();
    let done = sent(&env, &mut store, MusicEdit::Append { playlist: DISCO, tracks: [6, 7, 8].map(track_pid).to_vec() });
    let ticked = store.ticked(&env.music.snapshot());
    let mut open = Vec::new();
    merge_reread(&mut open, &done, Instant::now());
    let pass = |open: &[Reread]| reread_due(open, &mut |playlist| read_entries(&env.music, ticked.clone(), playlist));
    assert_eq!(pass(&open), []);
    // iCloud cuts the playlist back by one: too small for `shrank`, found
    // by the re-read.
    let all = env.music.playlists.borrow()[2].entries.clone();
    env.music.playlists.borrow_mut()[2].entries.pop();
    let holds = pass(&open);
    assert_eq!(holds.len(), 1);
    assert!(holds[0].1.starts_with("Music no longer has 1 entry rbxport added"), "{holds:?}");
    // Cut to nothing: read as empty, not as the two reads disagreeing.
    env.music.playlists.borrow_mut()[2].entries.clear();
    assert!(pass(&open)[0].1.contains("3 entries"));
    // iCloud rewrote the playlist: every entry id new, every track there.
    env.music.playlists.borrow_mut()[2].entries = all.iter().map(|(e, t)| (e + 50_000, *t)).collect();
    assert_eq!(pass(&open), [], "rewritten ids alone hold nothing");
    // A copy the playlist had before (Disco holds track 4; add it again) is
    // counted: losing the older one is short too.
    let env2 = self::env();
    let twice = sent(&env2, &mut store, MusicEdit::Append { playlist: DISCO, tracks: vec![track_pid(4)] });
    let mut open2 = Vec::new();
    merge_reread(&mut open2, &twice, Instant::now());
    assert_eq!(open2[0].copies.get(&track_pid(4)), Some(&2));
    env2.music.playlists.borrow_mut()[2].entries.remove(0);
    assert_eq!(reread_due(&open2, &mut |playlist| read_entries(&env2.music, ticked.clone(), playlist)).len(), 1);
    // An undo that removed them takes them out of the re-reads, with their copies.
    let Recorded::Added { added, .. } = &done else { panic!() };
    let removed = Recorded::Removed {
        playlist: DISCO,
        before: Vec::new(),
        removed: added.iter().zip([6, 7, 8]).zip(1..).map(|((e, t), position)| Removal { entry: *e, position, track: track_pid(t) }).collect(),
        entries: vec![],
    };
    merge_reread(&mut open, &removed, Instant::now());
    assert_eq!(open, []);
    // Due at 30 s, then at the end of the shrink window.
    let reread = Reread { playlist: DISCO, added: vec![], copies: std::collections::BTreeMap::new(), at: Instant::now(), passes: 0 };
    assert_eq!(reread.due(), reread.at + Duration::from_secs(30));
    assert_eq!(Reread { passes: 1, ..reread.clone() }.due(), reread.at + EXPECT_FOR);
    // Each alert's hold reason says what happened.
    let never = ShrinkAlert { id: HOUSE, name: "HOUSE".into(), before: 25, after: Some(10), sent_edit: true };
    assert_eq!(alert_reason(&never), "Music shows 10 entries where an edit rbxport sent left 25.");
}

// ---------------------------------------------------------------- the canary (P4b-2 item 3)

const SANDBOX_DIR: u64 = 0xD5;
const DUMMY: u64 = 0x7050;
const DUMMY2: u64 = 0x7051;

/// The library with the sandbox folder and a dummy track by its artist.
fn sandboxed() -> Fake {
    let music = library();
    music.playlists.borrow_mut().push(P {
        id: 110,
        pid: SANDBOX_DIR,
        name: SANDBOX.into(),
        parent: None,
        class: FOLDER_PLAYLIST,
        special: SPECIAL_FOLDER,
        smart: false,
        entries: vec![],
    });
    music.tracks.borrow_mut().push(T { id: 5050, pid: DUMMY, cloud: *b"kUpl", artist: SANDBOX });
    music.tracks.borrow_mut().push(T { id: 5051, pid: DUMMY2, cloud: *b"kUpl", artist: SANDBOX });
    music
}

fn new_version() -> MusicVersion {
    MusicVersion { music: "1.5.7".into(), os: "24G517".into() }
}

/// An env on Music 1.5.7, which has not passed, and a set-up sandbox.
fn canary_env() -> (TestEnv, LinkStore) {
    let mut env = env_with(sandboxed());
    env.version = Some(new_version());
    let mut store = sending_link();
    let proposal = propose_sandbox(&env).unwrap();
    assert_eq!((proposal.folder, proposal.track, proposal.second), (SANDBOX_DIR, DUMMY, DUMMY2));
    set_up_sandbox(&env, &mut store, proposal.folder, proposal.track, proposal.second).unwrap();
    assert!(store.ticks.contains(&SANDBOX_DIR), "ticked, so the firewall admits it");
    (env, store)
}

#[test]
fn the_canary_makes_its_playlist_then_adds_removes_and_renames_and_passes_the_version() {
    let (env, mut store) = canary_env();
    let (_d, journal) = self::journal();
    *env.music.journal.borrow_mut() = Some(journal.path().to_path_buf());
    // Before: an edit on the new version is checked, not sent.
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7)] });
    assert!(matches!(&report.verdict, Verdict::Checked { check_first: true, not_sent, .. } if not_sent.starts_with("check first")), "{report:?}");
    *env.music.journal.borrow_mut() = Some(journal.path().to_path_buf());
    assert_eq!(canary(&env, &mut store, &journal), Ok(new_version()));
    assert!(store.passed.0.contains(&new_version()));
    assert!(store.reorder_passed.contains(&new_version()), "the pass covers range moves");
    // Create, Append A, Append B B, the range move, Remove of the three,
    // Rename, Rename back: each event sent.
    assert_eq!(env.music.sends.get(), 10);
    let made = store.canary.as_ref().unwrap().playlist.unwrap();
    let canary_list = env.music.playlists.borrow().iter().find(|p| p.pid == made).cloned().unwrap();
    assert_eq!((canary_list.name.as_str(), canary_list.parent, canary_list.entries.len()), (CANARY, Some(SANDBOX_DIR), 0));
    assert!(store.holds.is_empty() && store.suspended.is_none());
    assert!(lines(&journal).iter().any(|l| matches!(l, JournalLine::Canary { passed: true, .. })));
    // A second run reuses the playlist.
    assert_eq!(canary(&env, &mut store, &journal), Ok(new_version()));
    assert_eq!(env.music.sends.get(), 19);
    // Now an edit is sent.
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7)] });
    assert!(matches!(report.verdict, Verdict::Sent { .. }), "{report:?}");
}

#[test]
fn a_canary_that_fails_holds_its_playlist_and_leaves_the_version_unpassed() {
    let (env, mut store) = canary_env();
    let (_d, journal) = self::journal();
    *env.music.journal.borrow_mut() = Some(journal.path().to_path_buf());
    // Music deletes the dummy from the library on its Remove (send 6).
    env.music.fault.set(Some((6, Fault::DeletesLibraryTrack)));
    let why = canary(&env, &mut store, &journal).unwrap_err();
    assert!(why.contains("no longer in your library"), "{why}");
    assert!(!store.passed.0.contains(&new_version()));
    let made = store.canary.as_ref().unwrap().playlist.unwrap();
    assert_eq!(store.holds.iter().map(|h| h.id).collect::<Vec<_>>(), [made]);
    assert!(store.suspended.is_some());
    assert_eq!(env.music.sends.get(), 6, "nothing after the failed event");
    assert_eq!(store.reorder_passed, []);
    assert!(lines(&journal).iter().any(|l| matches!(l, JournalLine::Canary { passed: false, .. })));
    // A failure after the add was sent (the rename goes elsewhere) is kind (c) too.
    let (env, mut store) = canary_env();
    *env.music.journal.borrow_mut() = Some(journal.path().to_path_buf());
    env.music.fault.set(Some((9, Fault::RenameOther)));
    assert!(canary(&env, &mut store, &journal).is_err());
    assert!(store.suspended.is_some() && !store.passed.0.contains(&new_version()));
}

#[test]
fn the_canary_range_step_fails_on_every_wrong_move_and_passes_nothing() {
    // Send 5 is the range move: A and the first B to the end.
    for fault in [Fault::Reversed, Fault::Single, Fault::Ignored, Fault::Refuses, Fault::DropsEntry, Fault::MoveDeletesLibraryTrack] {
        let (env, mut store) = canary_env();
        let (_d, journal) = self::journal();
        *env.music.journal.borrow_mut() = Some(journal.path().to_path_buf());
        env.music.fault.set(Some((5, fault)));
        let why = canary(&env, &mut store, &journal).unwrap_err();
        assert!(why.contains("check"), "{fault:?}: {why}");
        assert!(!store.passed.0.contains(&new_version()) && store.reorder_passed.is_empty(), "{fault:?}");
        assert_eq!(env.music.sends.get(), 5, "{fault:?}: nothing after the move");
        // An order-only or refused move is a clean stop; a loss holds.
        let lost = matches!(fault, Fault::DropsEntry | Fault::MoveDeletesLibraryTrack);
        assert_eq!(store.suspended.is_some(), lost, "{fault:?}: {why}");
        // The next check takes the dummies left in it as they are, and passes.
        if !lost {
            assert_eq!(canary(&env, &mut store, &journal), Ok(new_version()), "{fault:?}");
            assert!(store.reorder_passed.contains(&new_version()));
        }
    }
}

#[test]
fn a_sandbox_from_before_the_range_step_is_asked_for_again_and_keeps_its_playlist() {
    let (env, mut store) = canary_env();
    let (_d, journal) = self::journal();
    *env.music.journal.borrow_mut() = Some(journal.path().to_path_buf());
    assert!(canary(&env, &mut store, &journal).is_ok());
    let made = store.canary.as_ref().unwrap().playlist;
    store.canary.as_mut().unwrap().second = None;
    assert!(needs_sandbox(&store));
    let sends = env.music.sends.get();
    assert!(canary(&env, &mut store, &journal).unwrap_err().contains("Set it up again"));
    assert_eq!(env.music.sends.get(), sends);
    // Set up again in the same folder: the playlist it made is kept.
    store.canary = Some(CanarySetup { folder: SANDBOX_DIR, track: DUMMY, second: None, playlist: made });
    set_up_sandbox(&env, &mut store, SANDBOX_DIR, DUMMY, DUMMY2).unwrap();
    assert_eq!(store.canary.as_ref().unwrap().playlist, made);
    assert!(!needs_sandbox(&store));
    assert!(set_up_sandbox(&env, &mut store, SANDBOX_DIR, DUMMY, DUMMY).is_err());
}

#[test]
fn the_canary_refuses_a_missing_or_changed_sandbox_and_asks_for_it_again() {
    // Missing.
    let (env, mut store) = canary_env();
    env.music.playlists.borrow_mut().retain(|p| p.pid != SANDBOX_DIR);
    env.refresh().unwrap();
    let (_d, journal) = self::journal();
    assert!(canary(&env, &mut store, &journal).unwrap_err().contains("Set it up again"));
    assert!(store.canary.is_none(), "the next check asks for the sandbox again");
    assert_eq!(env.music.sends.get(), 0);
    // Another folder of that name, with another persistent ID.
    let (env, mut store) = canary_env();
    env.music.playlists.borrow_mut().iter_mut().find(|p| p.pid == SANDBOX_DIR).unwrap().pid = 0xD6;
    env.refresh().unwrap();
    assert!(canary(&env, &mut store, &journal).unwrap_err().contains("Set it up again"));
    assert_eq!(env.music.sends.get(), 0);
    // The dummy track gone, or no longer by the sandbox artist.
    let (env, mut store) = canary_env();
    env.music.tracks.borrow_mut().iter_mut().find(|t| t.pid == DUMMY).unwrap().artist = "Someone";
    assert!(canary(&env, &mut store, &journal).is_err());
    assert_eq!(env.music.sends.get(), 0);
    // No sandbox at all: nothing to propose.
    let env = self::env();
    assert!(propose_sandbox(&env).unwrap_err().contains(SANDBOX));
}

#[test]
fn the_canary_refuses_a_playlist_holding_a_foreign_track() {
    let (env, mut store) = canary_env();
    let (_d, journal) = self::journal();
    *env.music.journal.borrow_mut() = Some(journal.path().to_path_buf());
    assert!(canary(&env, &mut store, &journal).is_ok());
    let made = store.canary.as_ref().unwrap().playlist.unwrap();
    env.music.playlists.borrow_mut().iter_mut().find(|p| p.pid == made).unwrap().entries.push((7000, track_pid(1)));
    let sends = env.music.sends.get();
    let why = canary(&env, &mut store, &journal).unwrap_err();
    assert!(why.contains("other than the check's own"), "{why}");
    assert_eq!(env.music.sends.get(), sends, "nothing sent");
    assert!(store.holds.is_empty(), "refused before anything was sent: no hold");
}

#[test]
fn the_canary_exception_covers_only_its_own_playlist() {
    let (env, store) = canary_env();
    let version = Some(new_version());
    let decide = |edit: &MusicEdit, purpose: &Purpose| not_sent(edit, &store, &env.snapshot(), version.as_ref(), true, purpose, false, &|id| hex(id)).map(|n| n.reason);
    // The canary's Create in the sandbox needs no switch and no passed version.
    let create = MusicEdit::CreatePlaylist { parent: Some(SANDBOX_DIR), name: CANARY.into() };
    assert_eq!(decide(&create, &Purpose::Canary), None);
    // From the window, the same edit is not sent.
    assert!(decide(&create, &Purpose::Window).unwrap().contains("check first"));
    // The canary may not touch anything else.
    let elsewhere = MusicEdit::Append { playlist: HOUSE, tracks: vec![DUMMY] };
    assert!(decide(&elsewhere, &Purpose::Canary).unwrap().contains("only its own"));
    // A suspension still stops it.
    let mut suspended = store.clone();
    suspended.hold([], hex, "r");
    assert!(not_sent(&create, &suspended, &env.snapshot(), version.as_ref(), true, &Purpose::Canary, false, &|id| hex(id)).unwrap().reason.contains("suspended"));
}

// ---------------------------------------------------------------- the journal and the version (round-2 notes)

#[test]
fn a_version_taken_off_stays_off_at_start_until_a_canary_passes_it() {
    let env = faulty(Fault::DeletesLibraryTrack, 1);
    let mut copy = sending_link();
    let (report, _dir, journal) = send(&env, &mut copy, MusicEdit::Remove { playlist: HOUSE, entries: vec![Entry { position: 0, track: track_pid(1) }] });
    assert!(matches!(report.verdict, Verdict::Indeterminate { .. }));
    let version = Passed::default().0[0].clone();
    assert!(matches!(lines(&journal).last(), Some(JournalLine::End { version_off: Some(v), .. }) if *v == version));
    // The settings were never saved: the next start takes it off again.
    let mut store = sending_link();
    app::suspend_at_start(&mut store, &journal);
    assert!(!store.passed.0.contains(&version));
    // A canary pass on that version later brings it back.
    journal.write(&JournalLine::Canary { at: String::new(), version: version.clone(), passed: true, reason: None }).unwrap();
    assert_eq!(journal.state().unwrap().versions_off, []);
    // The Sent line says the removed track was checked in the library.
    assert!(lines(&journal).iter().any(|l| matches!(l, JournalLine::Sent { removed_in_library: Some(true), .. })));
}

#[test]
fn ive_checked_it_closes_cut_off_edits_then_clears_holds() {
    let env = self::env();
    let (_dir, journal) = self::journal();
    journal.write(&begin(&env, "cut", true)).unwrap();
    let mut store = sending_link();
    assert!(app::suspend_at_start(&mut store, &journal));
    app::clear_holds(&journal, &mut store).unwrap();
    assert!(store.holds.is_empty() && store.suspended.is_none());
    let tail: Vec<&'static str> = lines(&journal).iter().rev().take(2).map(|l| match l {
        JournalLine::End { outcome: EndOutcome::CutOff, .. } => "cutOff",
        JournalLine::Checked { .. } => "checked",
        _ => "other",
    }).collect();
    assert_eq!(tail, ["checked", "cutOff"]);
    assert!(!app::suspend_at_start(&mut sending_link(), &journal));
    // Refused, changing nothing, while the journal can't be read.
    std::fs::write(journal.path(), "{\"line\":\"what\"}\n{\"line\":\"checked\",\"at\":\"\"}\n").unwrap();
    let mut held = sending_link();
    held.hold([HOUSE], |_| "HOUSE".into(), "r");
    assert!(app::clear_holds(&journal, &mut held).is_err());
    assert_eq!(held.holds.len(), 1);
}

// -------- what becomes of a history entry (review round 1)

fn history_with(record: Recorded) -> (crate::state::EditHistory, crate::state::MusicEntry) {
    let mut history = crate::state::EditHistory::default();
    history.record(crate::state::LibraryEdit::Track(Vec::new()), "Track Edit");
    history.record_music("Rename HOUSE (iTunes)".into(), record);
    let entry = history.music_next(true).unwrap();
    (history, entry)
}

#[test]
fn an_undo_that_can_no_longer_be_built_leaves_the_history_and_unblocks_older_ones() {
    // Renamed again on the iPhone since (Funky → Funk → Disco): the inverse
    // cannot be built.
    let env = self::env();
    let renamed = Recorded::Renamed { id: DISCO, from: "Funky".into(), to: "Funk".into() };
    let why = renamed.inverse(&env.snapshot).unwrap_err();
    assert!(!renamed.not_shown_yet(&env.snapshot), "named neither as before nor as after");
    let (mut history, entry) = history_with(renamed);
    let said = settle(&mut history, true, &entry, Err(Unbuilt { why: &why, may_pass: false })).unwrap_err();
    assert!(matches!(&said, Unsettled::Gone(why) if why.contains("taken out of Undo")), "{said:?}");
    // The rekordbox edit under it can be undone again.
    assert!(history.music_next(true).is_none());
    assert_eq!(history.next_label(true).as_deref(), Some("Track Edit"));
}

#[test]
fn a_quick_undo_while_itunes_library_lags_is_kept_to_try_again() {
    let env = self::env();
    let mut store = sending_link();
    // A Create, and a rename, that the read does not show yet.
    let made = sent(&env, &mut store, MusicEdit::CreatePlaylist { parent: Some(DJ), name: "New".into() });
    let renamed = sent(&env, &mut store, MusicEdit::Rename { id: HOUSE, name: "House 24".into() });
    for done in [&made, &renamed] {
        let why = done.inverse(&env.snapshot).unwrap_err();
        assert!(done.not_shown_yet(&env.snapshot), "{done:?}");
        let (mut history, entry) = history_with(done.clone());
        let said = settle(&mut history, true, &entry, Err(Unbuilt { why: &why, may_pass: true })).unwrap_err();
        assert!(matches!(&said, Unsettled::Kept(why) if why.contains("Try again in a moment")), "{said:?}");
        assert_eq!(history.music_next(true).map(|e| e.seq), Some(entry.seq), "kept");
    }
    // Once the read shows it, the undo is built.
    env.refresh().unwrap();
    assert!(!made.not_shown_yet(&env.snapshot()) && made.inverse(&env.snapshot()).is_ok());
    // A Move shows its old folder until read; a Redo of a delete, its old ID.
    let moved = Recorded::Moved { id: HOUSE, from: DJ, to: EMPTYDIR };
    assert!(moved.not_shown_yet(&env.music.snapshot()));
    let deleted = Recorded::Deleted { id: DISCO, parent: Some(DJ), name: "Disco".into(), folder: false };
    assert!(deleted.not_shown_yet(&env.music.snapshot()));
}

#[test]
fn a_refused_undo_is_kept_or_dropped_by_why_and_a_sent_one_moves_to_redo() {
    let env = self::env();
    let mut store = sending_link();
    let done = sent(&env, &mut store, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7)] });
    // Kept: sending off for it.
    let (mut history, entry) = history_with(done.clone());
    let mut off = LinkStore { mode: Mode::ReadOnly, ..store.clone() };
    let (report, _d) = undo(&env, &mut off, &done);
    assert!(matches!(settle(&mut history, true, &entry, Ok(&report)), Err(Unsettled::Kept(_))));
    assert_eq!(history.music_next(true).map(|e| e.seq), Some(entry.seq));
    // Sent: on Redo as what the undo did.
    let (report, _d) = undo(&env, &mut store, &done);
    let note = settle(&mut history, true, &entry, Ok(&report)).unwrap();
    assert!(note.starts_with("Undone in Music"), "{note}");
    assert!(history.music_next(true).is_none());
    assert!(matches!(history.music_next(false).map(|e| e.record), Some(Recorded::Removed { .. })));
    // A second run of the same, stale entry finds it gone: nothing moves.
    let before = (history.music_undo.len(), history.music_redo.len());
    history.take_music(true, entry.seq);
    assert_eq!((history.music_undo.len(), history.music_redo.len()), before);
    // Dropped: the playlist changed since.
    let env = self::env();
    let done = sent(&env, &mut store, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7)] });
    env.music.playlists.borrow_mut()[1].entries.push((9999, track_pid(9)));
    let (mut history, entry) = history_with(done.clone());
    let (report, _d) = undo(&env, &mut store, &done);
    assert!(matches!(settle(&mut history, true, &entry, Ok(&report)), Err(Unsettled::Gone(_))));
    assert!(history.music_next(true).is_none());
}

#[test]
fn an_undo_stopped_partway_leaves_the_rest_on_undo_and_the_part_on_redo() {
    let mut env = self::env();
    let mut store = sending_link();
    let done = sent(&env, &mut store, MusicEdit::Append { playlist: DISCO, tracks: [6, 7, 8].map(track_pid).to_vec() });
    let (mut history, entry) = history_with(done.clone());
    env.stop_after = Some(4);
    let (report, _d) = undo(&env, &mut store, &done);
    assert!(matches!(report.verdict, Verdict::Stopped { done: 1, .. }), "{report:?}");
    assert!(matches!(settle(&mut history, true, &entry, Ok(&report)), Err(Unsettled::Gone(why)) if why.contains("stopped after 1 of 3")));
    assert!(matches!(history.music_next(true).map(|e| e.record), Some(Recorded::Added { added, .. }) if added.len() == 2));
    assert!(matches!(history.music_next(false).map(|e| e.record), Some(Recorded::Removed { removed, .. }) if removed.len() == 1));
}

#[test]
fn a_canary_stopped_before_its_rename_back_puts_the_name_back_first() {
    let (env, mut store) = canary_env();
    let (_d, journal) = self::journal();
    *env.music.journal.borrow_mut() = Some(journal.path().to_path_buf());
    assert!(canary(&env, &mut store, &journal).is_ok());
    let made = store.canary.as_ref().unwrap().playlist.unwrap();
    env.music.playlists.borrow_mut().iter_mut().find(|p| p.pid == made).unwrap().name = "rbxport canary (checking)".into();
    assert!(canary(&env, &mut store, &journal).is_ok());
    assert_eq!(env.music.playlists.borrow().iter().find(|p| p.pid == made).unwrap().name, CANARY);
    // A refusal before anything was sent holds nothing.
    let mut paused = env_with(sandboxed());
    paused.version = Some(new_version());
    paused.paused = true;
    let mut store = store.clone();
    assert!(canary(&paused, &mut store, &journal).is_err());
    assert!(store.holds.is_empty() && store.suspended.is_none());
}

// ---------------------------------------------------------------- P4b-2b: holds, re-reads, quick undo

#[test]
fn a_shrink_holds_its_playlist_alone_clears_by_itself_or_by_that_was_me_but_not_by_ive_checked_it() {
    let ticked_store = || LinkStore { ticks: vec![HOUSE, BIG, LOOSE], ..sending_link() };
    let mut store = ticked_store();
    let mut expected = Vec::new();
    let now = Instant::now();
    let full = counts(&[(HOUSE, 40), (BIG, 60), (LOOSE, 9)]);
    // The first read after opening is judged against the saved counts.
    let (raised, changed) = judge_read(&mut store, &mut expected, None, &full, now);
    assert!(raised.is_empty() && changed, "counts saved");
    let cut = counts(&[(HOUSE, 3), (BIG, 60), (LOOSE, 9)]);
    let (raised, _) = judge_read(&mut store, &mut expected, Some(&full), &cut, now);
    assert_eq!(raised.len(), 1);
    assert_eq!(store.holds.iter().map(|h| (h.id, h.shrank_from)).collect::<Vec<_>>(), [(HOUSE, Some(40))]);
    assert!(store.suspended.is_none(), "a shrink by no sent edit suspends nothing");
    // Back to its count: the hold clears by itself.
    let (_, changed) = judge_read(&mut store, &mut expected, Some(&cut), &full, now);
    assert!(changed && store.holds.is_empty());
    // Cut again; a hold after a sent edit (Big) comes too.
    judge_read(&mut store, &mut expected, Some(&full), &cut, now);
    store.hold([BIG], |_| "Big".into(), "an edit's outcome was not the one meant");
    // I've Checked It is for the sent edit's hold only.
    let (_dir, journal) = self::journal();
    app::clear_holds(&journal, &mut store).unwrap();
    assert_eq!(store.holds.iter().map(|h| h.id).collect::<Vec<_>>(), [HOUSE]);
    assert!(store.suspended.is_none());
    // That Was Me clears HOUSE's, and only a shrink hold.
    store.hold([BIG], |_| "Big".into(), "r");
    assert!(!store.clear_shrink(BIG));
    assert!(store.clear_shrink(HOUSE));
    assert_eq!(store.holds.iter().map(|h| h.id).collect::<Vec<_>>(), [BIG]);
    // A shrink hold that a sent edit's alert then reaches is that kind now.
    let mut store = ticked_store();
    store.hold_shrink(HOUSE, "HOUSE", "r", 40);
    store.hold([HOUSE], |_| "HOUSE".into(), "never shown");
    assert_eq!(store.holds[0].shrank_from, None);
    // A store saved before shrink holds had a kind loads them as sent-edit holds.
    let old: Hold = serde_json::from_str(r#"{"id":"A1","name":"HOUSE","reason":"r","at":""}"#).unwrap();
    assert_eq!(old.shrank_from, None);
}

#[test]
fn a_baseline_loss_across_a_restart_holds_at_the_first_read_and_sent_edit_suspends() {
    // Counts saved, then the store loaded at the next start.
    let ticked: HashSet<u64> = [HOUSE].into_iter().collect();
    let dir = tempfile::tempdir().unwrap();
    LinkStore { ticks: vec![HOUSE], counts: counts_of(&counts(&[(HOUSE, 40)]), &ticked), ..sending_link() }.save(dir.path()).unwrap();
    let mut store = LinkStore::load(dir.path()).unwrap().unwrap();
    let (raised, _) = judge_read(&mut store, &mut Vec::new(), None, &counts(&[(HOUSE, 2)]), Instant::now());
    assert_eq!(raised.len(), 1);
    assert_eq!(store.holds[0].shrank_from, Some(40));
    // An edit rbxport sent that never showed holds and suspends.
    let mut store = LinkStore { ticks: vec![HOUSE], ..sending_link() };
    let now = Instant::now();
    let mut open = expecting(10, 25, now);
    let at10 = counts(&[(HOUSE, 10)]);
    judge_read(&mut store, &mut open, Some(&at10), &at10, now + EXPECT_FOR);
    assert_eq!(store.holds[0].shrank_from, None);
    assert!(store.suspended.is_some());
}

#[test]
fn an_undo_of_an_append_waits_out_a_name_itunes_library_has_not_caught_up_on() {
    let env = self::env();
    let mut store = sending_link();
    let done = sent(&env, &mut store, MusicEdit::Append { playlist: DISCO, tracks: vec![track_pid(7)] });
    env.refresh().unwrap();
    // Built from a read that shows the old name, then renamed in Music.
    let request = done.inverse(&env.snapshot()).unwrap();
    env.music.playlists.borrow_mut()[2].name = "Funk".into();
    let (_d, journal) = self::journal();
    let report = run(&env, &mut store, &journal, &request);
    assert!(refused(&report).contains("Try again in a moment") && !report.stale, "{report:?}");
    // Once read, the undo runs.
    let (report, _d) = undo(&env, &mut store, &done);
    assert_eq!(report.verdict, Verdict::Sent { events: 1 }, "{report:?}");
    // A rename's own undo, though, depends on the name: one that changed
    // since is stale.
    let env = self::env();
    let renamed = sent(&env, &mut store, MusicEdit::Rename { id: DISCO, name: "Funk".into() });
    env.refresh().unwrap();
    let request = renamed.inverse(&env.snapshot()).unwrap();
    env.music.playlists.borrow_mut()[2].name = "Soul".into();
    let report = run(&env, &mut store, &journal, &request);
    assert!(report.stale, "{report:?}");
}

#[test]
fn a_cut_while_a_sent_edit_settles_is_held_as_that_edits_and_suspends() {
    // A Remove sent (40 → 39), then iCloud puts back a 3-entry copy.
    let mut store = LinkStore { ticks: vec![HOUSE], ..sending_link() };
    let now = Instant::now();
    let mut open = expecting(40, 39, now);
    let (raised, _) = judge_read(&mut store, &mut open, Some(&counts(&[(HOUSE, 40)])), &counts(&[(HOUSE, 3)]), now);
    assert!(raised.len() == 1 && raised[0].sent_edit);
    assert_eq!(store.holds[0].shrank_from, None, "not a shrink hold: That Was Me and the count coming back don't clear it");
    assert!(store.suspended.is_some());
    assert!(!store.clear_shrink(HOUSE));
    judge_read(&mut store, &mut Vec::new(), Some(&counts(&[(HOUSE, 3)])), &counts(&[(HOUSE, 39)]), now);
    assert_eq!(store.holds.len(), 1);
}

#[test]
fn an_edit_merged_back_makes_a_shrink_hold_a_sent_edits_and_never_the_reverse() {
    let before = sending_link();
    let mut live = before.clone();
    live.hold_shrink(HOUSE, "HOUSE", "lost", 40);
    // The edit's copy held HOUSE after a send.
    let mut after = before.clone();
    after.hold([HOUSE], |_| "HOUSE".into(), "not the one meant");
    live.merge_edit(&before, &after);
    assert_eq!((live.holds.len(), live.holds[0].shrank_from), (1, None));
    assert!(live.suspended.is_some());
    // A shrink hold from an edit's copy never softens a sent edit's hold.
    let mut live = before.clone();
    live.hold([HOUSE], |_| "HOUSE".into(), "r");
    let mut after = before.clone();
    after.hold_shrink(HOUSE, "HOUSE", "lost", 40);
    live.merge_edit(&before, &after);
    assert_eq!(live.holds[0].shrank_from, None);
}

// -------- the confirmed view (b2, docs/plans/confirmed-view.md)

impl TestEnv {
    /// Keeps what an edit Music read back as meant left, as `run_one` does.
    fn confirm(&self, report: &Report) {
        let applied = report.applied.as_ref().expect("an edit that was sent");
        let awaited = crate::music_pending::Awaited::of(applied, "edit".into(), self.now());
        crate::music_pending::add(&mut self.pending.borrow_mut(), awaited);
    }

    /// The view the window draws: the library read with what Music confirmed.
    fn view(&self) -> Arc<MusicSnapshot> {
        Arc::clone(crate::music_pending::Confirmed::of(&self.snapshot(), &self.pending.borrow(), self.now()).view())
    }

    /// A request from the window, built from the view it draws.
    fn ask(&self, edit: MusicEdit) -> EditRequest {
        let view = self.view();
        let expected = match &edit {
            MusicEdit::CreatePlaylist { parent, .. } | MusicEdit::CreateFolder { parent, .. } => vec![Expected::of(&view, *parent).unwrap()],
            other => other.touched().into_iter().map(|id| Expected::of(&view, Some(id)).unwrap()).collect(),
        };
        EditRequest { request: uuid::Uuid::new_v4().to_string(), edit, expected, confirmed: None, purpose: Purpose::Window }
    }
}

/// Runs a request on a sending link with the journal watched by the Fake.
fn send_request(env: &TestEnv, store: &mut LinkStore, request: &EditRequest) -> Report {
    let (_dir, journal) = self::journal();
    *env.music.journal.borrow_mut() = Some(journal.path().to_path_buf());
    run(env, store, &journal, request)
}

#[test]
fn a_playlist_just_made_takes_songs_and_two_renames_before_the_library_lists_it() {
    // The library read (`snapshot`) never catches up in this test.
    let env = self::env();
    let mut store = sending_link();
    let made = env.ask(MusicEdit::CreatePlaylist { parent: Some(DJ), name: "Opener".into() });
    let report = send_request(&env, &mut store, &made);
    assert_eq!(report.verdict, Verdict::Sent { events: 1 });
    env.confirm(&report);
    let id = *store.created.last().unwrap();
    assert!(!env.snapshot().playlists.iter().any(|p| p.id == id), "the library doesn't list it yet");
    // Songs dragged onto it, twice, then renamed twice: each checked against
    // what Music confirmed, each sent.
    for tracks in [vec![track_pid(1)], vec![track_pid(3), track_pid(4)]] {
        let add = env.ask(MusicEdit::Append { playlist: id, tracks });
        let report = send_request(&env, &mut store, &add);
        assert!(matches!(report.verdict, Verdict::Sent { .. }), "{report:?}");
        env.confirm(&report);
    }
    for name in ["Opener B", "Opener C"] {
        let rename = env.ask(MusicEdit::Rename { id, name: name.into() });
        let report = send_request(&env, &mut store, &rename);
        assert_eq!(report.verdict, Verdict::Sent { events: 1 }, "{report:?}");
        env.confirm(&report);
    }
    let live = env.music.playlists.borrow().iter().find(|p| p.pid == id).map(|p| (p.name.clone(), p.entries.iter().map(|(_, t)| *t).collect::<Vec<_>>())).unwrap();
    assert_eq!(live, ("Opener C".to_owned(), vec![track_pid(1), track_pid(3), track_pid(4)]));
    let drawn = env.view();
    let drawn = drawn.playlists.iter().find(|p| p.id == id).unwrap();
    assert_eq!((drawn.name.as_str(), drawn.items.len()), ("Opener C", 3));
}

#[test]
fn undoing_a_just_made_playlist_deletes_it_at_once_and_a_stale_view_is_refused() {
    let env = self::env();
    let mut store = sending_link();
    let made = env.ask(MusicEdit::CreatePlaylist { parent: Some(DJ), name: "Oops".into() });
    let report = send_request(&env, &mut store, &made);
    env.confirm(&report);
    let id = *store.created.last().unwrap();
    // ⌘Z before the library lists it (the user's choice): the one empty delete.
    let undo = report.applied.as_ref().unwrap().inverse(&env.view()).unwrap();
    let report = send_request(&env, &mut store, &undo);
    assert_eq!(report.verdict, Verdict::Sent { events: 1 }, "{report:?}");
    assert!(!env.music.playlists.borrow().iter().any(|p| p.pid == id), "deleted in Music");
    // A playlist renamed on the phone after Music confirmed rbxport's edit:
    // the view is wrong, S5 refuses the next edit as stale, nothing is sent.
    let env = self::env();
    let mut store = sending_link();
    let rename = env.ask(MusicEdit::Rename { id: DISCO, name: "Disco B".into() });
    let report = send_request(&env, &mut store, &rename);
    env.confirm(&report);
    env.music.playlists.borrow_mut().iter_mut().find(|p| p.pid == DISCO).unwrap().name = "From the phone".into();
    let sends = env.music.sends.get();
    let again = env.ask(MusicEdit::Rename { id: DISCO, name: "Disco C".into() });
    let report = send_request(&env, &mut store, &again);
    assert!(report.stale && refused(&report).contains("renamed or moved"), "{report:?}");
    assert_eq!(env.music.sends.get(), sends, "nothing sent");
}

#[test]
fn undo_redo_and_undo_of_a_just_made_playlist_and_an_appends_undo_go_ahead_before_the_library_shows_them() {
    let env = self::env();
    let mut store = sending_link();
    let made = env.ask(MusicEdit::CreatePlaylist { parent: Some(DJ), name: "Opener".into() });
    let report = send_request(&env, &mut store, &made);
    env.confirm(&report);
    let mut record = report.applied.clone().unwrap();
    // ⌘Z, ⇧⌘Z, ⌘Z, each built from what Music confirmed, each sent.
    for _ in 0..3 {
        let step = record.inverse(&env.view()).unwrap();
        let report = send_request(&env, &mut store, &step);
        assert_eq!(report.verdict, Verdict::Sent { events: 1 }, "{report:?}");
        env.confirm(&report);
        record = report.applied.clone().unwrap();
    }
    assert!(!env.music.playlists.borrow().iter().any(|p| p.name == "Opener"), "made, undone, redone and undone");
    // Songs added to HOUSE, then undone before the library shows them.
    let add = env.ask(MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(5), track_pid(6)] });
    let report = send_request(&env, &mut store, &add);
    env.confirm(&report);
    let before = env.snapshot().playlists.iter().find(|p| p.id == HOUSE).unwrap().items.clone();
    let undo = report.applied.as_ref().unwrap().inverse(&env.view()).unwrap();
    let report = send_request(&env, &mut store, &undo);
    assert!(matches!(report.verdict, Verdict::Sent { events: 2 }), "{report:?}");
    assert_eq!(entries_of(&env, 101), before, "back to what it held");
}

/// A probe Music didn't answer is said apart from one it answered with
/// something else.
#[test]
fn a_probe_music_did_not_answer_is_said_apart_from_one_it_answered_otherwise() {
    let answered = music_shadow::Probe {
        reference: "track id 70 of user playlist id 900".into(),
        track: true,
        library: false,
        expected: Some(0x1111),
        persistent_id: Ok("0000000000002222".into()),
        class: Ok("cFlT".into()),
        name: Ok("x".into()),
    };
    let unanswered = music_shadow::Probe { persistent_id: Err("Connection is invalid. (-609)".into()), ..answered.clone() };
    let planned = |probes: Vec<music_shadow::Probe>| music_shadow::Planned { what: "remove".into(), aeprint: String::new(), check: Ok(()), probes };

    let (outcome, reason) = judge(&planned(vec![unanswered.clone()]));
    assert_eq!(outcome, EventOutcome::Mismatch);
    assert!(reason.as_deref().is_some_and(|r| r.contains("may be gone")), "{reason:?}");

    // One reference answered with something else outweighs one unanswered.
    for probes in [vec![answered.clone()], vec![unanswered, answered]] {
        let (outcome, reason) = judge(&planned(probes));
        assert_eq!(outcome, EventOutcome::Mismatch);
        assert!(reason.as_deref().is_some_and(|r| r.contains("now something else")), "{reason:?}");
    }
}

/// Stage 1, step 9: Music quit and opened again between two events. The
/// edit stops cleanly after the ones sent, and says Music quit, not that
/// something an event names is something else.
#[test]
fn music_quitting_between_events_stops_and_says_so() {
    let mut env = self::env();
    // After event 1, Music quits and is opened again: event 2's checks ask
    // a Music that is not the one the edit started with.
    env.between = Some((1, Box::new(|music: &Fake| music.process.set(MusicProcess { pid: 8, launched_ms: 8 }))));
    let mut store = sending_link();
    let (report, _dir, journal) = send(&env, &mut store, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7), track_pid(8)] });
    assert!(matches!(&report.verdict, Verdict::Stopped { done: 1, total: 2, by_you: false, .. }), "{report:?}");
    assert!(store.holds.is_empty() && store.suspended.is_none(), "a clean stop holds nothing");
    match lines(&journal).last() {
        Some(JournalLine::End { outcome: EndOutcome::Stopped { at: 2, reason }, .. }) => assert_eq!(reason, MUSIC_GONE),
        other => panic!("{other:?}"),
    }
}

// ---------------------------------------------------------------- R1: entries by (position, track)

/// A Fake whose entry ids swap between the copies of a track at every read
/// of them (reorder spikes R6, R7), each read a third of a second, so the
/// facts age and are read again within an edit.
fn swapping() -> TestEnv {
    let mut music = library();
    music.per_read = Duration::from_millis(333);
    music.swap_copies.set(true);
    env_with(music)
}

#[test]
fn removes_appends_and_their_undo_and_redo_pass_while_music_swaps_the_ids_of_copies() {
    // HOUSE is 1, 2, 3, 2: both copies of 2, and the 1.
    let env = swapping();
    let mut store = reorder_link(&env);
    let entries = [(0, 1), (1, 2), (3, 2)].map(|(position, t)| Entry { position, track: track_pid(t) }).to_vec();
    let done = sent(&env, &mut store, MusicEdit::Remove { playlist: HOUSE, entries });
    assert_eq!(entries_of(&env, 101), [track_pid(3)]);
    assert!(matches!(&done, Recorded::Removed { removed, .. } if removed.iter().map(|r| r.track).eq([1, 2, 2].map(track_pid))), "{done:?}");
    let (report, _d) = undo(&env, &mut store, &done);
    assert!(matches!(report.verdict, Verdict::Sent { .. }), "{report:?}");
    assert_eq!(entries_of(&env, 101), [1, 2, 3, 2].map(track_pid), "put back in place");
    // Redo removes the re-added three by position, copies and all.
    let (report, _d) = undo(&env, &mut store, &report.applied.unwrap());
    assert_eq!(report.verdict, Verdict::Sent { events: 3 }, "{report:?}");
    assert_eq!(entries_of(&env, 101), [track_pid(3)]);
    assert!(store.holds.is_empty() && store.suspended.is_none());

    // An Append of a track the playlist holds: Music's answer may name the
    // other copy by the read-back, and the undo still takes the last ones.
    let env = swapping();
    let done = sent(&env, &mut store, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(2), track_pid(2)] });
    assert_eq!(entries_of(&env, 101), [1, 2, 3, 2, 2, 2].map(track_pid));
    let (report, _d) = undo(&env, &mut store, &done);
    assert_eq!(report.verdict, Verdict::Sent { events: 2 }, "{report:?}");
    assert_eq!(entries_of(&env, 101), [1, 2, 3, 2].map(track_pid));
    let (report, _d) = undo(&env, &mut store, &report.applied.unwrap());
    assert_eq!(report.verdict, Verdict::Sent { events: 2 }, "{report:?}");
    assert_eq!(entries_of(&env, 101), [1, 2, 3, 2, 2, 2].map(track_pid));
}

#[test]
fn emptying_a_playlist_in_shadow_checks_out_while_music_swaps_the_ids_of_copies() {
    // Big holds five tracks twelve times each; read again chunk by chunk.
    let env = swapping();
    let (_dir, journal) = journal();
    let report = run(&env, &mut link(), &journal, &empty_big(&env));
    assert!(sound(&report), "{report:?}");
    assert_eq!(report.events.len(), 60);
    assert!(env.music.facts_reads.get() > 4, "{}", env.music.facts_reads.get());
}

#[test]
fn music_renumbering_its_entries_between_events_or_before_an_undo_changes_nothing() {
    // Between events: time passes and Music gives HOUSE new entry ids. The
    // next event's facts are read again and continue from the last read-back.
    let mut env = self::env();
    env.between = Some((1, Box::new(|music: &Fake| {
        music.clock.set(music.clock.get() + Duration::from_secs(10));
        music.renumber(101);
    })));
    let mut store = reorder_link(&env);
    let entries = vec![Entry { position: 0, track: track_pid(1) }, Entry { position: 2, track: track_pid(3) }];
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::Remove { playlist: HOUSE, entries });
    assert_eq!(report.verdict, Verdict::Sent { events: 2 }, "{report:?}");
    assert_eq!(entries_of(&env, 101), [2, 2].map(track_pid));
    // Before the undo: the precondition is the tracks, not the ids.
    let done = report.applied.unwrap();
    env.music.renumber(101);
    let (report, _d) = undo(&env, &mut store, &done);
    assert!(matches!(report.verdict, Verdict::Sent { .. }), "{report:?}");
    assert_eq!(entries_of(&env, 101), [1, 2, 3, 2].map(track_pid));

    // An undo of an Append stopped partway, renumbered before the rest is
    // undone: the rest is the last entries, by position.
    let mut env = self::env();
    let mut store = sending_link();
    let done = sent(&env, &mut store, MusicEdit::Append { playlist: DISCO, tracks: [6, 7, 8].map(track_pid).to_vec() });
    let (mut history, entry) = history_with(done.clone());
    env.stop_after = Some(4);
    let (report, _d) = undo(&env, &mut store, &done);
    assert!(matches!(settle(&mut history, true, &entry, Ok(&report)), Err(Unsettled::Gone(_))));
    let rest = history.music_next(true).unwrap().record;
    assert!(matches!(&rest, Recorded::Added { added, .. } if added.len() == 2), "{rest:?}");
    env.stop_after = None;
    env.music.renumber(102);
    let (report, _d) = undo(&env, &mut store, &rest);
    assert_eq!(report.verdict, Verdict::Sent { events: 2 }, "{report:?}");
    assert_eq!(entries_of(&env, 102), [track_pid(4)]);
}

#[test]
fn a_remove_that_takes_another_copy_of_the_track_is_indeterminate() {
    // HOUSE is 1, 2, 3, 2: the first 2 is named, Music takes the second.
    for swap in [false, true] {
        let env = faulty(Fault::OtherCopy, 1);
        env.music.swap_copies.set(swap);
        let mut store = sending_link();
        let (report, _dir, journal) = send(&env, &mut store, MusicEdit::Remove { playlist: HOUSE, entries: vec![Entry { position: 1, track: track_pid(2) }] });
        assert_indeterminate(&env, &report, &store, &[HOUSE], 1);
        assert_eq!(entries_of(&env, 101), [1, 2, 3].map(track_pid));
        let applied = lines(&journal).into_iter().find_map(|l| match l {
            JournalLine::Sent { applied, .. } => Some(applied),
            _ => None,
        });
        assert_eq!(applied, Some(None), "neither the edit nor the state before");
    }
}

#[test]
fn each_remove_names_the_entry_id_its_copy_has_in_that_events_own_read() {
    // Big's positions 0 and 5 both hold track 2, one of twelve copies. After
    // the first event the ids of the copies have moved on: the second event
    // must name the id position 0 has now, not the one planned from.
    let env = swapping();
    let mut store = sending_link();
    let entries = vec![Entry { position: 0, track: track_pid(2) }, Entry { position: 5, track: track_pid(2) }];
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::Remove { playlist: BIG, entries });
    assert_eq!(report.verdict, Verdict::Sent { events: 2 }, "{report:?}");
    let want: Vec<u64> = (1..=60).map(|n| track_pid(n % 5 + 1)).enumerate().filter(|(i, _)| ![0, 5].contains(i)).map(|(_, t)| t).collect();
    assert_eq!(entries_of(&env, 106), want);
}

#[test]
fn while_music_swaps_the_ids_of_copies_a_real_change_still_stops_or_refuses() {
    // A phone add between events is still a clean stop.
    let mut env = swapping();
    env.between = Some((1, Box::new(|music: &Fake| {
        music.clock.set(music.clock.get() + Duration::from_secs(10));
        music.playlists.borrow_mut()[1].entries.push((1999, track_pid(9)));
    })));
    let mut store = sending_link();
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(2), track_pid(8)] });
    assert!(matches!(&report.verdict, Verdict::Stopped { done: 1, by_you: false, reason, .. } if reason.contains("changed in Music during the edit")), "{report:?}");
    assert!(store.holds.is_empty() && store.suspended.is_none());
    // An undo whose playlist really changed since is refused, and stale.
    let env = swapping();
    let done = sent(&env, &mut store, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(2)] });
    env.music.playlists.borrow_mut()[1].entries.remove(0);
    let sends = env.music.sends.get();
    let (report, _d) = undo(&env, &mut store, &done);
    assert!(report.stale && env.music.sends.get() == sends, "{report:?}");
}

#[test]
fn a_remove_that_takes_the_adjacent_copy_of_its_track_leaves_the_same_playlist_and_passes() {
    // The remaining risk of §12: when the copies sit side by side, either
    // one going leaves the same playlist.
    let mut music = library();
    music.playlists.get_mut()[4].entries.push((3001, track_pid(5)));
    let env = env_with(music);
    env.music.fault.set(Some((1, Fault::OtherCopy)));
    let mut store = sending_link();
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::Remove { playlist: LOOSE, entries: vec![Entry { position: 0, track: track_pid(5) }] });
    assert_eq!(report.verdict, Verdict::Sent { events: 1 }, "{report:?}");
    assert_eq!(env.music.playlist(104).unwrap().entries, [(3000, track_pid(5))], "the other copy went");
}

// ---------------------------------------------------------------- R4: reorder by range moves

/// Loose holds eight different songs, 1 to 8: position p holds song p + 1.
fn crate_env() -> TestEnv {
    let mut music = library();
    music.playlists.get_mut()[4].entries = (1..=8).map(|n| (3000 + n as i64, track_pid(n))).collect();
    env_with(music)
}

/// Sending on, with range moves passed for this version too.
fn reorder_link(env: &TestEnv) -> LinkStore {
    LinkStore { reorder_passed: env.version.clone().into_iter().collect(), ..sending_link() }
}

/// The order after lifting Loose's songs at `lifted` (0-based positions)
/// and putting them down before the `at`-th of the rest.
fn drag(lifted: &[u32], at: usize) -> Vec<Entry> {
    let mut rest: Vec<u32> = (0..8).filter(|p| !lifted.contains(p)).collect();
    let at = at.min(rest.len());
    rest.splice(at..at, lifted.iter().copied());
    rest.into_iter().map(|position| Entry { position, track: track_pid(u64::from(position) + 1) }).collect()
}

fn songs(order: &[Entry]) -> Vec<u64> {
    order.iter().map(|e| e.track).collect()
}

fn reorder(order: Vec<Entry>) -> MusicEdit {
    MusicEdit::Reorder { playlist: LOOSE, order }
}

/// A Sent line's applied, read-back and moved-in-library.
type SentLine = (Option<bool>, Result<String, String>, Option<bool>);

fn sent_lines(journal: &Journal) -> Vec<SentLine> {
    lines(journal).into_iter().filter_map(|l| match l {
        JournalLine::Sent { applied, read_back, moved_in_library, .. } => Some((applied, read_back, moved_in_library)),
        _ => None,
    }).collect()
}

#[test]
fn drags_of_every_shape_are_sent_as_range_moves_within_their_bound() {
    // (lifted, put down before the at-th of the rest, events)
    let cases: [(&[u32], usize, usize); 7] = [
        (&[5], 1, 2),        // up
        (&[1], 5, 2),        // down
        (&[6], 0, 2),        // to the top
        (&[2], 7, 1),        // to the bottom
        (&[3, 4, 5], 1, 2),  // a block up
        (&[1, 4, 6], 7, 3),  // a scattered selection to the bottom: k runs on one side
        (&[0, 7], 3, 3),     // both ends into the middle
    ];
    for (lifted, at, events) in cases {
        let env = crate_env();
        let mut store = reorder_link(&env);
        let order = drag(lifted, at);
        let (report, _dir, journal) = send(&env, &mut store, reorder(order.clone()));
        assert_eq!(report.verdict, Verdict::Sent { events }, "{lifted:?} at {at}: {report:?}");
        assert_eq!(entries_of(&env, 104), songs(&order));
        // Each read back as planned, both ends library tracks.
        let sent = sent_lines(&journal);
        assert_eq!(sent.len(), events);
        assert!(sent.iter().all(|(applied, back, moved)| *applied == Some(true) && back.as_ref().is_ok_and(|b| b.ends_with("as planned")) && *moved == Some(true)), "{sent:?}");
        // The plan is journalled; the record has every state, and the
        // shrink detector expects the count unchanged.
        let plan = lines(&journal).into_iter().find_map(|l| match l {
            JournalLine::Begin { plan, .. } => plan,
            _ => None,
        });
        assert_eq!(plan.map(|p| (p.moves.len(), p.target)), Some((events, songs(&order))));
        let Some(Recorded::Reordered { before, states, .. }) = &report.applied else { panic!("{:?}", report.applied) };
        assert_eq!(*before, (1..=8).map(track_pid).collect::<Vec<_>>());
        assert_eq!(states.len(), events + 1);
        let expect = env.progress.borrow().last().unwrap().2.clone().unwrap();
        assert_eq!((expect.before, expect.after), (8, 8));
        assert!(store.holds.is_empty() && store.suspended.is_none());
    }
}

#[test]
fn the_second_copy_of_a_duplicate_moves_alone() {
    // HOUSE is 1, 2, 3, 2: the second 2 to the top.
    let env = self::env();
    let mut store = reorder_link(&env);
    let order = [3, 0, 1, 2].map(|position| Entry { position, track: track_pid([1, 2, 3, 2][position as usize]) }).to_vec();
    let (report, _dir, _j) = send(&env, &mut store, MusicEdit::Reorder { playlist: HOUSE, order });
    assert_eq!(report.verdict, Verdict::Sent { events: 1 }, "{report:?}");
    // The first copy of 2 now sits second, as a move of the second copy leaves it.
    assert_eq!(entries_of(&env, 101), [2, 1, 2, 3].map(track_pid));
}

#[test]
fn a_reorder_music_answers_in_another_order_is_a_clean_stop_that_takes_back_only_range_moves() {
    for fault in [Fault::Reversed, Fault::Ignored, Fault::Single] {
        let env = faulty_crate(fault, 1);
        let mut store = reorder_link(&env);
        let (report, _dir, journal) = send(&env, &mut store, reorder(drag(&[2, 3], 0)));
        let done = usize::from(fault != Fault::Ignored);
        let Verdict::Stopped { done: d, by_you: false, reason, .. } = &report.verdict else { panic!("{fault:?}: {report:?}") };
        assert_eq!(*d, done, "{fault:?}");
        let said = if fault == Fault::Ignored { "did not reorder" } else { "another order than planned" };
        assert!(reason.contains(said), "{reason}");
        // Nothing held or suspended; range moves need the check again.
        assert!(store.holds.is_empty() && store.suspended.is_none(), "{fault:?}");
        assert_eq!((store.reorder_passed.as_slice(), &store.passed), (&[][..], &Passed::default()), "{fault:?}");
        assert!(matches!(lines(&journal).last(), Some(JournalLine::End { reorder_off: Some(_), .. })));
        // What Music shows is recorded, so Undo puts the order back; a move
        // Music ignored changed nothing, so there is nothing to undo.
        match (&report.applied, fault) {
            (None, Fault::Ignored) => {}
            (Some(Recorded::Reordered { entries, .. }), _) => assert_eq!(tracks(entries).collect::<Vec<_>>(), entries_of(&env, 104)),
            (other, _) => panic!("{fault:?}: {other:?}"),
        }
    }
}

/// `crate_env`, with a fault on send `at`.
fn faulty_crate(fault: Fault, at: usize) -> TestEnv {
    let env = crate_env();
    env.music.fault.set(Some((at, fault)));
    env
}

#[test]
fn a_reorder_that_loses_an_entry_or_a_library_track_holds_and_suspends() {
    for (fault, version_off) in [(Fault::DropsEntry, false), (Fault::MoveDeletesLibraryTrack, true), (Fault::ErrorAfter, false), (Fault::Timeout { applied: true }, false)] {
        let env = faulty_crate(fault, 1);
        let mut store = reorder_link(&env);
        let (report, _dir, journal) = send(&env, &mut store, reorder(drag(&[2, 3], 0)));
        let reason = assert_indeterminate(&env, &report, &store, &[LOOSE], 1);
        assert_eq!(store.passed.0.is_empty(), version_off, "{fault:?}: {reason}");
        if version_off {
            assert!(reason.contains("no longer in your library"), "{reason}");
            assert!(matches!(lines(&journal).last(), Some(JournalLine::End { version_off: Some(_), .. })));
        }
    }
}

#[test]
fn an_iphone_reorder_between_events_is_a_clean_stop_with_the_part_done_recorded() {
    let mut env = crate_env();
    env.between = Some((1, Box::new(|music: &Fake| {
        music.clock.set(music.clock.get() + Duration::from_secs(10));
        music.playlists.borrow_mut()[4].entries.swap(0, 1);
    })));
    let mut store = reorder_link(&env);
    let (report, _dir, _j) = send(&env, &mut store, reorder(drag(&[6], 0)));
    assert!(matches!(&report.verdict, Verdict::Stopped { done: 1, total: 2, by_you: false, reason } if reason.contains("changed in Music during the edit")), "{report:?}");
    assert!(store.holds.is_empty() && store.suspended.is_none() && !store.reorder_passed.is_empty());
    assert!(matches!(&report.applied, Some(Recorded::Reordered { states, .. }) if states.len() == 2));
}

#[test]
fn hidden_entries_a_sorted_order_and_a_reorder_that_changes_nothing_are_refused_before_begin() {
    // A song with no file here.
    let env = crate_env();
    let mut snapshot = (*env.snapshot).clone();
    snapshot.files.insert(track_pid(3), None);
    let env = TestEnv { snapshot: Arc::new(snapshot), ..env };
    let (report, _dir, journal) = send(&env, &mut reorder_link(&env), reorder(drag(&[5], 0)));
    assert!(refused(&report).contains("Loose has 1 song rbxport doesn't show"), "{report:?}");
    assert!(nothing_begun(&journal));
    // A sorted view: reversed is no single drag.
    let env = crate_env();
    let reversed: Vec<Entry> = (0..8).rev().map(|position| Entry { position, track: track_pid(u64::from(position) + 1) }).collect();
    let (report, _dir, _j) = send(&env, &mut reorder_link(&env), reorder(reversed.clone()));
    assert!(refused(&report).contains("Show the playlist in Music's order"), "{report:?}");
    // The same order of songs: two copies swapped, or nothing moved.
    let env = self::env();
    let swapped = [0, 3, 2, 1].map(|position| Entry { position, track: track_pid([1, 2, 3, 2][position as usize]) }).to_vec();
    let (report, _dir, _j) = send(&env, &mut reorder_link(&env), MusicEdit::Reorder { playlist: HOUSE, order: swapped });
    assert_eq!(refused(&report), "Nothing to reorder.");
    // An order missing an entry, or naming one twice.
    let env = crate_env();
    let mut short = drag(&[5], 0);
    short.pop();
    assert!(refused(&send(&env, &mut reorder_link(&env), reorder(short)).0).contains("every entry"));
    let mut twice = drag(&[5], 0);
    twice[1] = twice[0];
    assert!(refused(&send(&env, &mut reorder_link(&env), reorder(twice)).0).contains("every entry"));
    // A track no longer where the window saw it (by S5's own read).
    let env = crate_env();
    let mut wrong = drag(&[5], 0);
    wrong[0].track = track_pid(9);
    assert!(refused(&send(&env, &mut reorder_link(&env), reorder(wrong)).0).contains("no longer where it was"));
    assert_eq!(env.music.sends.get(), 0);
    // From the window, an Arrange is never asked for.
    let env = crate_env();
    let arrange = MusicEdit::Arrange { playlist: LOOSE, target: (1..=8).rev().map(track_pid).collect(), add: vec![], places: vec![] };
    assert!(refused(&send(&env, &mut reorder_link(&env), arrange).0).contains("Only Undo and Redo"));
}

#[test]
fn more_than_ten_moves_asks_first_and_appends_never_count() {
    // Big's first twelve entries reversed: eleven moves.
    let env = self::env();
    let big: Vec<u64> = (1..=60).map(|n| track_pid(n % 5 + 1)).collect();
    let order: Vec<Entry> = (0..12).rev().chain(12..60).map(|position| Entry { position, track: big[position as usize] }).collect();
    let mut store = reorder_link(&env);
    // An Undo's Arrange may order anything; from the window this is no drag.
    let ask = |env: &TestEnv, store: &mut LinkStore, edit: MusicEdit, confirmed: Option<u64>| {
        let mut request = request(env, edit);
        request.purpose = Purpose::Undo(Precondition::Tracks(big.clone()));
        request.confirmed = confirmed.map(|count| Confirmation { count });
        let (_d, journal) = self::journal();
        run(env, store, &journal, &request)
    };
    let eleven = MusicEdit::Arrange { playlist: BIG, target: songs(&order), add: vec![], places: vec![] };
    let report = ask(&env, &mut store, eleven.clone(), None);
    match &report.verdict {
        Verdict::NeedsConfirmation { count: 11, text } => assert!(text.starts_with("Put \"Big\" back in order in Music in 11 steps?"), "{text}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(env.music.reads.get(), 0, "asked before Music is read");
    assert_eq!(ask(&env, &mut store, eleven, Some(11)).verdict, Verdict::Sent { events: 11 });
    // Exactly ten moves after three appends: not asked.
    let env = self::env();
    let add = [7, 8, 9].map(track_pid).to_vec();
    let start: Vec<u64> = big.iter().chain(&add).copied().collect();
    let moves = |target: &[u64]| crate::music_reorder::plan(&crate::music_reorder::permutation(&start, target).unwrap()).unwrap().len();
    let order = (2..40)
        .map(|k| add.iter().copied().chain((0..k).rev().chain(k..60).map(|p| big[p])).collect::<Vec<u64>>())
        .find(|target| moves(target) == 10)
        .expect("an order ten moves away");
    let ten = MusicEdit::Arrange { playlist: BIG, target: order.clone(), add, places: vec![] };
    let report = ask(&env, &mut reorder_link(&env), ten, None);
    assert_eq!(report.verdict, Verdict::Sent { events: 3 + 10 }, "{report:?}");
    assert_eq!(entries_of(&env, 106), order);
}

#[test]
fn in_shadow_a_reorder_is_checked_and_only_its_first_move_probes_its_ends() {
    let env = crate_env();
    let (_dir, journal) = journal();
    let report = run(&env, &mut link(), &journal, &request(&env, reorder(drag(&[6], 0))));
    assert!(sound(&report), "{report:?}");
    assert_eq!(report.events.len(), 2);
    // Event 1 probes both ends of its range; event 2, after one not sent, none.
    assert_eq!(report.events[0].tracks.len(), 2, "{:?}", report.events[0]);
    assert_eq!(report.events[1].outcome, EventOutcome::DependsOnEarlier);
    assert_eq!(report.events[1].tracks, Vec::<String>::new());
    assert_eq!(env.music.sends.get(), 0);
}

#[test]
fn a_reorder_needs_the_check_to_cover_range_moves_and_sends_nothing_until_then() {
    let env = crate_env();
    let (report, _dir, _j) = send(&env, &mut sending_link(), reorder(drag(&[6], 0)));
    assert!(matches!(&report.verdict, Verdict::Checked { not_sent, check_first: true, .. } if not_sent.contains("covers reordering")), "{report:?}");
    assert_eq!(env.music.sends.get(), 0);
    // Adding songs needs no such pass.
    let (report, _dir, _j) = send(&env, &mut sending_link(), MusicEdit::Append { playlist: LOOSE, tracks: vec![track_pid(9)] });
    assert_eq!(report.verdict, Verdict::Sent { events: 1 });
    // A store saved before reordering existed loads with none passed.
    let old: LinkStore = serde_json::from_str(r#"{"mode":"shadow","ticks":[]}"#).unwrap();
    assert_eq!(old.reorder_passed, []);
}

// ---------------------------------------------------------------- R5: Arrange, the inverses, Restored

#[test]
fn undo_of_a_reorder_puts_the_order_back_and_redo_does_it_again() {
    let env = crate_env();
    let mut store = reorder_link(&env);
    let order = drag(&[6], 1);
    let done = sent(&env, &mut store, reorder(order.clone()));
    let (report, _d) = undo(&env, &mut store, &done);
    assert_eq!(report.verdict, Verdict::Sent { events: 2 }, "{report:?}");
    assert_eq!(entries_of(&env, 104), (1..=8).map(track_pid).collect::<Vec<_>>());
    let undone = report.applied.unwrap();
    assert!(matches!(&undone, Recorded::Reordered { before, .. } if *before == songs(&order)), "{undone:?}");
    let (report, _d) = undo(&env, &mut store, &undone);
    assert_eq!(report.verdict, Verdict::Sent { events: 2 }, "{report:?}");
    assert_eq!(entries_of(&env, 104), songs(&order));
    // An undo of a reorder needs range moves passed too.
    let env = crate_env();
    let done = sent(&env, &mut reorder_link(&env), reorder(drag(&[6], 1)));
    let (report, _d) = undo(&env, &mut sending_link(), &done);
    assert!(refused(&report).contains("covers reordering") && !report.stale, "{report:?}");
}

#[test]
fn an_undo_of_many_moves_asks_and_stays_on_its_stack_then_runs_confirmed() {
    // Big's first twelve reversed takes eleven moves either way.
    let env = self::env();
    let mut store = reorder_link(&env);
    let big: Vec<u64> = (1..=60).map(|n| track_pid(n % 5 + 1)).collect();
    let order: Vec<Entry> = (0..12).rev().chain(12..60).map(|position| Entry { position, track: big[position as usize] }).collect();
    let done = Recorded::Reordered { playlist: BIG, before: songs(&order), entries: (0..60).map(|p| (4000 + p as i64, big[p])).collect(), states: vec![] };
    let (mut history, entry) = history_with(done.clone());
    let (report, _d) = undo(&env, &mut store, &done);
    let asked = settle(&mut history, true, &entry, Ok(&report));
    assert!(matches!(&asked, Err(Unsettled::Ask { count: 11, text }) if text.contains("11 steps")), "{asked:?}");
    assert_eq!(history.music_next(true).map(|e| e.seq), Some(entry.seq), "kept on Undo");
    assert_eq!(env.music.sends.get(), 0);
    // Confirmed, as the window does after asking.
    env.refresh().unwrap();
    let mut request = done.inverse(&env.snapshot()).unwrap();
    assert_eq!(request.confirmed, None, "an inverse never confirms moves itself");
    request.confirmed = Some(Confirmation { count: 11 });
    let (_d, journal) = self::journal();
    let report = run(&env, &mut store, &journal, &request);
    assert_eq!(report.verdict, Verdict::Sent { events: 11 }, "{report:?}");
    assert_eq!(entries_of(&env, 106), songs(&order));
}

#[test]
fn a_remove_undone_in_place_puts_every_song_back_where_it_was_as_one_entry() {
    // Loose 1–8: remove 2, 5 and 6 (positions 1, 4, 5).
    let env = crate_env();
    let mut store = reorder_link(&env);
    let entries = [1, 4, 5].map(|position| Entry { position, track: track_pid(u64::from(position) + 1) }).to_vec();
    let removed = sent(&env, &mut store, MusicEdit::Remove { playlist: LOOSE, entries });
    let Recorded::Removed { before, removed: gone, .. } = &removed else { panic!("{removed:?}") };
    assert_eq!(*before, (1..=8).map(track_pid).collect::<Vec<_>>());
    assert_eq!(gone.iter().map(|r| (r.position, r.track)).collect::<Vec<_>>(), [(1, track_pid(2)), (4, track_pid(5)), (5, track_pid(6))]);
    // Undo in place: three appends, then range moves, one history entry.
    env.refresh().unwrap();
    let request = removed.inverse_with(&env.snapshot(), true).unwrap();
    assert!(matches!(&request.edit, MusicEdit::Arrange { add, .. } if add.len() == 3), "{:?}", request.edit);
    let (_d, journal) = self::journal();
    *env.music.journal.borrow_mut() = Some(journal.path().to_path_buf());
    let report = run(&env, &mut store, &journal, &request);
    assert!(matches!(report.verdict, Verdict::Sent { events } if events > 3), "{report:?}");
    assert_eq!(entries_of(&env, 104), (1..=8).map(track_pid).collect::<Vec<_>>());
    let restored = report.applied.unwrap();
    assert!(matches!(&restored, Recorded::Restored { inserted, .. } if *inserted == [1, 4, 5]), "{restored:?}");
    // Redo removes exactly those three again, by position.
    let (report, _d) = undo(&env, &mut store, &restored);
    assert_eq!(report.verdict, Verdict::Sent { events: 3 }, "{report:?}");
    assert_eq!(entries_of(&env, 104), [1, 3, 4, 7, 8].map(track_pid));
    assert!(matches!(report.applied, Some(Recorded::Removed { .. })));
}

#[test]
fn an_undo_stopped_partway_leaves_the_rest_on_undo() {
    // Remove → Restored stopped during its moves: the order is still off,
    // so a Removed with nothing left to append stays, to arrange it.
    let restored = Recorded::Restored {
        playlist: LOOSE,
        before: vec![1, 3],
        inserted: vec![2],
        entries: vec![(1, 1), (3, 3), (9, 2)],
        states: vec![],
    };
    let removed = Recorded::Removed { playlist: LOOSE, before: vec![1, 2, 3], removed: vec![Removal { entry: 2, position: 1, track: 2 }], entries: vec![(1, 1), (3, 3)] };
    let left = removed.left_after(&restored).unwrap();
    assert!(matches!(&left, Recorded::Removed { removed, entries, .. } if removed.is_empty() && entries.len() == 3), "{left:?}");
    // Back where it was: nothing left.
    let back = Recorded::Restored { playlist: LOOSE, before: vec![1, 3], inserted: vec![1], entries: vec![(1, 1), (9, 2), (3, 3)], states: vec![] };
    assert_eq!(removed.left_after(&back), None);
    // A reorder's undo stopped partway: the rest is the order before.
    let reordered = Recorded::Reordered { playlist: LOOSE, before: vec![1, 2, 3], entries: vec![(1, 3), (2, 1), (3, 2)], states: vec![] };
    let part = Recorded::Reordered { playlist: LOOSE, before: vec![3, 1, 2], entries: vec![(4, 1), (5, 3), (6, 2)], states: vec![] };
    assert!(matches!(reordered.left_after(&part), Some(Recorded::Reordered { before, .. }) if before == [1, 2, 3]));
    // A Restored's Remove stopped partway: the rest keep their places.
    let three = Recorded::Restored { playlist: LOOSE, before: vec![1, 3], inserted: vec![0, 2], entries: vec![(9, 2), (1, 1), (8, 4), (3, 3)], states: vec![] };
    let took = Recorded::Removed { playlist: LOOSE, before: vec![2, 1, 4, 3], removed: vec![Removal { entry: 8, position: 2, track: 4 }], entries: vec![(9, 2), (1, 1), (3, 3)] };
    assert!(matches!(three.left_after(&took), Some(Recorded::Restored { inserted, .. }) if inserted == [0]));
}

#[test]
fn songs_put_back_are_read_again_as_added_ones() {
    let mut open = Vec::new();
    let restored = Recorded::Restored { playlist: LOOSE, before: vec![], inserted: vec![1], entries: vec![(1, 7), (2, 8), (3, 9)], states: vec![] };
    merge_reread(&mut open, &restored, Instant::now());
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].added, [(2, 8)]);
    // A reorder alone reads nothing again.
    let mut none = Vec::new();
    merge_reread(&mut none, &Recorded::Reordered { playlist: LOOSE, before: vec![], entries: vec![(1, 7)], states: vec![] }, Instant::now());
    assert_eq!(none, []);
}

#[test]
fn a_reorder_is_waited_for_through_every_state_it_passed_and_its_view_shows_the_new_order() {
    use crate::music_pending::{add, Awaited, Confirmed};
    let env = crate_env();
    let mut store = reorder_link(&env);
    let order = drag(&[6], 1);
    let (report, _dir, _j) = send(&env, &mut store, reorder(order.clone()));
    let done = report.applied.unwrap();
    let mut pending = Vec::new();
    add(&mut pending, Awaited::of(&done, "Reorder".into(), Instant::now()).in_process(env.music.process()));
    // A library read still at the order before, or halfway: the view shows
    // Music's new order, as read back.
    let view = |pending: &[Awaited], raw: &MusicSnapshot| Confirmed::of(&Arc::new(raw.clone()), pending, Instant::now()).view().playlists.iter().find(|p| p.id == LOOSE).unwrap().items.clone();
    let at_start = (*env.snapshot).clone();
    assert_eq!(view(&pending, &at_start), songs(&order));
    let mut halfway = at_start.clone();
    let Recorded::Reordered { states, .. } = &done else { panic!() };
    assert_eq!(states.len(), 3, "before, after move 1, after move 2");
    // The state after move 1, as the first read-back saw it.
    let mut first = (1..=8).map(track_pid).collect::<Vec<_>>();
    crate::music_reorder::apply(&mut first, crate::music_reorder::RangeMove { first: 1, last: 5 });
    assert_eq!((states[1].0, states[1].1.clone()), (8, order_hash(first.iter().copied())));
    halfway.playlists.iter_mut().find(|p| p.id == LOOSE).unwrap().items = first;
    assert_eq!(view(&pending, &halfway), songs(&order), "halfway is waiting, not something else");
}

#[test]
fn a_reorder_raises_no_shrink_alert_at_any_state_but_a_cut_during_it_does() {
    // A reorder keeps HOUSE's count, at its start, halfway and at its end
    // alike (the detector reads counts): its expectation is 40 to 40.
    let now = Instant::now();
    let store = || LinkStore { ticks: vec![HOUSE], ..sending_link() };
    let full = counts(&[(HOUSE, 40)]);
    let (mut s, mut open) = (store(), expecting(40, 40, now));
    assert_eq!(judge_read(&mut s, &mut open, Some(&full), &full, now).0, vec![]);
    let (mut s, mut open) = (store(), expecting(40, 40, now));
    let (raised, _) = judge_read(&mut s, &mut open, Some(&full), &counts(&[(HOUSE, 3)]), now);
    assert_eq!(raised.len(), 1, "a cut while it runs is still a shrink");
}

#[test]
fn a_remove_put_back_in_place_whose_move_music_ignored_records_where_the_song_really_is() {
    // Loose 1–8, song 2 removed; its Undo appends 2, then a move Music ignores.
    let env = crate_env();
    let mut store = reorder_link(&env);
    let removed = sent(&env, &mut store, MusicEdit::Remove { playlist: LOOSE, entries: vec![Entry { position: 1, track: track_pid(2) }] });
    env.refresh().unwrap();
    let request = removed.inverse_with(&env.snapshot(), true).unwrap();
    env.music.fault.set(Some((env.music.sends.get() + 2, Fault::Ignored)));
    let (_d, journal) = self::journal();
    *env.music.journal.borrow_mut() = Some(journal.path().to_path_buf());
    let report = run(&env, &mut store, &journal, &request);
    assert!(matches!(&report.verdict, Verdict::Stopped { done: 1, .. }), "the append only: {report:?}");
    let after: Vec<u64> = [1, 3, 4, 5, 6, 7, 8, 2].map(track_pid).to_vec();
    assert_eq!(entries_of(&env, 104), after);
    // The record names the song where it is, the last place, not where the
    // plan would have put it.
    let restored = report.applied.unwrap();
    assert!(matches!(&restored, Recorded::Restored { inserted, .. } if *inserted == [7]), "{restored:?}");
    // Redo removes song 2 alone.
    let (report, _d) = undo(&env, &mut store, &restored);
    assert_eq!(report.verdict, Verdict::Sent { events: 1 }, "{report:?}");
    assert_eq!(entries_of(&env, 104), [1, 3, 4, 5, 6, 7, 8].map(track_pid));
}

#[test]
fn a_move_music_refuses_with_nothing_changed_is_a_clean_stop_and_a_timeout_still_holds() {
    let env = faulty_crate(Fault::Refuses, 1);
    let mut store = reorder_link(&env);
    let (report, _dir, journal) = send(&env, &mut store, reorder(drag(&[6], 0)));
    let Verdict::Stopped { done: 0, reason, .. } = &report.verdict else { panic!("{report:?}") };
    assert!(reason.contains("Music refused to reorder") && reason.contains("nothing changed"), "{reason}");
    assert!(store.holds.is_empty() && store.suspended.is_none() && store.reorder_passed.is_empty());
    assert!(report.applied.is_none(), "nothing to undo");
    assert!(matches!(lines(&journal).last(), Some(JournalLine::End { reorder_off: Some(_), .. })));
    // A timeout with the playlist unchanged: Music may still move it.
    let env = faulty_crate(Fault::Timeout { applied: false }, 1);
    let mut store = reorder_link(&env);
    let (report, _dir, _j) = send(&env, &mut store, reorder(drag(&[6], 0)));
    assert_indeterminate(&env, &report, &store, &[LOOSE], 1);
    // An Append or a Remove refused stays held: one done later is a loss
    // with no record.
    for edit in [MusicEdit::Append { playlist: LOOSE, tracks: vec![track_pid(9)] }, MusicEdit::Remove { playlist: LOOSE, entries: vec![Entry { position: 0, track: track_pid(1) }] }] {
        let env = faulty_crate(Fault::Refuses, 1);
        let mut store = reorder_link(&env);
        let (report, _dir, _j) = send(&env, &mut store, edit);
        assert_indeterminate(&env, &report, &store, &[LOOSE], 1);
    }
}

#[test]
fn a_reorder_goes_by_place_while_music_swaps_the_ids_of_copies() {
    // HOUSE 1, 2, 3, 2, ids swapping at every read: the second 2 to the top.
    let env = swapping();
    let mut store = reorder_link(&env);
    let order = [3, 0, 1, 2].map(|position| Entry { position, track: track_pid([1, 2, 3, 2][position as usize]) }).to_vec();
    let done = sent(&env, &mut store, MusicEdit::Reorder { playlist: HOUSE, order });
    assert_eq!(entries_of(&env, 101), [2, 1, 2, 3].map(track_pid));
    let (report, _d) = undo(&env, &mut store, &done);
    assert!(matches!(report.verdict, Verdict::Sent { .. }), "{report:?}");
    assert_eq!(entries_of(&env, 101), [1, 2, 3, 2].map(track_pid));
}

#[test]
fn music_relaunched_during_a_move_holds() {
    let env = faulty_crate(Fault::Relaunch, 1);
    let mut store = reorder_link(&env);
    let (report, _dir, _j) = send(&env, &mut store, reorder(drag(&[6], 0)));
    assert_indeterminate(&env, &report, &store, &[LOOSE], 1);
}

#[test]
fn an_undo_music_refuses_or_ignores_with_nothing_changed_stays_on_undo() {
    for fault in [Fault::Refuses, Fault::Ignored] {
        let env = crate_env();
        let mut store = reorder_link(&env);
        let done = sent(&env, &mut store, reorder(drag(&[6], 1)));
        let (mut history, entry) = history_with(done.clone());
        env.music.fault.set(Some((env.music.sends.get() + 1, fault)));
        let (report, _d) = undo(&env, &mut store, &done);
        assert!(matches!(&report.verdict, Verdict::Stopped { done: 0, .. }) && report.applied.is_none(), "{fault:?}: {report:?}");
        assert!(matches!(settle(&mut history, true, &entry, Ok(&report)), Err(Unsettled::Kept(_))), "{fault:?}");
        assert_eq!(history.music_next(true).map(|e| e.seq), Some(entry.seq), "{fault:?}: still the next Undo");
    }
}

#[test]
fn a_move_refused_partway_keeps_what_was_done() {
    // Two moves; Music refuses the second: one done, and recorded.
    let env = faulty_crate(Fault::Refuses, 2);
    let mut store = reorder_link(&env);
    let (report, _dir, _j) = send(&env, &mut store, reorder(drag(&[6], 1)));
    assert!(matches!(&report.verdict, Verdict::Stopped { done: 1, total: 2, .. }), "{report:?}");
    assert!(matches!(&report.applied, Some(Recorded::Reordered { states, .. }) if states.len() == 2), "{:?}", report.applied);
    assert!(store.holds.is_empty() && store.reorder_passed.is_empty());
}

#[test]
fn a_reorder_pass_taken_off_stays_off_at_the_next_start_even_unsaved() {
    let (_dir, journal) = journal();
    let version = MusicVersion { music: "1.5.6".into(), os: "24G517".into() };
    let end = JournalLine::End { request: "r".into(), outcome: EndOutcome::Stopped { at: 2, reason: "x".into() }, ended_at: String::new(), ms: 0, reads: 0, version_off: None, reorder_off: Some(version.clone()) };
    journal.write(&end).unwrap();
    let mut store = LinkStore { reorder_passed: vec![version.clone()], ..sending_link() };
    app::suspend_at_start(&mut store, &journal);
    assert_eq!(store.reorder_passed, []);
    assert_eq!(store.passed, Passed::default(), "the plain pass is not touched");
    // A passed canary after it lifts it.
    journal.write(&JournalLine::Canary { at: String::new(), version: version.clone(), passed: true, reason: None }).unwrap();
    assert_eq!(journal.state().unwrap().reorder_off, []);
}

#[test]
fn undo_of_a_remove_puts_each_copy_back_where_that_copy_was_and_redo_takes_the_same_one() {
    // HOUSE is 1, 2, 3, 2. The first 2 removed leaves 1, 3, 2.
    for env in [self::env(), swapping()] {
        let mut store = reorder_link(&env);
        let done = sent(&env, &mut store, MusicEdit::Remove { playlist: HOUSE, entries: vec![Entry { position: 1, track: track_pid(2) }] });
        assert_eq!(entries_of(&env, 101), [1, 3, 2].map(track_pid));
        let request = done.inverse(&env.snapshot()).unwrap();
        assert!(matches!(&request.edit, MusicEdit::Arrange { places, .. } if places == &[1]), "{:?}", request.edit);
        let (report, _d) = undo(&env, &mut store, &done);
        assert!(matches!(report.verdict, Verdict::Sent { .. }), "{report:?}");
        assert_eq!(entries_of(&env, 101), [1, 2, 3, 2].map(track_pid));
        let restored = report.applied.unwrap();
        assert!(matches!(&restored, Recorded::Restored { inserted, .. } if inserted == &[1]), "{restored:?}");
        // Redo takes out the copy put back, not the other one.
        let (report, _d) = undo(&env, &mut store, &restored);
        assert!(matches!(report.verdict, Verdict::Sent { .. }), "{report:?}");
        assert_eq!(entries_of(&env, 101), [1, 3, 2].map(track_pid), "the same copy removed again");
        assert!(store.holds.is_empty() && store.suspended.is_none());
    }
}

#[test]
fn a_drag_against_a_view_music_has_moved_on_from_is_refused_before_anything_is_sent() {
    let env = crate_env();
    let mut store = reorder_link(&env);
    let request = request(&env, reorder(drag(&[0], 3)));
    // Music's library shows another order by the time it is checked.
    env.music.playlists.borrow_mut()[4].entries.swap(1, 2);
    env.refresh().unwrap();
    let (_d, journal) = self::journal();
    let sends = env.music.sends.get();
    let report = run(&env, &mut store, &journal, &request);
    assert!(matches!(&report.verdict, Verdict::Refused { reason } if reason.contains("changed in Music since it was shown")), "{report:?}");
    assert_eq!(env.music.sends.get(), sends);
}
