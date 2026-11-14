//! One row, one entry (docs/plans/music-app-live-link.md §9.9): the index
//! and every keyed write must read a playlist's entries the same way, or a
//! key made from the index would be refused by the writer, or worse, mean
//! another entry. Built on the writer's fixture and indexed from it, with a
//! tied track number and a membership whose track is gone.
#![allow(clippy::pedantic, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use rbl_db::fixture::{self, track_id, Shape};
use rbl_db::write::{Writer, ROOT};
use rbl_db::{Library as Db, OpenMode};
use rbl_index::{SortColumn, TrackSource, ViewSpec};

#[test]
fn the_index_and_the_writer_agree_on_a_playlists_entries() {
    let dir = tempfile::tempdir().unwrap();
    let location = fixture::build(dir.path(), Shape::default()).expect("build the fixture");
    let mut writer = Writer::open(location.clone(), dir.path().join("backups")).expect("open for writing");
    let list = writer.create_playlist("Set", ROOT).unwrap();
    writer.add_tracks(&list, &[track_id(0), track_id(1), track_id(2), track_id(3)]).unwrap();
    writer.add_tracks_with_undo(&list, &[track_id(1)], true).unwrap();
    let conn = writer.library().connection();
    let rows: Vec<String> = conn
        .prepare("SELECT ID FROM djmdSongPlaylist WHERE PlaylistID = ?1 AND rb_local_deleted = 0 ORDER BY TrackNo, ID")
        .unwrap()
        .query_map([&list], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    conn.execute("UPDATE djmdSongPlaylist SET TrackNo = 1 WHERE ID = ?1", [&rows[2]]).unwrap();
    conn.execute("UPDATE djmdSongPlaylist SET ContentID = 'gone' WHERE ID = ?1", [&rows[3]]).unwrap();
    // A track deleted from the collection: its membership stays, numeric.
    conn.execute("UPDATE djmdContent SET rb_local_deleted = 1 WHERE ID = ?1", [&track_id(0)]).unwrap();

    let entries = rbl_db::write::playlist_entries(writer.library().connection(), &list).unwrap();
    // Five rows: one renamed away, one whose track was deleted; three left.
    assert_eq!(entries.len(), 3);
    let state = rbl_db::write::EntryState::of(&entries);

    let db = Db::open(location, OpenMode::ReadOnly).expect("open read-only");
    let (library, _stats) = rbl_index::load(&db).expect("index");
    let index = library.playlists().ids.iter().position(|id| id.to_string() == list).expect("the playlist is indexed");
    let view = library.open_view(&ViewSpec {
        source: TrackSource::Playlist(index),
        sort: SortColumn::Title,
        descending: true,
        query: String::new(),
        filter: Default::default(),
    });
    let base = view.entry_base().expect("an ordinary playlist's view has entries");
    assert_eq!((base.list.as_str(), base.count, base.hash.as_str()), (list.as_str(), state.count, state.hash.as_str()));
    // However the view is sorted, each row's place names its own entry.
    for at in 0..view.len() {
        let position = view.entry_position(at).unwrap() as usize;
        let id = library.ids[view.rows[at] as usize].to_string();
        assert_eq!(entries[position].1, id, "row {at}");
    }
}
