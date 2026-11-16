//! Music playlists on a stick (`docs/plans/music-to-usb.md` §5): their own
//! ids at the stick's top beside the library's, named across syncs by their persistent ID
//! alone, kept as the stick has them when asked, and taken off only when
//! the instruction says so.
//!
//! Every stick here is written by the export pipeline into a temporary
//! directory; nothing touches a real device.
#![allow(clippy::pedantic, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::path::Path;

use rbl_export::device_library::{self, Edit, Format};
use rbl_export::{ExportOptions, Manifest, MusicSource, SourcePlaylist, SourceTrack, SyncSource, MUSIC_ID_BASE};

const DB_ID: u64 = 4242;
const HOUSE: u64 = 0x11;
const DJ: u64 = 0x10;
const DISCO: u64 = 0x20;

fn track(dir: &Path, id: u64) -> SourceTrack {
    let path = dir.join(format!("music-{id}.mp3"));
    std::fs::write(&path, vec![id as u8; 2048]).unwrap();
    SourceTrack {
        id,
        source_path: path,
        title: format!("Track {id}"),
        artist: "Artist".into(),
        bpm_x100: 12_000,
        duration_sec: 240,
        analysis: vec![("DAT".into(), rbl_anlz::AnlzBuilder::new().path("/x.mp3").finish())],
        ..SourceTrack::default()
    }
}

/// The library's tree: a playlist "HOUSE" (10) and a folder named
/// "iTunes" (20) holding "Warm" (21).
fn sync_source() -> SyncSource {
    let tree = vec![
        rbl_export::SyncNode { id: 10, parent: 0, attribute: 0 },
        rbl_export::SyncNode { id: 20, parent: 0, attribute: 1 },
        rbl_export::SyncNode { id: 21, parent: 20, attribute: 0 },
    ];
    SyncSource { db_id: DB_ID, tree, ..Default::default() }
}

fn library_playlists() -> Vec<SourcePlaylist> {
    vec![
        SourcePlaylist { id: 10, name: "HOUSE".into(), track_indices: vec![0, 1], ..Default::default() },
        SourcePlaylist { id: 20, name: "iTunes".into(), folder: true, ..Default::default() },
        SourcePlaylist { id: 21, parent_id: 20, name: "Warm".into(), track_indices: vec![1], ..Default::default() },
    ]
}

fn music(n: u64, pid: u64, parent: Option<u64>, name: &str, folder: bool, tracks: Vec<usize>) -> SourcePlaylist {
    SourcePlaylist {
        id: MUSIC_ID_BASE + n,
        parent_id: parent.map_or(0, |p| MUSIC_ID_BASE + p),
        name: name.into(),
        folder,
        track_indices: tracks,
        music: Some(MusicSource { pid, count: None }),
        ..Default::default()
    }
}

/// Music's folder DJ (1) with HOUSE (2), and Disco (3), at the stick's
/// top, holding what `house` and `disco` say.
fn music_nodes(house: Option<Vec<usize>>, disco: Option<Vec<usize>>) -> Vec<SourcePlaylist> {
    let mut out = vec![music(1, DJ, None, "DJ", true, Vec::new())];
    if let Some(house) = house {
        out.push(music(2, HOUSE, Some(1), "HOUSE", false, house));
    }
    if let Some(disco) = disco {
        out.push(music(3, DISCO, None, "Disco", false, disco));
    }
    out
}

fn sync(dest: &Path, tracks: &[SourceTrack], playlists: &[SourcePlaylist], keep_music: Option<&BTreeSet<u64>>, keep_unlisted: bool) -> rbl_export::ExportReport {
    let source = sync_source();
    rbl_export::export_with_options(
        dest,
        tracks,
        playlists,
        &[],
        &ExportOptions { sync: Some(&source), keep_music, keep_unlisted, ..Default::default() },
        &mut |_| {},
    )
    .unwrap()
}

/// Each node of one library as (path of names, titles), depth first.
fn tree(dest: &Path, format: Format) -> Vec<(String, Vec<String>)> {
    let library = device_library::read(dest, format).unwrap();
    let path = |mut id: u32| {
        let mut names = Vec::new();
        while let Some(node) = library.node(id) {
            names.push(node.name.clone());
            id = node.parent;
        }
        names.reverse();
        names.join("/")
    };
    library
        .nodes
        .iter()
        .map(|n| (path(n.id), n.tracks.iter().map(|t| library.track(*t).unwrap().title.clone()).collect()))
        .collect()
}

fn both(dest: &Path) -> Vec<(String, Vec<String>)> {
    let legacy = tree(dest, Format::DeviceLibrary);
    assert_eq!(legacy, tree(dest, Format::OneLibrary), "both libraries agree");
    legacy
}

fn names(tree: &[(String, Vec<String>)]) -> Vec<&str> {
    tree.iter().map(|(n, _)| n.as_str()).collect()
}

fn titles(tree: &[(String, Vec<String>)], name: &str) -> Vec<String> {
    tree.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("{name} on the stick")).1.clone()
}

/// A Music node of the manifest: pid, name, count, device-only, library id.
type Recorded = (Option<u64>, String, Option<u32>, bool, u64);

fn manifest_music(dest: &Path) -> Vec<Recorded> {
    Manifest::load(dest).unwrap().playlists.iter().filter(|p| p.music.is_some()).map(|p| (p.music, p.name.clone(), p.music_count, p.device_only, p.library_id)).collect()
}

fn tracks(dir: &Path) -> Vec<SourceTrack> {
    (1..=5).map(|id| track(dir, id)).collect()
}

#[test]
fn a_rekordbox_and_a_music_playlist_of_one_name_keep_their_own_identity_across_syncs() {
    let src = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let tracks = tracks(src.path());
    let mut playlists = library_playlists();
    playlists.extend(music_nodes(Some(vec![2, 3, 2]), Some(vec![4])));
    let empty = BTreeSet::new();
    sync(dest.path(), &tracks, &playlists, Some(&empty), false);
    let first = both(dest.path());
    assert_eq!(names(&first), ["HOUSE", "iTunes", "iTunes/Warm", "DJ", "DJ/HOUSE", "Disco"], "Music's at the top, beside the library's");
    assert_eq!(titles(&first, "HOUSE"), ["Track 1", "Track 2"]);
    assert_eq!(titles(&first, "DJ/HOUSE"), ["Track 3", "Track 4", "Track 3"], "copies stay copies");
    let recorded = Manifest::load(dest.path()).unwrap();
    let ids: Vec<u32> = recorded.playlists.iter().map(|p| p.export_id).collect();
    assert_eq!(
        manifest_music(dest.path()),
        [
            (Some(DJ), "DJ".into(), None, false, 0),
            (Some(HOUSE), "HOUSE".into(), Some(3), false, 0),
            (Some(DISCO), "Disco".into(), Some(1), false, 0),
        ],
        "named by pid, library id 0, the written count"
    );
    // rekordbox's own record names the library's playlists alone.
    let record = rbl_export::sync_record::read(dest.path()).unwrap();
    assert_eq!(record.ticked.iter().copied().collect::<BTreeSet<_>>(), BTreeSet::from([10, 21]));

    // Numbered the other way round this time: the pid, not the id, names it.
    let mut again = library_playlists();
    let mut nodes = music_nodes(Some(vec![2, 3]), Some(vec![4]));
    for (n, node) in nodes.iter_mut().rev().enumerate() {
        node.id = MUSIC_ID_BASE + 10 + n as u64;
    }
    for node in &mut nodes {
        node.parent_id = match node.name.as_str() {
            "HOUSE" => MUSIC_ID_BASE + 12,
            _ => 0,
        };
    }
    again.extend(nodes);
    sync(dest.path(), &tracks, &again, Some(&empty), false);
    let second = both(dest.path());
    assert_eq!(titles(&second, "DJ/HOUSE"), ["Track 3", "Track 4"]);
    assert_eq!(titles(&second, "HOUSE"), ["Track 1", "Track 2"]);
    let after: Vec<u32> = Manifest::load(dest.path()).unwrap().playlists.iter().map(|p| p.export_id).collect();
    assert_eq!(ids.iter().collect::<BTreeSet<_>>(), after.iter().collect::<BTreeSet<_>>(), "every node kept its device id");
}

#[test]
fn unticked_music_playlists_come_off_and_no_empty_music_folder_is_left() {
    let src = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let tracks = tracks(src.path());
    let mut playlists = library_playlists();
    playlists.extend(music_nodes(Some(vec![2]), Some(vec![4])));
    sync(dest.path(), &tracks, &playlists, None, false);
    let empty = BTreeSet::new();
    sync(dest.path(), &tracks, &library_playlists(), Some(&empty), false);
    assert_eq!(names(&both(dest.path())), ["HOUSE", "iTunes", "iTunes/Warm"], "only the library's stay, its folder named iTunes too");
    assert_eq!(manifest_music(dest.path()), []);
}

#[test]
fn no_instruction_keeps_every_music_node_owned_and_a_later_sync_can_still_take_it_off() {
    let src = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let tracks = tracks(src.path());
    let mut playlists = library_playlists();
    playlists.extend(music_nodes(Some(vec![2, 3]), Some(vec![4])));
    sync(dest.path(), &tracks, &playlists, None, false);
    // The link off, a failed read, Windows: no Music node, no instruction.
    sync(dest.path(), &tracks, &library_playlists(), None, false);
    let kept = both(dest.path());
    assert_eq!(names(&kept), ["HOUSE", "iTunes", "iTunes/Warm", "DJ", "DJ/HOUSE", "Disco"]);
    assert_eq!(titles(&kept, "DJ/HOUSE"), ["Track 3", "Track 4"]);
    let recorded = manifest_music(dest.path());
    assert_eq!(recorded.len(), 3);
    assert!(recorded.iter().all(|(_, _, _, device_only, library)| !device_only && *library == 0), "still rbxport's: {recorded:?}");
    assert_eq!(recorded.iter().find(|m| m.0 == Some(HOUSE)).unwrap().2, Some(2), "the count it was written with");
    // Once more: still kept, and still once.
    sync(dest.path(), &tracks, &library_playlists(), None, false);
    assert_eq!(names(&both(dest.path())), names(&kept));
    // A SYNC that says so takes them off.
    let empty = BTreeSet::new();
    sync(dest.path(), &tracks, &library_playlists(), Some(&empty), false);
    assert_eq!(names(&both(dest.path())), ["HOUSE", "iTunes", "iTunes/Warm"]);
}

#[test]
fn a_kept_playlist_stays_as_the_stick_has_it_while_its_neighbour_syncs_in_one_folder() {
    let src = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let tracks = tracks(src.path());
    let mut playlists = library_playlists();
    playlists.extend(music_nodes(Some(vec![0, 1, 2, 3]), Some(vec![4])));
    sync(dest.path(), &tracks, &playlists, None, false);
    // HOUSE dropped in Music and the person kept the stick's version: the
    // window took it out of the selection; its folder DJ stays there, now
    // empty, and Disco changed.
    let mut playlists = library_playlists();
    playlists.extend(music_nodes(None, Some(vec![4, 2])));
    let keep = BTreeSet::from([HOUSE]);
    sync(dest.path(), &tracks, &playlists, Some(&keep), false);
    let after = both(dest.path());
    assert_eq!(names(&after), ["HOUSE", "iTunes", "iTunes/Warm", "DJ", "DJ/HOUSE", "Disco"], "one DJ, HOUSE in it");
    assert_eq!(titles(&after, "DJ/HOUSE"), ["Track 1", "Track 2", "Track 3", "Track 4"], "the stick's version");
    assert_eq!(titles(&after, "Disco"), ["Track 5", "Track 3"]);
    let house = manifest_music(dest.path()).into_iter().find(|m| m.0 == Some(HOUSE)).unwrap();
    assert_eq!((house.2, house.3), (Some(4), false), "its count from before, so the next sync asks again");
    // Kept with nothing of Music's in the selection at all: DJ comes
    // along as Music's, never the stick's own.
    sync(dest.path(), &tracks, &library_playlists(), Some(&keep), false);
    let only = both(dest.path());
    assert_eq!(names(&only), ["HOUSE", "iTunes", "iTunes/Warm", "DJ", "DJ/HOUSE"]);
    let recorded = manifest_music(dest.path());
    assert_eq!(recorded.iter().map(|m| m.0).collect::<BTreeSet<_>>(), BTreeSet::from([Some(DJ), Some(HOUSE)]));
    assert!(recorded.iter().all(|m| !m.3));
    // And the next SYNC that picks it again writes Music's, in place.
    let mut playlists = library_playlists();
    playlists.extend(music_nodes(Some(vec![0]), None));
    let empty = BTreeSet::new();
    sync(dest.path(), &tracks, &playlists, Some(&empty), false);
    let back = both(dest.path());
    assert_eq!(names(&back), ["HOUSE", "iTunes", "iTunes/Warm", "DJ", "DJ/HOUSE"]);
    assert_eq!(titles(&back, "DJ/HOUSE"), ["Track 1"]);
}

#[test]
fn export_playlist_keeps_music_nodes_and_the_next_sync_does_not_duplicate_them() {
    let src = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let tracks = tracks(src.path());
    let mut playlists = library_playlists();
    playlists.extend(music_nodes(Some(vec![2]), None));
    sync(dest.path(), &tracks, &playlists, None, false);
    // Export Playlist: adds to what the stick holds, Music unread.
    let empty = BTreeSet::new();
    sync(dest.path(), &tracks, &library_playlists()[..1], Some(&empty), true);
    let added = both(dest.path());
    assert!(names(&added).contains(&"DJ/HOUSE"), "{added:?}");
    sync(dest.path(), &tracks, &playlists, Some(&empty), false);
    let synced = both(dest.path());
    assert_eq!(names(&synced).iter().filter(|n| **n == "DJ/HOUSE").count(), 1);
    assert_eq!(names(&synced).iter().filter(|n| **n == "DJ").count(), 1);
}

#[test]
fn songs_a_player_added_to_a_music_playlist_are_listed_and_stay_on_the_stick() {
    let src = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let tracks = tracks(src.path());
    let mut playlists = library_playlists();
    playlists.extend(music_nodes(Some(vec![2]), None));
    sync(dest.path(), &tracks, &playlists, None, false);
    // A player adds Track 1 to the Music HOUSE, in both libraries.
    for format in [Format::DeviceLibrary, Format::OneLibrary] {
        let library = device_library::read(dest.path(), format).unwrap();
        let house = library.nodes.iter().find(|n| n.name == "HOUSE" && n.parent != 0).unwrap().id;
        let one = library.tracks.iter().find(|t| t.title == "Track 1").unwrap().id;
        device_library::apply(dest.path(), format, &Edit::Add { playlist: house, tracks: vec![one], duplicates: true }).unwrap();
    }
    let empty = BTreeSet::new();
    let report = sync(dest.path(), &tracks, &playlists, Some(&empty), false);
    assert_eq!(report.music_stick_additions, [("HOUSE".to_owned(), 1)]);
    assert_eq!(titles(&both(dest.path()), "DJ/HOUSE"), ["Track 3"], "written from Music");
}

#[test]
fn the_format_conversion_keeps_music_s_tree_and_every_pid() {
    let src = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let tracks = tracks(src.path());
    let mut playlists = library_playlists();
    playlists.extend(music_nodes(Some(vec![2, 3]), Some(vec![4])));
    sync(dest.path(), &tracks, &playlists, None, false);
    let before = both(dest.path());
    let recorded = manifest_music(dest.path());
    let root = rbl_export::export_root(dest.path());
    std::fs::remove_file(root.join("rekordbox/exportLibrary.db")).unwrap();
    assert!(rbl_export::create_library(dest.path(), None, &[], Some(&sync_source())).unwrap());
    assert_eq!(both(dest.path()), before);
    let sorted = |mut v: Vec<_>| { v.sort(); v };
    assert_eq!(sorted(manifest_music(dest.path())), sorted(recorded));
    // And a SYNC after it still knows them by pid.
    let empty = BTreeSet::new();
    sync(dest.path(), &tracks, &playlists, Some(&empty), false);
    assert_eq!(both(dest.path()), before);
}

#[test]
fn adding_files_in_place_keeps_music_s_tree_and_every_pid() {
    let src = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let tracks = tracks(src.path());
    let mut playlists = library_playlists();
    playlists.extend(music_nodes(Some(vec![2, 3]), Some(vec![4])));
    sync(dest.path(), &tracks, &playlists, None, false);
    let before = both(dest.path());
    let mut recorded = manifest_music(dest.path());
    recorded.sort();
    // A file already on the stick, added to the rekordbox HOUSE in place.
    let contents = dest.path().join("Contents");
    std::fs::create_dir_all(&contents).unwrap();
    let mut on_stick = track(&contents, 9);
    on_stick.id = 0;
    let library = device_library::read(dest.path(), Format::OneLibrary).unwrap();
    let house = library.nodes.iter().find(|n| n.name == "HOUSE" && n.parent == 0).unwrap().id;
    rbl_export::add_in_place_to_playlist(dest.path(), Format::OneLibrary, house, &[on_stick]).unwrap();
    let after = both(dest.path());
    assert_eq!(titles(&after, "HOUSE"), ["Track 1", "Track 2", "Track 9"]);
    let others = |tree: &[(String, Vec<String>)]| tree.iter().filter(|(n, _)| n != "HOUSE").cloned().collect::<Vec<_>>();
    assert_eq!(others(&after), others(&before), "Music's tree as it was");
    let mut now = manifest_music(dest.path());
    now.sort();
    assert_eq!(now, recorded, "every pid, and its count");
}

/// "Delete music not in any playlist" off (`keep_tracks`): an unticked
/// playlist's songs stay on the stick, and the plan neither copies them
/// again nor counts them as removed, so the space check never refuses the
/// sync for them.
#[test]
fn an_unticked_playlist_s_kept_songs_are_neither_copied_nor_counted_removed() {
    let src = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let tracks = tracks(src.path());
    let source = sync_source();
    let options = |keep_tracks| ExportOptions { sync: Some(&source), keep_tracks, ..Default::default() };
    let warm = SourcePlaylist { id: 21, name: "Warm".into(), track_indices: vec![2, 3], ..Default::default() };
    let house = library_playlists()[0].clone();
    rbl_export::export_with_options(dest.path(), &tracks[..4], &[house.clone(), warm], &[], &options(true), &mut |_| {}).unwrap();
    let before = audio(dest.path());
    // Warm unticked: only HOUSE's songs (1 and 2) in the selection.
    let plan = rbl_export::plan::preview(dest.path(), &tracks[..2], std::slice::from_ref(&house), &[], &options(true)).unwrap();
    assert_eq!((plan.estimate.tracks_new, plan.estimate.tracks_removed), (0, 0), "{:?}", plan.estimate);
    assert_eq!((plan.estimate.copy_bytes, plan.estimate.free_bytes), (0, 0));
    assert_eq!(plan.estimate.tracks_kept, 4);
    let report = rbl_export::export_with_options(dest.path(), &tracks[..2], std::slice::from_ref(&house), &[], &options(true), &mut |_| {}).unwrap();
    assert_eq!((report.tracks_added, report.removed), (0, 0), "what the sync says matches the plan");
    assert_eq!(audio(dest.path()), before, "Warm's songs stay");
    // The next plan is quiet too.
    let plan = rbl_export::plan::preview(dest.path(), &tracks[..2], std::slice::from_ref(&house), &[], &options(true)).unwrap();
    assert_eq!((plan.estimate.tracks_new, plan.estimate.tracks_removed, plan.estimate.copy_bytes), (0, 0, 0));
    // Cleanup on: they are counted as removed, and go.
    let plan = rbl_export::plan::preview(dest.path(), &tracks[..2], std::slice::from_ref(&house), &[], &options(false)).unwrap();
    assert_eq!(plan.estimate.tracks_removed, 2);
    rbl_export::export_with_options(dest.path(), &tracks[..2], std::slice::from_ref(&house), &[], &options(false), &mut |_| {}).unwrap();
    assert_eq!(audio(dest.path()).len(), 2);
}

/// The audio files under the stick's `Contents`, by name.
fn audio(dest: &Path) -> BTreeSet<String> {
    fn walk(dir: &Path, out: &mut BTreeSet<String>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() { walk(&path, out); } else if let Some(name) = path.file_name() { out.insert(name.to_string_lossy().into_owned()); }
        }
    }
    let mut out = BTreeSet::new();
    walk(&dest.join("Contents"), &mut out);
    out
}

/// The user's test stick, written by b1f154f9 with Music's nodes in an
/// "iTunes" folder (pid 0): a sync with the picks writes them at the top and
/// takes the old folder off, with every song still there. No migration
/// code: the old folder is an unticked Music node like any other.
#[test]
fn a_stick_with_the_old_itunes_folder_gets_music_s_at_the_top_from_a_sync_with_picks() {
    let src = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let tracks = tracks(src.path());
    let mut old = vec![music(0, 0, None, "iTunes", true, Vec::new())];
    for mut node in music_nodes(Some(vec![2, 3]), Some(vec![4])) {
        if node.parent_id == 0 {
            node.parent_id = MUSIC_ID_BASE;
        }
        node.id += 10;
        if node.parent_id > MUSIC_ID_BASE {
            node.parent_id += 10;
        }
        old.push(node);
    }
    sync(dest.path(), &tracks, &old, None, false);
    assert_eq!(names(&both(dest.path())), ["iTunes", "iTunes/DJ", "iTunes/DJ/HOUSE", "iTunes/Disco"]);
    let files = audio(dest.path());
    let empty = BTreeSet::new();
    sync(dest.path(), &tracks, &music_nodes(Some(vec![2, 3]), Some(vec![4])), Some(&empty), false);
    let after = both(dest.path());
    assert_eq!(names(&after), ["DJ", "DJ/HOUSE", "Disco"]);
    assert_eq!(titles(&after, "DJ/HOUSE"), ["Track 3", "Track 4"]);
    assert_eq!(audio(dest.path()), files, "every song still there");
    assert!(manifest_music(dest.path()).iter().all(|m| m.0 != Some(0)));
}
