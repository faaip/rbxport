//! A row's own entry in a playlist (docs/plans/music-app-live-link.md §9.9).
//!
//! A playlist can hold one track twice, and both rows share the track's id,
//! so a selection by id cannot tell the copies apart. A row of a view of one
//! playlist therefore carries its entry as well:
//!
//! ```text
//! entry:<list>:<count>:<hash>:<position>:<id>
//! ```
//!
//! `list` is the playlist; `count` and `hash` are its entry count and the
//! hash of its ordered tracks, from the read the view was built from;
//! `position` is the entry's place in the playlist's own order; `id` is the
//! row's id, last, so a `file:` id with `:` in it still parses. The key
//! survives a sort or a search and goes stale as soon as the playlist
//! changes, so a key resolves to the entry that was clicked or to nothing.

/// What every entry key starts with. No row id does: library ids are
/// numbers and loose files are `file:`.
pub const PREFIX: &str = "entry:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryKey {
    pub list: String,
    pub count: u64,
    pub hash: String,
    pub position: u32,
    pub id: String,
}

impl EntryKey {
    #[must_use]
    pub fn format(&self) -> String {
        format!("{PREFIX}{}:{}:{}:{}:{}", self.list, self.count, self.hash, self.position, self.id)
    }

    /// The key `text` names, or None for anything else: a plain id, or a key
    /// with a part missing or malformed.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.strip_prefix(PREFIX)?.splitn(5, ':');
        let list = parts.next().filter(|s| !s.is_empty())?.to_owned();
        let count = parts.next()?.parse().ok()?;
        let hash = parts.next().filter(|s| !s.is_empty())?.to_owned();
        let position = parts.next()?.parse().ok()?;
        let id = parts.next().filter(|s| !s.is_empty())?.to_owned();
        let key = Self { list, count, hash, position, id };
        // Only the one spelling `format` makes: no `+4` or `03`.
        (key.format() == text).then_some(key)
    }
}

/// The entry key of a rekordbox playlist view's row at view `position`,
/// whose id is `id`; None for any other view.
#[must_use]
pub fn of_view_row(view: &rbl_index::View, position: usize, id: &str) -> Option<String> {
    let base = view.entry_base()?;
    Some(
        EntryKey { list: base.list.clone(), count: base.count, hash: base.hash.clone(), position: view.entry_position(position)?, id: id.to_owned() }
            .format(),
    )
}

/// What a keyed edit of the rekordbox playlist `playlist` names: refused
/// (None) unless every key parses, names `playlist`, and all share one
/// count and hash. A plain track id is no key: an edit by track would act on
/// every copy of it, which is what keys are for.
#[must_use]
pub fn playlist_refs(playlist: &str, keys: &[String]) -> Option<(rbl_db::write::EntryState, Vec<rbl_db::write::EntryRef>)> {
    let keys = keys.iter().map(|key| EntryKey::parse(key)).collect::<Option<Vec<_>>>()?;
    let first = keys.first()?;
    let state = rbl_db::write::EntryState { count: first.count, hash: first.hash.clone() };
    keys.iter()
        .map(|key| {
            (key.list == playlist && key.count == state.count && key.hash == state.hash)
                .then(|| rbl_db::write::EntryRef { position: key.position, content: key.id.clone() })
        })
        .collect::<Option<Vec<_>>>()
        .map(|refs| (state, refs))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a fixture that must parse")]
mod tests {
    use super::*;

    /// The same string is parsed by the window (src/lib/selection.test.ts).
    pub const FIXTURE: &str = "entry:00000000000000A1:4:0123456789ABCDEF:3:file:/Music/a:b.mp3";

    #[test]
    fn a_key_round_trips_and_a_file_id_may_hold_colons() {
        let key = EntryKey::parse(FIXTURE).unwrap();
        assert_eq!(
            key,
            EntryKey { list: "00000000000000A1".into(), count: 4, hash: "0123456789ABCDEF".into(), position: 3, id: "file:/Music/a:b.mp3".into() }
        );
        assert_eq!(key.format(), FIXTURE);
    }

    #[test]
    fn a_keyed_edit_names_one_playlist_in_one_state() {
        let key = |list: &str, hash: &str, position: u32, id: &str| format!("entry:{list}:3:{hash}:{position}:{id}");
        let (state, refs) = playlist_refs("9", &[key("9", "AA", 2, "7"), key("9", "AA", 0, "7")]).unwrap();
        assert_eq!(state, rbl_db::write::EntryState { count: 3, hash: "AA".into() });
        assert_eq!(refs.iter().map(|r| (r.position, r.content.as_str())).collect::<Vec<_>>(), [(2, "7"), (0, "7")]);
        // Another playlist, a mixed state, a plain id, nothing: refused.
        assert!(playlist_refs("8", &[key("9", "AA", 2, "7")]).is_none());
        assert!(playlist_refs("9", &[key("9", "AA", 2, "7"), key("9", "BB", 0, "7")]).is_none());
        assert!(playlist_refs("9", &[key("9", "AA", 2, "7"), "7".into()]).is_none());
        assert!(playlist_refs("9", &[]).is_none());
    }

    #[test]
    fn anything_else_is_no_key() {
        for text in ["12345", "file:/x.mp3", "entry:", "entry:A1:4:H:3:", "entry:A1:x:H:3:5", "entry:A1:4:H:-1:5", "entry::4:H:3:5", "entry:A1:+4:H:3:5", "entry:A1:4:H:03:5"] {
            assert_eq!(EntryKey::parse(text), None, "{text}");
        }
    }
}
