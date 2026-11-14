#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::cast_possible_wrap, clippy::cast_possible_truncation, reason = "test fixtures with small numbers")]

use super::*;
use crate::music_firewall::code::{
    CLASS, CLOUD_STATUS, COUNT, FORM_ID, FORM_INDEX, FORM_TEST, GENIUS, GET, ID, LIBRARY_PLAYLIST, NAME, NEW,
    PERSISTENT_ID, PLAYLIST, PROPERTY, SMART, SOURCE, SPECIAL_KIND, TRACK,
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
}

/// A Music library in memory, answering the reads rbxport sends the way
/// Music 1.5.6 does. It takes reads only: [`Music`] has no other method.
struct Fake {
    playlists: RefCell<Vec<P>>,
    tracks: Vec<T>,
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
    let tracks = (1..=9).map(|n| T { id: 5000 + n as i64, pid: track_pid(n), cloud: *b"kUpl" }).collect();
    Fake {
        playlists: RefCell::new(playlists),
        tracks,
        per_read: Duration::ZERO,
        clock: Cell::new(Duration::ZERO),
        reads: Cell::new(0),
        facts_reads: Cell::new(0),
        journal: RefCell::new(None),
        probed_before_journal: Cell::new(false),
        change_after: RefCell::new(None),
        pause_after: Cell::new(None),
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
        MusicSnapshot { playlists, files: HashMap::new() }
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
            (TRACK, FORM_TEST) => {
                let wanted = whose_text(of);
                list(self.tracks.iter().filter(|t| hex(t.pid) == wanted).map(|t| Desc::Int(t.id)).collect())
            }
            (TRACK, FORM_INDEX) => {
                let Desc::Int(id) = spec(&of.container).key else { panic!() };
                let p = self.playlist(id).ok_or_else(not_found)?;
                if p.entries.is_empty() {
                    return Err(not_found());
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
                            let t = self.tracks.iter().find(|t| t.id == id).ok_or_else(not_found)?;
                            if property == CLOUD_STATUS {
                                return Ok(Desc::Enum(t.cloud));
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

impl Music for Fake {
    fn process(&self) -> Option<MusicProcess> {
        Some(MusicProcess { pid: 7, launched_ms: 7 })
    }

    fn read(&self, read: &CheckedRead<'_>, _to: MusicProcess) -> AppResult<Desc> {
        self.tick();
        self.answer(read.event())
    }
}

struct TestEnv {
    music: Fake,
    snapshot: Arc<MusicSnapshot>,
    start: Instant,
    gate: Result<(), String>,
    backup: Result<Duration, String>,
    backups_asked: RefCell<Vec<Duration>>,
    paused: bool,
    locked: HashSet<u64>,
    ages: RefCell<Vec<Duration>>,
}

impl Env for TestEnv {
    fn music(&self) -> &dyn Music {
        &self.music
    }
    fn snapshot(&self) -> Arc<MusicSnapshot> {
        Arc::clone(&self.snapshot)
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
    fn shrink_locked(&self, playlist: u64) -> bool {
        self.locked.contains(&playlist)
    }
    fn now(&self) -> Instant {
        self.start + self.music.clock.get()
    }
    fn checked_at(&self, age: Duration) {
        self.ages.borrow_mut().push(age);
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
        start: Instant::now(),
        gate: Ok(()),
        backup: Ok(Duration::ZERO),
        backups_asked: RefCell::new(Vec::new()),
        paused: false,
        locked: HashSet::new(),
        ages: RefCell::new(Vec::new()),
    }
}

fn link() -> LinkStore {
    let identity = Identity { source: 1, library_url: "/Music/Library.musiclibrary".into() };
    LinkStore { mode: Mode::Shadow, ticks: vec![DJ, LOOSE], identity: Some(identity), ..LinkStore::default() }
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
    EditRequest { request: uuid::Uuid::new_v4().to_string(), edit, expected, confirmed: None }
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
        Verdict::Checked { sound } => sound,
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
    assert!(refused(&report).contains("turned off"));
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
fn deleting_a_playlist_removes_every_entry_last_first_then_the_empty_playlist() {
    let mut music = library();
    // Each read takes a third of a second: facts go stale within a chunk.
    music.per_read = Duration::from_millis(333);
    let env = env_with(music);
    let (_dir, journal) = journal();
    let ask = request(&env, MusicEdit::DeletePlaylist { id: BIG });
    let report = run(&env, &mut link(), &journal, &ask);
    assert!(matches!(report.verdict, Verdict::NeedsConfirmation { count: 60, .. }));
    let report = run(&env, &mut link(), &journal, &confirmed(ask, 60));
    assert!(sound(&report), "{report:?}");
    assert_eq!(report.events.len(), 61);
    assert!(report.events[0].aeprint.contains("4059"));
    assert!(report.events[59].aeprint.contains("4000"));
    assert!(report.events[60].aeprint.contains("delo"));
    assert_eq!(report.events[60].outcome, EventOutcome::DependsOnEarlier);
    assert!(env.music.facts_reads.get() > 4, "the facts were read again as they aged: {}", env.music.facts_reads.get());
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
fn a_playlist_delete_names_its_songs_in_the_journal_but_not_in_the_window() {
    let env = env();
    let (_dir, journal) = journal();
    let report = run(&env, &mut link(), &journal, &confirmed(request(&env, MusicEdit::DeletePlaylist { id: DISCO }), 1));
    assert!(sound(&report), "{report:?}");
    assert!(report.what.contains("its songs stay in your library"), "{}", report.what);
    assert!(report.events.iter().all(|e| e.tracks.is_empty()), "{:?}", report.events);
    let journalled: Vec<Vec<String>> = lines(&journal).into_iter().filter_map(|l| match l {
        JournalLine::Event { tracks, .. } => Some(tracks),
        _ => None,
    }).collect();
    assert_eq!(journalled[0], vec![format!("track {:X}", track_pid(4))]);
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
        [JournalLine::Refused { reason, checks, .. }] => {
            assert!(reason.contains("disk is full"));
            assert!(checks.iter().any(|c| c.name == "backup" && !c.passed));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_track_icloud_does_not_know_yet_is_not_added() {
    let mut music = library();
    music.tracks[6].cloud = *b"kUnk";
    let env = env_with(music);
    let (_dir, journal) = journal();
    let report = run(&env, &mut link(), &journal, &request(&env, MusicEdit::Append { playlist: HOUSE, tracks: vec![track_pid(7)] }));
    assert!(refused(&report).contains("iCloud"));
}

#[test]
fn a_playlist_under_a_shrink_alert_is_read_only() {
    let mut env = env();
    env.locked.insert(HOUSE);
    let (_dir, journal) = journal();
    let report = run(&env, &mut link(), &journal, &request(&env, MusicEdit::Rename { id: HOUSE, name: "x".into() }));
    assert!(refused(&report).contains("lost many"));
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
fn creating_at_the_top_checks_the_top_level_and_a_folder_create_checks_the_folder() {
    let env = env();
    let (_dir, journal) = journal();
    let report = run(&env, &mut link(), &journal, &request(&env, MusicEdit::CreatePlaylist { parent: None, name: "New".into() }));
    assert!(sound(&report), "{report:?}");
    let report = run(&env, &mut link(), &journal, &request(&env, MusicEdit::CreateFolder { parent: Some(DJ), name: "Sub".into() }));
    assert!(sound(&report), "{report:?}");
    // A playlist appears at the top after the window drew it.
    let ask = request(&env, MusicEdit::CreatePlaylist { parent: None, name: "New".into() });
    env.music.playlists.borrow_mut().push(P { id: 200, pid: 0xEE, name: "Phone".into(), parent: None, class: USER_PLAYLIST, special: SPECIAL_NONE, smart: false, entries: vec![] });
    assert!(refused(&run(&env, &mut link(), &journal, &ask)).contains("top level"));
}

#[test]
fn the_top_level_check_skips_smart_playlists_and_ones_music_does_not_have() {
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
    // A top-level playlist moved into a folder since: Music still has it.
    let ask = request(&env, MusicEdit::CreatePlaylist { parent: None, name: "New".into() });
    env.music.playlists.borrow_mut().iter_mut().find(|p| p.pid == LOOSE).unwrap().parent = Some(DJ);
    assert!(refused(&run(&env, &mut link(), &journal, &ask)).contains("top level"));
}

#[test]
fn a_folder_check_still_sees_a_plain_playlist_made_in_it_since() {
    let env = env();
    let (_dir, journal) = journal();
    let ask = request(&env, MusicEdit::CreatePlaylist { parent: Some(DJ), name: "New".into() });
    env.music.playlists.borrow_mut().push(P { id: 202, pid: 0xF1, name: "New".into(), parent: Some(DJ), class: USER_PLAYLIST, special: SPECIAL_NONE, smart: false, entries: vec![] });
    assert!(refused(&run(&env, &mut link(), &journal, &ask)).contains("holds"));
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
    JournalLine::End { request: request.into(), outcome: EndOutcome::Completed, ended_at: String::new(), ms: 0, reads: 0 }
}

fn begin(env: &TestEnv, request: &str, sends: bool) -> JournalLine {
    JournalLine::Begin {
        v: JOURNAL_VERSION,
        request: request.into(),
        mode: Mode::Shadow,
        sends,
        at: String::new(),
        what: String::new(),
        edit: MusicEdit::DeletePlaylist { id: HOUSE },
        expected: vec![Expected::of(&env.snapshot, Some(HOUSE)).unwrap()],
        state: vec![],
        checks: vec![],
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
        let report = run(&env, &mut link(), &journal, &confirmed(request(&env, MusicEdit::DeletePlaylist { id: BIG }), 60));
        assert!(sound(&report), "{per_read} ms: {report:?}");
        assert_eq!(report.events.len(), 61);
        let ages = env.ages.borrow();
        assert_eq!(ages.len(), 61);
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
    let report = run(&env, &mut link(), &journal, &confirmed(request(&env, MusicEdit::DeletePlaylist { id: BIG }), 60));
    assert!(refused(&report).contains("too slowly"), "{report:?}");
    assert!(matches!(lines(&journal).last(), Some(JournalLine::End { outcome: EndOutcome::Refused { .. }, .. })));
}

#[test]
fn in_shadow_a_later_chunk_is_compared_with_the_state_first_shown() {
    let mut music = library();
    music.per_read = Duration::from_millis(250);
    let env = env_with(music);
    let (_dir, journal) = journal();
    let ask = confirmed(request(&env, MusicEdit::DeletePlaylist { id: BIG }), 60);
    // The phone adds to Big once the first chunk has been checked.
    *env.music.change_after.borrow_mut() = Some((env.music.reads.get() + 60, 106));
    let report = run(&env, &mut link(), &journal, &ask);
    assert!(refused(&report).contains("during the edit"), "{report:?}");
    assert!(!report.events.is_empty() && report.events.len() < 61);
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

/// Only the sender and the sandbox may name `send_change`: the app build
/// has no way to send a change to Music (§9.2).
#[test]
fn nothing_else_names_send_change() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut offenders = Vec::new();
    for entry in walk(&dir) {
        let name = entry.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
        if name == "music_sender.rs" || name == "music_sandbox.rs" || name == "music_link_tests.rs" {
            continue;
        }
        if std::fs::read_to_string(&entry).unwrap_or_default().contains("send_change") {
            offenders.push(entry);
        }
    }
    assert_eq!(offenders, Vec::<PathBuf>::new());
}

/// The one sending function is compiled into tests only, and nothing but
/// the read path and it reaches the sender's `send`.
#[test]
fn the_sender_sends_a_change_only_in_test_builds() {
    let sender = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/music_sender.rs")).unwrap();
    let lines: Vec<&str> = sender.lines().map(str::trim).collect();
    let at = lines.iter().position(|l| l.starts_with("pub fn send_change(")).expect("send_change");
    assert_eq!(lines[at - 1], "#[cfg(test)]", "send_change must stay test-only");
    let export = lines.iter().position(|l| l.contains("pub use native::send_change")).expect("its re-export");
    assert_eq!(lines[export - 1], "#[cfg(all(test, target_os = \"macos\"))]");
    // `send(` is defined once and called from send_read and send_change only.
    let calls: Vec<&&str> = lines.iter().filter(|l| l.starts_with("send(")).collect();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls.iter().any(|l| l.starts_with("send(read.event()")));
    assert!(calls.iter().any(|l| l.starts_with("send(change.event()")));
    assert_eq!(sender.matches("fn send(").count(), 1);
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
fn a_ticked_playlist_that_shrinks_or_vanishes_raises_an_alert_until_it_recovers() {
    let before = library().snapshot();
    let mut after = before.clone_for_test();
    // Big loses 30 of 60; HOUSE (4) loses 1; Disco vanishes; Loose is not ticked here.
    after.playlists[6].items.truncate(30);
    after.playlists[1].items.pop();
    after.playlists.remove(2);
    let ticked: HashSet<u64> = [BIG, HOUSE, DISCO].into_iter().collect();
    let raised = shrink_alerts(&before, &after, &ticked);
    let ids: Vec<u64> = raised.iter().map(|a| a.id).collect();
    assert_eq!(ids, [DISCO, BIG]);
    assert_eq!(raised[0].after, None);
    let mut open = Vec::new();
    update_alerts(&mut open, raised, &after);
    assert_eq!(open.len(), 2);
    // Big comes back; Disco stays gone.
    let mut recovered = after.clone_for_test();
    recovered.playlists[5].items = before.playlists[6].items.clone();
    update_alerts(&mut open, Vec::new(), &recovered);
    assert_eq!(open.iter().map(|a| a.id).collect::<Vec<_>>(), [DISCO]);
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
