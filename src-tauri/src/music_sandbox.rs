//! The sandbox spikes (docs/plans/music-app-live-link.md §8c item 4c): the
//! first changes rbxport sends to Music, one event at a time, each approved
//! by the person at the keyboard, and only to a sandbox: playlists inside one
//! folder the user made, and dummy tracks of artist "rbxport sandbox".
//!
//! This module exists in test builds only, as does the sender for changes:
//! the rbxport app cannot send a change to Music.
//!
//! For each event:
//! 1. read Music whole (iTunesLibrary: every playlist and track, every
//!    audio file's size, mtime and inode; the library's track count);
//! 2. read fresh facts, check the event and probe each reference it names;
//! 3. show the decoded event and the probes, and wait for `y`;
//! 4. send it, and read back until the expected sandbox state shows;
//! 5. diff everything outside the sandbox, then again at 30 s and 2 min.
//!
//! Any change outside the sandbox, an expectation not met, a timeout or a
//! refused event stops the run at once. Nothing is retried. Nothing here
//! deletes a track from the library, and cleanup is left to the user.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::print_stdout, clippy::too_many_lines)]

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::itunes_link::{hex, read_export, Detail, LibraryExport, MusicPlaylist, MusicPlaylistKind};
use crate::music_firewall::code::{CLOUD_STATUS, COMMENT, FOLDER_PLAYLIST, LIBRARY_PLAYLIST, PERSISTENT_ID, RATING, TRACK, USER_PLAYLIST};
use crate::music_firewall::{build, check_change, check_read, AppleEvent, Context, Desc, Facts};
use crate::music_shadow::{plan, read_facts, Ids, Known, Outcome, Reads, RealMusic};

/// The events the run sends.
const STEPS: usize = 20;

/// The artist every dummy track has.
pub const SANDBOX_ARTIST: &str = "rbxport sandbox";

/// One audio file's identity on disk.
type FileStat = (u64, std::time::SystemTime, u64);

/// Music at one moment, as far as the diff needs it.
struct Snapshot {
    export: LibraryExport,
    files: HashMap<PathBuf, FileStat>,
}

fn stat(path: &Path) -> Option<FileStat> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?, meta.ino()))
}

fn snapshot() -> Snapshot {
    let export = read_export(Detail::Tracks).expect("iTunesLibrary read");
    let files = export.tracks.values().filter_map(|t| t.path.clone()).filter_map(|p| stat(&p).map(|s| (p, s))).collect();
    Snapshot { export, files }
}

/// The folder and every playlist under it, by persistent ID.
fn sandbox_playlists(playlists: &[MusicPlaylist], folder: u64) -> HashSet<u64> {
    let mut inside: HashSet<u64> = [folder].into_iter().collect();
    loop {
        let before = inside.len();
        for p in playlists {
            if p.parent.is_some_and(|parent| inside.contains(&parent)) {
                inside.insert(p.id);
            }
        }
        if inside.len() == before {
            return inside;
        }
    }
}

/// Everything that differs between two reads outside the sandbox: any
/// playlist not in it, any track not in it (play counts excepted), and any
/// audio file not belonging to it. The entries of smart playlists and of
/// `updating` ones (Apple Music playlists in the library, which Apple
/// updates) may change; their name, folder and existence may not. Empty
/// when the sandbox kept to itself.
fn outside_changes(before: &Snapshot, after: &Snapshot, folder: u64, tracks: &HashSet<u64>, updating: &HashSet<u64>) -> Vec<String> {
    let mut out = Vec::new();
    // Inside: what was in the sandbox before, and what is new in it now. A
    // playlist from outside that moved in is not: its move is a change.
    let existed: HashSet<u64> = before.export.playlists.iter().map(|p| p.id).collect();
    let mut inside = sandbox_playlists(&before.export.playlists, folder);
    inside.extend(sandbox_playlists(&after.export.playlists, folder).into_iter().filter(|id| !existed.contains(id)));
    let by_id = |s: &Snapshot| s.export.playlists.iter().filter(|p| !inside.contains(&p.id)).map(|p| (p.id, p.clone())).collect::<HashMap<_, _>>();
    let (a, b) = (by_id(before), by_id(after));
    let folder_of = |s: &Snapshot| s.export.playlists.iter().find(|p| p.id == folder).map(|p| (p.name.clone(), p.parent, p.kind));
    if folder_of(before) != folder_of(after) {
        out.push(format!("the sandbox folder ({}) itself changed or is gone", hex(folder)));
    }
    for (id, p) in &a {
        match b.get(id) {
            None => out.push(format!("playlist {} ({}) is gone", p.name, hex(*id))),
            Some(q) if q.name != p.name || q.parent != p.parent || q.kind != p.kind => {
                out.push(format!("playlist {} ({}) changed name, folder or kind", p.name, hex(*id)));
            }
            // A sandbox track turning up in a playlist Apple updates is a leak.
            Some(q) if updating.contains(id) && q.items.iter().chain(&p.items).any(|t| tracks.contains(t)) => {
                out.push(format!("Apple Music playlist {} ({}) holds a sandbox track", p.name, hex(*id)));
            }
            Some(q) if q.kind != MusicPlaylistKind::Smart && !updating.contains(id) && q.items != p.items => {
                out.push(format!("playlist {} ({}) changed entries: {} -> {}", p.name, hex(*id), p.items.len(), q.items.len()));
            }
            Some(_) => {}
        }
    }
    for (id, q) in &b {
        if !a.contains_key(id) {
            out.push(format!("playlist {} ({}) appeared outside the sandbox", q.name, hex(*id)));
        }
    }
    let quiet = |t: &crate::itunes_link::ExportTrack| crate::itunes_link::ExportTrack { play_count: 0, ..t.clone() };
    for (id, t) in &before.export.tracks {
        if tracks.contains(id) {
            continue;
        }
        // A track that left every playlist is gone from this read; the
        // playlists' entries say where it went.
        if after.export.tracks.get(id).is_some_and(|u| quiet(u) != quiet(t)) {
            out.push(format!("track {} - {} ({}) changed", t.artist, t.title, hex(*id)));
        }
    }
    let sandbox_files: HashSet<&PathBuf> = tracks
        .iter()
        .flat_map(|id| [before.export.tracks.get(id), after.export.tracks.get(id)])
        .flatten()
        .filter_map(|t| t.path.as_ref())
        .collect();
    for (path, stat) in &before.files {
        if sandbox_files.contains(path) {
            continue;
        }
        match after.files.get(path) {
            None => out.push(format!("file {} is gone", path.display())),
            Some(now) if now != stat => out.push(format!("file {} changed", path.display())),
            Some(_) => {}
        }
    }
    out
}

/// A dummy track: a quiet tone at its own pitch, with a short click
/// pattern, so iCloud cannot match it to a catalogue song.
fn write_tone(path: &Path, n: u32) {
    use lofty::config::WriteOptions;
    use lofty::prelude::{Accessor, TagExt};

    let rate: u32 = 44_100;
    let seconds = 20;
    let frames = rate * seconds;
    let frequency = 180.0 + 37.0 * f64::from(n);
    let mut samples = Vec::with_capacity(frames as usize * 2);
    for i in 0..frames {
        let t = f64::from(i) / f64::from(rate);
        let click = if (i / (rate / (n + 2))) % 7 == 0 && i % (rate / (n + 2)) < 40 { 0.2 } else { 0.0 };
        #[allow(clippy::cast_possible_truncation, reason = "a sample in -1..1 times i16::MAX")]
        let sample = (((t * frequency * std::f64::consts::TAU).sin() * 0.05 + click) * f64::from(i16::MAX)) as i16;
        samples.extend_from_slice(&sample.to_be_bytes());
    }
    // AIFF: FORM, COMM (1 channel, 16 bits, 44.1 kHz as an 80-bit float), SSND.
    let mut comm = Vec::new();
    comm.extend_from_slice(&1u16.to_be_bytes());
    comm.extend_from_slice(&frames.to_be_bytes());
    comm.extend_from_slice(&16u16.to_be_bytes());
    comm.extend_from_slice(&[0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
    let mut body = Vec::new();
    body.extend_from_slice(b"AIFF");
    body.extend_from_slice(b"COMM");
    body.extend_from_slice(&u32::try_from(comm.len()).unwrap().to_be_bytes());
    body.extend_from_slice(&comm);
    body.extend_from_slice(b"SSND");
    body.extend_from_slice(&u32::try_from(samples.len() + 8).unwrap().to_be_bytes());
    body.extend_from_slice(&[0; 8]);
    body.extend_from_slice(&samples);
    let mut file = Vec::new();
    file.extend_from_slice(b"FORM");
    file.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
    file.extend_from_slice(&body);
    std::fs::write(path, file).unwrap();

    let mut tag = lofty::id3::v2::Id3v2Tag::default();
    tag.set_title(format!("{SANDBOX_ARTIST} {n:02}"));
    tag.set_artist(SANDBOX_ARTIST.to_owned());
    tag.set_album(SANDBOX_ARTIST.to_owned());
    tag.save_to_path(path, WriteOptions::default()).unwrap();
}

/// Writes the 13 dummy tracks: 12 for the user to add to Music by hand, the
/// 13th for rbxport's own `add` step.
/// `RBXPORT_SANDBOX_TONES_TO=<folder> cargo test --lib sandbox_tones -- --ignored`.
#[test]
#[ignore = "writes the sandbox's dummy tracks where asked"]
fn sandbox_tones() {
    let Some(to) = std::env::var_os("RBXPORT_SANDBOX_TONES_TO") else { return };
    let to = PathBuf::from(to);
    std::fs::create_dir_all(&to).unwrap();
    for n in 1..=13 {
        let path = to.join(format!("{SANDBOX_ARTIST} {n:02}.aiff"));
        assert!(!path.exists(), "{} exists already", path.display());
        write_tone(&path, n);
        println!("{}", path.display());
    }
}

/// Reads the Apple Music playlists' IDs, as the run will; sends only reads.
#[test]
#[ignore = "reads the real Music library through Apple Events"]
fn sandbox_subscriptions() {
    if std::env::var_os("RBXPORT_SANDBOX_READ").is_none() {
        return;
    }
    let ids: Vec<String> = subscription_playlists().into_iter().map(hex).collect();
    println!("{} subscription playlists: {ids:?}", ids.len());
}

/// Reads the facts of the folders named, as a step will; sends only reads.
/// `RBXPORT_SANDBOX_FOLDERS=<pid>,<pid> cargo test --lib sandbox_folder_facts -- --ignored --nocapture`.
#[test]
#[ignore = "reads the real Music library through Apple Events"]
fn sandbox_folder_facts() {
    let Ok(folders) = std::env::var("RBXPORT_SANDBOX_FOLDERS") else { return };
    let pids: Vec<u64> = folders.split(',').map(|f| crate::itunes_link::parse_hex(f.trim()).unwrap()).collect();
    let export = read_export(Detail::Entries).unwrap();
    let known = Known::from_playlists(&export.playlists, pids.iter().copied().collect());
    let started = Instant::now();
    let (facts, ids) = read_facts(&RealMusic, &pids, &[], &known).expect("facts");
    println!("read in {:?}", started.elapsed());
    for pid in &pids {
        let p = &facts.playlists[&ids.playlists[pid]];
        println!("{} {}: class {} child_count {} (iTunesLibrary {})", hex(*pid), playlist(&export, *pid).unwrap().name, crate::music_firewall::show(p.class), p.child_count, known.children[pid]);
    }
    // Plans (never sends) step 1 against the first folder, as the run would.
    let event = build::make(USER_PLAYLIST, "sandbox A", Some(ids.playlists[&pids[0]]));
    let planned = plan(&RealMusic, &facts, &ids, "step 1, planned only", &event);
    println!("step 1 planned: check {:?}, sound {}, probes {:?}", planned.check, planned.sound(), planned.probes.iter().map(|p| (p.reference.clone(), p.outcome())).collect::<Vec<_>>());
}

fn ask(question: &str) -> bool {
    print!("{question} [y/N] ");
    std::io::stdout().flush().unwrap();
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).unwrap();
    line.trim().eq_ignore_ascii_case("y")
}

fn wait_for_enter(message: &str) {
    print!("{message} ");
    std::io::stdout().flush().unwrap();
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).unwrap();
}

/// The Apple Music playlists in the library (`subscription playlist`), by
/// persistent ID: Apple changes their entries, rbxport never does.
fn subscription_playlists() -> HashSet<u64> {
    let process = crate::music_sender::music_process().expect("Music is not open");
    let read = |event: &AppleEvent| crate::music_sender::send_read(&check_read(event).unwrap(), process).expect("read");
    let library = Desc::Enum(crate::music_firewall::code::LIBRARY_SOURCE);
    let source = match read(&build::get(build::property(
        crate::music_firewall::code::ID,
        build::whose(crate::music_firewall::code::SOURCE, Desc::Null, crate::music_firewall::code::KIND, library),
    ))) {
        Desc::List(ids) if ids.len() == 1 => ids[0].clone(),
        Desc::Int(id) => Desc::Int(id),
        other => panic!("STOPPED: the library source read as {other:?}"),
    };
    let Desc::Int(source) = source else { panic!("STOPPED: the library source read as {source:?}") };
    let every = build::every(*b"cSuP", build::by_id(crate::music_firewall::code::SOURCE, source, Desc::Null));
    let ids = match read(&build::get(build::property(PERSISTENT_ID, every))) {
        Desc::List(items) => items,
        Desc::Text(one) => vec![Desc::Text(one)],
        other => panic!("STOPPED: subscription playlists read as {other:?}"),
    };
    ids.into_iter()
        .map(|d| match d {
            Desc::Text(text) => crate::itunes_link::parse_hex(&text).expect("a persistent ID"),
            other => panic!("STOPPED: a persistent ID read as {other:?}"),
        })
        .collect()
}

/// The run's state between steps.
struct Run {
    music: RealMusic,
    folder: u64,
    updating: HashSet<u64>,
    /// The dummy tracks, in title order, and the track `add` brought in.
    dummies: Vec<u64>,
    added: Option<u64>,
    add_file: PathBuf,
    events: usize,
    /// The first step to send; earlier ones were done in an earlier run.
    from: usize,
}

impl Run {
    fn tracks(&self) -> HashSet<u64> {
        self.dummies.iter().copied().chain(self.added).collect()
    }

    fn facts(&self, now: &LibraryExport) -> (Facts, Ids) {
        let inside = sandbox_playlists(&now.playlists, self.folder);
        let pids: Vec<u64> = now.playlists.iter().filter(|p| inside.contains(&p.id)).map(|p| p.id).collect();
        // The sandbox deletes for real: every check before a delete, on every step.
        let known = Known { reads: Reads::Delete, ..Known::from_playlists(&now.playlists, inside) };
        let tracks: Vec<u64> = self.tracks().into_iter().collect();
        let (mut facts, ids) = read_facts(&self.music, &pids, &tracks, &known).expect("facts");
        facts.addable = [self.add_file.clone()].into_iter().collect();
        // The dummies are the sandbox's own: their files may move.
        facts.files_stay_put = self.dummies.iter().filter_map(|pid| ids.tracks.get(pid).copied()).collect();
        (facts, ids)
    }

    fn read(facts: &Facts, of: Desc, property: crate::music_firewall::Code) -> Desc {
        let event = build::get(build::property(property, of));
        crate::music_sender::send_read(&check_read(&event).unwrap(), facts.process).expect("read")
    }

    /// The number of tracks in the library: what no snapshot of playlists
    /// can show is a track gone from the library itself.
    fn library_count(facts: &Facts) -> i64 {
        let library = build::by_id(LIBRARY_PLAYLIST, facts.library_playlist, Desc::Null);
        let event = build::count(TRACK, library);
        match crate::music_sender::send_read(&check_read(&event).unwrap(), facts.process).expect("count") {
            Desc::Int(n) => n,
            other => panic!("STOPPED: Music answered {other:?} for the library's size"),
        }
    }

    /// One event: snapshot, facts, check and probe, approval, a fresh read
    /// that must rebuild the same event, send, read back, and the diffs.
    /// `grows` is how many tracks the library gains (1 for `add`, else 0).
    /// Answers Music's reply, or `None` for a step skipped as done in an
    /// earlier run (a sent `delete` answers `Some(Desc::Null)`).
    fn step(
        &mut self,
        title: &str,
        grows: i64,
        build_event: impl Fn(&Facts, &Ids) -> AppleEvent,
        expect: impl Fn(&LibraryExport) -> bool,
    ) -> Option<Desc> {
        let number = self.events + 1;
        if number < self.from {
            self.events += 1;
            println!("=== step {number} of {STEPS}: {title}: done in an earlier run, skipped ===");
            return None;
        }
        println!("\n=== step {number} of {STEPS}: {title} ===");
        let before = snapshot();
        let (facts, ids) = self.facts(&before.export);
        let count = Self::library_count(&facts);
        let event = build_event(&facts, &ids);
        let planned = plan(&self.music, &facts, &ids, title, &event);
        println!("The event, decoded:\n  {}", planned.aeprint);
        println!("What it names, as Music answered just now:");
        for probe in &planned.probes {
            let verdict = match probe.outcome() {
                Outcome::Matched => "OK",
                Outcome::Mismatch => "MISMATCH",
                Outcome::Unverified => "unverified",
            };
            let name = probe.name.as_deref().unwrap_or("?");
            println!("  {verdict:10} {} = \"{name}\"", probe.reference);
        }
        assert!(planned.sound(), "STOPPED before sending: the change is not sound: {:?}", planned.check);
        println!("Library: {count} tracks. Expected after: {}.", count + grows);
        assert!(ask(&format!("Send exactly this one event (step {number}: {title})? N stops the run.")), "STOPPED by you before step {number}. Nothing more was sent.");
        // The approval may have taken a while: read Music again, and send only
        // the very event approved, checked against facts read this moment (S5).
        let (fresh, fresh_ids) = self.facts(&read_export(Detail::Entries).expect("iTunesLibrary read"));
        let again = build_event(&fresh, &fresh_ids);
        assert!(again == event, "STOPPED: Music changed while you read; the event is no longer the one approved. Nothing was sent.");
        assert_eq!(Self::library_count(&fresh), count, "STOPPED: the library changed size while you read. Nothing was sent.");
        let context = Context { facts: &fresh, target: fresh.process, now: Instant::now() };
        let change = check_change(&again, &context).unwrap_or_else(|r| panic!("STOPPED: refused on the fresh read: {r}. Nothing was sent."));
        let sent_at = Instant::now();
        let reply = crate::music_sender::send_change(&change).unwrap_or_else(|e| {
            panic!("STOPPED: Music did not take the event: {} {:?}. Read Music before anything else.", e.message, e.detail)
        });
        self.events += 1;
        println!("sent; Music answered {reply:?}");
        // Read back until the expected state shows; a gap or a sleep makes the
        // outcome indeterminate (§8a item 5).
        let mut shown = false;
        while sent_at.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(800));
            if expect(&read_export(Detail::Entries).expect("iTunesLibrary read")) {
                shown = true;
                break;
            }
        }
        assert!(shown, "STOPPED: Music did not show the expected result within 20 s");
        self.check_outside(&before, &fresh, count + grows, "right after");
        for (wait, label) in [(30, "after 30 s"), (120, "after 2 min")] {
            let left = Duration::from_secs(wait).saturating_sub(sent_at.elapsed());
            println!("waiting {} s for the {label} check…", left.as_secs());
            std::thread::sleep(left);
            assert!(
                expect(&read_export(Detail::Entries).expect("iTunesLibrary read")),
                "STOPPED: {label}, the sandbox no longer shows the expected result (iCloud?)"
            );
            self.check_outside(&before, &fresh, count + grows, label);
        }
        println!("step {number} OK");
        Some(reply)
    }

    fn check_outside(&self, before: &Snapshot, facts: &Facts, count: i64, label: &str) {
        let after = snapshot();
        let changes = outside_changes(before, &after, self.folder, &self.tracks(), &self.updating);
        assert!(changes.is_empty(), "STOPPED: {label}, something outside the sandbox changed:\n{}", changes.join("\n"));
        assert_eq!(Self::library_count(facts), count, "STOPPED: {label}, the library has the wrong number of tracks");
        println!("  {label}: nothing outside the sandbox changed; the library has {count} tracks");
    }

    /// What a step made: from Music's reply, or, for a step done in an
    /// earlier run, the one playlist in the sandbox with one of `names`;
    /// `None` when an earlier run has deleted it since. More than one
    /// stops the run.
    fn made_or_found(&self, reply: Option<&Desc>, names: &[&str]) -> Option<u64> {
        if let Some(reply) = reply {
            return Some(Self::made(reply));
        }
        let now = read_export(Detail::Entries).unwrap();
        let inside = sandbox_playlists(&now.playlists, self.folder);
        let found: Vec<u64> = now.playlists.iter().filter(|p| inside.contains(&p.id) && names.contains(&p.name.as_str())).map(|p| p.id).collect();
        assert!(found.len() <= 1, "STOPPED: resuming found {} of {names:?} in the sandbox", found.len());
        if let Some(id) = found.first() {
            println!("  (found {} from the earlier run)", hex(*id));
        }
        found.first().copied()
    }

    /// The persistent ID of what a `make` or `add` answered.
    fn made(reply: &Desc) -> u64 {
        let process = crate::music_sender::music_process().unwrap();
        let event = build::get(build::property(PERSISTENT_ID, reply.clone()));
        let read = check_read(&event).expect("a reference Music answered is readable");
        match crate::music_sender::send_read(&read, process).expect("read") {
            Desc::Text(text) => crate::itunes_link::parse_hex(&text).unwrap(),
            other => panic!("STOPPED: Music answered {other:?} for a persistent ID"),
        }
    }
}

fn playlist(export: &LibraryExport, id: u64) -> Option<&MusicPlaylist> {
    export.playlists.iter().find(|p| p.id == id)
}

/// The sandbox run. Read docs/plans/music-app-live-link.md §8c item 4 and
/// the steps printed at the start before running it, in a terminal you can
/// type in:
///
/// ```text
/// RBXPORT_SANDBOX_FOLDER=<folder persistent ID> \
/// RBXPORT_SANDBOX_ADD=<path of dummy 13> \
/// RBXPORT_SANDBOX_BACKUP_TO=<backup folder> \
/// cargo test --lib sandbox_run -- --ignored --nocapture --test-threads=1
/// ```
#[test]
#[ignore = "sends changes to the real Music library, one approved event at a time"]
fn sandbox_run() {
    let (Some(folder), Some(add_file), Some(backup_to)) = (
        std::env::var("RBXPORT_SANDBOX_FOLDER").ok(),
        std::env::var_os("RBXPORT_SANDBOX_ADD"),
        std::env::var_os("RBXPORT_SANDBOX_BACKUP_TO"),
    ) else {
        return;
    };
    let folder = crate::itunes_link::parse_hex(folder.trim()).expect("a persistent ID");
    let add_file = PathBuf::from(add_file);
    assert!(add_file.is_file(), "{} is not a file", add_file.display());
    let noise_minutes: u64 = std::env::var("RBXPORT_SANDBOX_NOISE_MINUTES").ok().and_then(|m| m.parse().ok()).unwrap_or(10);

    // Keep the Mac awake for as long as this process runs: `-w` ends it with us.
    #[allow(clippy::zombie_processes, reason = "caffeinate -w exits when this process does")]
    let _awake = std::process::Command::new("/usr/bin/caffeinate")
        .args(["-dimsu", "-w", &std::process::id().to_string()])
        .spawn()
        .expect("caffeinate");

    let start = read_export(Detail::Tracks).expect("iTunesLibrary read");
    let sandbox = playlist(&start, folder).expect("no playlist or folder with that persistent ID");
    assert_eq!(sandbox.kind, MusicPlaylistKind::Folder, "RBXPORT_SANDBOX_FOLDER must be a folder");
    // Resuming from step N continues what an earlier run left in the sandbox.
    let from: usize = std::env::var("RBXPORT_SANDBOX_FROM").ok().and_then(|m| m.parse().ok()).unwrap_or(1);
    assert!((1..=STEPS).contains(&from), "RBXPORT_SANDBOX_FROM must be 1–{STEPS}");
    let inside = sandbox_playlists(&start.playlists, folder);
    if from == 1 {
        assert_eq!(inside.len(), 1, "start with an empty sandbox folder");
    } else {
        println!("Resuming at step {from}: steps 1–{} were done in an earlier run.", from - 1);
    }
    let mut dummies: Vec<(String, u64)> = start
        .tracks
        .iter()
        .filter(|(_, t)| t.artist == SANDBOX_ARTIST && t.path.is_some())
        .map(|(id, t)| (t.title.clone(), *id))
        .collect();
    dummies.sort();
    // The read lists tracks that are in a playlist: the 12 dummies sit in a
    // playlist of their own, outside the sandbox folder, which no step touches.
    assert!(
        dummies.len() >= 3,
        "found {} dummy tracks (artist \"{SANDBOX_ARTIST}\", with a file, in a playlist); put the 12 in a playlist \"rbxport dummies\"",
        dummies.len()
    );
    println!("sandbox folder: {} ({}), dummy tracks: {}", sandbox.name, hex(folder), dummies.len());
    println!(
        "{STEPS} events, each shown and sent only on your y. Not in this run: moving a playlist back to the top level \
         (spike 5), until its specifier is known."
    );

    println!("\nBacking up Music first…");
    let read = crate::itunes_link::read_export;
    let sources = crate::music_backup::Sources { read: &read, bundle: crate::itunes_link::library_bundle(), wait: &std::thread::sleep, pin: false };
    let (set, manifest) = crate::music_backup::create_in(Path::new(&backup_to), &sources).expect("backup");
    assert_eq!(manifest.verified, crate::music_backup::Verification::Matched, "STOPPED: Music changed during the backup");
    println!("backup: {} ({} playlists, {} entries)", set.display(), manifest.playlists, manifest.entries);

    let updating = subscription_playlists();
    println!("Apple Music playlists in the library, whose entries Apple may change: {}", updating.len());
    for id in &updating {
        match playlist(&start, *id) {
            Some(p) => println!("  {} ({})", p.name, hex(*id)),
            None => println!("  {} is not in rbxport's read of the library: its entries are still checked", hex(*id)),
        }
    }
    println!("\nNoise check: reading Music now and again in {noise_minutes} min. Do not use Music or any synced device meanwhile.");
    let first = snapshot();
    std::thread::sleep(Duration::from_secs(noise_minutes * 60));
    let second = snapshot();
    let noise = outside_changes(&first, &second, folder, &HashSet::new(), &updating);
    assert!(noise.is_empty(), "STOPPED: Music changed on its own; find out why first:\n{}", noise.join("\n"));
    println!("no noise");

    let mut run = Run { music: RealMusic, folder, updating, dummies: dummies.iter().map(|(_, id)| *id).collect(), added: None, add_file, events: 0, from };
    let d = run.dummies.clone();
    let entries_of = |export: &LibraryExport, id: u64| playlist(export, id).map(|p| p.items.clone());

    // 1. A playlist in the sandbox folder.
    let reply = run.step(
        "make playlist \"sandbox A\" in the sandbox folder",
        0,
        |_, ids| build::make(USER_PLAYLIST, "sandbox A", Some(ids.playlists[&folder])),
        |e| e.playlists.iter().any(|p| p.name == "sandbox A" && p.parent == Some(folder)),
    );
    let a = run.made_or_found(reply.as_ref(), &["sandbox A", "sandbox A renamed"]);
    // A step that needs A when it is gone stops, in its own planning,
    // before anything is sent.
    let a = || a.expect("STOPPED: sandbox A is not in the sandbox");
    // 2–3. Append three dummies, then the first again: always at the end?
    // One track per event: Music refuses a list.
    for n in 0..3 {
        run.step(
            &format!("append dummy {} to sandbox A", n + 1),
            0,
            |f, ids| build::append(f.library_playlist, ids.tracks[&d[n]], ids.playlists[&a()]),
            |e| entries_of(e, a()) == Some(d[..=n].to_vec()),
        );
    }
    run.step(
        "append dummy 1 again: a second copy, at the end",
        0,
        |f, ids| build::append(f.library_playlist, ids.tracks[&d[0]], ids.playlists[&a()]),
        |e| entries_of(e, a()) == Some(vec![d[0], d[1], d[2], d[0]]),
    );
    // 4. Spike 3: remove only the second copy.
    run.step(
        "remove only the second copy of dummy 1 (the last entry)",
        0,
        |_, ids| build::remove_entry(ids.playlists[&a()], ids.entries[&a()].last().unwrap().0),
        |e| entries_of(e, a()) == Some(vec![d[0], d[1], d[2]]),
    );
    run.step(
        "remove dummy 2",
        0,
        |_, ids| {
            let entry = ids.entries[&a()].iter().find(|(_, t)| *t == d[1]).unwrap().0;
            build::remove_entry(ids.playlists[&a()], entry)
        },
        |e| entries_of(e, a()) == Some(vec![d[0], d[2]]),
    );
    run.step(
        "rename sandbox A to \"sandbox A renamed\"",
        0,
        |_, ids| build::rename(build::user_playlist(ids.playlists[&a()]), "sandbox A renamed"),
        |e| playlist(e, a()).is_some_and(|p| p.name == "sandbox A renamed"),
    );
    // 7–8. A folder inside the sandbox, and a move into it.
    let reply = run.step(
        "make folder \"sandbox sub\" in the sandbox folder",
        0,
        |_, ids| build::make(FOLDER_PLAYLIST, "sandbox sub", Some(ids.playlists[&folder])),
        |e| e.playlists.iter().any(|p| p.name == "sandbox sub" && p.parent == Some(folder)),
    );
    let sub = run.made_or_found(reply.as_ref(), &["sandbox sub"]);
    let sub = || sub.expect("STOPPED: sandbox sub is not in the sandbox");
    run.step(
        "move sandbox A into sandbox sub",
        0,
        |_, ids| build::move_into(ids.playlists[&a()], ids.playlists[&sub()]),
        |e| playlist(e, a()).is_some_and(|p| p.parent == Some(sub())),
    );
    // 11–13. Two removes, one entry per event (Music takes no list), then
    // the delete. A window delete is one event whatever the playlist holds
    // (§9.13c); the sandbox empties A first so this run's steps stay as run.
    for (n, left) in [(0, vec![d[2]]), (2, vec![])] {
        run.step(
            &format!("remove dummy {} from sandbox A", n + 1),
            0,
            |_, ids| {
                let entry = ids.entries[&a()].iter().find(|(_, t)| *t == d[n]).expect("the entry").0;
                build::remove_entry(ids.playlists[&a()], entry)
            },
            |e| entries_of(e, a()) == Some(left.clone()),
        );
    }
    let deleted = run.step("delete the empty sandbox A", 0, |_, ids| build::delete_playlist(ids.playlists[&a()]), |e| playlist(e, a()).is_none());
    // Only right after this run deleted A: a skipped delete needs no relaunch.
    if deleted.is_some() {
        let process_before = crate::music_sender::music_process();
        wait_for_enter("\nQuit Music, open it again (Music has shown a deleted playlist's ghost before), then press Enter.");
        let relaunched = crate::music_sender::music_process().expect("STOPPED: Music is not open");
        assert_ne!(Some(relaunched), process_before, "STOPPED: Music was not relaunched");
        assert!(playlist(&read_export(Detail::Entries).unwrap(), a()).is_none(), "STOPPED: the deleted sandbox A came back after the relaunch");
    }
    run.step("delete the empty folder sandbox sub", 0, |_, ids| build::delete_empty_folder(ids.playlists[&sub()]), |e| playlist(e, sub()).is_none());
    // 12. `add` to the library only; S14: wait until iCloud knows the file.
    let file = run.add_file.clone();
    let reply = run.step("add dummy 13 to the library (no playlist)", 1, move |_, _| build::add_file(&file), |_| true);
    let new = if let Some(reply) = &reply {
        Run::made(reply)
    } else {
        // Done in an earlier run: dummy 13 is found in sandbox B, the only
        // place a read of the playlists can see it.
        let now = read_export(Detail::Tracks).unwrap();
        let found: Vec<u64> = now.tracks.iter().filter(|(_, t)| t.artist == SANDBOX_ARTIST && t.title.ends_with(" 13")).map(|(id, _)| *id).collect();
        assert_eq!(found.len(), 1, "STOPPED: resuming needs dummy 13 in a playlist, found {}", found.len());
        found[0]
    };
    run.added = Some(new);
    println!("waiting for iCloud to know dummy 13 (S14)…");
    let started = Instant::now();
    loop {
        let (facts, ids) = run.facts(&read_export(Detail::Entries).unwrap());
        let track = build::by_id(TRACK, ids.tracks[&new], build::by_id(LIBRARY_PLAYLIST, facts.library_playlist, Desc::Null));
        let status = Run::read(&facts, track, CLOUD_STATUS);
        println!("  cloud status: {status:?}");
        match status {
            // Uploaded or matched: iCloud knows the file.
            Desc::Enum(code) if &code == b"kUpl" || &code == b"kMat" => break,
            Desc::Enum(code) if &code == b"kUnk" || &code == b"kUpP" => {}
            other => panic!("STOPPED: iCloud answered {other:?} for dummy 13; nothing more is sent"),
        }
        assert!(
            started.elapsed() < Duration::from_secs(15 * 60),
            "STOPPED: iCloud did not settle in 15 min. Dummy 13 is in your library with no playlist; delete it by hand when you clean up."
        );
        std::thread::sleep(Duration::from_secs(20));
    }
    // 13–14. Only now does the new track go into a playlist.
    let reply = run.step(
        "make playlist \"sandbox B\" in the sandbox folder",
        0,
        |_, ids| build::make(USER_PLAYLIST, "sandbox B", Some(ids.playlists[&folder])),
        |e| e.playlists.iter().any(|p| p.name == "sandbox B" && p.parent == Some(folder)),
    );
    let b = run.made_or_found(reply.as_ref(), &["sandbox B"]).expect("STOPPED: sandbox B is not in the sandbox");
    run.step(
        "append dummy 13 to sandbox B",
        0,
        |f, ids| build::append(f.library_playlist, ids.tracks[&new], ids.playlists[&b]),
        |e| entries_of(e, b) == Some(vec![new]),
    );
    // 15. Dummy 1 into B, so it is in a ticked playlist and its details may be set.
    run.step(
        "append dummy 1 to sandbox B",
        0,
        |f, ids| build::append(f.library_playlist, ids.tracks[&d[0]], ids.playlists[&b]),
        |e| entries_of(e, b) == Some(vec![new, d[0]]),
    );
    // 16–17. Details on a dummy.
    run.step(
        "set dummy 1's rating to 60",
        0,
        |f, ids| build::set_track_field(f.library_playlist, ids.tracks[&d[0]], RATING, Desc::Int(60)),
        |_| true,
    );
    run.step(
        "set dummy 1's comment",
        0,
        |f, ids| build::set_track_field(f.library_playlist, ids.tracks[&d[0]], COMMENT, Desc::Text("rbxport sandbox comment".into())),
        |_| true,
    );
    let after = read_export(Detail::Tracks).unwrap();
    let dummy = &after.tracks[&d[0]];
    assert_eq!((dummy.rating, dummy.comment.as_str()), (60, "rbxport sandbox comment"), "STOPPED: the details did not land");
    println!(
        "\nDONE: {} events sent, every one as approved, nothing outside the sandbox changed.\n\
         Leave the sandbox as it is for the report, or clean up by hand in Music:\n\
         - delete the playlist \"sandbox B\" and the folder (rbxport never deletes from the library);\n\
         - Songs, artist \"{SANDBOX_ARTIST}\": select all, Delete from Library.",
        run.events
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::itunes_link::ExportTrack;
    use std::collections::BTreeMap;

    fn list(id: u64, parent: Option<u64>, kind: MusicPlaylistKind, items: Vec<u64>) -> MusicPlaylist {
        MusicPlaylist { id, parent, name: format!("p{id}"), kind, items }
    }

    fn snap(playlists: Vec<MusicPlaylist>, tracks: &[(u64, &str, i64)], files: &[(&str, u64)]) -> Snapshot {
        let tracks: BTreeMap<u64, ExportTrack> = tracks
            .iter()
            .map(|(id, path, rating)| (*id, ExportTrack { title: format!("t{id}"), rating: *rating, path: Some(PathBuf::from(path)), ..ExportTrack::default() }))
            .collect();
        let at = std::time::SystemTime::UNIX_EPOCH;
        let files = files.iter().map(|(p, len)| (PathBuf::from(p), (*len, at, 1))).collect();
        Snapshot { export: LibraryExport { playlists, tracks, ..LibraryExport::default() }, files }
    }

    #[test]
    fn changes_inside_the_sandbox_are_allowed_and_outside_reported() {
        let folder = 100;
        let base = || {
            vec![
                list(folder, None, MusicPlaylistKind::Folder, vec![]),
                list(1, None, MusicPlaylistKind::Playlist, vec![10, 11]),
                list(2, None, MusicPlaylistKind::Smart, vec![10]),
            ]
        };
        let tracks = [(10, "/m/a", 0), (11, "/m/b", 0), (50, "/m/dummy", 0)];
        let files = [("/m/a", 5), ("/m/b", 6), ("/m/dummy", 7)];
        let before = snap(base(), &tracks, &files);
        let sandbox: HashSet<u64> = [50].into_iter().collect();

        // Inside: a new playlist in the folder, a dummy's rating and file.
        let mut inside = base();
        inside.push(list(101, Some(folder), MusicPlaylistKind::Playlist, vec![50]));
        inside[2].items = vec![10, 11]; // a smart playlist changing by itself
        let after = snap(inside, &[(10, "/m/a", 0), (11, "/m/b", 0), (50, "/m/dummy", 60)], &[("/m/a", 5), ("/m/b", 6), ("/m/dummy", 9)]);
        let none = HashSet::new();
        assert_eq!(outside_changes(&before, &after, folder, &sandbox, &none), Vec::<String>::new());

        // Outside: an entry gone, a rating changed, a file changed, a playlist moved.
        let mut outside = base();
        outside[1].items = vec![10];
        outside[1].parent = Some(folder);
        let after = snap(outside, &[(10, "/m/a", 20), (11, "/m/b", 0), (50, "/m/dummy", 0)], &[("/m/a", 5), ("/m/b", 8)]);
        let changes = outside_changes(&before, &after, folder, &sandbox, &none);
        // An Apple Music playlist's entries may change; its name may not.
        let updating: HashSet<u64> = [1].into_iter().collect();
        let mut curated = base();
        curated[1].items = vec![12, 10, 11];
        let after_curated = snap(curated.clone(), &tracks, &files);
        assert_eq!(outside_changes(&before, &after_curated, folder, &sandbox, &updating), Vec::<String>::new());
        assert_ne!(outside_changes(&before, &after_curated, folder, &sandbox, &none), Vec::<String>::new());
        curated[1].name = "renamed".into();
        assert_ne!(outside_changes(&before, &snap(curated.clone(), &tracks, &files), folder, &sandbox, &updating), Vec::<String>::new());
        // A sandbox track in an Apple Music playlist is reported.
        curated[1].name = "p1".into();
        curated[1].items.push(50);
        assert_ne!(outside_changes(&before, &snap(curated, &tracks, &files), folder, &sandbox, &updating), Vec::<String>::new());
        assert!(changes.iter().any(|c| c.contains("t10") && c.contains("changed")), "{changes:?}");
        assert!(changes.iter().any(|c| c.contains("/m/b changed")), "{changes:?}");
        // p1 moved into the sandbox folder from outside: still a change.
        assert!(changes.iter().any(|c| c.contains("p1") && c.contains("folder")), "{changes:?}");
    }

    #[test]
    fn a_dummy_tone_is_a_tagged_aiff() {
        use lofty::prelude::{Accessor, AudioFile, TaggedFileExt};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.aiff");
        write_tone(&path, 3);
        let file = lofty::read_from_path(&path).unwrap();
        let tag = file.primary_tag().or_else(|| file.first_tag()).unwrap();
        assert_eq!(tag.artist().as_deref(), Some(SANDBOX_ARTIST));
        assert_eq!(tag.title().as_deref(), Some("rbxport sandbox 03"));
        assert_eq!(file.properties().sample_rate(), Some(44_100));
    }
}
