//! What Music playlists put on a USB stick (`docs/plans/music-to-usb.md`
//! §3): planned from one read of Music's library, and nothing else.
//!
//! Pure: it takes iTunesLibrary's snapshot and a way to find a file's
//! Collection track, and never talks to Music. A sync reads Music, it never
//! writes it (§2, rule 1).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::itunes_link::{MusicPlaylist, MusicPlaylistKind, MusicSnapshot};

/// What the picked Music playlists put on a stick, from one read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MusicExport {
    /// Every playlist and folder the read holds: a stick's Music playlist
    /// missing from it is gone from Music (§6). One unticked is not.
    pub pids: HashSet<u64>,
    /// The folders and playlists to write, in Music's tree order, each
    /// after its parent.
    pub nodes: Vec<MusicNode>,
    /// Shown files no Collection track has, each once, in the order first
    /// met: what import on use adds (§4).
    pub to_add: Vec<PathBuf>,
}

/// One Music folder or playlist as the stick gets it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicNode {
    pub pid: u64,
    /// The written folder it is in; `None` at the top of the stick.
    pub parent: Option<u64>,
    pub name: String,
    pub folder: bool,
    /// Collection track ids in Music's order, a copy at each of its places.
    /// Shown files with no Collection track are left out until added.
    pub entries: Vec<u64>,
    /// Entries with no file on this Mac (not downloaded, cloud-only, DRM),
    /// by track persistent ID, in Music's order: listed, left out.
    pub not_downloaded: Vec<u64>,
    /// Shown files with no Collection track, in Music's order.
    pub unmatched: Vec<PathBuf>,
}

impl MusicNode {
    /// Entries with a file on this Mac, matched or not: the count a drop is
    /// judged by (§6).
    #[must_use]
    pub fn shown(&self) -> usize {
        self.entries.len() + self.unmatched.len()
    }
}

/// The export of `picks` (persistent IDs of playlists, and of folders
/// standing for everything under them) from `snapshot`, each shown file
/// found in the Collection by `collection`. A pick the read doesn't hold is
/// left out; one picked itself and through a folder is planned once. A pick
/// under a parent loop (a bad read) can't be reached from the top and is
/// left out too, though its pid is in `pids`: U2 must not read a missing
/// node as a drop to 0. Every
/// written node brings its Music folders with it, so the stick keeps the
/// shape.
pub fn plan(snapshot: &MusicSnapshot, picks: &[u64], collection: &dyn Fn(&Path) -> Option<u64>) -> MusicExport {
    let pids: HashSet<u64> = snapshot.playlists.iter().map(|p| p.id).collect();
    // A parent is a folder the read holds; anything else (gone, a built-in,
    // or a playlist named as one by a bad read) puts the child at the top,
    // as the tree draws a parent it doesn't hold.
    let folders: HashSet<u64> = snapshot.playlists.iter().filter(|p| p.kind == MusicPlaylistKind::Folder).map(|p| p.id).collect();
    let parent_of: HashMap<u64, u64> =
        snapshot.playlists.iter().filter_map(|p| p.parent.filter(|id| folders.contains(id)).map(|parent| (p.id, parent))).collect();
    let mut children: HashMap<Option<u64>, Vec<&MusicPlaylist>> = HashMap::new();
    for p in &snapshot.playlists {
        children.entry(parent_of.get(&p.id).copied()).or_default().push(p);
    }
    let below = |id: u64| children.get(&Some(id)).into_iter().flatten().copied();

    // What is written: each pick and everything under it, then their folders.
    let mut chosen: HashSet<u64> = HashSet::new();
    let mut stack: Vec<u64> = picks.iter().copied().filter(|id| pids.contains(id)).collect();
    while let Some(id) = stack.pop() {
        if chosen.insert(id) {
            stack.extend(below(id).map(|p| p.id));
        }
    }
    let mut ancestors: HashSet<u64> = HashSet::new();
    for &id in &chosen {
        let mut up = parent_of.get(&id).copied();
        // Each folder once: a parent loop in a bad read ends too.
        while let Some(folder) = up.filter(|f| ancestors.insert(*f)) {
            up = parent_of.get(&folder).copied();
        }
    }
    chosen.extend(ancestors);

    // Depth first in Music's order, from the top: a folder before what it
    // holds. Each playlist is under one parent, and a parent loop can't be
    // reached from the top, so none is met twice.
    let mut order: Vec<&MusicPlaylist> = Vec::with_capacity(chosen.len());
    let mut walk: Vec<&MusicPlaylist> = children.get(&None).into_iter().flatten().rev().copied().collect();
    while let Some(p) = walk.pop() {
        if chosen.contains(&p.id) {
            order.push(p);
            walk.extend(children.get(&Some(p.id)).into_iter().flatten().rev().copied());
        }
    }

    // Each track looked up once, however many playlists hold it.
    let mut matched: HashMap<u64, Option<u64>> = HashMap::new();
    let mut adding: HashSet<&Path> = HashSet::new();
    let mut to_add: Vec<PathBuf> = Vec::new();
    let nodes = order
        .into_iter()
        .map(|p| {
            let folder = p.kind == MusicPlaylistKind::Folder;
            let mut node = MusicNode {
                pid: p.id,
                parent: parent_of.get(&p.id).copied(),
                name: p.name.clone(),
                folder,
                entries: Vec::new(),
                not_downloaded: Vec::new(),
                unmatched: Vec::new(),
            };
            // A folder's own list is Music's union of its children: not written.
            if folder {
                return node;
            }
            for track in &p.items {
                let Some(Some(path)) = snapshot.files.get(track) else {
                    node.not_downloaded.push(*track);
                    continue;
                };
                if let Some(id) = *matched.entry(*track).or_insert_with(|| collection(path)) {
                    node.entries.push(id);
                } else {
                    node.unmatched.push(path.clone());
                    if adding.insert(path) {
                        to_add.push(path.clone());
                    }
                }
            }
            node
        })
        .collect();
    MusicExport { pids, nodes, to_add }
}

/// [`plan`] against the Collection: a file is its track when the library
/// holds that path, by [`rbl_core::path_key`] as the iTunes view matches it
/// (case, and composed or decomposed accents; every other character counts). A copy of the song at another path is not that
/// track (`music-to-usb.md` §3).
pub fn plan_in(snapshot: &MusicSnapshot, picks: &[u64], library: &rbl_index::Library) -> MusicExport {
    plan(snapshot, picks, &|path| library.row_for_path(path).and_then(|row| library.ids.get(row as usize).copied()))
}

/// What the sync path must never name (§2, rule 1), spelled in parts:
/// `music_link`'s own test allows the sender's name in one file only.
#[cfg(test)]
pub(crate) const NO_SEND: [&str; 5] = [concat!("music_", "sender"), "music_link::run", concat!("send_", "change"), "music_firewall", "step_music"];

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "test fixtures")]
mod tests {
    use super::*;

    fn list(id: u64, parent: Option<u64>, name: &str, kind: MusicPlaylistKind, items: &[u64]) -> MusicPlaylist {
        MusicPlaylist { id, parent, name: name.into(), kind, items: items.to_vec() }
    }

    /// DJ (folder) holds HOUSE and Warm (folder), which holds Deep; Disco
    /// is at the top, and Smart is a smart playlist.
    fn snapshot() -> MusicSnapshot {
        use MusicPlaylistKind::{Folder, Playlist, Smart};
        let playlists = vec![
            list(0x10, None, "DJ", Folder, &[]),
            list(0x11, Some(0x10), "HOUSE", Playlist, &[1, 2, 1, 3, 4]),
            list(0x12, Some(0x10), "Warm", Folder, &[]),
            list(0x13, Some(0x12), "Deep", Playlist, &[2, 5]),
            list(0x20, None, "Disco", Playlist, &[5, 4]),
            list(0x30, None, "Smart", Smart, &[1]),
        ];
        // 1 and 2 in the Collection; 3 a file not in it; 4 not downloaded;
        // 5 another file not in it.
        let files = HashMap::from([
            (1, Some(PathBuf::from("/m/one.mp3"))),
            (2, Some(PathBuf::from("/m/two.mp3"))),
            (3, Some(PathBuf::from("/m/three.mp3"))),
            (4, None),
            (5, Some(PathBuf::from("/m/five.mp3"))),
        ]);
        MusicSnapshot { playlists, files }
    }

    fn collection(path: &Path) -> Option<u64> {
        match path.to_str()? {
            "/m/one.mp3" => Some(101),
            "/m/two.mp3" => Some(102),
            _ => None,
        }
    }

    fn names(export: &MusicExport) -> Vec<&str> {
        export.nodes.iter().map(|n| n.name.as_str()).collect()
    }

    #[test]
    fn a_playlist_keeps_copies_and_lists_what_is_not_downloaded_or_not_in_the_collection() {
        let export = plan(&snapshot(), &[0x11], &collection);
        assert_eq!(names(&export), ["DJ", "HOUSE"], "its folder comes with it");
        let house = &export.nodes[1];
        assert_eq!(house.entries, [101, 102, 101], "a copy at each of its places; the unmatched left out");
        assert_eq!(house.shown(), 4, "every entry with a file, matched or not");
        assert_eq!(house.not_downloaded, [4]);
        assert_eq!(house.unmatched, [PathBuf::from("/m/three.mp3")]);
        assert_eq!(house.parent, Some(0x10));
        assert_eq!(export.to_add, [PathBuf::from("/m/three.mp3")]);
        assert!(export.nodes[0].folder && export.nodes[0].parent.is_none() && export.nodes[0].entries.is_empty());
    }

    #[test]
    fn a_folder_brings_everything_under_it_in_music_order_each_after_its_parent() {
        let export = plan(&snapshot(), &[0x10], &collection);
        assert_eq!(names(&export), ["DJ", "HOUSE", "Warm", "Deep"]);
        let deep = export.nodes.iter().find(|n| n.name == "Deep").unwrap();
        assert_eq!((deep.parent, deep.entries.as_slice()), (Some(0x12), &[102][..]));
        for (at, node) in export.nodes.iter().enumerate() {
            if let Some(parent) = node.parent {
                assert!(export.nodes[..at].iter().any(|n| n.pid == parent && n.folder), "{} after its folder", node.name);
            }
        }
    }

    #[test]
    fn a_playlist_picked_itself_and_through_its_folder_is_planned_once() {
        let export = plan(&snapshot(), &[0x13, 0x10, 0x13, 0x11], &collection);
        assert_eq!(names(&export), ["DJ", "HOUSE", "Warm", "Deep"]);
        // A file two playlists share is added once.
        let export = plan(&snapshot(), &[0x13, 0x20], &collection);
        assert_eq!(export.to_add, [PathBuf::from("/m/five.mp3")]);
        assert_eq!(names(&export), ["DJ", "Warm", "Deep", "Disco"]);
    }

    #[test]
    fn a_smart_playlist_is_written_like_a_plain_one_and_a_pick_the_read_lacks_is_left_out() {
        let export = plan(&snapshot(), &[0x30, 0x99], &collection);
        assert_eq!(names(&export), ["Smart"]);
        assert_eq!(export.nodes[0].entries, [101]);
        // Every playlist the read holds is named, picked or not: gone means not in it.
        assert_eq!(export.pids.len(), 6);
        assert!(!export.pids.contains(&0x99));
        assert_eq!(plan(&snapshot(), &[], &collection).nodes, []);
    }

    #[test]
    fn a_parent_the_read_does_not_list_counts_as_the_top() {
        let mut snap = snapshot();
        snap.playlists.push(list(0x40, Some(0x77), "Orphan", MusicPlaylistKind::Playlist, &[1]));
        let export = plan(&snap, &[0x40], &collection);
        assert_eq!(names(&export), ["Orphan"]);
        assert_eq!(export.nodes[0].parent, None);
    }

    #[test]
    fn the_collection_is_matched_by_the_folded_path_only() {
        use rbl_index::testing::{library_from, TestTrack};
        let library = library_from(&[
            TestTrack { id: 7, path: "/m/One.MP3", ..TestTrack::default() },
            TestTrack { id: 8, path: "/dj/two.mp3", ..TestTrack::default() },
        ]);
        let export = plan_in(&snapshot(), &[0x11], &library);
        let house = &export.nodes[1];
        assert_eq!(house.entries, [7, 7], "case folded");
        assert!(house.unmatched.contains(&PathBuf::from("/m/two.mp3")), "a copy at another path is not that track");
    }

    #[test]
    fn nothing_here_can_send_to_music() {
        // A sync reads Music and never writes it (music-to-usb.md §2 rule 1).
        let source = include_str!("music_export.rs");
        let code = &source[..source.find("#[cfg(test)]").unwrap()];
        for forbidden in NO_SEND {
            assert!(!code.contains(forbidden), "music_export names {forbidden}");
        }
    }

    #[test]
    fn a_parent_loop_in_a_bad_read_ends() {
        let mut snap = snapshot();
        snap.playlists.push(list(0x50, Some(0x51), "A", MusicPlaylistKind::Folder, &[]));
        snap.playlists.push(list(0x51, Some(0x50), "B", MusicPlaylistKind::Folder, &[]));
        snap.playlists.push(list(0x52, Some(0x50), "In", MusicPlaylistKind::Playlist, &[1]));
        let export = plan(&snap, &[0x52], &collection);
        assert_eq!(export.nodes, [], "left out, not looped");
        assert!(export.pids.contains(&0x52), "and not gone");
    }

    #[test]
    fn an_empty_folder_a_list_with_nothing_downloaded_and_picks_out_of_order() {
        let mut snap = snapshot();
        snap.playlists.push(list(0x60, None, "Empty", MusicPlaylistKind::Folder, &[]));
        snap.playlists.push(list(0x61, None, "Cloud", MusicPlaylistKind::Playlist, &[4, 4]));
        let export = plan(&snap, &[0x61, 0x60, 0x20, 0x13], &collection);
        assert_eq!(names(&export), ["DJ", "Warm", "Deep", "Disco", "Empty", "Cloud"], "Music's order, whatever the picks' order");
        let cloud = export.nodes.iter().find(|n| n.name == "Cloud").unwrap();
        assert_eq!((cloud.shown(), cloud.not_downloaded.as_slice()), (0, &[4, 4][..]), "a drop to 0 is a count, not a missing node");
        assert!(export.nodes.iter().any(|n| n.name == "Empty" && n.folder));
    }

    #[test]
    fn a_playlist_named_as_a_parent_puts_its_child_at_the_top() {
        let mut snap = snapshot();
        snap.playlists.push(list(0x70, Some(0x20), "Under Disco", MusicPlaylistKind::Playlist, &[1]));
        let export = plan(&snap, &[0x70], &collection);
        assert_eq!(export.nodes.iter().map(|n| (n.name.as_str(), n.parent)).collect::<Vec<_>>(), [("Under Disco", None)]);
    }
}
