//! What one stick does with its Music playlists at a sync
//! (`docs/plans/music-to-usb.md` §5 and §6): which come off, which stay as
//! the stick has them, and what to ask first.
//!
//! Pure: it compares the sync's one read of Music with a stick's manifest
//! and the person's answers. It never talks to Music (§2, rule 1).

use std::collections::{BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::music_export::MusicExport;

/// The Music side of a sync, as the window asks for it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicRequest {
    /// The Music playlists and folders ticked for the sync, as node ids
    /// (`music:` and the persistent ID). Shared by every stick.
    #[serde(default)]
    pub picks: Vec<String>,
    /// Every playlist in the window's read of Music, ticked or not, shown or
    /// left out by Choose Playlists, as node ids: only one of these can be
    /// unticked. One missing from that read (iCloud hiding it) stays as the
    /// stick has it (§2, rule 5).
    #[serde(default)]
    pub offered: Vec<String>,
    /// Each stick's instruction, by mount point. A stick without one keeps
    /// every Music playlist it has (§2, rule 6).
    #[serde(default)]
    pub sticks: HashMap<String, MusicOnStick>,
}

impl MusicRequest {
    /// The picks as persistent IDs; anything else is left out.
    pub fn pick_ids(&self) -> Vec<u64> {
        self.picks.iter().filter_map(|id| crate::itunes_link::parse_node_id(id)).collect()
    }

    /// The playlists the window showed, as persistent IDs.
    pub fn offered_ids(&self) -> HashSet<u64> {
        self.offered.iter().filter_map(|id| crate::itunes_link::parse_node_id(id)).collect()
    }

    /// `stick`'s instruction: `KeepAll` when the window sent none.
    pub fn for_stick(&self, stick: &str) -> MusicOnStick {
        self.sticks.get(stick).cloned().unwrap_or_default()
    }
}

/// What one stick does with the Music playlists its manifest names (§5,
/// "The per-stick instruction").
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MusicOnStick {
    /// The window showed Music: what is not picked comes off, after §6's
    /// checks and these answers.
    Picks {
        #[serde(default)]
        answers: Vec<Answer>,
    },
    /// The window couldn't show Music (the link off or not loaded, Windows):
    /// every Music node on the stick stays as it is.
    #[default]
    KeepAll,
}

/// What the person chose for one Music playlist on one stick, and Music's
/// count the question showed (0 for one gone).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    #[serde(with = "crate::itunes_link::hex_id")]
    pub pid: u64,
    pub choice: Choice,
    pub after: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Choice {
    /// *Keep the Stick's Version* / *Keep Them on the Stick*.
    Keep,
    /// *Sync Anyway*.
    SyncAnyway,
    /// *Remove Them*.
    Remove,
}

/// What the sync's one read of Music says, for §6's checks.
#[derive(Debug, Clone, Default)]
pub struct MusicRead {
    /// Every playlist and folder the read holds: gone means not in here,
    /// never "not picked".
    pub pids: HashSet<u64>,
    /// Each picked playlist the export writes, and its shown count.
    pub shown: HashMap<u64, u32>,
    /// Playlists rbxport holds after a shrink alert: these ask whatever the
    /// counts.
    pub held: HashSet<u64>,
    /// Picks the read holds that the export couldn't place (a parent loop in
    /// a bad read): kept as the stick has them, never taken for unticked.
    pub unplaced: HashSet<u64>,
    /// The playlists the window showed: one not picked is unticked only
    /// when it is in here.
    pub offered: HashSet<u64>,
}

impl MusicRead {
    pub fn of(export: &MusicExport, picks: &[u64], offered: HashSet<u64>, held: HashSet<u64>) -> Self {
        let placed: HashSet<u64> = export.nodes.iter().map(|n| n.pid).collect();
        Self {
            pids: export.pids.clone(),
            shown: export.nodes.iter().filter(|n| !n.folder).map(|n| (n.pid, u32::try_from(n.shown()).unwrap_or(u32::MAX))).collect(),
            held,
            unplaced: picks.iter().copied().filter(|pid| export.pids.contains(pid) && !placed.contains(pid)).collect(),
            offered,
        }
    }
}

/// A Music playlist a stick holds, by its manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnStick {
    pub pid: u64,
    pub name: String,
    /// What the last sync left on it; `None` in a record without one.
    pub count: Option<u32>,
}

/// The Music playlists (not folders, not the iTunes folder) `manifest`
/// names, in its order.
pub fn on_stick(manifest: &rbl_export::Manifest) -> Vec<OnStick> {
    manifest
        .playlists
        .iter()
        .filter(|p| !p.folder && !p.device_only)
        .filter_map(|p| p.music.filter(|pid| *pid != 0).map(|pid| OnStick { pid, name: p.name.clone(), count: p.music_count }))
        .collect()
}

/// A question for one playlist on one stick, asked before anything is
/// written (§6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    #[serde(with = "crate::itunes_link::hex_id")]
    pub pid: u64,
    pub name: String,
    pub kind: QuestionKind,
    /// The songs the stick got at its last sync.
    pub before: u32,
    /// Music's count now: what an answer carries back as `after`.
    pub after: u32,
    /// Held after a shrink alert, whatever the counts.
    pub held: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum QuestionKind {
    /// Far fewer songs than the stick has: *Sync Anyway* / *Keep the
    /// Stick's Version*.
    Drop,
    /// One of several gone from Music in one read: *Remove Them* / *Keep
    /// Them on the Stick*.
    Gone,
}

/// What a stick does with its Music playlists.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Judgement {
    /// Kept as the stick has them: the answered *Keep*s, and every question
    /// without an answer that still holds.
    pub keep: BTreeSet<u64>,
    /// The questions no answer settles. Each is in `keep`: the estimate asks
    /// them, and a sync that meets one keeps it and says so.
    pub questions: Vec<Question>,
}

/// §6's checks for one stick: the drop rule and a hold against the stick's
/// counts, and more than one gone at once, each settled by an answer that
/// still holds. A playlist neither picked nor gone comes off when the
/// window showed it (unticked), and is kept when it didn't;
/// exactly one gone comes off; more are kept until answered.
pub fn judge(stick: &[OnStick], read: &MusicRead, answers: &[Answer]) -> Judgement {
    let mut out = Judgement::default();
    let mut gone: Vec<&OnStick> = Vec::new();
    // Every one gone in this read, answered or not: a loss that grows while
    // the person answers is still more than one.
    let gone_now = stick.iter().filter(|p| !read.pids.contains(&p.pid)).count();
    for p in stick {
        let answer = answers.iter().find(|a| a.pid == p.pid);
        if answer.is_some_and(|a| a.choice == Choice::Keep) || read.unplaced.contains(&p.pid) {
            out.keep.insert(p.pid);
            continue;
        }
        if !read.pids.contains(&p.pid) {
            // *Remove* stands while it is still gone.
            if !answer.is_some_and(|a| a.choice == Choice::Remove) {
                gone.push(p);
            }
            continue;
        }
        // Not picked: unticked, so it comes off, if the window showed it.
        // One it didn't show was never offered for unticking: kept.
        let Some(&after) = read.shown.get(&p.pid) else {
            if !read.offered.contains(&p.pid) {
                out.keep.insert(p.pid);
            }
            continue;
        };
        let held = read.held.contains(&p.pid);
        let dropped = p.count.is_some_and(|before| crate::music_link::shrank(u64::from(before), u64::from(after)));
        if !held && !dropped {
            continue;
        }
        // *Sync Anyway* stands while Music shows no fewer than it did.
        if answer.is_some_and(|a| a.choice == Choice::SyncAnyway && after >= a.after) {
            continue;
        }
        out.keep.insert(p.pid);
        out.questions.push(Question { pid: p.pid, name: p.name.clone(), kind: QuestionKind::Drop, before: p.count.unwrap_or(0), after, held });
    }
    // One gone is a delete in Music; several at once look like iCloud's
    // loss of September 2026, and ask about each not answered yet.
    if gone_now > 1 {
        for p in gone {
            out.keep.insert(p.pid);
            out.questions.push(Question { pid: p.pid, name: p.name.clone(), kind: QuestionKind::Gone, before: p.count.unwrap_or(0), after: 0, held: false });
        }
    }
    out
}

/// What a stick's sync did, or would do, with Music: the window's list
/// after a sync, and its questions before one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicStickDto {
    /// Music couldn't be read: every Music playlist on the stick was kept as
    /// it was.
    pub unreadable: bool,
    /// For the estimate, what to ask; for a sync, what it kept for want of
    /// an answer ("Music changed while syncing").
    pub questions: Vec<Question>,
    /// Files no Collection track has, for the playlists written to this
    /// stick: what *Add and Sync* adds.
    pub to_add: Vec<String>,
    /// The Music playlists written, in order.
    pub playlists: Vec<MusicWrittenDto>,
    /// Kept as the stick has them.
    pub kept: Vec<MusicNamedDto>,
    /// Taken off: unticked, or gone from Music.
    pub removed: Vec<MusicNamedDto>,
    /// Songs a player added on the stick to a Music playlist, which this
    /// sync took off it.
    pub stick_additions: Vec<MusicStickAdditionDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicWrittenDto {
    #[serde(with = "crate::itunes_link::hex_id")]
    pub pid: u64,
    pub name: String,
    pub songs: u32,
    /// Entries with no file on this Mac, by track persistent ID.
    #[serde(with = "crate::itunes_link::hex_list")]
    pub not_downloaded: Vec<u64>,
    /// Files no Collection track has, left out.
    pub not_added: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicNamedDto {
    #[serde(with = "crate::itunes_link::hex_id")]
    pub pid: u64,
    pub name: String,
}

impl From<&OnStick> for MusicNamedDto {
    fn from(p: &OnStick) -> Self {
        Self { pid: p.pid, name: p.name.clone() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicStickAdditionDto {
    pub name: String,
    pub songs: usize,
}

/// The stick's report for `judgement` of `stick` against `export`.
pub fn report(export: &MusicExport, stick: &[OnStick], judgement: &Judgement) -> MusicStickDto {
    let mut seen = HashSet::new();
    let written: Vec<_> = export.nodes.iter().filter(|n| !n.folder && !judgement.keep.contains(&n.pid)).collect();
    MusicStickDto {
        questions: judgement.questions.clone(),
        to_add: written
            .iter()
            .flat_map(|n| &n.unmatched)
            .filter(|path| seen.insert(*path))
            .map(|path| path.to_string_lossy().into_owned())
            .collect(),
        playlists: written
            .iter()
            .map(|n| MusicWrittenDto {
                pid: n.pid,
                name: n.name.clone(),
                songs: u32::try_from(n.entries.len()).unwrap_or(u32::MAX),
                not_downloaded: n.not_downloaded.clone(),
                not_added: n.unmatched.iter().map(|p| p.to_string_lossy().into_owned()).collect(),
            })
            .collect(),
        kept: stick.iter().filter(|p| judgement.keep.contains(&p.pid)).map(MusicNamedDto::from).collect(),
        removed: stick
            .iter()
            .filter(|p| !judgement.keep.contains(&p.pid) && !written.iter().any(|n| n.pid == p.pid))
            .map(MusicNamedDto::from)
            .collect(),
        ..MusicStickDto::default()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "test fixtures")]
mod tests {
    use super::*;

    fn stick() -> Vec<OnStick> {
        [(1, "HOUSE", 64), (2, "Disco", 10), (3, "Techno", 30), (4, "Warm", 5)]
            .into_iter()
            .map(|(pid, name, count)| OnStick { pid, name: name.into(), count: Some(count) })
            .collect()
    }

    /// Music holds all four, each with the count the stick has.
    fn read() -> MusicRead {
        MusicRead {
            pids: [1, 2, 3, 4, 99].into(),
            shown: [(1, 64), (2, 10), (3, 30), (4, 5)].into(),
            offered: [1, 2, 3, 4].into(),
            ..MusicRead::default()
        }
    }

    fn answer(pid: u64, choice: Choice, after: u32) -> Answer {
        Answer { pid, choice, after }
    }

    #[test]
    fn nothing_changed_writes_everything_and_an_unticked_playlist_comes_off() {
        assert_eq!(judge(&stick(), &read(), &[]), Judgement::default());
        let mut read = read();
        read.shown.remove(&2);
        assert_eq!(judge(&stick(), &read, &[]), Judgement::default(), "Disco is not kept: it comes off");
    }

    #[test]
    fn a_playlist_the_window_did_not_show_is_kept_not_unticked() {
        // iCloud hid Disco when the window read Music; it is back for the
        // sync's read, not picked: never offered, so it stays.
        let mut read = read();
        read.shown.remove(&2);
        read.offered.remove(&2);
        let judged = judge(&stick(), &read, &[]);
        assert_eq!((judged.keep, judged.questions), (BTreeSet::from([2]), Vec::new()));
    }

    #[test]
    fn a_big_drop_asks_and_is_kept_until_answered() {
        let mut read = read();
        read.shown.insert(1, 3);
        let judged = judge(&stick(), &read, &[]);
        assert_eq!(judged.keep, BTreeSet::from([1]));
        assert_eq!(judged.questions, [Question { pid: 1, name: "HOUSE".into(), kind: QuestionKind::Drop, before: 64, after: 3, held: false }]);
        // Sync Anyway at 3 stands at 3 or more; a further drop is kept again.
        assert_eq!(judge(&stick(), &read, &[answer(1, Choice::SyncAnyway, 3)]), Judgement::default());
        read.shown.insert(1, 2);
        assert_eq!(judge(&stick(), &read, &[answer(1, Choice::SyncAnyway, 3)]).keep, BTreeSet::from([1]));
        // Keep the Stick's Version: kept, nothing asked.
        let kept = judge(&stick(), &read, &[answer(1, Choice::Keep, 2)]);
        assert_eq!((kept.keep, kept.questions), (BTreeSet::from([1]), Vec::new()));
    }

    #[test]
    fn growth_and_a_small_loss_do_not_ask_and_a_held_playlist_does() {
        let mut read = read();
        read.shown.insert(1, 200);
        read.shown.insert(3, 25);
        assert_eq!(judge(&stick(), &read, &[]), Judgement::default());
        // Small playlists: more than half of 4 or more.
        read.shown.insert(4, 2);
        assert_eq!(judge(&stick(), &read, &[]).keep, BTreeSet::from([4]));
        read.shown.insert(4, 5);
        read.held.insert(2);
        let judged = judge(&stick(), &read, &[]);
        assert_eq!(judged.keep, BTreeSet::from([2]));
        assert!(judged.questions[0].held);
    }

    #[test]
    fn one_gone_comes_off_and_more_ask() {
        let mut read = read();
        read.pids.remove(&2);
        assert_eq!(judge(&stick(), &read, &[]), Judgement::default(), "one gone: a delete in Music");
        read.pids.remove(&3);
        let judged = judge(&stick(), &read, &[]);
        assert_eq!(judged.keep, BTreeSet::from([2, 3]));
        assert!(judged.questions.iter().all(|q| q.kind == QuestionKind::Gone && q.after == 0));
        // Remove Them stands while they are still gone.
        assert_eq!(judge(&stick(), &read, &[answer(2, Choice::Remove, 0), answer(3, Choice::Remove, 0)]), Judgement::default());
        assert_eq!(judge(&stick(), &read, &[answer(2, Choice::Keep, 0), answer(3, Choice::Keep, 0)]).keep, BTreeSet::from([2, 3]));
        // A loss that grows while the person answers: the third gone is
        // still one of several, and asks.
        let mut more = read.clone();
        more.pids.remove(&4);
        let judged = judge(&stick(), &more, &[answer(2, Choice::Remove, 0), answer(3, Choice::Remove, 0)]);
        assert_eq!((judged.keep, judged.questions.len()), (BTreeSet::from([4]), 1));
        // Back in Music after Remove: written as any other pick.
        read.pids.insert(2);
        assert_eq!(judge(&stick(), &read, &[answer(2, Choice::Remove, 0)]), Judgement::default());
    }

    #[test]
    fn a_pick_the_read_could_not_place_is_kept_not_unticked() {
        let mut read = read();
        read.shown.remove(&3);
        read.unplaced.insert(3);
        assert_eq!(judge(&stick(), &read, &[]).keep, BTreeSet::from([3]));
    }

    #[test]
    fn a_record_without_a_count_never_asks() {
        let stick = vec![OnStick { pid: 1, name: "HOUSE".into(), count: None }];
        let mut read = read();
        read.shown.insert(1, 0);
        assert_eq!(judge(&stick, &read, &[]), Judgement::default());
    }

    #[test]
    fn the_request_parses_and_absence_keeps_everything() {
        let request: MusicRequest = serde_json::from_str(
            r#"{"picks":["music:0000000000000011","bogus"],"offered":["music:0000000000000011","music:0000000000000020"],"sticks":{"/Volumes/A":{"kind":"picks","answers":[{"pid":"0000000000000011","choice":"syncAnyway","after":3}]},"/Volumes/B":{"kind":"keepAll"}}}"#,
        )
        .unwrap();
        assert_eq!(request.pick_ids(), [0x11]);
        assert_eq!(request.offered_ids(), HashSet::from([0x11, 0x20]));
        let old: MusicRequest = serde_json::from_str(r#"{"picks":[],"sticks":{}}"#).unwrap();
        assert!(old.offered_ids().is_empty(), "no list: nothing was offered, so nothing is unticked");
        assert_eq!(request.for_stick("/Volumes/A"), MusicOnStick::Picks { answers: vec![answer(0x11, Choice::SyncAnyway, 3)] });
        assert_eq!(request.for_stick("/Volumes/B"), MusicOnStick::KeepAll);
        assert_eq!(request.for_stick("/Volumes/C"), MusicOnStick::KeepAll, "no instruction: keep every Music node");
    }

    #[test]
    fn nothing_here_or_in_the_sync_commands_can_send_to_music() {
        // A sync reads Music and never writes it (music-to-usb.md §2 rule 1).
        let commands = include_str!("commands.rs");
        let sync = |name: &str| {
            let start = commands.find(&format!("fn {name}")).unwrap();
            let end = commands[start..].find("\n}\n").unwrap();
            &commands[start..start + end]
        };
        let source = include_str!("music_sync.rs");
        let method = |name: &str| {
            let start = commands.find(&format!("fn {name}")).unwrap();
            let end = commands[start..].find("\n    }\n").unwrap();
            &commands[start..start + end]
        };
        let parts = [
            &source[..source.find("#[cfg(test)]").unwrap()],
            sync("sync_devices"), sync("estimate_sync"), sync("sync_one_device"), sync("music_part"),
            sync("write_export_registered"), sync("write_export_with_phase"),
            method("for_sync"), method("for_stick_inspected"), method("music_for_stick"), method("without_kept"), method("without_music"),
        ];
        for code in parts {
            for forbidden in crate::music_export::NO_SEND {
                assert!(!code.contains(forbidden), "the sync names {forbidden}");
            }
        }
    }
}
