//! USB-to-library reads. Never infer track identity from a title or USB row id.
use std::{collections::{HashMap, HashSet}, path::{Path, PathBuf}, sync::Arc};
use serde::Serialize;
use tauri::{State, Manager};
use crate::{commands::{announce_history, blocking, reload, write_error, wrote_outside_history}, dto::{DeviceLibraryTreeDto, DevicePlaylistNodeDto}, error::{AppError, AppResult, ErrorKind}, state::AppState};

mod ratings;

fn err(e: impl std::fmt::Display) -> AppError {
    let detail = format!("USB import: {e}");
    AppError::new(ErrorKind::Internal, detail.clone()).with_detail(detail)
}
fn within(root: &Path, relative: &str) -> AppResult<PathBuf> {
    let path = root.join(relative.trim_start_matches('/')).canonicalize().map_err(err)?;
    if !path.starts_with(root.canonicalize().map_err(err)?) { return Err(err("File lies outside the USB device")); }
    Ok(path)
}

pub fn library_trees(root: &Path) -> AppResult<Vec<DeviceLibraryTreeDto>> {
    let export = rbl_devices::settings::export_root(root);
    let mut libraries = Vec::new();
    let pdb = export.join("rekordbox/export.pdb");
    if pdb.exists() {
        let bytes = std::fs::read(pdb).map_err(err)?;
        let parsed = rbl_pdb::Pdb::parse(&bytes).map_err(err)?;
        let mut nodes = parsed.table(rbl_pdb::PageType::PlaylistTree).map(|t| parsed.playlist_nodes(t)).unwrap_or_default();
        nodes.sort_by_key(|n| (n.parent_id, n.sort_order));
        libraries.push(DeviceLibraryTreeDto { name: "Device Library".into(), nodes: nodes.into_iter().map(|n| DevicePlaylistNodeDto {
            id: n.id.to_string(), parent_id: n.parent_id.to_string(), name: n.name, folder: n.is_folder,
        }).collect() });
    }
    let one = export.join("rekordbox/exportLibrary.db");
    if one.exists() {
        let db = rbl_onelibrary::ExportLibrary::open_read_only(&one).map_err(err)?;
        let mut q = db.connection().prepare("SELECT playlist_id, COALESCE(playlist_id_parent,0), name, attribute FROM playlist ORDER BY sequenceNo").map_err(err)?;
        let nodes = q.query_map([], |r| Ok(DevicePlaylistNodeDto { id: r.get::<_,i64>(0)?.to_string(), parent_id: r.get::<_,i64>(1)?.to_string(), name: r.get(2)?, folder: r.get::<_,i64>(3)? != 0 })).map_err(err)?.collect::<Result<Vec<_>,_>>().map_err(err)?;
        libraries.push(DeviceLibraryTreeDto { name: "OneLibrary".into(), nodes });
    }
    Ok(libraries)
}

/// Where My Settings imported from a stick are kept: beside the state
/// directory `state_dir` (the backups' recovery folder). Export reads the same
/// folder to give them to a stick that has none, so both sides must agree,
/// including under `RBXPORT_STATE_DIR`.
pub(crate) fn settings_stash(state_dir: &Path) -> PathBuf {
    state_dir.parent().unwrap_or(state_dir).join("usb-settings")
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all="camelCase")]
pub struct ImportReport {
    tracks: usize, histories: usize, settings: usize, ratings: usize, skipped: usize,
    /// Tracks whose cues and grid on the stick already match the library.
    unchanged: usize,
    warnings: Vec<String>,
    #[serde(skip)] changed: Vec<String>,
}

/// Explicit imports and Sync Manager imports share identity checks.
#[tauri::command]
#[allow(clippy::too_many_arguments, reason = "Tauri injects the app and state alongside the independent import choices")]
#[allow(clippy::fn_params_excessive_bools, reason = "independent import choices preserve the existing flat IPC contract")]
pub async fn import_usb<R: tauri::Runtime>(app: tauri::AppHandle<R>, state: State<'_, Arc<AppState>>, path: String, cues: bool, history: bool, settings: bool, ratings: bool) -> AppResult<ImportReport> {
    let state = Arc::clone(&state);
    let worker = Arc::clone(&state);
    if !rbl_devices::list().iter().any(|d| d.mount_point == Path::new(&path)) { return Err(err("Device is no longer connected")); }
    let editor = Arc::clone(&app.state::<Arc<crate::grid::GridEditor>>());
    let log_path = path.clone();
    let result = blocking("import_usb", move || import(&worker, &editor, Path::new(&path), cues, history, settings, ratings)).await;
    match result {
        Ok(result) => {
            if result.tracks > 0 || result.histories > 0 || result.ratings > 0 {
                // Cues, histories and ratings written outside the library
                // history: a Redo must not put back a rating this replaced.
                wrote_outside_history(&state, false);
                reload(app.clone(), Arc::clone(&state)).await?;
                announce_history(&app, &state);
            }
            for id in &result.changed {
                let _ = tauri::Emitter::emit(&app, "grid:changed", id);
                let _ = tauri::Emitter::emit(&app, "cues:changed", id);
            }
            Ok(result)
        }
        Err(e) => {
            tracing::error!(path = %log_path, cues, history, settings, ratings, error = %e, "USB import failed");
            // Part of it may have landed before the failure.
            wrote_outside_history(&state, false);
            let _ = reload(app.clone(), Arc::clone(&state)).await;
            announce_history(&app, &state);
            Err(e)
        }
    }
}

#[allow(clippy::fn_params_excessive_bools, reason = "the same independent choices as import_usb")]
fn import(state: &AppState, editor: &crate::grid::GridEditor, root: &Path, cues: bool, history: bool, settings: bool, ratings: bool) -> AppResult<ImportReport> {
    // The stick first, the library after: an import waiting here for an
    // export to finish writing the stick must not hold the library's edit
    // gate, or every analysis and the next sync's preparation wait behind
    // it (#284). An export never asks for the gate while it holds the stick.
    rbl_devices::settings::recover(root)
        .map_err(|e| err(format!("Could not recover an interrupted export before importing: {e}")))?;
    let _device_read = rbl_core::durable::read_lock(root).map_err(err)?;
    let _gate = state.edit_gate.lock();
    let _files = state.analysis_write.lock();
    let mut report = ImportReport::default();
    let location = state.location()?;
    crate::file_journal::recover(state.backup_dir(), &location)?;
    let export = rbl_devices::settings::export_root(root);
    let one_path = export.join("rekordbox/exportLibrary.db");
    let one = if one_path.exists() { Some(rbl_onelibrary::ExportLibrary::open_read_only(&one_path).map_err(err)?) } else { None };
    let db_id = state.read_db(|db| rbl_db::export_info::db_id(db.connection())).map_err(write_error)?;
    // USB id -> master id, analysis path. masterDbId prevents importing another library's ids.
    let mut tracks: HashMap<u32, (String, String)> = HashMap::new();
    if let Some(db) = &one {
        let mut q = db.connection().prepare("SELECT content_id, masterContentId, COALESCE(analysisDataFilePath,'') FROM content WHERE masterDbId=?1 AND masterContentId>0").map_err(err)?;
        for entry in q.query_map([i64::try_from(db_id).unwrap_or(i64::MAX)], |r| Ok((r.get::<_,u32>(0)?, (r.get::<_,i64>(1)?.to_string(), r.get::<_,String>(2)?)))).map_err(err)? {
            let (id, value) = entry.map_err(err)?; tracks.insert(id, value);
        }
    }
    // Checked before the manifest's entries join: theirs are already checked.
    let gone = retain_live(state, &mut tracks)?;
    // Our manifest also works on legacy-only exports; validate its source path against master.db.
    let manifest = rbl_export::Manifest::load(root).filter(|m| m.db_id == 0 || m.db_id == db_id);
    let mut rating_tracks = HashMap::new();
    // What the last sync wrote into each matched track's analysis files.
    let mut synced: HashMap<u32, (&str, &std::collections::BTreeMap<String, u64>)> = HashMap::new();
    if let Some(manifest) = &manifest {
        // The manifest records the path as the index resolved it.
        let drive = state.read_db(|db| Ok(db.drive_mapping())).map_err(write_error)?;
        for t in &manifest.tracks {
            let id = t.library_id.to_string();
            let stored = state.read_db(|db| Ok(db.connection().query_row("SELECT FolderPath FROM djmdContent WHERE ID=?1 AND rb_local_deleted=0", [&id], |r| r.get::<_,String>(0)).ok())).map_err(write_error)?;
            let matched = stored.is_some_and(|p| drive.as_ref().map_or(std::borrow::Cow::Borrowed(p.as_str()), |d| d.apply(&p)) == t.source.as_str());
            if matched {
                rating_tracks.insert(t.export_id, id.clone());
                synced.insert(t.export_id, (t.anlz_dir.as_str(), &t.analysis_hashes));
                let analysis = if t.anlz_dir.is_empty() { String::new() } else { format!("{}/ANLZ0000.DAT", t.anlz_dir) };
                tracks.entry(t.export_id).or_insert((id, analysis));
            }
        }
    }
    // Resolve all rating conflicts before any requested imports write to the library.
    if ratings { ratings::import(state, root, manifest.as_ref(), &rating_tracks, db_id, &mut report)?; }
    if cues && tracks.is_empty() { return Err(err("No tracks from this library were found on the device.")); }
    if cues {
        report.skipped += gone;
        // Open the guarded writer even for an empty device; read-only must not look like success.
        state.write(|_| Ok(())).map_err(write_error)?;
        for (usb_id, (id, analysis)) in &tracks {
            // Read on the open handle. Opening the library, for the lock
            // bit here and the analysis path below, derives its key again:
            // about 155 ms each, two per track, so a stick of 20,000 tracks
            // held the library, and every analysis and sync, for well over
            // an hour (#284).
            if editor.is_locked(id) || state.read_db(|db| crate::grid::locked_in(db, id)).map_err(write_error)? { report.skipped += 1; continue; }
            if analysis.is_empty() { report.skipped += 1; continue; }
            // Analysis files still as the last sync wrote them were not
            // edited on a player: there is nothing to bring back, and
            // bringing them back would undo the library's edits since.
            if let Some((dir, hashes)) = synced.get(usb_id) {
                if untouched_since_sync(root, dir, hashes)? { report.unchanged += 1; continue; }
            }
            let source_path = root.join(analysis.trim_start_matches('/'));
            match std::fs::metadata(&source_path) {
                Ok(_) => {},
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    report.skipped += 1;
                    report.warnings.push(format!("Track {id}: USB analysis file is missing ({analysis}); cues and grid were left unchanged."));
                    continue;
                }
                Err(e) => return Err(err(e)),
            }
            let source = within(root, analysis)?;
            let source_dat = rbl_anlz::Anlz::read(&source).map_err(err)?;
            // `source` is canonical and `root` need not be (a symlinked mount),
            // so the `.EXT` is found from the relative path, not by stripping.
            let ext_relative = Path::new(analysis).with_extension("EXT");
            let source_cues = if source.with_extension("EXT").exists() { rbl_anlz::Anlz::read(&within(root, &ext_relative.to_string_lossy())?).map_err(err)? } else { source_dat.clone() };
            if source_cues.section(b"PCO2").is_none() { report.skipped += 1; continue; }
            let entries = source_cues.cue_entries();
            let beats = source_dat.beat_grid().unwrap_or_default();
            let relative = state.read_db(|db| rbl_db::write::analysis_data_path(db.connection(), id)).map_err(write_error)?;
            let target = rbl_anlz::resolve(&location.share_root, &relative);
            let dat_path = target.with_extension("DAT");
            let ext_path = target.with_extension("EXT");
            let (has_dat, has_ext) = (dat_path.exists(), ext_path.exists());
            // A track the library has no analysis for is left as it is.
            if !has_dat && !has_ext { report.skipped += 1; continue; }
            // A change is what the library would show differently: the cues
            // in `djmdCue` or the beat grid in the `.DAT`. The library's own
            // analysis files keep their cue lists empty (the cues are rows),
            // so they are never compared with the stick's, nor copied in.
            let change = cue_change(state, id, &entries)?;
            let mut files = Vec::new();
            // The section the grid was read from, and only a grid a player
            // could have written.
            let in_range = beats.iter().all(|b| (rbl_anlz::grid::MIN_BPM_X100..=rbl_anlz::grid::MAX_BPM_X100).contains(&b.tempo_x100));
            if !beats.is_empty() && !in_range {
                report.warnings.push(format!("Track {id}: the USB beat grid has a tempo outside 40-499 BPM; the grid was left unchanged."));
            }
            let stick_grid = source_dat.sections.iter().find(|s| s.as_beat_grid().is_some()).filter(|_| has_dat && !beats.is_empty() && in_range);
            if let Some(grid) = stick_grid {
                let dat = rbl_anlz::Anlz::read(&dat_path).map_err(err)?;
                if dat.section(b"PQTZ") != Some(grid) {
                    // The stick's grid, byte for byte, where the library's was.
                    files.push((dat_path.clone(), dat.with_beat_grid_section(grid.clone())));
                    // The extended grid is kept only while it still agrees
                    // with the new grid, as a grid edit does.
                    if has_ext {
                        let old = dat.beat_grid().unwrap_or_default();
                        if let Some(bytes) = rbl_anlz::Anlz::read(&ext_path).map_err(err)?.with_extended_grid_edit(&old, &beats, 0) {
                            files.push((ext_path.clone(), bytes));
                        }
                    }
                }
            }
            if files.is_empty() && change.is_none() { report.unchanged += 1; continue; }
            let cues = change.as_ref().map(|(remove, add)| rbl_db::write::UsbCueChange { remove, add });
            if files.is_empty() {
                state.write(|w| w.import_usb_cues(id, cues, None)).map_err(write_error)?;
            } else {
                // A grid of one tempo is the track's BPM. A variable grid's
                // first beat is not: the track keeps the BPM it has.
                let bpm = if rbl_anlz::grid::is_dynamic_from(&beats, None) {
                    state.read_db(|db| Ok(db.connection().query_row("SELECT COALESCE(BPM,0) FROM djmdContent WHERE ID=?1 AND rb_local_deleted=0", [id], |r| r.get::<_,u32>(0))?)).map_err(write_error)?
                } else {
                    u32::from(rbl_anlz::grid::tempo_x100(&beats))
                };
                let journal = crate::file_journal::FileJournal::prepare(state.backup_dir(), &location, id, bpm, None, true, &files)?;
                if let Err(e) = journal.publish() { journal.rollback()?; return Err(e); }
                if let Err(e) = state.write(|w| w.import_usb_cues(id, cues, Some(bpm))) { journal.reconcile(&location)?; return Err(write_error(e)); }
                journal.commit()?;
                // The grid undo history described the grid just replaced.
                editor.forget_history(id);
            }
            report.changed.push(id.clone());
            report.tracks += 1;
        }
    }
    if history {
        let snapshot = rbl_export::snapshot::Snapshot::read(root)
            .map_err(|e| err(format!("Could not read play history: {e}")))?;
        for session in snapshot.history.iter().filter(|h| !h.folder) {
            let matched: Vec<String> = session.tracks.iter().filter_map(|id| tracks.get(id).map(|t| t.0.clone())).collect();
            if matched.len() != session.tracks.len() {
                report.skipped += session.tracks.len() - matched.len();
                report.warnings.push(format!("History '{}' contains tracks that could not be matched to this library; it was left on the USB.", session.name));
                continue;
            }
            if matched.is_empty() { continue; }
            // A session keeps one identity as more tracks are appended. The
            // writer rejects a changed prefix instead of silently duplicating it.
            let key = format!("{}:{}:{}", rbl_devices::volume_id(root), session.id, session.name);
            let hash = rbl_export::manifest::hash(key.as_bytes());
            let uuid = format!("00000000-0000-4000-8000-{:012x}", hash & 0xffff_ffff_ffff);
            report.histories += state.write(|w| w.import_usb_history(&format!("{} (USB {:06x})", session.name, hash & 0x00ff_ffff), &uuid, &matched)).map_err(write_error)?;
        }
    }
    if settings {
        let destination = settings_stash(state.backup_dir());
        for name in ["MYSETTING.DAT", "MYSETTING2.DAT", "DJMMYSETTING.DAT"] {
            let source = export.join(name);
            if !source.exists() { continue; }
            let bytes = std::fs::read(within(root, &source.strip_prefix(root).map_err(err)?.to_string_lossy())?).map_err(err)?;
            validate_settings(name, &bytes)
                .map_err(|e| err(format!("Could not import {name}: {e}")))?;
            std::fs::create_dir_all(&destination).map_err(err)?;
            crate::durable::write(&destination.join(name), &bytes).map_err(err)?;
            report.settings += 1;
        }
    }
    Ok(report)
}

/// Drops the stick's tracks whose library id names no live `djmdContent`
/// row, and says how many went.
///
/// A stick keeps naming a track by `masterContentId` after the track has
/// left the library: removed from the collection, or the stick written from
/// another copy of the same library (the same `masterDbId`). Such a track is
/// treated as one from another library: its cues are not imported, and a
/// history that plays it stays on the stick with a warning. Trusting the id
/// failed the whole import part-way, with "Query returned no rows" for cues
/// and "USB history contains an unknown track" for history, and so every
/// sync that imports history first (#138).
fn retain_live(state: &AppState, tracks: &mut HashMap<u32, (String, String)>) -> AppResult<usize> {
    if tracks.is_empty() { return Ok(0); }
    let before = tracks.len();
    let ids: Vec<String> = tracks.values().map(|(id, _)| id.clone()).collect();
    let live: HashSet<String> = state.read_db(|db| {
        let mut q = db.connection().prepare("SELECT 1 FROM djmdContent WHERE ID=?1 AND rb_local_deleted=0")?;
        let mut live = HashSet::new();
        for id in ids {
            if q.exists([&id])? { live.insert(id); }
        }
        Ok(live)
    }).map_err(write_error)?;
    tracks.retain(|_, (id, _)| live.contains(id));
    Ok(before - tracks.len())
}

/// Whether every analysis file the last sync recorded for a track (`dir`
/// on the stick) still has the bytes it wrote. False when there is no record
/// to go by, or a file is missing or different.
fn untouched_since_sync(root: &Path, dir: &str, hashes: &std::collections::BTreeMap<String, u64>) -> AppResult<bool> {
    if dir.is_empty() || !hashes.contains_key("DAT") { return Ok(false); }
    for (extension, expected) in hashes {
        let relative = format!("{dir}/ANLZ0000.{extension}");
        let Ok(path) = within(root, &relative) else { return Ok(false) };
        match std::fs::read(path) {
            Ok(bytes) if rbl_export::manifest::hash(&bytes) == *expected => {}
            Ok(_) => return Ok(false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(err(e)),
        }
    }
    Ok(true)
}

/// What differs between the stick's cue `entries` and the library's cue
/// rows of `id`: the rows to remove and the entries to add, or `None` when
/// they agree.
///
/// Each row goes through the export's own mapping (an Active Loop goes out
/// as a memory cue, a negative time as 0, a loop sized in beats with its end
/// worked out) and is read back as the stick's entries are, so a stick
/// synced from this library agrees by construction. A row is kept whenever
/// an entry matches it, keeping what a stick cannot carry; a row the export
/// cannot write is never removed. Matched as a set: the order rows were
/// inserted in carries no meaning.
fn cue_change(state: &AppState, id: &str, entries: &[rbl_anlz::CueEntry]) -> AppResult<Option<(Vec<String>, Vec<rbl_anlz::CueEntry>)>> {
    let rows = state.read_db(|db| rbl_db::export_info::track_cues(db.connection(), id)).map_err(write_error)?;
    let mut library = Vec::with_capacity(rows.len());
    for (row, cue) in rows {
        let bytes = rbl_anlz::write::render(&[], &rbl_anlz::cues::sections(std::slice::from_ref(&cue), true));
        if let [entry] = rbl_anlz::parse(&bytes).map_err(err)?.cue_entries().as_slice() {
            library.push((row, stored(entry)));
        }
    }
    let mut add = Vec::new();
    for entry in entries {
        let wanted = stored(entry);
        match library.iter().position(|(_, cue)| *cue == wanted) {
            Some(at) => { library.swap_remove(at); }
            None => add.push(entry.clone()),
        }
    }
    let remove: Vec<String> = library.into_iter().map(|(row, _)| row).collect();
    Ok((!remove.is_empty() || !add.is_empty()).then_some((remove, add)))
}

/// What [`rbl_db::write::Writer::import_usb_cues`] stores of a cue: two
/// entries that agree here are the same row, whatever else a player wrote
/// (a colour's RGB, a plain cue's end, no comment or an empty one). An
/// Active Loop is a memory loop as the stick reads; a memory cue's colour
/// outside 0-7 is none.
fn stored(cue: &rbl_anlz::CueEntry) -> (u32, Option<u32>, u32, Option<i64>, u8, String) {
    let kind = match cue.library_kind() { 4 => 0, kind => kind };
    let end = (cue.kind == 2).then_some(cue.loop_time_ms);
    let colour = Some(cue.library_color()).filter(|c| (0..=7).contains(c));
    (cue.time_ms, end, kind, colour, cue.library_color_table_index(), cue.comment.clone().unwrap_or_default())
}

fn validate_settings(name: &str, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 108 || bytes.len() > 4096 { return Err(format!("Invalid {name}")); }
    let size = u32::from_le_bytes(bytes[100..104].try_into().map_err(|e: std::array::TryFromSliceError| e.to_string())?) as usize;
    if size + 108 != bytes.len() || bytes[0..4] != [96, 0, 0, 0] { return Err(format!("Invalid {name} length")); }
    let end = 104 + size;
    let mut crc = 0u16;
    for byte in &bytes[if name == "DJMMYSETTING.DAT" { 0 } else { 104 }..end] {
        crc ^= u16::from(*byte) << 8;
        for _ in 0..8 { crc = if crc & 0x8000 == 0 { crc << 1 } else { (crc << 1) ^ 0x1021 }; }
    }
    let stored = u16::from_le_bytes([bytes[end], bytes[end+1]]);
    if stored != crc { return Err(format!("Invalid {name} checksum")); }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn imports_only_cues_and_grid_preserving_local_path_and_waveform() {
        let dir = tempfile::tempdir().unwrap();
        let location = rbl_db::fixture::build(dir.path(), rbl_db::fixture::Shape::default()).unwrap();
        let db = rbl_db::Library::open(location.clone(), rbl_db::OpenMode::ReadOnly).unwrap();
        let (library, _) = rbl_index::load(&db).unwrap();
        let state = AppState::with_backups(dir.path().join("backups"));
        state.set_library(library, false, db.schema().db_version, 0, location.clone());
        let id = rbl_db::fixture::track_id(0);
        let source_path: String = db.connection().query_row("SELECT FolderPath FROM djmdContent WHERE ID=?1", [&id], |r| r.get(0)).unwrap();
        drop(db);
        let relative = state.write(|w| w.analysis_data_path_for(&id)).unwrap();
        state.write(|w| w.register_analysis(&id, &rbl_db::write::AnalysisRegistration { bpm_x100: 12000, key: None, analysis_data_path: &relative })).unwrap();
        let target = rbl_anlz::resolve(&location.share_root, &relative);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let mut original = rbl_anlz::write::AnlzBuilder::new();
        original.path("/original.mp3").waveform_preview(b"PWAV", &[1,2,3]).beat_grid(&[rbl_anlz::Beat { beat_number: 1, tempo_x100: 12000, time_ms: 0 }]).cue_lists(true);
        std::fs::write(&target, original.finish()).unwrap();
        let usb = dir.path().join("usb");
        let anlz = "PIONEER/USBANLZ/test";
        std::fs::create_dir_all(usb.join(anlz)).unwrap();
        let mut changed = rbl_anlz::write::AnlzBuilder::new();
        changed.path("/usb.mp3").beat_grid(&[rbl_anlz::Beat { beat_number: 1, tempo_x100: 12800, time_ms: 250 }]).cue_lists(true);
        std::fs::write(usb.join(anlz).join("ANLZ0000.DAT"), changed.finish()).unwrap();
        save_manifest(&usb, &id, source_path, anlz, &["DAT"]);
        let editor = crate::grid::GridEditor::at(state.backup_dir());
        let report = import(&state, &editor, &usb, true, false, false, false).unwrap();
        assert_eq!(report.tracks, 1);
        let result = rbl_anlz::Anlz::read(&target).unwrap();
        assert_eq!(result.path().as_deref(), Some("/original.mp3"));
        assert_eq!(result.waveform(b"PWAV").unwrap().1, &[1,2,3]);
        assert_eq!(result.beat_grid().unwrap()[0].time_ms, 250);
        assert_eq!(result.beat_grid().unwrap()[0].tempo_x100, 12800);
        // The same stick again carries nothing new: no file, row or analysis
        // counter is touched, so nothing reloads and the next sync has nothing
        // to copy back (#134).
        let stamp = |state: &AppState| state.read_db(|db| Ok(db.connection().query_row(
            "SELECT AnalysisUpdated, rb_local_usn FROM djmdContent WHERE ID=?1", [&id],
            |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<i64>>(1)?)))?)).unwrap();
        let before = (stamp(&state), std::fs::read(&target).unwrap());
        let again = import(&state, &editor, &usb, true, false, false, false).unwrap();
        assert_eq!((again.tracks, again.unchanged, again.skipped), (0, 1, 0));
        assert_eq!(again.changed, Vec::<String>::new());
        assert_eq!((stamp(&state), std::fs::read(&target).unwrap()), before);
        editor.set_locked(&id, true).unwrap();
        assert_eq!(import(&state, &editor, &usb, true, false, false, false).unwrap().skipped, 1);
        editor.set_locked(&id, false).unwrap();
        // A USB database can still name an analysis file that has been
        // removed. Preserve the other USB bytes and the local library, then
        // make the same attempt twice: the missing track must not abort sync.
        let usb_dat = usb.join(anlz).join("ANLZ0000.DAT");
        std::fs::remove_file(&usb_dat).unwrap();
        let marker = usb.join("unrelated.bin");
        std::fs::write(&marker, b"keep this USB file").unwrap();
        let before = (stamp(&state), std::fs::read(&target).unwrap(), std::fs::read(&marker).unwrap());
        for _ in 0..2 {
            let missing = import(&state, &editor, &usb, true, false, false, false).unwrap();
            assert_eq!((missing.tracks, missing.skipped), (0, 1));
            assert_eq!(missing.warnings.len(), 1);
            assert!(missing.warnings[0].contains("analysis file is missing"));
            assert_eq!((stamp(&state), std::fs::read(&target).unwrap(), std::fs::read(&marker).unwrap()), before);
        }
        let mut manifest = rbl_export::Manifest::load(&usb).unwrap();
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("ANLZ0000.DAT"), std::fs::read(&target).unwrap()).unwrap();
        manifest.tracks[0].anlz_dir = "../outside".into();
        manifest.save(&usb).unwrap();
        assert!(import(&state, &editor, &usb, true, false, false, false).is_err(), "an analysis path outside the USB is rejected");
        assert_eq!((stamp(&state), std::fs::read(&target).unwrap(), std::fs::read(&marker).unwrap()), before, "failed import leaves library and unrelated USB bytes intact");
        manifest.tracks[0].anlz_dir.clear();
        manifest.save(&usb).unwrap();
        // Identity remains available for history even without cue analysis.
        assert_eq!(import(&state, &editor, &usb, true, false, false, false).unwrap().skipped, 1);
    }

    /// A manifest naming the library's track `id` as the stick's track 1,
    /// with its analysis in `anlz`.
    fn save_manifest(usb: &Path, id: &str, source: String, anlz: &str, extensions: &[&str]) {
        rbl_export::Manifest { generation: None, db_id: 0, baseline: None, version: 1, written: String::new(), playlists: vec![], loose: vec![], tracks: vec![rbl_export::manifest::ManifestTrack { analysis_hashes: std::collections::BTreeMap::new(), analysis_extensions: extensions.iter().map(|e| (*e).into()).collect(), audio_hash: 0,
            export_id: 1, library_id: id.parse().unwrap(), source, audio: "audio.mp3".into(), anlz_dir: anlz.into(), size: 0, modified: 0, analysis: 0, artwork: String::new(), conversion: String::new(), conversion_source_hash: 0, in_place: false, preserved: Some(false), copy_stamp: None,
        }] }.save(usb).unwrap();
    }

    /// A cue as the master database holds it (`Kind` 0 memory, 1-3 A-C,
    /// 5-17 D-P), for the stick's analysis files.
    fn stick_cue(kind: u8, time_ms: u32, loop_end: Option<u32>, color_code: u8, comment: &str) -> rbl_anlz::cues::ExportCue {
        rbl_anlz::cues::ExportCue { kind, time_ms, loop_time_ms: loop_end, color_code, comment: comment.into(), ..Default::default() }
    }

    /// Writes a stick's `.DAT` and `.EXT` the way an export lays them out:
    /// memory cues and A-C in `PCOB`, D-P and the full lists in `PCO2`, over
    /// one fixed grid.
    fn write_stick(dir: &Path, cues: &[rbl_anlz::cues::ExportCue]) {
        write_stick_with_grid(dir, &[rbl_anlz::Beat { beat_number: 1, tempo_x100: 12800, time_ms: 250 }], cues);
    }

    fn write_stick_with_grid(dir: &Path, grid: &[rbl_anlz::Beat], cues: &[rbl_anlz::cues::ExportCue]) {
        let mut dat = rbl_anlz::write::AnlzBuilder::new();
        dat.path("/usb.mp3").beat_grid(grid);
        for section in rbl_anlz::cues::sections(cues, false) { dat.copy_section(&section); }
        std::fs::write(dir.join("ANLZ0000.DAT"), dat.finish()).unwrap();
        let mut ext = rbl_anlz::write::AnlzBuilder::new();
        ext.path("/usb.mp3");
        for section in rbl_anlz::cues::sections(cues, true) { ext.copy_section(&section); }
        std::fs::write(dir.join("ANLZ0000.EXT"), ext.finish()).unwrap();
    }

    /// The "unchanged" check on a track with real cues: every mapping from a
    /// stick entry to a `djmdCue` row (slot E and later shifted by one, a
    /// cue's missing end, the colour index, an empty comment) has to agree,
    /// or every real track would be rewritten again on each import (#134);
    /// and a stick or library that differs only in its cues must still be
    /// written.
    #[test]
    fn unchanged_check_compares_real_cues_both_ways() {
        let dir = tempfile::tempdir().unwrap();
        let location = rbl_db::fixture::build(dir.path(), rbl_db::fixture::Shape::default()).unwrap();
        let db = rbl_db::Library::open(location.clone(), rbl_db::OpenMode::ReadOnly).unwrap();
        let (library, _) = rbl_index::load(&db).unwrap();
        let state = AppState::with_backups(dir.path().join("backups"));
        state.set_library(library, false, db.schema().db_version, 0, location.clone());
        let id = rbl_db::fixture::track_id(0);
        let source_path: String = db.connection().query_row("SELECT FolderPath FROM djmdContent WHERE ID=?1", [&id], |r| r.get(0)).unwrap();
        drop(db);
        let relative = state.write(|w| w.analysis_data_path_for(&id)).unwrap();
        state.write(|w| w.register_analysis(&id, &rbl_db::write::AnalysisRegistration { bpm_x100: 12800, key: None, analysis_data_path: &relative })).unwrap();
        let target = rbl_anlz::resolve(&location.share_root, &relative);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let mut dat = rbl_anlz::write::AnlzBuilder::new();
        dat.path("/original.mp3").waveform_preview(b"PWAV", &[1, 2, 3]).beat_grid(&[rbl_anlz::Beat { beat_number: 1, tempo_x100: 12800, time_ms: 250 }]).cue_lists(false);
        std::fs::write(&target, dat.finish()).unwrap();
        let mut ext = rbl_anlz::write::AnlzBuilder::new();
        ext.path("/original.mp3").waveform_preview(b"PWV3", &[4, 5, 6]).cue_lists(true);
        std::fs::write(target.with_extension("EXT"), ext.finish()).unwrap();

        let usb = dir.path().join("usb");
        let anlz = "PIONEER/USBANLZ/test";
        std::fs::create_dir_all(usb.join(anlz)).unwrap();
        let mut cues = vec![
            stick_cue(0, 1000, None, 0, ""),               // a memory cue
            stick_cue(1, 2000, None, 22, "Drop"),          // hot cue A, coloured, with a comment
            stick_cue(6, 3000, None, 1, ""),               // hot cue E: Kind 6, slot 5
            stick_cue(0, 4000, Some(8000), 0, ""),         // a memory loop
        ];
        write_stick(&usb.join(anlz), &cues);
        save_manifest(&usb, &id, source_path, anlz, &["DAT", "EXT"]);
        let editor = crate::grid::GridEditor::at(state.backup_dir());
        let rows = |state: &AppState| state.read_db(|db| {
            let mut q = db.connection().prepare("SELECT InMsec, OutMsec, Kind, ColorTableIndex, Comment FROM djmdCue WHERE ContentID=?1 AND rb_local_deleted=0 ORDER BY InMsec")?;
            let rows = q.query_map([&id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, Option<String>>(4)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        }).unwrap();
        let snapshot = |state: &AppState| (
            state.read_db(|db| Ok(db.connection().query_row(
                "SELECT AnalysisUpdated, rb_local_usn FROM djmdContent WHERE ID=?1", [&id],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<i64>>(1)?)))?)).unwrap(),
            std::fs::read(&target).unwrap(),
            std::fs::read(target.with_extension("EXT")).unwrap(),
            rows(state),
        );
        let import_cues = || import(&state, &editor, &usb, true, false, false, false).unwrap();
        // Imports once, then asserts the same stick is a no-op that touches
        // no file, row or counter.
        let import_then_unchanged = |why: &str| {
            let first = import_cues();
            assert_eq!((first.tracks, first.unchanged, first.skipped), (1, 0, 0), "{why}: the change is written");
            let before = snapshot(&state);
            let again = import_cues();
            assert_eq!((again.tracks, again.unchanged, again.skipped), (0, 1, 0), "{why}: the same stick again is unchanged");
            assert_eq!(again.changed, Vec::<String>::new());
            assert_eq!(snapshot(&state), before, "{why}: nothing is touched");
        };

        // (a) and (b): the first import writes the cues, the second is a no-op.
        import_then_unchanged("first import");
        assert_eq!(rows(&state), vec![
            (1000, None, 0, 0, Some(String::new())),
            (2000, None, 1, 22, Some("Drop".into())),
            (3000, None, 6, 1, Some(String::new())),
            (4000, Some(8000), 0, 0, Some(String::new())),
        ]);
        let written = rbl_anlz::Anlz::read(&target).unwrap();
        assert_eq!(written.waveform(b"PWAV").unwrap().1, &[1, 2, 3]);

        // (c): one cue's time, colour or comment changes on the stick, the
        // grid does not; each is written, and then settles.
        cues[2].time_ms = 3500;
        write_stick(&usb.join(anlz), &cues);
        import_then_unchanged("hot cue E moved");
        cues[1].color_code = 46;
        write_stick(&usb.join(anlz), &cues);
        import_then_unchanged("hot cue A recoloured");
        cues[1].comment = "Break".into();
        write_stick(&usb.join(anlz), &cues);
        import_then_unchanged("hot cue A renamed");
        // A memory cue's colour row is stored one down in `Color`, as
        // rekordbox reads it back (#617): row 3 is Orange, 2.
        let memory_colour = |state: &AppState| state.read_db(|db| Ok(db.connection().query_row(
            "SELECT Color FROM djmdCue WHERE ContentID=?1 AND rb_local_deleted=0 AND InMsec=1000", [&id], |r| r.get::<_, i64>(0))?)).unwrap();
        assert_eq!(memory_colour(&state), 255, "no colour row, no colour");
        cues[0].color_id = 3;
        write_stick(&usb.join(anlz), &cues);
        import_then_unchanged("memory cue colour row changed");
        assert_eq!(memory_colour(&state), 2, "colour row 3 is Orange");
        // The library's colour alone differing is a change too: the stick's
        // is written back.
        let memory: String = state.read_db(|db| Ok(db.connection().query_row(
            "SELECT ID FROM djmdCue WHERE ContentID=?1 AND rb_local_deleted=0 AND InMsec=1000", [&id], |r| r.get(0))?)).unwrap();
        state.write(|w| w.set_cue_colour(&memory, Some(6))).unwrap();
        import_then_unchanged("memory cue recoloured in the library");
        assert_eq!(memory_colour(&state), 2);
        assert!(rows(&state).contains(&(2000, None, 1, 46, Some("Break".into()))));
        assert!(rows(&state).contains(&(3500, None, 6, 1, Some(String::new()))));

        // A row rekordbox wrote keeps a cue's end as -1 and may leave its
        // comment NULL: that is the same cue, not a change.
        let writable = rbl_db::Library::open(location.clone(), rbl_db::OpenMode::ReadWrite).unwrap();
        assert_eq!(writable.connection().execute("UPDATE djmdCue SET OutMsec=-1 WHERE ContentID=?1 AND rb_local_deleted=0 AND OutMsec IS NULL", [&id]).unwrap(), 3);
        assert_eq!(writable.connection().execute("UPDATE djmdCue SET Comment=NULL WHERE ContentID=?1 AND rb_local_deleted=0 AND Comment=''", [&id]).unwrap(), 3);
        drop(writable);
        let again = import_cues();
        assert_eq!((again.tracks, again.unchanged), (0, 1), "rekordbox's -1 end and NULL comment match the stick");

        // (d): only the library's cue row changes, the analysis files are
        // identical; the stick's cue is written back.
        let memory: String = state.read_db(|db| Ok(db.connection().query_row(
            "SELECT ID FROM djmdCue WHERE ContentID=?1 AND rb_local_deleted=0 AND InMsec=1000", [&id], |r| r.get(0))?)).unwrap();
        state.write(|w| w.move_cue(&memory, 1200)).unwrap();
        let files = (std::fs::read(&target).unwrap(), std::fs::read(target.with_extension("EXT")).unwrap());
        import_then_unchanged("library cue moved");
        assert!(rows(&state).contains(&(1000, None, 0, 0, Some(String::new()))));
        assert_eq!((std::fs::read(&target).unwrap(), std::fs::read(target.with_extension("EXT")).unwrap()), files);
    }

    /// The import of 2026-12-06: a stick synced from this library, imported
    /// back. The library keeps its analysis files' cue lists empty (cues are
    /// rows) and has a filled extended grid; the stick's cue lists carry the
    /// cues; grids vary in tempo, and the track's BPM is not its first
    /// beat's. Nothing that matches the library may be written: no row, no
    /// file, no BPM. A real change writes only what changed.
    #[test]
    fn a_stick_synced_from_this_library_changes_nothing_and_changes_write_only_themselves() {
        let dir = tempfile::tempdir().unwrap();
        let location = rbl_db::fixture::build(dir.path(), rbl_db::fixture::Shape::default()).unwrap();
        let db = rbl_db::Library::open(location.clone(), rbl_db::OpenMode::ReadOnly).unwrap();
        let (library, _) = rbl_index::load(&db).unwrap();
        let state = AppState::with_backups(dir.path().join("backups"));
        state.set_library(library, false, db.schema().db_version, 0, location.clone());
        let id = rbl_db::fixture::track_id(0);
        let source_path: String = db.connection().query_row("SELECT FolderPath FROM djmdContent WHERE ID=?1", [&id], |r| r.get(0)).unwrap();
        drop(db);
        let relative = state.write(|w| w.analysis_data_path_for(&id)).unwrap();
        state.write(|w| w.register_analysis(&id, &rbl_db::write::AnalysisRegistration { bpm_x100: 12000, key: None, analysis_data_path: &relative })).unwrap();
        let target = rbl_anlz::resolve(&location.share_root, &relative);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let beat = |n: u16, tempo_x100: u16, time_ms: u32| rbl_anlz::Beat { beat_number: n, tempo_x100, time_ms };
        let variable = [beat(1, 12100, 250), beat(2, 12200, 740)];
        let mut dat = rbl_anlz::write::AnlzBuilder::new();
        dat.path("/original.mp3").waveform_preview(b"PWAV", &[1, 2, 3]).beat_grid(&variable).cue_lists(false);
        std::fs::write(&target, dat.finish()).unwrap();
        let pqt2 = rbl_anlz::write::extended_grid_empty_section();
        let mut ext = rbl_anlz::write::AnlzBuilder::new();
        ext.path("/original.mp3").raw(pqt2.tag, pqt2.header.clone(), vec![7; 32]).waveform_preview(b"PWV3", &[4, 5, 6]).cue_lists(true);
        std::fs::write(target.with_extension("EXT"), ext.finish()).unwrap();

        let usb = dir.path().join("usb");
        let anlz = "PIONEER/USBANLZ/test";
        std::fs::create_dir_all(usb.join(anlz)).unwrap();
        let stick = |grid: &[rbl_anlz::Beat], cues: &[rbl_anlz::cues::ExportCue]| write_stick_with_grid(&usb.join(anlz), grid, cues);
        save_manifest(&usb, &id, source_path, anlz, &["DAT", "EXT"]);
        let editor = crate::grid::GridEditor::at(state.backup_dir());
        let row = |state: &AppState| state.read_db(|db| Ok(db.connection().query_row(
            "SELECT BPM, CAST(COALESCE(AnalysisUpdated,'0') AS INTEGER), rb_local_usn FROM djmdContent WHERE ID=?1", [&id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, Option<i64>>(2)?)))?)).unwrap();
        let cue_rows = |state: &AppState, deleted: bool| state.read_db(|db| Ok(db.connection().query_row(
            "SELECT COUNT(*) FROM djmdCue WHERE ContentID=?1 AND (rb_local_deleted<>0)=?2", rusqlite::params![&id, deleted], |r| r.get::<_, i64>(0))?)).unwrap();
        let files = || (std::fs::read(&target).unwrap(), std::fs::read(target.with_extension("EXT")).unwrap());
        let import_cues = || import(&state, &editor, &usb, true, false, false, false).unwrap();

        // (a) The grid the library has, no cues on either side: unchanged,
        // though the first beat (121.00) is not the BPM (120.00).
        stick(&variable, &[]);
        let before = (row(&state), files());
        let report = import_cues();
        assert_eq!((report.tracks, report.unchanged), (0, 1), "a stick that matches is no change");
        assert_eq!((row(&state), files()), before, "no row, BPM or file is touched");

        // (b) The stick's cues differ, the grid does not: the cue rows are
        // written, and nothing else. The analysis files keep their empty cue
        // lists and their extended grid; BPM and AnalysisUpdated stay.
        let cues = [stick_cue(0, 1000, None, 0, ""), stick_cue(1, 2000, None, 22, "Drop")];
        stick(&variable, &cues);
        let (bpm, analysed, _) = row(&state);
        let report = import_cues();
        assert_eq!((report.tracks, report.unchanged), (1, 0));
        assert_eq!(cue_rows(&state, false), 2);
        assert_eq!(files(), before.1, "the analysis files are untouched");
        let (bpm_now, analysed_now, _) = row(&state);
        assert_eq!((bpm_now, analysed_now), (bpm, analysed), "BPM and AnalysisUpdated stay");
        let settled = (row(&state), files(), cue_rows(&state, true));
        let report = import_cues();
        assert_eq!((report.tracks, report.unchanged), (0, 1), "the same stick again is unchanged");
        assert_eq!((row(&state), files(), cue_rows(&state, true)), settled, "and the cue rows are not rewritten");

        // (c) The stick's grid changed, still variable: the library's grid is
        // replaced where it was, the extended grid emptied with it, the cue
        // rows left, and the BPM kept: a variable grid's first beat is not it.
        let moved = [beat(1, 12100, 300), beat(2, 12300, 790)];
        stick(&moved, &cues);
        let tags = |bytes: &[u8]| rbl_anlz::parse(bytes).unwrap().sections.iter().map(|s| s.tag).collect::<Vec<_>>();
        let report = import_cues();
        assert_eq!(report.tracks, 1);
        let (dat_after, ext_after) = files();
        assert_eq!(tags(&dat_after), tags(&before.1.0), "the DAT keeps its section order");
        let written = rbl_anlz::parse(&dat_after).unwrap();
        assert_eq!(written.beat_grid().unwrap()[0].time_ms, 300);
        assert_eq!(written.waveform(b"PWAV").unwrap().1, &[1, 2, 3]);
        let ext_now = rbl_anlz::parse(&ext_after).unwrap();
        assert!(ext_now.section(b"PQT2").unwrap().payload.is_empty(), "the extended grid follows the grid");
        assert!(ext_now.sections.iter().filter(|s| s.is_cue_list()).all(|s| s.payload.is_empty()), "the library's cue lists stay empty");
        assert_eq!(row(&state).0, bpm, "a variable grid keeps the track's BPM");
        assert_eq!(row(&state).1, analysed + 1, "AnalysisUpdated counts the new grid");
        assert_eq!(cue_rows(&state, true), settled.2, "the cue rows are not rewritten");
        let report = import_cues();
        assert_eq!((report.tracks, report.unchanged), (0, 1));

        // (d) A grid of one tempo is the track's BPM.
        stick(&[beat(1, 12500, 300), beat(2, 12500, 780)], &cues);
        assert_eq!(import_cues().tracks, 1);
        assert_eq!(row(&state).0, 12500);
    }

    /// Cue rows a stick cannot carry as they are: an Active Loop (Kind 4), a
    /// loop sized in beats with no end of its own, a cue before the track's
    /// start (#781). A stick synced from them reads back differently, yet is
    /// no change; a cue edited on a player changes that cue alone, and the
    /// rows around it keep what the stick could not carry. A stick whose
    /// analysis files are still the bytes the last sync wrote brings nothing
    /// back, even when the library has been edited since.
    #[test]
    fn rows_a_stick_cannot_carry_survive_and_a_stick_untouched_since_sync_brings_nothing_back() {
        let dir = tempfile::tempdir().unwrap();
        let location = rbl_db::fixture::build(dir.path(), rbl_db::fixture::Shape::default()).unwrap();
        let db = rbl_db::Library::open(location.clone(), rbl_db::OpenMode::ReadOnly).unwrap();
        let (library, _) = rbl_index::load(&db).unwrap();
        let state = AppState::with_backups(dir.path().join("backups"));
        state.set_library(library, false, db.schema().db_version, 0, location.clone());
        let id = rbl_db::fixture::track_id(0);
        let source_path: String = db.connection().query_row("SELECT FolderPath FROM djmdContent WHERE ID=?1", [&id], |r| r.get(0)).unwrap();
        drop(db);
        let relative = state.write(|w| w.analysis_data_path_for(&id)).unwrap();
        state.write(|w| w.register_analysis(&id, &rbl_db::write::AnalysisRegistration { bpm_x100: 12800, key: None, analysis_data_path: &relative })).unwrap();
        let target = rbl_anlz::resolve(&location.share_root, &relative);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let mut dat = rbl_anlz::write::AnlzBuilder::new();
        dat.path("/original.mp3").beat_grid(&[rbl_anlz::Beat { beat_number: 1, tempo_x100: 12800, time_ms: 250 }]).cue_lists(false);
        std::fs::write(&target, dat.finish()).unwrap();
        let mut ext = rbl_anlz::write::AnlzBuilder::new();
        ext.path("/original.mp3").cue_lists(true);
        std::fs::write(target.with_extension("EXT"), ext.finish()).unwrap();

        // The library's rows, as rekordbox leaves them.
        let active = state.write(|w| w.add_cue(&id, 0, 4000)).unwrap();
        let hot = state.write(|w| w.add_cue(&id, 1, 2000)).unwrap();
        let early = state.write(|w| w.add_cue(&id, 0, 500)).unwrap();
        let writable = rbl_db::Library::open(location.clone(), rbl_db::OpenMode::ReadWrite).unwrap();
        writable.connection().execute("UPDATE djmdCue SET Kind=4, OutMsec=-1, BeatLoopSize=1048577, ActiveLoop=1 WHERE ID=?1", [&active]).unwrap();
        writable.connection().execute("UPDATE djmdCue SET InMsec=-121 WHERE ID=?1", [&early]).unwrap();
        drop(writable);
        let rows = |state: &AppState| state.read_db(|db| {
            let mut q = db.connection().prepare("SELECT ID, Kind, InMsec, OutMsec, BeatLoopSize, ActiveLoop, rb_local_deleted FROM djmdCue WHERE ContentID=?1 ORDER BY ID")?;
            let rows = q.query_map([&id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, Option<i64>>(3)?, r.get::<_, Option<i64>>(4)?, r.get::<_, Option<i64>>(5)?, r.get::<_, i64>(6)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        }).unwrap();

        // The stick a sync writes from those rows.
        let usb = dir.path().join("usb");
        let anlz = "PIONEER/USBANLZ/test";
        std::fs::create_dir_all(usb.join(anlz)).unwrap();
        let exported = |state: &AppState| state.read_db(|db| rbl_db::export_info::track_cues(db.connection(), &id)).unwrap()
            .into_iter().map(|(_, cue)| cue).collect::<Vec<_>>();
        let mut cues = exported(&state);
        assert_eq!(cues.len(), 3);
        write_stick(&usb.join(anlz), &cues);
        save_manifest(&usb, &id, source_path, anlz, &["DAT", "EXT"]);
        let editor = crate::grid::GridEditor::at(state.backup_dir());
        let import_cues = || import(&state, &editor, &usb, true, false, false, false).unwrap();

        let before = rows(&state);
        let report = import_cues();
        assert_eq!((report.tracks, report.unchanged), (0, 1), "a synced stick is no change, Active Loop and all");
        assert_eq!(rows(&state), before, "no cue row is touched");

        // Hot cue A moved on a player: that row alone is replaced.
        let at = cues.iter().position(|c| c.kind == 1).unwrap();
        cues[at].time_ms = 2500;
        write_stick(&usb.join(anlz), &cues);
        assert_eq!(import_cues().tracks, 1);
        let after = rows(&state);
        let live = |id: &str| after.iter().find(|r| r.0 == id).unwrap().clone();
        assert_eq!(live(&active), before.iter().find(|r| r.0 == active).unwrap().clone(), "the Active Loop keeps Kind 4 and its beat-loop size");
        assert_eq!(live(&early), before.iter().find(|r| r.0 == early).unwrap().clone(), "the cue before the start keeps its time");
        assert_eq!(live(&hot).6, 1, "the moved cue's old row is removed");
        assert!(after.iter().any(|r| r.1 == 1 && r.2 == 2500 && r.6 == 0), "and the stick's cue added");
        assert_eq!(after.iter().filter(|r| r.6 == 0).count(), 3);
        assert_eq!(import_cues().unchanged, 1, "and then it settles");

        // The last sync's record says the stick's files are its own bytes:
        // a cue moved in the library since is not undone.
        let mut manifest = rbl_export::Manifest::load(&usb).unwrap();
        for extension in ["DAT", "EXT"] {
            let bytes = std::fs::read(usb.join(anlz).join(format!("ANLZ0000.{extension}"))).unwrap();
            manifest.tracks[0].analysis_hashes.insert(extension.into(), rbl_export::manifest::hash(&bytes));
        }
        manifest.save(&usb).unwrap();
        state.write(|w| w.move_cue(&early, 900)).unwrap();
        let edited = rows(&state);
        assert_eq!(import_cues().unchanged, 1, "a stick untouched since sync brings nothing back");
        assert_eq!(rows(&state), edited, "the library's edit stays");
        // Edited on a player after the sync: imported again.
        cues[at].time_ms = 3000;
        write_stick(&usb.join(anlz), &cues);
        assert_eq!(import_cues().tracks, 1);
    }

    /// A cue is matched on what the library stores of it, so a player that
    /// writes a field the library keeps nothing of differently does not make
    /// an untouched cue look changed, and with it lose its row.
    #[test]
    fn a_cue_is_matched_on_what_the_library_stores() {
        let cue = rbl_anlz::CueEntry { active_loop: false, hot_cue: 1, kind: 1, time_ms: 1000, loop_time_ms: u32::MAX, color_id: 0, comment: Some(String::new()), color_code: Some(22), rgb: Some([1, 2, 3]) };
        let player = rbl_anlz::CueEntry { loop_time_ms: 0, comment: None, rgb: None, ..cue.clone() };
        assert_eq!(stored(&player), stored(&cue));
        let memory_loop = rbl_anlz::CueEntry { hot_cue: 0, kind: 2, loop_time_ms: 5000, color_code: Some(0), ..cue.clone() };
        assert_eq!(stored(&rbl_anlz::CueEntry { active_loop: true, ..memory_loop.clone() }), stored(&memory_loop), "an Active Loop is a memory loop");
        assert_ne!(stored(&rbl_anlz::CueEntry { loop_time_ms: 6000, ..memory_loop.clone() }), stored(&memory_loop), "a loop's end is stored");
        assert_ne!(stored(&rbl_anlz::CueEntry { time_ms: 1001, ..cue.clone() }), stored(&cue));
        assert_ne!(stored(&rbl_anlz::CueEntry { color_code: Some(23), ..cue.clone() }), stored(&cue));
        assert_ne!(stored(&rbl_anlz::CueEntry { comment: Some("Drop".into()), ..cue.clone() }), stored(&cue));
    }

    /// A stick rekordbox wrote to an HFS+ drive (`.PIONEER`, `OneLibrary`
    /// identity only) still names tracks the library no longer has: one
    /// whose id is gone, one removed (`rb_local_deleted`). Both used to fail
    /// the whole import (#138); now they are skipped and the rest comes in.
    #[test]
    fn tracks_the_library_no_longer_has_are_skipped_not_fatal() {
        let dir = tempfile::tempdir().unwrap();
        let location = rbl_db::fixture::build(dir.path(), rbl_db::fixture::Shape::default()).unwrap();
        let db = rbl_db::Library::open(location.clone(), rbl_db::OpenMode::ReadOnly).unwrap();
        let (library, _) = rbl_index::load(&db).unwrap();
        let db_id = rbl_db::export_info::db_id(db.connection()).unwrap();
        let state = AppState::with_backups(dir.path().join("backups"));
        state.set_library(library, false, db.schema().db_version, 0, location.clone());
        drop(db);
        let live = rbl_db::fixture::track_id(0);
        let removed = rbl_db::fixture::track_id(1);
        let relative = state.write(|w| w.analysis_data_path_for(&live)).unwrap();
        state.write(|w| w.register_analysis(&live, &rbl_db::write::AnalysisRegistration { bpm_x100: 12800, key: None, analysis_data_path: &relative })).unwrap();
        let target = rbl_anlz::resolve(&location.share_root, &relative);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let mut original = rbl_anlz::write::AnlzBuilder::new();
        original.path("/original.mp3").beat_grid(&[rbl_anlz::Beat { beat_number: 1, tempo_x100: 12800, time_ms: 250 }]).cue_lists(true);
        std::fs::write(&target, original.finish()).unwrap();
        let writable = rbl_db::Library::open(location, rbl_db::OpenMode::ReadWrite).unwrap();
        assert_eq!(writable.connection().execute("UPDATE djmdContent SET rb_local_deleted=1 WHERE ID=?1", [&removed]).unwrap(), 1);
        drop(writable);

        let usb = dir.path().join("usb");
        let one = usb.join(".PIONEER/rekordbox/exportLibrary.db");
        std::fs::create_dir_all(one.parent().unwrap()).unwrap();
        let mut builder = rbl_onelibrary::build::Builder::create(&one).unwrap();
        // Stick id 1 is in the library; 2 never was (or was deleted for
        // good); 3 is in it but removed.
        for (content_id, master) in [(1, live.as_str()), (2, "99999"), (3, removed.as_str())] {
            let analysis = format!("/.PIONEER/USBANLZ/P000/{content_id:08X}/ANLZ0000.DAT");
            std::fs::create_dir_all(usb.join(analysis.trim_start_matches('/')).parent().unwrap()).unwrap();
            write_stick(usb.join(analysis.trim_start_matches('/')).parent().unwrap(), &[stick_cue(1, 2000, None, 22, "")]);
            builder.add_track(&rbl_onelibrary::build::Track {
                content_id, master_db_id: i64::try_from(db_id).unwrap(), master_content_id: master.parse().unwrap(),
                title: format!("Track {content_id}"), path: format!("/Contents/{content_id}.mp3"), analysis_path: analysis,
                ..Default::default()
            }).unwrap();
        }
        builder.add_history(1, "Only ours", 0, 1, false).unwrap();
        builder.add_history_track(1, 1, 1).unwrap();
        builder.add_history(2, "With a gone track", 0, 2, false).unwrap();
        for (seq, content) in [1, 2, 3].into_iter().enumerate() {
            builder.add_history_track(2, content, i64::try_from(seq + 1).unwrap()).unwrap();
        }
        builder.finish("Playlist 1 HFS+", "2026-10-09", 0).unwrap();

        let editor = crate::grid::GridEditor::at(state.backup_dir());
        let cues = import(&state, &editor, &usb, true, false, false, false).unwrap();
        assert_eq!((cues.tracks, cues.skipped), (1, 2), "the live track's cues come in; the other two are skipped");
        let local_before = std::fs::read(&target).unwrap();
        let usb_db_before = std::fs::read(&one).unwrap();
        std::fs::remove_file(usb.join(".PIONEER/USBANLZ/P000/00000001/ANLZ0000.DAT")).unwrap();
        let missing = import(&state, &editor, &usb, true, false, false, false).unwrap();
        assert_eq!((missing.tracks, missing.skipped), (0, 3));
        assert_eq!(missing.warnings.len(), 1);
        assert!(missing.warnings[0].contains("analysis file is missing"));
        assert_eq!(std::fs::read(&target).unwrap(), local_before);
        assert_eq!(std::fs::read(&one).unwrap(), usb_db_before);
        let history = import(&state, &editor, &usb, false, true, false, false).unwrap();
        assert_eq!(history.histories, 1, "the session of library tracks comes in");
        assert_eq!(history.skipped, 2);
        assert_eq!(history.warnings, vec!["History 'With a gone track' contains tracks that could not be matched to this library; it was left on the USB.".to_owned()]);
        let imported: Vec<String> = state.read_db(|db| {
            let mut q = db.connection().prepare("SELECT s.ContentID FROM djmdSongHistory s JOIN djmdHistory h ON h.ID=s.HistoryID WHERE h.Name LIKE 'Only ours (USB %' AND s.rb_local_deleted=0")?;
            let rows = q.query_map([], |r| r.get(0))?.collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        }).unwrap();
        assert_eq!(imported, vec![live]);
    }

    /// A library and a stick rekordbox wrote from it: every fixture track on
    /// the stick, with cues, under `OneLibrary` identity.
    fn library_and_stick(dir: &Path) -> (AppState, rbl_db::LibraryLocation, std::path::PathBuf, usize) {
        let location = rbl_db::fixture::build(dir, rbl_db::fixture::Shape::default()).unwrap();
        let db = rbl_db::Library::open(location.clone(), rbl_db::OpenMode::ReadOnly).unwrap();
        let (library, _) = rbl_index::load(&db).unwrap();
        let db_id = rbl_db::export_info::db_id(db.connection()).unwrap();
        let tracks = library.len();
        let state = AppState::with_backups(dir.join("backups"));
        state.set_library(library, false, db.schema().db_version, 0, location.clone());
        drop(db);
        let usb = dir.join("usb");
        let one = usb.join("PIONEER/rekordbox/exportLibrary.db");
        std::fs::create_dir_all(one.parent().unwrap()).unwrap();
        let mut builder = rbl_onelibrary::build::Builder::create(&one).unwrap();
        for index in 0..tracks {
            let content_id = i64::try_from(index + 1).unwrap();
            let analysis = format!("/PIONEER/USBANLZ/P000/{content_id:08X}/ANLZ0000.DAT");
            let folder = usb.join(analysis.trim_start_matches('/')).parent().unwrap().to_path_buf();
            std::fs::create_dir_all(&folder).unwrap();
            write_stick(&folder, &[stick_cue(1, 2000, None, 22, "")]);
            builder.add_track(&rbl_onelibrary::build::Track {
                content_id, master_db_id: i64::try_from(db_id).unwrap(),
                master_content_id: rbl_db::fixture::track_id(index).parse().unwrap(),
                title: format!("Track {content_id}"), path: format!("/Contents/{content_id}.mp3"), analysis_path: analysis,
                ..Default::default()
            }).unwrap();
        }
        builder.finish("Playlist 1 HFS+", "2026-10-09", 0).unwrap();
        (state, location, usb, tracks)
    }

    #[test]
    fn a_missing_usb_analysis_file_does_not_block_other_cue_imports() {
        let dir = tempfile::tempdir().unwrap();
        let (state, location, usb, tracks) = library_and_stick(dir.path());
        let mut local = Vec::new();
        for index in 0..2 {
            let id = rbl_db::fixture::track_id(index);
            let relative = state.write(|w| w.analysis_data_path_for(&id)).unwrap();
            state.write(|w| w.register_analysis(&id, &rbl_db::write::AnalysisRegistration {
                bpm_x100: 12000, key: None, analysis_data_path: &relative,
            })).unwrap();
            let target = rbl_anlz::resolve(&location.share_root, &relative);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            let mut original = rbl_anlz::write::AnlzBuilder::new();
            original.path("/original.mp3").beat_grid(&[rbl_anlz::Beat { beat_number: 1, tempo_x100: 12000, time_ms: 0 }]).cue_lists(true);
            std::fs::write(&target, original.finish()).unwrap();
            local.push(target);
        }
        let missing = usb.join("PIONEER/USBANLZ/P000/00000001/ANLZ0000.DAT");
        std::fs::remove_file(&missing).unwrap();
        let before_missing = std::fs::read(&local[0]).unwrap();
        let usb_db = usb.join("PIONEER/rekordbox/exportLibrary.db");
        let before_usb_db = std::fs::read(&usb_db).unwrap();
        let editor = crate::grid::GridEditor::at(state.backup_dir());
        let report = import(&state, &editor, &usb, true, false, false, false).unwrap();
        assert_eq!((report.tracks, report.skipped), (1, tracks - 1));
        assert_eq!(report.warnings.len(), 1);
        assert!(report.warnings[0].contains("analysis file is missing"));
        assert_eq!(std::fs::read(&local[0]).unwrap(), before_missing);
        assert_eq!(rbl_anlz::Anlz::read(&local[1]).unwrap().beat_grid().unwrap()[0].time_ms, 250);
        assert_eq!(std::fs::read(&usb_db).unwrap(), before_usb_db);
        let repeat = import(&state, &editor, &usb, true, false, false, false).unwrap();
        assert_eq!((repeat.tracks, repeat.unchanged, repeat.skipped), (0, 1, tracks - 1));
    }

    /// Importing cues reads two things from the library for each track on
    /// the stick, its analysis lock and its analysis path. Each used to open
    /// the library again, deriving its key every time (about 155 ms), so a
    /// stick of 20,000 tracks held the library's edit gate, and with it
    /// every analysis and every sync's preparation, for well over an hour
    /// (#284). Measured against one open on this machine, the whole import
    /// of the stick must cost a fraction of an open per track.
    #[test]
    fn importing_cues_does_not_reopen_the_library_for_every_track() {
        let dir = tempfile::tempdir().unwrap();
        let (state, location, usb, tracks) = library_and_stick(dir.path());
        assert!(tracks >= 40);
        let editor = crate::grid::GridEditor::at(state.backup_dir());
        // Warm the shared handle and the writer, as an app that has loaded
        // the library has.
        import(&state, &editor, &usb, true, false, false, false).unwrap();
        let started = std::time::Instant::now();
        for _ in 0..3 {
            drop(rbl_db::Library::open(location.clone(), rbl_db::OpenMode::ReadOnly).unwrap());
        }
        let one_open = started.elapsed() / 3;
        let started = std::time::Instant::now();
        let report = import(&state, &editor, &usb, true, false, false, false).unwrap();
        let elapsed = started.elapsed();
        // No local analysis files: each track is looked up, then skipped.
        assert_eq!((report.tracks, report.skipped), (0, tracks));
        assert!(
            elapsed < one_open * u32::try_from(tracks / 4).unwrap(),
            "{tracks} tracks took {elapsed:?}; one open of the library takes {one_open:?}",
        );
    }

    /// An import that has to wait for the stick, while an export holds it,
    /// waits without the library's edit gate or analysis lock, so analysis
    /// and the next sync's preparation go on (#284).
    #[test]
    fn an_import_waiting_for_the_stick_holds_no_library_lock() {
        let dir = tempfile::tempdir().unwrap();
        let (state, _location, usb, _tracks) = library_and_stick(dir.path());
        let state = std::sync::Arc::new(state);
        let editor = std::sync::Arc::new(crate::grid::GridEditor::at(state.backup_dir()));
        // What an export holds for its whole run: the stick's write lock.
        let export = rbl_core::durable::Publication::new(&usb, ".rbxport-publication-284").unwrap();
        let (sent, finished) = std::sync::mpsc::channel();
        let worker = {
            let (state, editor, usb) = (std::sync::Arc::clone(&state), std::sync::Arc::clone(&editor), usb.clone());
            std::thread::spawn(move || {
                let result = import(&state, &editor, &usb, false, true, false, false);
                sent.send(()).unwrap();
                result
            })
        };
        // Long enough for the import to have reached the stick's lock.
        assert!(finished.recv_timeout(std::time::Duration::from_millis(300)).is_err(), "the import waits for the export");
        let other = {
            let state = std::sync::Arc::clone(&state);
            std::thread::spawn(move || state.edit_gate.try_lock().is_some() && state.analysis_write.try_lock().is_some())
        };
        assert!(other.join().unwrap(), "an analysis can take the library's locks while the import waits");
        drop(export);
        finished.recv_timeout(std::time::Duration::from_secs(30)).unwrap();
        worker.join().unwrap().unwrap();
    }

    /// A player's `MYSETTING.DAT`: the 104-byte header, a 40-byte body and
    /// CRC-16/XMODEM over the body, as a rekordbox stick carries it.
    fn my_setting(body_byte: u8) -> Vec<u8> {
        let mut bytes = vec![0u8; 104];
        bytes[0] = 96;
        bytes[4..14].copy_from_slice(b"PIONEER DJ");
        bytes[100] = 40;
        bytes.extend([body_byte; 40]);
        let mut crc = 0u16;
        for byte in &bytes[104..] {
            crc ^= u16::from(*byte) << 8;
            for _ in 0..8 { crc = if crc & 0x8000 == 0 { crc << 1 } else { (crc << 1) ^ 0x1021 }; }
        }
        bytes.extend(crc.to_le_bytes());
        bytes.extend([0, 0]);
        bytes
    }

    #[test]
    fn imported_settings_land_where_export_reads_them() {
        let dir = tempfile::tempdir().unwrap();
        let location = rbl_db::fixture::build(dir.path(), rbl_db::fixture::Shape::default()).unwrap();
        let db = rbl_db::Library::open(location.clone(), rbl_db::OpenMode::ReadOnly).unwrap();
        let (library, _) = rbl_index::load(&db).unwrap();
        drop(db);
        let state = AppState::with_backups(dir.path().join("state/backups"));
        state.set_library(library, false, None, 0, location);
        let usb = dir.path().join("usb");
        std::fs::create_dir_all(usb.join("PIONEER")).unwrap();
        let file = my_setting(7);
        std::fs::write(usb.join("PIONEER/MYSETTING.DAT"), &file).unwrap();
        let editor = crate::grid::GridEditor::at(state.backup_dir());
        let report = import(&state, &editor, &usb, false, false, true, false).unwrap();
        assert_eq!(report.settings, 1);
        // The folder the export reads from, for the same state directory.
        assert_eq!(settings_stash(state.backup_dir()), dir.path().join("state/usb-settings"));
        assert_eq!(std::fs::read(settings_stash(state.backup_dir()).join("MYSETTING.DAT")).unwrap(), file);
    }

    #[test]
    fn onelibrary_tree_is_read_without_a_legacy_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("PIONEER/rekordbox/exportLibrary.db");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut builder = rbl_onelibrary::build::Builder::create(&path).unwrap();
        builder.add_playlist(1, "Set", 0, 0).unwrap();
        builder.finish("USB", "2026-09-21", 0).unwrap();
        let trees = library_trees(dir.path()).unwrap();
        assert_eq!(trees.len(), 1);
        assert_eq!(trees[0].name, "OneLibrary");
        assert_eq!(trees[0].nodes[0].name, "Set");
    }

    #[test]
    fn invalid_settings_and_escaped_paths_are_rejected() {
        assert!(validate_settings("MYSETTING.DAT", &[0; 148]).is_err());
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("usb")).unwrap();
        std::fs::write(dir.path().join("outside"), b"x").unwrap();
        assert!(within(&dir.path().join("usb"), "../outside").is_err());
    }

    #[test]
    fn import_explains_an_interrupted_export_that_cannot_be_recovered() {
        let dir = tempfile::tempdir().unwrap();
        let usb = dir.path().join("usb");
        let journal = usb.join(".rbxport-publication");
        std::fs::create_dir_all(&journal).unwrap();
        std::fs::write(
            journal.join("publication.json"),
            br#"[{"path":"missing-track.wav","present":true}]"#,
        )
        .unwrap();
        let state = AppState::with_backups(dir.path().join("backups"));
        let editor = crate::grid::GridEditor::at(state.backup_dir());

        let error = import(&state, &editor, &usb, false, true, false, false).unwrap_err();
        assert!(error.message.contains("Could not recover an interrupted export"));
        assert!(error.message.contains("missing-track.wav"));
    }
}
