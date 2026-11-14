//! Deleting old Music backup sets (docs/plans/music-app-live-link.md §9.11,
//! phase 2), the only code that deletes a set.
//!
//! Never deleted: the oldest set and the oldest Matched set (the library as
//! it was before rbxport touched Music, within this folder), the newest set
//! holding a copy of the library bundle (a set is Matched on its playlist
//! export alone, and the bundle is skipped while Music writes), and any
//! pinned set. Also kept: the sets named in `keep`, the newest 14, every set from
//! the last 7 days, and the newest set of each of the last 8 calendar weeks.
//!
//! Only whole sets are looked at: real folders named as [`super::reserve`]
//! names them, holding `playlists.json` and a manifest this build can read.
//! Any other folder or file in the backup folder is never touched.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::{set_order, BundleOutcome, Manifest, Verification, FORMAT, PARTIAL, PINNED};

/// A set being deleted is renamed to this first, so a half-deleted set never
/// looks like a set.
const PRUNED: &str = ".pruned-";
const KEEP_NEWEST: usize = 14;
const KEEP_DAYS: u64 = 7;
const KEEP_WEEKS: u64 = 8;
const DAY_MS: u64 = 86_400_000;

/// A directory itself, not a link to one.
fn real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

fn real_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}

/// One whole set: what retention and [`super::latest`] look at.
#[derive(Debug)]
pub(super) struct Set {
    pub path: PathBuf,
    name: String,
    pub order: (u64, u32),
    /// Its manifest's `created_at`, in ms since the epoch.
    pub created: u64,
    pub matched: bool,
    pinned: bool,
    /// It holds a copy of Music's library bundle.
    bundled: bool,
}

fn whole_set(path: PathBuf) -> Option<Set> {
    let name = path.file_name()?.to_str()?.to_owned();
    let order = set_order(&name)?;
    if !real_dir(&path) || !real_file(&path.join("playlists.json")) || !real_file(&path.join("manifest.json")) {
        return None;
    }
    let manifest: Manifest = serde_json::from_slice(&fs::read(path.join("manifest.json")).ok()?).ok()?;
    if manifest.format > FORMAT {
        return None;
    }
    let created = rbl_core::time::parse_millis(&manifest.created_at)?;
    let pinned = fs::symlink_metadata(path.join(PINNED)).is_ok();
    let bundled = matches!(manifest.bundle, BundleOutcome::Copied { .. });
    Some(Set { path, name, order, created, matched: manifest.verified == Verification::Matched, pinned, bundled })
}

/// The calendar week (Monday to Sunday, UTC) of a moment: 1970-01-01 was a
/// Thursday, so day 0 is in week 0 and the Monday after starts week 1.
fn week(ms: u64) -> u64 {
    (ms / DAY_MS + 3) / 7
}

/// Which sets retention deletes, by index.
fn doomed(sets: &[Set], keep: &[PathBuf], now: u64) -> Vec<usize> {
    let mut kept: HashSet<usize> = HashSet::new();
    let oldest = |matched_only: bool| {
        sets.iter().enumerate().filter(|(_, s)| !matched_only || s.matched).min_by_key(|(_, s)| s.order).map(|(i, _)| i)
    };
    kept.extend(oldest(false));
    kept.extend(oldest(true));
    for (i, set) in sets.iter().enumerate() {
        // A set from the future counts as new: a clock that ran ahead keeps
        // sets rather than losing them.
        if set.pinned || keep.contains(&set.path) || set.created.saturating_add(KEEP_DAYS * DAY_MS) > now {
            kept.insert(i);
        }
    }
    let mut newest: Vec<usize> = (0..sets.len()).collect();
    newest.sort_by_key(|&i| std::cmp::Reverse((sets[i].created, sets[i].order)));
    kept.extend(newest.iter().take(KEEP_NEWEST));
    // The newest bundle copy, and the newest not dated in the future, so a
    // clock that ran ahead cannot leave only that one.
    kept.extend(newest.iter().find(|&&i| sets[i].bundled));
    kept.extend(newest.iter().find(|&&i| sets[i].bundled && sets[i].created <= now));
    let this_week = week(now);
    let mut weeks = HashSet::new();
    for &i in &newest {
        let of = week(sets[i].created);
        if of <= this_week && this_week - of < KEEP_WEEKS && weeks.insert(of) {
            kept.insert(i);
        }
    }
    (0..sets.len()).filter(|i| !kept.contains(i)).collect()
}

/// Removes a folder retention set aside. Only a real directory: a link is
/// never followed.
fn remove(path: &Path) {
    if !real_dir(path) {
        return;
    }
    match rbl_core::durable::remove_tree(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            tracing::warn!(target: "music_link", "an old Music backup could not be deleted: {}: {e}", path.display());
        }
        _ => {}
    }
}

/// Every whole set in `root`.
pub(super) fn whole_sets(root: &Path) -> Vec<Set> {
    fs::read_dir(root).map(|entries| entries.flatten().filter_map(|e| whole_set(e.path())).collect()).unwrap_or_default()
}

/// Deletes the sets in `root` that retention does not keep. Errors are
/// logged and the next set is tried; nothing here fails a backup. The names
/// deleted, for tests and the log.
pub fn prune(root: &Path, keep: &[PathBuf], now: u64) -> Vec<String> {
    let Ok(entries) = fs::read_dir(root) else { return Vec::new() };
    let (mut sets, mut leftovers, mut partials) = (Vec::new(), Vec::new(), Vec::new());
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned) else { continue };
        if let Some(set) = name.strip_prefix(PRUNED) {
            if set_order(set).is_some() && real_dir(&path) {
                leftovers.push(path);
            }
        } else if name.ends_with(PARTIAL) {
            partials.push(name);
        } else if let Some(set) = whole_set(path) {
            sets.push(set);
        }
    }
    if !partials.is_empty() {
        // One may be another instance's backup in progress.
        tracing::info!(target: "music_link", ?partials, "unfinished Music backup folders are left alone");
    }
    // First, so a set renamed below never lands on an old name.
    for path in leftovers {
        remove(&path);
    }
    let mut deleted = Vec::new();
    for i in doomed(&sets, keep, now) {
        let set = &sets[i];
        let aside = root.join(format!("{PRUNED}{}", set.name));
        match rbl_core::durable::rename(&set.path, &aside) {
            Ok(()) => {}
            // Another instance got there first.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                tracing::warn!(target: "music_link", "an old Music backup could not be set aside: {}: {e}", set.path.display());
                continue;
            }
        }
        remove(&aside);
        tracing::info!(target: "music_link", set = set.name, "an old Music backup was deleted");
        deleted.push(set.name.clone());
    }
    deleted
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::super::tests::manifest;
    use super::*;

    const NOW: u64 = 1_800_000_000_000;

    /// A whole set named for its day before NOW, created then.
    fn set_at(root: &Path, name: &str, created: u64, matched: bool) -> PathBuf {
        let path = root.join(name);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("playlists.json"), b"{}").unwrap();
        fs::write(path.join("manifest.json"), serde_json::to_vec(&manifest(created, matched)).unwrap()).unwrap();
        path
    }

    /// `days` sets, one a day going back from NOW, named in order.
    fn daily(root: &Path, days: u64) -> Vec<PathBuf> {
        (0..days)
            .map(|d| {
                let created = NOW - d * DAY_MS;
                // Names sort as the days do: older days get smaller stamps.
                set_at(root, &format!("music-2026{:04}-1200", 1000 - d), created, true)
            })
            .collect()
    }

    fn names(root: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(root).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn retention_keeps_the_oldest_the_newest_14_the_last_week_and_one_a_week_for_8_weeks() {
        let dir = tempfile::tempdir().unwrap();
        let sets = daily(dir.path(), 120);
        let deleted = prune(dir.path(), &[], NOW);
        let left: HashSet<String> = names(dir.path()).into_iter().collect();
        // The newest 14 (days 0–13) cover the last 7 days.
        for (d, path) in sets.iter().enumerate() {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let expected = d < 14 || d == 119 || {
                let w = week(NOW - d as u64 * DAY_MS);
                week(NOW) - w < KEEP_WEEKS && (0..d).all(|e| week(NOW - e as u64 * DAY_MS) != w)
            };
            assert_eq!(left.contains(&name), expected, "day {d}");
        }
        assert_ne!(deleted, Vec::<String>::new());
        assert!(left.iter().all(|n| !n.starts_with(PRUNED)), "nothing set aside is left: {left:?}");
        // Pruning again deletes nothing more.
        assert_eq!(prune(dir.path(), &[], NOW), Vec::<String>::new());
    }

    #[test]
    fn pinned_kept_unmatched_future_and_first_verified_sets_stay() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let old = |d: u64| NOW - d * DAY_MS;
        // The very first set was taken while iCloud was busy.
        let first = set_at(root, "music-20250101-1200", old(400), false);
        let first_matched = set_at(root, "music-20250102-1200", old(399), true);
        let pinned = set_at(root, "music-20250103-1200", old(398), true);
        fs::write(pinned.join(PINNED), b"").unwrap();
        let kept = set_at(root, "music-20250104-1200", old(397), true);
        let gone = set_at(root, "music-20250105-1200", old(396), true);
        // A clock that ran ahead.
        let future = set_at(root, "music-20250106-1200", NOW + 30 * DAY_MS, true);
        daily(root, 20);
        let deleted = prune(root, std::slice::from_ref(&kept), NOW);
        for path in [&first, &first_matched, &pinned, &kept, &future] {
            assert!(path.exists(), "{}", path.display());
        }
        assert!(!gone.exists());
        assert!(deleted.contains(&"music-20250105-1200".to_owned()));
    }

    #[test]
    fn the_newest_copy_of_the_library_bundle_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let bundled = |name: &str, d: u64| {
            let path = set_at(root, name, NOW - d * DAY_MS, true);
            let mut m = manifest(NOW - d * DAY_MS, true);
            m.bundle = BundleOutcome::Copied { source: PathBuf::from("/Music"), bytes: 1 };
            fs::write(path.join("manifest.json"), serde_json::to_vec(&m).unwrap()).unwrap();
            path
        };
        bundled("music-20250101-1200", 400);
        let older = bundled("music-20250201-1200", 300);
        let newest = bundled("music-20250301-1200", 200);
        // Twenty recent sets whose bundle copy was skipped.
        daily(root, 20);
        prune(root, &[], NOW);
        assert!(newest.exists(), "the newest bundle copy stays");
        assert!(!older.exists());
    }

    #[test]
    fn a_1970_created_at_does_not_take_the_oldest_place() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let first = set_at(root, "music-20250101-1200", NOW - 400 * DAY_MS, true);
        let broken = set_at(root, "music-20250201-1200", 0, true);
        daily(root, KEEP_NEWEST as u64);
        prune(root, &[], NOW);
        assert!(first.exists(), "the oldest by name stays");
        assert!(!broken.exists());
    }

    #[test]
    fn only_whole_sets_this_build_can_read_are_ever_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let ancient = NOW - 400 * DAY_MS;
        set_at(root, "music-20240101-1200", ancient - DAY_MS, true);
        // None of these may be touched, however old.
        let partial = set_at(root, "music-20240102-1200.partial", ancient, true);
        let other = set_at(root, "my-music-20240103-1200", ancient, true);
        let no_export = set_at(root, "music-20240104-1200", ancient, true);
        fs::remove_file(no_export.join("playlists.json")).unwrap();
        let no_manifest = set_at(root, "music-20240105-1200", ancient, true);
        fs::remove_file(no_manifest.join("manifest.json")).unwrap();
        let unreadable = set_at(root, "music-20240106-1200", ancient, true);
        fs::write(unreadable.join("manifest.json"), b"{").unwrap();
        let undated = set_at(root, "music-20240107-1200", ancient, true);
        let mut m = manifest(ancient, true);
        m.created_at = "yesterday".into();
        fs::write(undated.join("manifest.json"), serde_json::to_vec(&m).unwrap()).unwrap();
        let newer = set_at(root, "music-20240108-1200", ancient, true);
        let mut m = manifest(ancient, true);
        m.format = FORMAT + 1;
        fs::write(newer.join("manifest.json"), serde_json::to_vec(&m).unwrap()).unwrap();
        // A link named as a set, to a folder holding a whole set.
        let elsewhere = tempfile::tempdir().unwrap();
        let target = set_at(elsewhere.path(), "music-20240109-1200", ancient, true);
        std::os::unix::fs::symlink(&target, root.join("music-20240109-1200")).unwrap();
        let doomed = set_at(root, "music-20240110-1200", ancient, true);
        daily(root, KEEP_NEWEST as u64);
        let deleted = prune(root, &[], NOW);
        assert_eq!(deleted, vec!["music-20240110-1200".to_owned()]);
        assert!(!doomed.exists());
        for path in [&partial, &other, &no_export, &no_manifest, &unreadable, &undated, &newer, &target] {
            assert!(path.exists(), "{}", path.display());
        }
        assert!(target.join("playlists.json").exists());
    }

    #[test]
    fn a_set_aside_left_by_a_failure_is_removed_but_nothing_else_named_so() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let leftover = set_at(root, ".pruned-music-20240101-1200", NOW, true);
        let foreign = set_at(root, ".pruned-foo", NOW, true);
        // A link named as a leftover is not followed.
        let elsewhere = tempfile::tempdir().unwrap();
        let target = set_at(elsewhere.path(), "keep-me", NOW, true);
        std::os::unix::fs::symlink(&target, root.join(".pruned-music-20240102-1200")).unwrap();
        prune(root, &[], NOW);
        assert!(!leftover.exists());
        assert!(foreign.exists());
        assert!(target.join("playlists.json").exists());
    }

    #[test]
    fn a_missing_backup_folder_prunes_nothing() {
        assert_eq!(prune(Path::new("/nonexistent/rbxport/Music backups"), &[], NOW), Vec::<String>::new());
    }
}
