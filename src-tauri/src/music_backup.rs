//! Backups of the Music library, taken before rbxport ever writes to Music
//! (docs/plans/music-app-live-link.md, R16, S7, §8a items 15–17, §8c item 4b).
//!
//! Only reads Music. Each set is a folder in the backup destination:
//!
//! - `playlists.json`: every playlist and folder (persistent IDs, parents,
//!   names, entries in order), and every track in them with the details that
//!   exist only in Music: rating, comment, BPM, play count, its file or none.
//!   Entries with no file here keep name, artist, album and duration, so they
//!   can be found again. This is the primary artefact (§8a item 16).
//! - `m3u8/`: each playlist as a list of its files, readable anywhere.
//! - `Music Library.musiclibrary/`: a copy of Music's library bundle, made
//!   only when its files hold still before and after the copy, and otherwise
//!   left out with a note. Music is never quit for it.
//! - `manifest.json`: what the set holds, and whether it was checked
//!   against a second read of Music.
//!
//! A set is staged under a `.partial` name and renamed when complete, so a
//! folder without that suffix is always whole. Old sets are deleted only by
//! retention (`music_backup/prune.rs`), only after a new Matched set, and never a
//! pinned one: a set taken with Back Up Now is pinned.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult, ErrorKind};
use crate::itunes_link::{hex, Detail, LibraryExport, MusicPlaylist, MusicPlaylistKind};

/// What a set holds, written last before the set is renamed into place.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub format: u32,
    pub created_at: String,
    /// iTunesLibrary's id for the library playlist, as 16 hex digits. Kept
    /// for reference; not a library identity.
    pub library_id: String,
    pub playlists: usize,
    pub entries: usize,
    pub tracks: usize,
    pub without_file: usize,
    pub m3u8_files: usize,
    /// Whether the library bundle was copied, and if not, why.
    pub bundle: BundleOutcome,
    /// Whether a second read of Music matched what was written.
    pub verified: Verification,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "outcome")]
pub enum BundleOutcome {
    Copied { source: PathBuf, bytes: u64 },
    Skipped { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "outcome")]
pub enum Verification {
    /// Every playlist's entries in the written file equal a second read.
    Matched,
    /// Music changed between the reads; the set is what the first read saw.
    ChangedDuringBackup { playlists: Vec<String> },
}

const FORMAT: u32 = 1;
const PREFIX: &str = "music-";
const PARTIAL: &str = ".partial";
/// A file whose presence pins a set: retention never deletes it.
const PINNED: &str = "pinned";
/// The longest an edit waits for a backup already running (§9.11).
pub const WAIT: Duration = Duration::from_secs(120);

mod prune;
/// How long Music must have left every file of its bundle alone before it is
/// copied: the guarantee the old 5 s wait gave, without the wait when idle.
const QUIET: Duration = Duration::from_secs(5);
/// How often a bundle that is not yet quiet is looked at again, and how many
/// times (15 s in all) before it is left out.
const POLL: Duration = Duration::from_millis(500);
const POLLS: u32 = 30;
/// The least free space left after a set: max(10 GB, twice the set).
const MIN_FREE: u64 = 10 * 1024 * 1024 * 1024;

fn error(message: impl Into<String>) -> AppError {
    AppError::new(ErrorKind::Internal, message.into())
}

fn io(context: &str) -> impl Fn(std::io::Error) -> AppError + '_ {
    move |e| error(format!("{context}: {e}"))
}

/// A file name that is safe on any file system, never empty.
fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { '_' } else { c })
        .collect();
    let trimmed = cleaned.trim().trim_start_matches('.').trim();
    let short: String = trimmed.chars().take(120).collect();
    if short.is_empty() {
        "Untitled".to_owned()
    } else {
        short
    }
}

/// The names of a playlist's folders, outermost first. A loop among the
/// parents, which is Music's data, stops the walk.
fn folder_path(by_id: &HashMap<u64, &MusicPlaylist>, playlist: &MusicPlaylist) -> Vec<String> {
    let mut names = Vec::new();
    let mut seen = HashSet::new();
    let mut at = playlist.parent;
    while let Some(id) = at {
        if !seen.insert(id) {
            break;
        }
        let Some(parent) = by_id.get(&id) else { break };
        names.push(parent.name.clone());
        at = parent.parent;
    }
    names.reverse();
    names
}

/// A playlist as an m3u8: its files in order, and a comment line for each
/// entry with no file here, so nothing is silently dropped.
fn m3u8(export: &LibraryExport, by_id: &HashMap<u64, &MusicPlaylist>, playlist: &MusicPlaylist) -> String {
    use std::fmt::Write as _;
    let one_line = |text: &str| text.replace('\n', " ");
    let mut out = String::from("#EXTM3U\n");
    let _ = writeln!(out, "#PLAYLIST:{}", one_line(&playlist.name));
    let _ = writeln!(out, "# persistentID {}", hex(playlist.id));
    let path = folder_path(by_id, playlist);
    if !path.is_empty() {
        let _ = writeln!(out, "# folder {}", one_line(&path.join(" / ")));
    }
    for id in &playlist.items {
        let track = export.tracks.get(id);
        let label = track.map_or_else(String::new, |t| one_line(&format!("{} - {}", t.artist, t.title)));
        let seconds = track.map_or(0, |t| t.duration_ms / 1000);
        let _ = writeln!(out, "#EXTINF:{seconds},{label}");
        match track.and_then(|t| t.path.as_ref()) {
            Some(file) => {
                let _ = writeln!(out, "{}", one_line(&file.to_string_lossy()));
            }
            None => {
                let _ = writeln!(out, "# not on this Mac: persistentID {}", hex(*id));
            }
        }
    }
    out
}

/// The m3u8 file name of a playlist: its name and persistent ID, so two
/// playlists with one name never collide.
fn m3u8_name(playlist: &MusicPlaylist) -> String {
    format!("{} [{}].m3u8", safe_name(&playlist.name), hex(playlist.id))
}

/// The playlists whose entries or folder differ between two reads, by name.
fn differences(written: &[MusicPlaylist], again: &[MusicPlaylist]) -> Vec<String> {
    let again: HashMap<u64, &MusicPlaylist> = again.iter().map(|p| (p.id, p)).collect();
    let mut changed: Vec<String> = written
        .iter()
        .filter(|p| again.get(&p.id).is_none_or(|q| q.items != p.items || q.parent != p.parent))
        .map(|p| p.name.clone())
        .collect();
    let known: HashSet<u64> = written.iter().map(|p| p.id).collect();
    changed.extend(again.values().filter(|p| !known.contains(&p.id)).map(|p| p.name.clone()));
    changed.sort();
    changed
}

type Stillness = BTreeMap<PathBuf, (u64, std::time::SystemTime)>;

/// Each file in a bundle, with its size and modification time: what must
/// not change while it is copied.
fn stillness(bundle: &Path) -> std::io::Result<Stillness> {
    let mut files = BTreeMap::new();
    let mut stack = vec![bundle.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let meta = entry.metadata()?;
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                files.insert(entry.path(), (meta.len(), meta.modified()?));
            }
        }
    }
    Ok(files)
}

/// Clones a file (`backup_copy::try_clone`): false where it cannot be
/// cloned here. A clone on APFS shares the blocks, takes no time, and is a
/// snapshot of the file at one moment, unflushed data included.
type CloneFile<'a> = dyn Fn(&Path, &Path) -> std::io::Result<bool> + 'a;

/// Clones each file of `files` from `from` into `to`, copying where a clone
/// cannot be made. Each file's data is pushed to the device and each folder
/// flushed once; the `F_FULLFSYNC` of `manifest.json`, written after, writes
/// the drive's cache for all of them.
fn copy_tree(from: &Path, to: &Path, files: &Stillness, clone: &CloneFile<'_>) -> std::io::Result<u64> {
    let mut bytes = 0;
    let mut dirs = std::collections::BTreeSet::new();
    for (file, (len, _)) in files {
        let Ok(relative) = file.strip_prefix(from) else { continue };
        let target = to.join(relative);
        if let Some(parent) = target.parent() {
            crate::durable::create_dir_all(parent)?;
            dirs.insert(parent.to_path_buf());
        }
        // The staging folder is the set's own, so a copy goes straight in.
        if !clone(file, &target)? {
            fs::copy(file, &target)?;
        }
        // Written to only on Windows, whose flush needs a writable handle; a
        // copy keeps the source's mode, which may be read-only.
        rbl_core::durable::push(&fs::File::options().read(true).write(cfg!(windows)).open(&target)?)?;
        // As read before the copy: the check after it holds the size to that.
        bytes += len;
    }
    for dir in dirs {
        crate::durable::sync_dir(&dir)?;
    }
    Ok(bytes)
}

/// When each folder of a bundle last changed: a file renamed or deleted in
/// it changes the folder, not the file.
fn folder_times(bundle: &Path) -> std::io::Result<Vec<std::time::SystemTime>> {
    let mut times = Vec::new();
    let mut stack = vec![bundle.to_path_buf()];
    while let Some(dir) = stack.pop() {
        times.push(fs::symlink_metadata(&dir)?.modified()?);
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            if entry.metadata()?.is_dir() {
                stack.push(entry.path());
            }
        }
    }
    Ok(times)
}

/// The bundle's files once Music has left it alone for [`QUIET`] (every
/// file and every folder), starting from `files` and looking again every
/// [`POLL`] up to [`POLLS`] times. None if it never did, or something in it
/// is dated in the future.
fn quiet(bundle: &Path, mut files: Stillness, wait: &dyn Fn(Duration)) -> Option<Stillness> {
    for poll in 0..=POLLS {
        if poll > 0 {
            wait(POLL);
            files = stillness(bundle).ok()?;
        }
        let now = std::time::SystemTime::now();
        let old = |modified: &std::time::SystemTime| now.duration_since(*modified).is_ok_and(|age| age >= QUIET);
        if files.values().all(|(_, modified)| old(modified)) && folder_times(bundle).ok()?.iter().all(old) {
            return Some(files);
        }
    }
    None
}

/// Copies the bundle only once its files are quiet ([`quiet`]) and if they
/// stay unchanged through the copy; otherwise the copy is removed and the
/// reason kept.
fn copy_bundle(bundle: &Path, first: Stillness, into: &Path, wait: &dyn Fn(Duration), clone: &CloneFile<'_>) -> BundleOutcome {
    let skipped = |reason: &str| BundleOutcome::Skipped { reason: reason.to_owned() };
    let Some(before) = quiet(bundle, first, wait) else {
        return skipped("Music was writing its library; try again when Music is idle");
    };
    let target = into.join("Music Library.musiclibrary");
    let outcome = match copy_tree(bundle, &target, &before, clone) {
        Ok(bytes) if stillness(bundle).ok().as_ref() == Some(&before) => {
            return BundleOutcome::Copied { source: bundle.to_path_buf(), bytes };
        }
        Ok(_) => skipped("Music wrote its library during the copy; try again when Music is idle"),
        Err(e) => BundleOutcome::Skipped { reason: format!("the copy failed: {e}") },
    };
    let _ = fs::remove_dir_all(&target);
    outcome
}

/// A new, unused set name in `root`.
fn reserve(root: &Path) -> PathBuf {
    let stamp = rbl_core::time::local_backup_stamp();
    let mut n = 1;
    loop {
        let name = if n == 1 { format!("{PREFIX}{stamp}") } else { format!("{PREFIX}{stamp}-{n}") };
        let path = root.join(&name);
        if !path.exists() && !root.join(format!("{name}{PARTIAL}")).exists() {
            return path;
        }
        n += 1;
    }
}

/// Writes a file in the staging folder and saves it with `sync`: a full
/// flush (`rbl_core::durable::flush`), or, for one of many files, a push
/// (`rbl_core::durable::push`), whose drive cache the `F_FULLFSYNC` of
/// `manifest.json`, written after them all, writes once for every one.
fn stage(path: &Path, bytes: &[u8], sync: fn(&fs::File) -> std::io::Result<()>) -> std::io::Result<()> {
    let mut file = fs::File::create(path)?;
    file.write_all(bytes)?;
    sync(&file)
}

/// How long each phase of a backup took (§9.11 phase 1), logged when it is
/// dropped, so a backup that failed or was refused at any point is logged too.
struct Phases {
    began: std::time::Instant,
    last: std::time::Instant,
    laps: Vec<(&'static str, u64)>,
    made: bool,
}

impl Phases {
    fn start() -> Self {
        let now = std::time::Instant::now();
        Self { began: now, last: now, laps: Vec::new(), made: false }
    }

    fn lap(&mut self, phase: &'static str) {
        let now = std::time::Instant::now();
        self.laps.push((phase, rbl_core::time::millis(now.duration_since(self.last))));
        self.last = now;
    }
}

impl Drop for Phases {
    fn drop(&mut self) {
        let laps: Vec<String> = self.laps.iter().map(|(phase, ms)| format!("{phase} {ms} ms")).collect();
        tracing::info!(target: "music_speed", total_ms = rbl_core::time::millis(self.began.elapsed()), made = self.made, "Music backup: {}", laps.join(", "));
    }
}

/// Everything a set is made from, so it can be made from fixtures in tests.
pub struct Sources<'a> {
    pub read: &'a dyn Fn(Detail) -> AppResult<LibraryExport>,
    pub bundle: Option<PathBuf>,
    pub wait: &'a dyn Fn(Duration),
    /// Pin the set, so retention never deletes it.
    pub pin: bool,
}

/// Takes one backup set in `root`. The set's folder on success.
pub fn create_in(root: &Path, sources: &Sources<'_>) -> AppResult<(PathBuf, Manifest)> {
    let mut timer = Phases::start();
    crate::durable::create_dir_all(root).map_err(io("The Music backup folder could not be made"))?;
    let export = (sources.read)(Detail::Tracks)?;
    timer.lap("export read");
    let json = serde_json::to_vec_pretty(&export).map_err(|e| error(e.to_string()))?;
    let bundle_before = sources.bundle.as_deref().map(stillness);
    let bundle_bytes: u64 = match &bundle_before {
        Some(Ok(files)) => files.values().map(|(len, _)| len).sum(),
        _ => 0,
    };
    let need = (json.len() as u64).saturating_mul(3).saturating_add(bundle_bytes);
    let free = rbl_export::device_import::free_space(root).map_err(io("The free space for a Music backup could not be read"))?;
    if free.saturating_sub(need) < MIN_FREE.max(need.saturating_mul(2)) {
        return Err(AppError::new(
            ErrorKind::ReadOnly,
            "There is not enough free space for a Music backup, so the iTunes link stays read-only.",
        ));
    }
    let final_path = reserve(root);
    let staging = PathBuf::from(format!("{}{PARTIAL}", final_path.display()));
    // `create_dir`, not `_all`: a staging folder another backup made is never shared.
    fs::create_dir(&staging).map_err(io("The Music backup could not be started"))?;
    timer.lap("prepare");
    let result = (|| {
        fs::create_dir(staging.join("m3u8")).map_err(io("The Music backup could not be started"))?;
        stage(&staging.join("playlists.json"), &json, rbl_core::durable::flush).map_err(io("playlists.json could not be written"))?;
        timer.lap("playlists.json");
        let by_id: HashMap<u64, &MusicPlaylist> = export.playlists.iter().map(|p| (p.id, p)).collect();
        let mut m3u8_files = 0;
        for playlist in export.playlists.iter().filter(|p| p.kind != MusicPlaylistKind::Folder) {
            let file = staging.join("m3u8").join(m3u8_name(playlist));
            stage(&file, m3u8(&export, &by_id, playlist).as_bytes(), rbl_core::durable::push).map_err(io("A playlist file could not be written"))?;
            m3u8_files += 1;
        }
        timer.lap("m3u8");
        let bundle = match (&sources.bundle, bundle_before) {
            (Some(bundle), Some(Ok(first))) => copy_bundle(bundle, first, &staging, sources.wait, &crate::backup_copy::try_clone),
            (Some(bundle), _) => BundleOutcome::Skipped { reason: format!("{} could not be read", bundle.display()) },
            (None, _) => BundleOutcome::Skipped { reason: "Music's library bundle was not found".into() },
        };
        timer.lap("bundle");
        // The file written is read back and set against a second read of
        // Music, so the set is known to say what Music holds.
        let written: LibraryExport = serde_json::from_slice(
            &fs::read(staging.join("playlists.json")).map_err(io("playlists.json could not be read back"))?,
        )
        .map_err(|e| error(format!("playlists.json did not read back: {e}")))?;
        if written != export {
            return Err(error("playlists.json did not read back as written."));
        }
        let changed = differences(&written.playlists, &(sources.read)(Detail::Entries)?.playlists);
        timer.lap("verify read");
        let verified = if changed.is_empty() { Verification::Matched } else { Verification::ChangedDuringBackup { playlists: changed } };
        let manifest = Manifest {
            format: FORMAT,
            created_at: rbl_core::time::now(),
            library_id: hex(export.library_id),
            playlists: export.playlists.len(),
            entries: export.playlists.iter().map(|p| p.items.len()).sum(),
            tracks: export.tracks.len(),
            without_file: export.tracks.values().filter(|t| t.path.is_none()).count(),
            m3u8_files,
            bundle,
            verified,
        };
        let bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| error(e.to_string()))?;
        if sources.pin {
            crate::durable::write(&staging.join(PINNED), b"").map_err(io("The backup could not be pinned"))?;
        }
        // Written last, so a set with a manifest is a whole set.
        crate::durable::write(&staging.join("manifest.json"), &bytes).map_err(io("manifest.json could not be written"))?;
        crate::durable::sync_dir(&staging.join("m3u8")).map_err(io("The playlist files could not be saved"))?;
        rbl_core::durable::rename(&staging, &final_path).map_err(io("The Music backup could not be completed"))?;
        crate::durable::sync_dir(root).map_err(io("The Music backup could not be completed"))?;
        timer.lap("finish");
        Ok(manifest)
    })();
    timer.made = result.is_ok();
    match result {
        Ok(manifest) => Ok((final_path, manifest)),
        Err(e) => {
            // Only the set's own unfinished folder is ever removed.
            let _ = fs::remove_dir_all(&staging);
            Err(e)
        }
    }
}

/// The newest whole set in `root` that a second read of Music confirmed,
/// and its manifest. A set Music changed during is not one.
#[cfg_attr(not(test), expect(dead_code, reason = "read by the Music writer, which lands in phase 2"))]
pub fn latest(root: &Path) -> Option<(PathBuf, Manifest)> {
    let newest = prune::whole_sets(root).into_iter().filter(|s| s.matched).max_by_key(|s| (s.created, s.order))?;
    let manifest = serde_json::from_slice(&fs::read(newest.path.join("manifest.json")).ok()?).ok()?;
    Some((newest.path, manifest))
}

/// A set's name in order: its stamp as `YYYYMMDDHHMM` and its number (1 for
/// none), as [`reserve`] makes them. None for any other name.
pub fn set_order(name: &str) -> Option<(u64, u32)> {
    let rest = name.strip_prefix(PREFIX)?;
    let bytes = rest.as_bytes();
    if bytes.len() < 13 || bytes[8] != b'-' || !bytes[..8].iter().chain(&bytes[9..13]).all(u8::is_ascii_digit) {
        return None;
    }
    let stamp = format!("{}{}", &rest[..8], &rest[9..13]).parse().ok()?;
    let n = match &rest[13..] {
        "" => 1,
        tail => {
            let digits = tail.strip_prefix('-')?;
            let n: u32 = digits.parse().ok()?;
            (n >= 2 && n.to_string() == digits).then_some(n)?
        }
    };
    Some((stamp, n))
}

/// Music backups live beside the library backups, in their own folder.
pub fn root(destination: &Path) -> PathBuf {
    destination.join("Music backups")
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicBackupDto {
    pub path: String,
    pub playlists: usize,
    pub entries: usize,
    pub without_file: usize,
    pub bundle_copied: bool,
    pub note: Option<String>,
    pub verified: bool,
}

/// One Music backup at a time.
static RUNNING: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// A set just taken, and the library bundle it is of: known only when
/// Music named the same bundle before and after.
#[derive(Debug)]
pub struct Taken {
    pub path: PathBuf,
    pub manifest: Manifest,
    pub library: Option<PathBuf>,
}

/// Takes a set while holding [`RUNNING`], then applies retention.
fn take_held(root: &Path, sources: &Sources<'_>) -> AppResult<Taken> {
    let (path, manifest) = create_in(root, sources)?;
    let library = sources.bundle.clone().filter(|b| crate::itunes_link::library_bundle().as_ref() == Some(b));
    let taken = Taken { path, manifest, library };
    retain(root, &taken);
    Ok(taken)
}

/// Retention after a set: only after a Matched one, so a verified set is
/// always left. The set S7 passes with is at most a day old, so the 7-day
/// rule keeps it without naming it.
fn retain(root: &Path, taken: &Taken) {
    if taken.manifest.verified == Verification::Matched {
        prune::prune(root, std::slice::from_ref(&taken.path), rbl_core::time::unix_millis());
    }
}

/// Back Up Now: a pinned set of the running library now, or Conflict if a
/// backup is running.
pub fn take(root: &Path) -> AppResult<Taken> {
    let _one = RUNNING.try_lock().ok_or_else(|| AppError::new(ErrorKind::Conflict, "A Music backup is already running."))?;
    let read = crate::itunes_link::read_export;
    take_held(root, &Sources { read: &read, bundle: crate::itunes_link::library_bundle(), wait: &std::thread::sleep, pin: true })
}

/// A set for S7, waiting up to `wait` for a backup already running. None
/// when `needed` says, once that one is over, that no set is needed now.
pub fn take_waiting(root: &Path, sources: &Sources<'_>, wait: Duration, needed: &dyn Fn() -> bool) -> AppResult<Option<Taken>> {
    let _one = RUNNING
        .try_lock_for(wait)
        .ok_or_else(|| AppError::new(ErrorKind::Conflict, "A Music backup is still running. Try again when it has finished."))?;
    if !needed() {
        return Ok(None);
    }
    take_held(root, sources).map(Some)
}

/// What the window is told of a Back Up Now.
pub fn dto(taken: &Taken) -> MusicBackupDto {
    let manifest = &taken.manifest;
    let (bundle_copied, mut note) = match &manifest.bundle {
        BundleOutcome::Copied { .. } => (true, None),
        BundleOutcome::Skipped { reason } => (false, Some(format!("The library bundle was not copied: {reason}."))),
    };
    if let Verification::ChangedDuringBackup { playlists } = &manifest.verified {
        note = Some(format!("Music changed during the backup ({} playlists); take another when it is idle.", playlists.len()));
    }
    MusicBackupDto {
        path: taken.path.to_string_lossy().into_owned(),
        playlists: manifest.playlists,
        entries: manifest.entries,
        without_file: manifest.without_file,
        bundle_copied,
        note,
        verified: manifest.verified == Verification::Matched,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::itunes_link::ExportTrack;
    use std::cell::Cell;

    fn playlist(id: u64, parent: Option<u64>, name: &str, kind: MusicPlaylistKind, items: Vec<u64>) -> MusicPlaylist {
        MusicPlaylist { id, parent, name: name.into(), kind, items }
    }

    fn library() -> LibraryExport {
        let mut tracks = BTreeMap::new();
        tracks.insert(
            1,
            ExportTrack {
                title: "Song".into(),
                artist: "Artist".into(),
                duration_ms: 61_500,
                rating: 80,
                comment: "keep".into(),
                bpm: 124,
                play_count: 3,
                path: Some(PathBuf::from("/Users/me/Music/a b.mp3")),
                ..ExportTrack::default()
            },
        );
        tracks.insert(2, ExportTrack { title: "Cloud".into(), artist: "Only".into(), ..ExportTrack::default() });
        LibraryExport {
            library_id: 0xABCD,
            exported_at: "2026-11-12T20:00:00.000Z".into(),
            playlists: vec![
                playlist(10, None, "0 - DJ", MusicPlaylistKind::Folder, vec![]),
                playlist(11, Some(10), "HOUSE/Disco", MusicPlaylistKind::Playlist, vec![1, 2, 1]),
                playlist(12, None, "HOUSE/Disco", MusicPlaylistKind::Smart, vec![]),
            ],
            tracks,
        }
    }

    fn no_wait(_: Duration) {}

    #[test]
    fn ids_are_written_as_hex_and_read_back_as_numbers() {
        let json = serde_json::to_string(&library()).unwrap();
        assert!(json.contains("\"persistentId\":\"000000000000000B\""));
        assert!(json.contains("\"parentId\":\"000000000000000A\""));
        assert!(json.contains("\"parentId\":null"));
        assert!(json.contains("\"kind\":\"smart\""));
        assert!(json.contains("\"0000000000000002\":{"));
        let back: LibraryExport = serde_json::from_str(&json).unwrap();
        assert_eq!(back, library());
    }

    #[test]
    fn an_m3u8_keeps_order_repeats_and_entries_without_a_file() {
        let export = library();
        let by_id = export.playlists.iter().map(|p| (p.id, p)).collect();
        let text = m3u8(&export, &by_id, &export.playlists[1]);
        assert_eq!(
            text,
            "#EXTM3U\n#PLAYLIST:HOUSE/Disco\n# persistentID 000000000000000B\n# folder 0 - DJ\n\
             #EXTINF:61,Artist - Song\n/Users/me/Music/a b.mp3\n\
             #EXTINF:0,Only - Cloud\n# not on this Mac: persistentID 0000000000000002\n\
             #EXTINF:61,Artist - Song\n/Users/me/Music/a b.mp3\n"
        );
        // Two playlists with one name get two files.
        assert_ne!(m3u8_name(&export.playlists[1]), m3u8_name(&export.playlists[2]));
        assert_eq!(m3u8_name(&export.playlists[1]), "HOUSE_Disco [000000000000000B].m3u8");
        assert_eq!(safe_name(" ..\u{0}"), "_");
        assert_eq!(safe_name("..."), "Untitled");
    }

    #[test]
    fn differences_name_changed_added_and_missing_playlists() {
        let a = library().playlists;
        let mut b = library().playlists;
        assert_eq!(differences(&a, &b), Vec::<String>::new());
        b[1].items.pop();
        b.remove(2);
        b.push(playlist(99, None, "New", MusicPlaylistKind::Playlist, vec![]));
        assert_eq!(differences(&a, &b), vec!["HOUSE/Disco".to_owned(), "HOUSE/Disco".to_owned(), "New".to_owned()]);
    }

    /// Dates a file `ago` in the past (or, negative, in the future).
    fn age(file: &Path, ago: i64) {
        let now = std::time::SystemTime::now();
        let at = if ago >= 0 { now - Duration::from_secs(ago.unsigned_abs()) } else { now + Duration::from_secs(ago.unsigned_abs()) };
        fs::File::options().write(true).open(file).unwrap().set_modified(at).unwrap();
    }

    /// A bundle Music last wrote a minute ago.
    fn bundle(dir: &Path) -> PathBuf {
        let bundle = dir.join("Music Library.musiclibrary");
        fs::create_dir_all(&bundle).unwrap();
        for (name, bytes) in [("Library.musicdb", &b"db"[..]), ("Preferences.plist", &b"prefs"[..])] {
            fs::write(bundle.join(name), bytes).unwrap();
            age(&bundle.join(name), 60);
        }
        age_folder(&bundle, 60);
        bundle
    }

    fn age_folder(dir: &Path, ago: u64) {
        let at = std::time::SystemTime::now() - Duration::from_secs(ago);
        let times = fs::FileTimes::new().set_modified(at).set_accessed(at);
        // Windows opens a folder only with FILE_FLAG_BACKUP_SEMANTICS, and
        // sets its times only through a writable handle; Unix opens it read-only.
        #[cfg(windows)]
        let folder = {
            use std::os::windows::fs::OpenOptionsExt as _;
            fs::OpenOptions::new().write(true).custom_flags(0x0200_0000).open(dir).unwrap()
        };
        #[cfg(not(windows))]
        let folder = fs::File::open(dir).unwrap();
        folder.set_times(times).unwrap();
    }

    #[test]
    fn a_bundle_music_writes_during_the_copy_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let source = bundle(dir.path());
        let into = dir.path().join("set");
        // Music saves while its files are being cloned.
        let clone = |from: &Path, to: &Path| {
            fs::write(source.join("Library.musicdb"), b"db, newer").unwrap();
            crate::backup_copy::try_clone(from, to)
        };
        let outcome = copy_bundle(&source, stillness(&source).unwrap(), &into, &no_wait, &clone);
        assert!(matches!(outcome, BundleOutcome::Skipped { .. }), "{outcome:?}");
        assert!(!into.join("Music Library.musiclibrary").exists());
    }

    #[test]
    fn a_file_renamed_or_removed_in_the_bundle_is_not_quiet() {
        let dir = tempfile::tempdir().unwrap();
        let source = bundle(dir.path());
        // A save by rename leaves old file times but a fresh folder time.
        fs::remove_file(source.join("Preferences.plist")).unwrap();
        let outcome = copy_bundle(&source, stillness(&source).unwrap(), &dir.path().join("set"), &no_wait, &crate::backup_copy::try_clone);
        assert!(matches!(outcome, BundleOutcome::Skipped { .. }), "{outcome:?}");
    }

    #[test]
    fn a_bundle_is_copied_once_music_has_left_it_alone() {
        let dir = tempfile::tempdir().unwrap();
        let source = bundle(dir.path());
        // Music wrote a moment ago; time passes while the set waits.
        fs::write(source.join("Library.musicdb"), b"db, newer").unwrap();
        let waits = std::cell::Cell::new(0);
        let wait = |_: Duration| {
            waits.set(waits.get() + 1);
            age(&source.join("Library.musicdb"), 10);
        };
        let into = dir.path().join("set");
        let clone = crate::backup_copy::try_clone;
        let outcome = copy_bundle(&source, stillness(&source).unwrap(), &into, &wait, &clone);
        assert!(matches!(outcome, BundleOutcome::Copied { bytes: 14, .. }), "{outcome:?}");
        assert_eq!(waits.get(), 1);
        assert_eq!(fs::read(into.join("Music Library.musiclibrary/Library.musicdb")).unwrap(), b"db, newer");
        // An idle Music is not waited for at all.
        let again = dir.path().join("again");
        let outcome = copy_bundle(&source, stillness(&source).unwrap(), &again, &|_| panic!("waited for an idle bundle"), &clone);
        assert!(matches!(outcome, BundleOutcome::Copied { .. }));
    }

    #[test]
    fn a_bundle_dated_in_the_future_is_not_quiet() {
        let dir = tempfile::tempdir().unwrap();
        let source = bundle(dir.path());
        age(&source.join("Preferences.plist"), -3600);
        let outcome = copy_bundle(&source, stillness(&source).unwrap(), &dir.path().join("set"), &no_wait, &crate::backup_copy::try_clone);
        assert!(matches!(outcome, BundleOutcome::Skipped { .. }), "{outcome:?}");
        assert!(!dir.path().join("set/Music Library.musiclibrary").exists());
    }

    #[test]
    fn a_file_that_cannot_be_cloned_here_is_copied_and_any_other_error_fails() {
        let dir = tempfile::tempdir().unwrap();
        let source = bundle(dir.path());
        let files = stillness(&source).unwrap();
        let elsewhere = |_: &Path, _: &Path| Ok(false);
        let bytes = copy_tree(&source, &dir.path().join("copied"), &files, &elsewhere).unwrap();
        assert_eq!(bytes, 7);
        assert_eq!(fs::read(dir.path().join("copied/Preferences.plist")).unwrap(), b"prefs");
        let denied = |_: &Path, _: &Path| Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert!(copy_tree(&source, &dir.path().join("denied"), &files, &denied).is_err());
    }

    /// The clone itself, on the dev Mac's APFS temp folder. It must be a
    /// clone: a fallback copy here would prove nothing.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_clone_holds_data_written_but_not_yet_flushed() {
        use std::io::Write as _;
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("Library.musicdb");
        // Kept open and never flushed, as Music's own file may be.
        let mut file = fs::File::create(&from).unwrap();
        file.write_all(b"written, never flushed").unwrap();
        let to = dir.path().join("clone");
        assert!(crate::backup_copy::try_clone(&from, &to).unwrap(), "clonefile on APFS");
        assert_eq!(fs::read(&to).unwrap(), b"written, never flushed");
    }

    #[test]
    fn a_set_holds_the_export_m3u8s_bundle_and_a_verified_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let source = bundle(dir.path());
        let root = dir.path().join("Music backups");
        let read = |_: Detail| Ok(library());
        let (path, manifest) = create_in(&root, &Sources { read: &read, bundle: Some(source.clone()), wait: &no_wait, pin: false }).unwrap();
        assert!(!path.to_string_lossy().ends_with(PARTIAL));
        assert_eq!(manifest.verified, Verification::Matched);
        assert_eq!((manifest.playlists, manifest.entries, manifest.tracks, manifest.without_file, manifest.m3u8_files), (3, 3, 2, 1, 2));
        assert!(matches!(manifest.bundle, BundleOutcome::Copied { bytes: 7, .. }));
        assert_eq!(fs::read(path.join("Music Library.musiclibrary/Library.musicdb")).unwrap(), b"db");
        let back: LibraryExport = serde_json::from_slice(&fs::read(path.join("playlists.json")).unwrap()).unwrap();
        assert_eq!(back, library());
        assert_eq!(fs::read_dir(path.join("m3u8")).unwrap().count(), 2);
        // The source is only read.
        assert_eq!(fs::read(source.join("Library.musicdb")).unwrap(), b"db");
        let (latest_path, _) = latest(&root).unwrap();
        assert_eq!(latest_path, path);
        // A second set never replaces the first.
        let (second, _) = create_in(&root, &Sources { read: &read, bundle: None, wait: &no_wait, pin: false }).unwrap();
        assert_ne!(second, path);
        assert!(path.join("manifest.json").exists());
    }

    #[test]
    fn a_bundle_that_moves_is_left_out_with_a_reason() {
        let dir = tempfile::tempdir().unwrap();
        let source = bundle(dir.path());
        let root = dir.path().join("Music backups");
        let read = |_: Detail| Ok(library());
        // Music keeps writing while the set waits for it to stop.
        fs::write(source.join("Library.musicdb"), b"db, newer").unwrap();
        let wait = |_: Duration| fs::write(source.join("Library.musicdb"), b"db, newer").unwrap();
        let (path, manifest) = create_in(&root, &Sources { read: &read, bundle: Some(source.clone()), wait: &wait, pin: false }).unwrap();
        assert!(matches!(manifest.bundle, BundleOutcome::Skipped { .. }));
        assert!(!path.join("Music Library.musiclibrary").exists());
        // The playlist export, the primary artefact, is still there.
        assert!(path.join("playlists.json").exists());
    }

    #[test]
    fn a_change_between_the_two_reads_is_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let read = |detail: Detail| {
            let mut export = library();
            if detail == Detail::Entries {
                export.playlists[1].items.clear();
            }
            Ok(export)
        };
        let (_, manifest) = create_in(dir.path(), &Sources { read: &read, bundle: None, wait: &no_wait, pin: false }).unwrap();
        assert_eq!(manifest.verified, Verification::ChangedDuringBackup { playlists: vec!["HOUSE/Disco".into()] });
        // Such a set does not count as a backup to write after.
        assert!(latest(dir.path()).is_none());
    }

    #[test]
    fn a_failed_read_leaves_no_set_behind() {
        let dir = tempfile::tempdir().unwrap();
        let reads = Cell::new(0);
        let read = |_: Detail| {
            reads.set(reads.get() + 1);
            if reads.get() > 1 {
                Err(error("Music went away"))
            } else {
                Ok(library())
            }
        };
        assert!(create_in(dir.path(), &Sources { read: &read, bundle: None, wait: &no_wait, pin: false }).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        assert!(latest(dir.path()).is_none());
    }

    /// A manifest made at `created` (ms since the epoch): for retention tests.
    pub(super) fn manifest(created: u64, matched: bool) -> Manifest {
        Manifest {
            format: FORMAT,
            created_at: rbl_core::time::format_utc(i64::try_from(created / 1000).unwrap(), 0),
            library_id: String::new(),
            playlists: 0,
            entries: 0,
            tracks: 0,
            without_file: 0,
            m3u8_files: 0,
            bundle: BundleOutcome::Skipped { reason: String::new() },
            verified: if matched { Verification::Matched } else { Verification::ChangedDuringBackup { playlists: vec![] } },
        }
    }

    #[test]
    fn set_names_are_read_with_their_number() {
        assert_eq!(set_order("music-20261114-0931"), Some((202_611_140_931, 1)));
        assert_eq!(set_order("music-20261114-0931-2"), Some((202_611_140_931, 2)));
        assert_eq!(set_order("music-20261114-0931-10"), Some((202_611_140_931, 10)));
        for bad in ["music-20261114-0931-1", "music-20261114-0931-02", "music-20261114-0931-", "music-2026111-0931", "music-20261114-0931.partial", "music-20261114-0931x", "other"] {
            assert_eq!(set_order(bad), None, "{bad}");
        }
        assert!(set_order("music-20261114-0931-10") > set_order("music-20261114-0931-2"));
    }

    #[test]
    fn one_backup_runs_at_a_time_and_a_waiting_one_is_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let (started, running) = std::sync::mpsc::channel();
        let slow = |_: Detail| {
            let _ = started.send(());
            std::thread::sleep(Duration::from_millis(300));
            Ok(library())
        };
        let read = |_: Detail| Ok(library());
        std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                take_waiting(dir.path(), &Sources { read: &slow, bundle: None, wait: &no_wait, pin: false }, WAIT, &|| true)
            });
            running.recv().unwrap();
            let sources = Sources { read: &read, bundle: None, wait: &no_wait, pin: false };
            // One that cannot wait long enough is refused, not blocked.
            let refused = take_waiting(dir.path(), &sources, Duration::from_millis(10), &|| true).unwrap_err();
            assert_eq!(refused.kind, ErrorKind::Conflict);
            // One that waits takes no second set once the first made it unneeded.
            let started = std::time::Instant::now();
            assert!(take_waiting(dir.path(), &sources, WAIT, &|| false).unwrap().is_none());
            assert!(started.elapsed() >= Duration::from_millis(100));
            assert!(first.join().unwrap().unwrap().is_some());
        });
    }

    #[test]
    fn a_pinned_set_is_marked_inside_it() {
        let dir = tempfile::tempdir().unwrap();
        let read = |_: Detail| Ok(library());
        let (path, _) = create_in(dir.path(), &Sources { read: &read, bundle: None, wait: &no_wait, pin: true }).unwrap();
        assert!(path.join(PINNED).exists());
        let (unpinned, _) = create_in(dir.path(), &Sources { read: &read, bundle: None, wait: &no_wait, pin: false }).unwrap();
        assert!(!unpinned.join(PINNED).exists());
    }

    #[test]
    fn retention_runs_only_after_a_matched_set() {
        let dir = tempfile::tempdir().unwrap();
        let read = |_: Detail| Ok(library());
        // Twenty sets from a year ago, more than retention keeps.
        let old = rbl_core::time::unix_millis() - 365 * 86_400_000;
        for _ in 0..20 {
            let (path, _) = create_in(dir.path(), &Sources { read: &read, bundle: None, wait: &no_wait, pin: false }).unwrap();
            fs::write(path.join("manifest.json"), serde_json::to_vec(&manifest(old, true)).unwrap()).unwrap();
        }
        let count = || fs::read_dir(dir.path()).unwrap().count();
        let taken = |matched| Taken { path: dir.path().join("new"), manifest: manifest(old, matched), library: None };
        retain(dir.path(), &taken(false));
        assert_eq!(count(), 20, "nothing is deleted after an unverified set");
        retain(dir.path(), &taken(true));
        assert!(count() < 20, "a verified set lets retention run");
    }

    /// Reads the real Music library and writes a set where asked, nowhere
    /// else: `RBXPORT_MUSIC_BACKUP_TO=<folder> cargo test --lib real_music_backup -- --ignored`.
    #[test]
    #[ignore = "reads the real Music library"]
    fn real_music_backup() {
        let Some(to) = std::env::var_os("RBXPORT_MUSIC_BACKUP_TO") else { return };
        let read = crate::itunes_link::read_export;
        let sources = Sources { read: &read, bundle: crate::itunes_link::library_bundle(), wait: &std::thread::sleep, pin: false };
        let started = std::time::Instant::now();
        let (path, manifest) = create_in(Path::new(&to), &sources).unwrap();
        eprintln!("{} in {:?}\n{}", path.display(), started.elapsed(), serde_json::to_string_pretty(&manifest).unwrap());
    }
}
