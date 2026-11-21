//! The one check every Apple Event to Music passes before it is sent
//! (docs/plans/music-app-live-link.md, S1 and §8c item 3).
//!
//! Deleting a track from the Music library must be impossible from rbxport,
//! not merely unused. The typed operations cannot express it, and this module
//! holds the line again on the event itself: it sees exactly the descriptors
//! that will be sent, and accepts only the few precise shapes rbxport's
//! operations build. Anything it does not recognise is refused: an unknown
//! command, key form, container, property, parameter or descriptor type.
//!
//! **Removing** an entry from a playlist takes it off that playlist only; the
//! track stays in the library, in iCloud and on every device, and its file is
//! untouched. **Deleting from the library** would remove it everywhere. Only
//! the first can pass.
//!
//! A mutation names everything by database `id`, and each id is checked
//! against [`Facts`]: what a fresh read of the *same* Music process said a
//! moment ago. Music's dictionary gives the application its own `track`
//! elements, so a specifier that lost its playlist container could resolve
//! library-wide instead of failing; here every container is spelled out and
//! matched.
//!
//! The only way to get a [`CheckedRead`] is [`check_read`], and of a
//! [`CheckedChange`], [`check_change`]. The sender takes nothing else, and in
//! this phase it sends only [`CheckedRead`]s.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// A four-character code.
pub type Code = [u8; 4];

/// Codes from Music 1.5.6's dictionary (`com.apple.Music.sdef`) and
/// `AppleEvents.h` / `AEObjects.h`.
pub mod code {
    use super::Code;

    // Event classes and ids.
    pub const CORE: Code = *b"core";
    pub const HOOK: Code = *b"hook";
    pub const GET: Code = *b"getd";
    pub const COUNT: Code = *b"cnte";
    pub const EXISTS: Code = *b"doex";
    pub const DELETE: Code = *b"delo";
    pub const DUPLICATE: Code = *b"clon";
    pub const MOVE: Code = *b"move";
    pub const MAKE: Code = *b"crel";
    pub const SET: Code = *b"setd";
    pub const ADD: Code = *b"Add ";
    pub const EXPORT: Code = *b"Expt";

    // Parameters.
    pub const DIRECT: Code = *b"----";
    /// `to` of duplicate, move, add and export; `at` of make (keyAEInsertHere).
    pub const TO: Code = *b"insh";
    /// `to` of set (keyAEData).
    pub const DATA: Code = *b"data";
    /// `new` of make (keyAEObjectClass).
    pub const NEW: Code = *b"kocl";
    /// `with properties` of make (keyAEPropData).
    pub const PROPERTIES: Code = *b"prdt";
    /// `as` of export.
    pub const EXPORT_AS: Code = *b"pExF";

    // Classes.
    pub const SOURCE: Code = *b"cSrc";
    pub const LIBRARY_PLAYLIST: Code = *b"cLiP";
    pub const USER_PLAYLIST: Code = *b"cUsP";
    pub const FOLDER_PLAYLIST: Code = *b"cFoP";
    pub const TRACK: Code = *b"cTrk";
    pub const PLAYLIST: Code = *b"cPly";
    /// cProperty: the class of a property specifier.
    pub const PROPERTY: Code = *b"prop";

    // Key forms.
    pub const FORM_ID: Code = *b"ID  ";
    pub const FORM_PROPERTY: Code = *b"prop";
    pub const FORM_INDEX: Code = *b"indx";
    pub const FORM_NAME: Code = *b"name";
    pub const FORM_TEST: Code = *b"test";
    pub const FORM_RANGE: Code = *b"rang";
    pub const FORM_RELATIVE: Code = *b"rele";
    pub const FORM_WHOSE: Code = *b"whos";

    /// kAEEnd, the insertion position `end of`.
    pub const END: Code = *b"end ";

    /// typeRangeDescriptor's boundaries (keyAERangeStart, keyAERangeStop).
    pub const RANGE_START: Code = *b"star";
    pub const RANGE_STOP: Code = *b"stop";
    /// typeCurrentContainer: what a range's boundaries are counted in.
    pub const CURRENT_CONTAINER: Code = *b"ccnt";

    // Properties.
    pub const NAME: Code = *b"pnam";
    pub const ARTIST: Code = *b"pArt";
    pub const ALBUM: Code = *b"pAlb";
    pub const GENRE: Code = *b"pGen";
    pub const YEAR: Code = *b"pYr ";
    pub const RATING: Code = *b"pRte";
    pub const COMMENT: Code = *b"pCmt";
    pub const BPM: Code = *b"pBPM";
    pub const LOCATION: Code = *b"pLoc";
    pub const ENABLED: Code = *b"enbl";
    /// `id`, as a property.
    pub const ID: Code = *b"ID  ";
    pub const CLASS: Code = *b"pcls";
    pub const PERSISTENT_ID: Code = *b"pPIS";
    pub const SPECIAL_KIND: Code = *b"pSpK";
    pub const SMART: Code = *b"pSmt";
    pub const GENIUS: Code = *b"pGns";
    pub const PARENT: Code = *b"pPlP";
    /// A source's `kind`.
    pub const KIND: Code = *b"pKnd";
    pub const CLOUD_STATUS: Code = *b"pClS";

    // Enumerators.
    pub const SPECIAL_NONE: Code = *b"kNon";
    pub const SPECIAL_FOLDER: Code = *b"kSpF";
    pub const SPECIAL_LIBRARY: Code = *b"kSpL";
    pub const SPECIAL_MUSIC: Code = *b"kSpZ";
    pub const XML: Code = *b"kXML";
    /// The source kind `library`.
    pub const LIBRARY_SOURCE: Code = *b"kLib";
}

/// An Apple Event descriptor, as it will be sent.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Desc {
    /// typeNull: the application, as the outermost container.
    Null,
    /// typeSInt32. Wider values are refused by the sender.
    Int(i64),
    /// typeUnicodeText.
    Text(String),
    Bool(bool),
    /// typeEnumerated.
    Enum(Code),
    /// typeType.
    Type(Code),
    /// typeFileURL.
    File(PathBuf),
    List(Vec<Desc>),
    /// typeAERecord, keys in the order they are sent.
    Record(Vec<(Code, Desc)>),
    /// typeObjectSpecifier.
    Object(Box<ObjectSpecifier>),
    /// typeInsertionLoc: a position (`end`, `beginning`…) of an object.
    Insertion { object: Box<Desc>, position: Code },
    /// A record of another descriptor type: a `whose` comparison
    /// (typeCompDescriptor), a logical test. Only ever part of a read.
    Typed { kind: Code, fields: Vec<(Code, Desc)> },
    /// Any other descriptor type, as its type and bytes: `every` (typeAbsoluteOrdinal),
    /// a `whose` test, a range. Never part of a mutation.
    Other { kind: Code, data: Vec<u8> },
}

/// typeObjectSpecifier: `<class> <form> <key> of <container>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ObjectSpecifier {
    /// keyAEDesiredClass (`want`).
    pub class: Code,
    /// keyAEKeyForm (`form`).
    pub form: Code,
    /// keyAEKeyData (`seld`).
    pub key: Desc,
    /// keyAEContainer (`from`).
    pub container: Desc,
}

/// An Apple Event to Music. Target, return id and transaction are the
/// sender's; there are no other attributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppleEvent {
    pub class: Code,
    pub id: Code,
    pub direct: Option<Desc>,
    /// Other parameters, by keyword, in the order they are sent.
    pub params: Vec<(Code, Desc)>,
}

/// The Music process that answered the read, which must be the one written to:
/// a relaunch renumbers nothing in theory and is not trusted in practice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MusicProcess {
    pub pid: i32,
    /// Launch time in ms since the epoch, so a reused pid is not the same process.
    pub launched_ms: u64,
}

/// One playlist or folder as a fresh Apple Event read gave it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlaylistFacts {
    /// Its actual class (`class of`), not the one a specifier claims:
    /// `folder playlist` inherits from `user playlist`.
    pub class: Code,
    pub special_kind: Code,
    pub smart: bool,
    pub genius: bool,
    /// Ticked in Choose Playlists (itself, or through a ticked folder).
    pub ticked: bool,
    /// The `id` of each of its track entries, hidden ones included.
    pub entries: HashSet<i64>,
    /// `count of tracks`, read by Apple Event: cloud-only entries count.
    pub track_count: u64,
    /// For a folder, its child playlists of every kind (smart, unticked,
    /// empty), read with `whose parent`. `count of tracks` is no test for a
    /// folder: one holding only empty playlists has none.
    pub child_count: u64,
}

/// What a fresh read of Music said, from which every mutation's ids must come.
#[derive(Debug, Clone)]
pub struct Facts {
    pub process: MusicProcess,
    pub read_at: Instant,
    /// The `id` of the library source.
    pub library_source: i64,
    /// The `id` of the library playlist: only ever a container to duplicate
    /// tracks from or set their fields through, never one to delete from.
    pub library_playlist: i64,
    pub playlists: HashMap<i64, PlaylistFacts>,
    /// Library tracks that may be duplicated into a playlist, by `id`.
    pub tracks: HashSet<i64>,
    /// Library tracks whose details may be set: those in a ticked playlist.
    pub settable: HashSet<i64>,
    /// Files `add` may bring in, each checked by the caller to be a regular
    /// file Music can play (not FLAC or OGG).
    pub addable: HashSet<PathBuf>,
    /// Tracks whose file Music will not rename or move when their title,
    /// artist or album changes: outside Music's media folder, or with *Keep
    /// Music Media folder organized* off. Only these may have those fields
    /// set (§8a item 6); a track not known to stay put does not.
    pub files_stay_put: HashSet<i64>,
}

/// How old the facts may be when an event built from them is sent.
pub const MAX_FACT_AGE: Duration = Duration::from_secs(10);

/// Where and when an event is about to be sent.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    pub facts: &'a Facts,
    pub target: MusicProcess,
    pub now: Instant,
}

/// Why an event was not sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// A mutation with no fresh read behind it.
    NoFacts,
    StaleFacts,
    /// Music is not the process the facts were read from.
    WrongProcess,
    /// A command rbxport never sends.
    Command { class: Code, id: Code },
    /// A parameter, descriptor or specifier outside the shapes allowed.
    Shape(&'static str),
    /// A playlist or folder that is not a ticked, writable one.
    NotWritable(i64),
    /// A playlist with entries, or a folder with playlists in it.
    NotEmpty(i64),
    /// A track the read did not list.
    UnknownTrack(i64),
    /// An entry the read did not list for that playlist.
    NotAnEntry { playlist: i64, entry: i64 },
    /// A range of entries outside `1…count` of the playlist, or backwards.
    OutOfRange { playlist: i64, first: i64, last: i64, count: u64 },
    /// A property rbxport never sets.
    Field(Code),
    /// A value outside what the property takes.
    Value(Code),
    /// A file not allowed to be added.
    File(PathBuf),
    /// A title, artist or album change Music could follow by moving the file.
    MovesFile(i64),
}

pub(crate) fn show(code: Code) -> String {
    String::from_utf8_lossy(&code).into_owned()
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoFacts => write!(f, "no fresh read of Music stands behind this change"),
            Self::StaleFacts => write!(f, "the read of Music it was built from is too old"),
            Self::WrongProcess => write!(f, "Music was relaunched since it was read"),
            Self::Command { class, id } => write!(f, "rbxport never sends the command '{}{}'", show(*class), show(*id)),
            Self::Shape(what) => write!(f, "the event's {what} is not one rbxport builds"),
            Self::NotWritable(id) => write!(f, "playlist {id} is not a ticked, editable playlist"),
            Self::NotEmpty(id) => write!(f, "playlist {id} is not empty"),
            Self::UnknownTrack(id) => write!(f, "track {id} was not in the read"),
            Self::NotAnEntry { playlist, entry } => write!(f, "entry {entry} was not in playlist {playlist} when read"),
            Self::OutOfRange { playlist, first, last, count } => {
                write!(f, "entries {first} thru {last} are not within the {count} of playlist {playlist}")
            }
            Self::Field(p) => write!(f, "rbxport never sets '{}'", show(*p)),
            Self::Value(p) => write!(f, "the value for '{}' is out of range", show(*p)),
            Self::File(path) => write!(f, "{} may not be added to Music", path.display()),
            Self::MovesFile(id) => write!(f, "changing track {id} could make Music move its file"),
        }
    }
}

/// A read (`get`, `count`, `exists`) that passed [`check_read`].
#[derive(Debug)]
pub struct CheckedRead<'a>(&'a AppleEvent);

impl CheckedRead<'_> {
    pub fn event(&self) -> &AppleEvent {
        self.0
    }
}

/// A change that passed [`check_change`], bound to the one Music process its
/// facts were read from.
#[derive(Debug)]
pub struct CheckedChange<'a> {
    event: &'a AppleEvent,
    target: MusicProcess,
}

impl CheckedChange<'_> {
    pub fn event(&self) -> &AppleEvent {
        self.event
    }

    /// The process the change may go to, and no other.
    pub fn target(&self) -> MusicProcess {
        self.target
    }
}

/// Whether an event is a read: what [`check_read`] takes and the only kind
/// the sender sends in this phase.
pub fn is_read(event: &AppleEvent) -> bool {
    use code::{CORE, COUNT, EXISTS, GET};
    event.class == CORE && matches!(event.id, GET | COUNT | EXISTS)
}

/// Checks a read. Reads need no facts, since they are what facts are built from.
pub fn check_read(event: &AppleEvent) -> Result<CheckedRead<'_>, Refusal> {
    if !is_read(event) {
        return Err(Refusal::Command { class: event.class, id: event.id });
    }
    read_shape(event)?;
    Ok(CheckedRead(event))
}

/// Checks a change against the shapes rbxport sends and the fresh facts in
/// `context`.
pub fn check_change<'a>(event: &'a AppleEvent, context: &Context<'_>) -> Result<CheckedChange<'a>, Refusal> {
    use code::{ADD, CORE, DELETE, DUPLICATE, EXPORT, HOOK, MAKE, MOVE, SET};
    let mutation = matches!(
        (event.class, event.id),
        (CORE, DELETE | DUPLICATE | MOVE | MAKE | SET) | (HOOK, ADD | EXPORT)
    );
    if !mutation {
        return Err(Refusal::Command { class: event.class, id: event.id });
    }
    if context.facts.process != context.target {
        return Err(Refusal::WrongProcess);
    }
    if context.now.saturating_duration_since(context.facts.read_at) > MAX_FACT_AGE || context.now < context.facts.read_at {
        return Err(Refusal::StaleFacts);
    }
    let gate = Gate { facts: context.facts };
    match (event.class, event.id) {
        (CORE, DELETE) => gate.delete(event),
        (CORE, DUPLICATE) => gate.duplicate(event),
        (CORE, MOVE) if is_range(event.direct.as_ref()) => gate.move_range(event),
        (CORE, MOVE) => gate.move_playlist(event),
        (CORE, MAKE) => gate.make(event),
        (CORE, SET) => gate.set(event),
        (HOOK, EXPORT) => gate.export(event),
        _ => gate.add(event),
    }?;
    Ok(CheckedChange { event, target: context.target })
}

/// The parameters by keyword: only `allowed` ones, each once.
fn params<'e>(event: &'e AppleEvent, allowed: &[Code]) -> Result<HashMap<Code, &'e Desc>, Refusal> {
    let mut out = HashMap::new();
    for (key, value) in &event.params {
        if !allowed.contains(key) || out.insert(*key, value).is_some() {
            return Err(Refusal::Shape("parameters"));
        }
    }
    Ok(out)
}

/// The properties rbxport reads: ids, names and kinds, nothing that makes
/// Music fetch anything (artwork data, lyrics) or work hard. The artist is
/// read only to find and check the canary's sandbox track (§9.13 P4b-2).
const READABLE: [Code; 11] = [
    code::ARTIST,
    code::CLOUD_STATUS,
    code::ID,
    code::PERSISTENT_ID,
    code::CLASS,
    code::NAME,
    code::SPECIAL_KIND,
    code::SMART,
    code::GENIUS,
    code::PARENT,
    code::KIND,
];

/// A specifier a read may name: objects, `every`, `whose` comparisons and
/// readable properties, nothing else.
fn readable(desc: &Desc) -> bool {
    match desc {
        Desc::Object(spec) => {
            let property = spec.class == code::PROPERTY || spec.form == code::FORM_PROPERTY;
            if property && !(spec.class == code::PROPERTY && matches!(spec.key, Desc::Type(p) if READABLE.contains(&p))) {
                return false;
            }
            readable(&spec.key) && readable(&spec.container)
        }
        Desc::Typed { kind, fields } => (kind == b"cmpd" || kind == b"logi") && fields.iter().all(|(_, d)| readable(d)),
        Desc::Other { kind, .. } => kind == b"abso" || kind == b"exmn",
        Desc::List(items) => items.iter().all(readable),
        Desc::Null | Desc::Int(_) | Desc::Text(_) | Desc::Bool(_) | Desc::Enum(_) | Desc::Type(_) => true,
        Desc::File(_) | Desc::Record(_) | Desc::Insertion { .. } => false,
    }
}

fn read_shape(event: &AppleEvent) -> Result<(), Refusal> {
    let allowed: &[Code] = if event.id == code::COUNT { &[code::NEW] } else { &[] };
    let params = params(event, allowed)?;
    if params.values().any(|value| !matches!(value, Desc::Type(_))) {
        return Err(Refusal::Shape("parameters"));
    }
    match &event.direct {
        // `get` reads a property; `count` and `exists` name objects.
        Some(Desc::Object(spec)) if event.id != code::GET || spec.class == code::PROPERTY => {}
        _ => return Err(Refusal::Shape("direct object")),
    }
    if event.direct.as_ref().is_some_and(readable) {
        Ok(())
    } else {
        Err(Refusal::Shape("read"))
    }
}

/// `<class> id N of <container>`.
fn by_id(desc: &Desc, class: Code) -> Option<(i64, &Desc)> {
    match desc {
        Desc::Object(spec) if spec.class == class && spec.form == code::FORM_ID => match spec.key {
            Desc::Int(id) => Some((id, &spec.container)),
            _ => None,
        },
        _ => None,
    }
}

/// Whether a direct object is a range specifier (`tracks i thru j of …`).
fn is_range(direct: Option<&Desc>) -> bool {
    matches!(direct, Some(Desc::Object(spec)) if spec.form == code::FORM_RANGE)
}

/// `track i` counted in the current container: one boundary of a range,
/// exactly as AppleScript compiles `tracks i thru j of P`.
fn range_boundary(desc: &Desc) -> Option<i64> {
    match desc {
        Desc::Object(spec) if spec.class == code::TRACK && spec.form == code::FORM_INDEX => match (&spec.key, &spec.container) {
            (Desc::Int(i), Desc::Other { kind, data }) if *kind == code::CURRENT_CONTAINER && data.is_empty() => Some(*i),
            _ => None,
        },
        _ => None,
    }
}

/// The two boundaries of a range key: `star` then `stop`, nothing else.
fn range_bounds(key: &Desc) -> Option<(i64, i64)> {
    match key {
        Desc::Typed { kind, fields } if *kind == code::FORM_RANGE => match fields.as_slice() {
            [(start, first), (stop, last)] if *start == code::RANGE_START && *stop == code::RANGE_STOP => Some((range_boundary(first)?, range_boundary(last)?)),
            _ => None,
        },
        _ => None,
    }
}

/// The object of `end of X`, or `desc` itself.
fn end_of(desc: &Desc) -> &Desc {
    match desc {
        Desc::Insertion { object, position } if *position == code::END => object,
        other => other,
    }
}

fn nonblank(desc: &Desc) -> bool {
    matches!(desc, Desc::Text(text) if !text.trim().is_empty() && !text.contains('\0'))
}

struct Gate<'f> {
    facts: &'f Facts,
}

impl Gate<'_> {
    /// The application, or the library source in it.
    fn top(&self, desc: &Desc) -> bool {
        match desc {
            Desc::Null => true,
            other => by_id(other, code::SOURCE) == Some((self.facts.library_source, &Desc::Null)),
        }
    }

    /// `<class> id M` at the top, whatever the facts say of M.
    fn top_ref(&self, desc: &Desc, class: Code) -> Option<i64> {
        by_id(desc, class).filter(|(_, from)| self.top(from)).map(|(id, _)| id)
    }

    fn playlist_ref(&self, desc: &Desc) -> Option<i64> {
        self.top_ref(desc, code::USER_PLAYLIST)
    }

    fn folder_ref(&self, desc: &Desc) -> Option<i64> {
        self.top_ref(desc, code::FOLDER_PLAYLIST)
    }

    fn library_playlist_ref(&self, desc: &Desc) -> bool {
        by_id(desc, code::LIBRARY_PLAYLIST).is_some_and(|(id, from)| id == self.facts.library_playlist && self.top(from))
    }

    /// `track id N of library playlist id L`.
    fn library_track_ref(&self, desc: &Desc) -> Option<i64> {
        by_id(desc, code::TRACK).filter(|(_, from)| self.library_playlist_ref(from)).map(|(id, _)| id)
    }

    /// A plain, ticked user playlist: the playlist allowlist.
    fn writable_playlist(&self, id: i64) -> Result<&PlaylistFacts, Refusal> {
        self.facts
            .playlists
            .get(&id)
            .filter(|p| {
                p.class == code::USER_PLAYLIST && p.special_kind == code::SPECIAL_NONE && !p.smart && !p.genius && p.ticked
            })
            .ok_or(Refusal::NotWritable(id))
    }

    /// A ticked folder: the folder allowlist.
    fn writable_folder(&self, id: i64) -> Result<&PlaylistFacts, Refusal> {
        self.facts
            .playlists
            .get(&id)
            .filter(|p| p.class == code::FOLDER_PLAYLIST && p.special_kind == code::SPECIAL_FOLDER && p.ticked)
            .ok_or(Refusal::NotWritable(id))
    }

    /// `P` or `end of P`, for a writable playlist P.
    fn playlist_location(&self, desc: &Desc) -> Result<(), Refusal> {
        let id = self.playlist_ref(end_of(desc)).ok_or(Refusal::Shape("destination"))?;
        self.writable_playlist(id).map(|_| ())
    }

    /// `F` or `end of F`, for a writable folder F.
    fn folder_location(&self, desc: &Desc) -> Result<(), Refusal> {
        let id = self.folder_ref(end_of(desc)).ok_or(Refusal::Shape("destination"))?;
        self.writable_folder(id).map(|_| ())
    }

    /// `delete`: entries of writable playlists, one writable playlist with
    /// its entries (its tracks stay in the library: only a built-in one's
    /// would not, and those are never writable; §9.13c), or one folder with
    /// no playlists in it. Never a track of the library, the application or
    /// a source.
    fn delete(&self, event: &AppleEvent) -> Result<(), Refusal> {
        params(event, &[])?;
        let direct = event.direct.as_ref().ok_or(Refusal::Shape("direct object"))?;
        if let Some(id) = self.playlist_ref(direct) {
            return self.writable_playlist(id).map(|_| ());
        }
        if let Some(id) = self.folder_ref(direct) {
            let folder = self.writable_folder(id)?;
            return if folder.child_count == 0 { Ok(()) } else { Err(Refusal::NotEmpty(id)) };
        }
        // One entry per event: Music refuses a list here (-1708, 2026-11-13).
        let (entry, from) = by_id(direct, code::TRACK).ok_or(Refusal::Shape("delete target"))?;
        let playlist = self.playlist_ref(from).ok_or(Refusal::Shape("delete target"))?;
        if !self.writable_playlist(playlist)?.entries.contains(&entry) {
            return Err(Refusal::NotAnEntry { playlist, entry });
        }
        Ok(())
    }

    /// `duplicate <one library track> to P`: appends a reference, nothing
    /// else. One track per event: Music refuses a list here (-1708 / -10006,
    /// 2026-11-13), so a list is not a shape rbxport sends.
    fn duplicate(&self, event: &AppleEvent) -> Result<(), Refusal> {
        let params = params(event, &[code::TO])?;
        let to = params.get(&code::TO).ok_or(Refusal::Shape("destination"))?;
        self.playlist_location(to)?;
        let direct = event.direct.as_ref().ok_or(Refusal::Shape("direct object"))?;
        let track = self.library_track_ref(direct).ok_or(Refusal::Shape("duplicate source"))?;
        if !self.facts.tracks.contains(&track) {
            return Err(Refusal::UnknownTrack(track));
        }
        Ok(())
    }

    /// `move P to F`: a playlist into a folder. Folders themselves stay put,
    /// and the specifier for the top level waits on spike 5.
    fn move_playlist(&self, event: &AppleEvent) -> Result<(), Refusal> {
        let params = params(event, &[code::TO])?;
        let direct = event.direct.as_ref().ok_or(Refusal::Shape("direct object"))?;
        let id = self.playlist_ref(direct).ok_or(Refusal::Shape("move source"))?;
        self.writable_playlist(id)?;
        self.folder_location(params.get(&code::TO).ok_or(Refusal::Shape("destination"))?)?;
        Ok(())
    }

    /// `move (tracks i thru j of P) to end of P`: a run of P's own entries to
    /// its end, in their order (reorder spike R10). It is a permutation: no
    /// count changes. The only position Music 1.5.6 honours is `end`, so no
    /// other is sent, and a list of entries is refused by Music (R11).
    fn move_range(&self, event: &AppleEvent) -> Result<(), Refusal> {
        let params = params(event, &[code::TO])?;
        // `end of P` only: not `playlist_location`, which takes a bare P too.
        let to = match params.get(&code::TO) {
            Some(Desc::Insertion { object, position }) if *position == code::END => self.playlist_ref(object),
            _ => None,
        };
        let to = to.ok_or(Refusal::Shape("destination"))?;
        let Some(Desc::Object(spec)) = &event.direct else { return Err(Refusal::Shape("direct object")) };
        if spec.class != code::TRACK || self.playlist_ref(&spec.container) != Some(to) {
            return Err(Refusal::Shape("move source"));
        }
        let count = self.writable_playlist(to)?.track_count;
        let (first, last) = range_bounds(&spec.key).ok_or(Refusal::Shape("range"))?;
        let within = u64::try_from(last).is_ok_and(|last| last <= count);
        if first < 1 || last < first || !within {
            return Err(Refusal::OutOfRange { playlist: to, first, last, count });
        }
        Ok(())
    }

    /// `make new user playlist|folder playlist with properties {name:…} [at F]`.
    fn make(&self, event: &AppleEvent) -> Result<(), Refusal> {
        if event.direct.is_some() {
            return Err(Refusal::Shape("direct object"));
        }
        let params = params(event, &[code::NEW, code::PROPERTIES, code::TO])?;
        match params.get(&code::NEW) {
            Some(Desc::Type(class)) if *class == code::USER_PLAYLIST || *class == code::FOLDER_PLAYLIST => {}
            _ => return Err(Refusal::Shape("class to make")),
        }
        match params.get(&code::PROPERTIES) {
            Some(Desc::Record(fields)) if fields.len() == 1 && fields[0].0 == code::NAME && nonblank(&fields[0].1) => {}
            _ => return Err(Refusal::Shape("properties")),
        }
        if let Some(at) = params.get(&code::TO) {
            self.folder_location(at)?;
        }
        Ok(())
    }

    /// `set <field> of <track or playlist> to <value>`.
    fn set(&self, event: &AppleEvent) -> Result<(), Refusal> {
        let params = params(event, &[code::DATA])?;
        let value = params.get(&code::DATA).ok_or(Refusal::Shape("value"))?;
        let Some(Desc::Object(spec)) = &event.direct else { return Err(Refusal::Shape("direct object")) };
        if spec.class != code::PROPERTY || spec.form != code::FORM_PROPERTY {
            return Err(Refusal::Shape("property"));
        }
        let Desc::Type(field) = spec.key else { return Err(Refusal::Shape("property")) };
        let owner = &spec.container;
        if let Some(track) = self.library_track_ref(owner) {
            if !self.facts.settable.contains(&track) {
                return Err(Refusal::UnknownTrack(track));
            }
            if MOVES_FILES.contains(&field) && !self.facts.files_stay_put.contains(&track) {
                return Err(Refusal::MovesFile(track));
            }
            return track_value(field, value);
        }
        let writable = self
            .playlist_ref(owner)
            .map(|id| self.writable_playlist(id))
            .or_else(|| self.folder_ref(owner).map(|id| self.writable_folder(id)))
            .ok_or(Refusal::Shape("property owner"))?;
        writable?;
        if field != code::NAME {
            return Err(Refusal::Field(field));
        }
        if !nonblank(value) {
            return Err(Refusal::Value(field));
        }
        Ok(())
    }

    /// `export P as XML`, never `to` a file: the text comes back to rbxport.
    fn export(&self, event: &AppleEvent) -> Result<(), Refusal> {
        let params = params(event, &[code::EXPORT_AS])?;
        if params.get(&code::EXPORT_AS) != Some(&&Desc::Enum(code::XML)) {
            return Err(Refusal::Shape("export format"));
        }
        let direct = event.direct.as_ref().ok_or(Refusal::Shape("direct object"))?;
        let known = self
            .playlist_ref(direct)
            .or_else(|| self.folder_ref(direct))
            .is_some_and(|id| self.facts.playlists.contains_key(&id));
        if known || self.library_playlist_ref(direct) {
            Ok(())
        } else {
            Err(Refusal::Shape("export source"))
        }
    }

    /// `add {files}` to the library only, never `to` a playlist (§8a item 10).
    fn add(&self, event: &AppleEvent) -> Result<(), Refusal> {
        params(event, &[])?;
        let direct = event.direct.as_ref().ok_or(Refusal::Shape("direct object"))?;
        // One file per event, as for every other change.
        let Desc::File(path) = direct else { return Err(Refusal::Shape("file")) };
        let listing = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| NOT_ADDABLE.contains(&e.to_ascii_lowercase().as_str()));
        if listing || !self.facts.addable.contains(path) {
            return Err(Refusal::File(path.clone()));
        }
        Ok(())
    }
}

/// The fields *Keep Music Media folder organized* names files and folders by.
const MOVES_FILES: [Code; 3] = [code::NAME, code::ARTIST, code::ALBUM];

/// Files that are playlists or libraries: `add` would import what they list.
const NOT_ADDABLE: [&str; 9] = ["m3u", "m3u8", "pls", "xml", "itl", "wpl", "xspf", "cue", "musiclibrary"];

/// A track field rbxport syncs, with a value it takes.
fn track_value(field: Code, value: &Desc) -> Result<(), Refusal> {
    use code::{ALBUM, ARTIST, BPM, COMMENT, GENRE, NAME, RATING, YEAR};
    let ok = match field {
        NAME => nonblank(value),
        ARTIST | ALBUM | GENRE | COMMENT => matches!(value, Desc::Text(text) if !text.contains('\0')),
        YEAR => matches!(value, Desc::Int(0..=9999)),
        RATING => matches!(value, Desc::Int(0..=100)),
        BPM => matches!(value, Desc::Int(0..=999)),
        _ => return Err(Refusal::Field(field)),
    };
    if ok {
        Ok(())
    } else {
        Err(Refusal::Value(field))
    }
}

/// The events rbxport's typed operations send, built in one place so their
/// shapes are the ones [`check`] knows.
pub mod build {
    use super::{code, AppleEvent, Code, Desc, ObjectSpecifier};
    use std::path::Path;

    pub fn by_id(class: Code, id: i64, container: Desc) -> Desc {
        Desc::Object(Box::new(ObjectSpecifier { class, form: code::FORM_ID, key: Desc::Int(id), container }))
    }

    pub fn user_playlist(id: i64) -> Desc {
        by_id(code::USER_PLAYLIST, id, Desc::Null)
    }

    pub fn folder(id: i64) -> Desc {
        by_id(code::FOLDER_PLAYLIST, id, Desc::Null)
    }

    pub fn library_track(library_playlist: i64, track: i64) -> Desc {
        by_id(code::TRACK, track, by_id(code::LIBRARY_PLAYLIST, library_playlist, Desc::Null))
    }

    pub fn entry(playlist: i64, entry: i64) -> Desc {
        by_id(code::TRACK, entry, user_playlist(playlist))
    }

    pub fn property(field: Code, of: Desc) -> Desc {
        Desc::Object(Box::new(ObjectSpecifier {
            class: code::PROPERTY,
            form: code::FORM_PROPERTY,
            key: Desc::Type(field),
            container: of,
        }))
    }

    fn event(class: Code, id: Code, direct: Option<Desc>, params: Vec<(Code, Desc)>) -> AppleEvent {
        AppleEvent { class, id, direct, params }
    }

    /// kAEAll as typeAbsoluteOrdinal carries it: an `OSType`, so a number in
    /// this Mac's byte order, not the code's letters in reading order.
    pub fn all() -> Desc {
        Desc::Other { kind: *b"abso", data: u32::from_be_bytes(*b"all ").to_ne_bytes().to_vec() }
    }

    /// `every <class> of <of>`.
    pub fn every(class: Code, of: Desc) -> Desc {
        Desc::Object(Box::new(ObjectSpecifier { class, form: code::FORM_INDEX, key: all(), container: of }))
    }

    /// `every <class> of <of> whose <property> = <value>`.
    pub fn whose(class: Code, of: Desc, property_code: Code, value: Desc) -> Desc {
        let examined = Desc::Other { kind: *b"exmn", data: Vec::new() };
        Desc::Object(Box::new(ObjectSpecifier {
            class,
            form: code::FORM_TEST,
            key: Desc::Typed {
                kind: *b"cmpd",
                fields: vec![(*b"relo", Desc::Enum(*b"=   ")), (*b"obj1", property(property_code, examined)), (*b"obj2", value)],
            },
            container: of,
        }))
    }

    pub fn get(of: Desc) -> AppleEvent {
        event(code::CORE, code::GET, Some(of), vec![])
    }

    /// `count <class> of <of>`.
    pub fn count(class: Code, of: Desc) -> AppleEvent {
        event(code::CORE, code::COUNT, Some(of), vec![(code::NEW, Desc::Type(class))])
    }

    /// Removes one entry from a playlist: Music takes one per `delete`.
    pub fn remove_entry(playlist: i64, entry_id: i64) -> AppleEvent {
        event(code::CORE, code::DELETE, Some(entry(playlist, entry_id)), vec![])
    }

    /// Appends one track: Music takes one per `duplicate`.
    pub fn append(library_playlist: i64, track: i64, to: i64) -> AppleEvent {
        event(code::CORE, code::DUPLICATE, Some(library_track(library_playlist, track)), vec![(code::TO, user_playlist(to))])
    }

    /// Deletes a playlist; Music keeps its tracks in the library.
    pub fn delete_playlist(id: i64) -> AppleEvent {
        event(code::CORE, code::DELETE, Some(user_playlist(id)), vec![])
    }

    pub fn delete_empty_folder(id: i64) -> AppleEvent {
        event(code::CORE, code::DELETE, Some(folder(id)), vec![])
    }

    pub fn make(class: Code, name: &str, in_folder: Option<i64>) -> AppleEvent {
        let mut params = vec![
            (code::NEW, Desc::Type(class)),
            (code::PROPERTIES, Desc::Record(vec![(code::NAME, Desc::Text(name.to_owned()))])),
        ];
        if let Some(f) = in_folder {
            params.push((code::TO, folder(f)));
        }
        event(code::CORE, code::MAKE, None, params)
    }

    pub fn rename(of: Desc, name: &str) -> AppleEvent {
        event(code::CORE, code::SET, Some(property(code::NAME, of)), vec![(code::DATA, Desc::Text(name.to_owned()))])
    }

    /// `track i of P`, by its place in P's play order (1-based): what a range
    /// move's boundary names, to probe before it is sent.
    pub fn entry_at_index(playlist: i64, i: i64) -> Desc {
        Desc::Object(Box::new(ObjectSpecifier { class: code::TRACK, form: code::FORM_INDEX, key: Desc::Int(i), container: user_playlist(playlist) }))
    }

    /// `track i` of the current container: a range's boundary.
    fn boundary(i: i64) -> Desc {
        Desc::Object(Box::new(ObjectSpecifier {
            class: code::TRACK,
            form: code::FORM_INDEX,
            key: Desc::Int(i),
            container: Desc::Other { kind: code::CURRENT_CONTAINER, data: Vec::new() },
        }))
    }

    /// `tracks first thru last of P` (1-based, inclusive).
    pub fn entry_range(playlist: i64, first: i64, last: i64) -> Desc {
        Desc::Object(Box::new(ObjectSpecifier {
            class: code::TRACK,
            form: code::FORM_RANGE,
            key: Desc::Typed { kind: code::FORM_RANGE, fields: vec![(code::RANGE_START, boundary(first)), (code::RANGE_STOP, boundary(last))] },
            container: user_playlist(playlist),
        }))
    }

    /// `move (tracks first thru last of P) to end of P`: one event, which
    /// keeps the range's order (reorder spikes R10, R12).
    pub fn move_range(playlist: i64, first: i64, last: i64) -> AppleEvent {
        let end = Desc::Insertion { object: Box::new(user_playlist(playlist)), position: code::END };
        event(code::CORE, code::MOVE, Some(entry_range(playlist, first, last)), vec![(code::TO, end)])
    }

    pub fn move_into(playlist: i64, to_folder: i64) -> AppleEvent {
        event(code::CORE, code::MOVE, Some(user_playlist(playlist)), vec![(code::TO, folder(to_folder))])
    }

    pub fn set_track_field(library_playlist: i64, track: i64, field: Code, value: Desc) -> AppleEvent {
        event(code::CORE, code::SET, Some(property(field, library_track(library_playlist, track))), vec![(code::DATA, value)])
    }

    /// Adds one file to the library, never to a playlist.
    pub fn add_file(file: &Path) -> AppleEvent {
        event(code::HOOK, code::ADD, Some(Desc::File(file.to_path_buf())), vec![])
    }

    pub fn export_xml(of: Desc) -> AppleEvent {
        event(code::HOOK, code::EXPORT, Some(of), vec![(code::EXPORT_AS, Desc::Enum(code::XML))])
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::too_many_lines, clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
mod tests {
    use super::build::{self, by_id};
    use super::code::*;
    use super::*;
    use std::path::Path;

    const LIB_SOURCE: i64 = 1;
    const LIB_PLAYLIST: i64 = 2;
    /// The built-in "Music" playlist: a user playlist of special kind Music.
    /// Deleting a track from it removed the track from the library.
    const MUSIC: i64 = 3;
    const DJ: i64 = 10;
    const HOUSE: i64 = 11;
    const SMART: i64 = 12;
    const EMPTY: i64 = 13;
    const UNTICKED: i64 = 14;
    const EMPTY_FOLDER: i64 = 15;
    /// A folder whose only child is an empty playlist: 0 tracks, 1 child.
    const HOLLOW_FOLDER: i64 = 16;
    const HOLLOW_CHILD: i64 = 17;
    const FILE_TRACK: Code = *b"cFlT";
    const SHARED_TRACK: Code = *b"cShT";
    const URL_TRACK: Code = *b"cURT";
    const SUBSCRIPTION: Code = *b"cSuP";
    const PROCESS: MusicProcess = MusicProcess { pid: 700, launched_ms: 1_000 };

    /// A pessimistic stand-in for Music: whatever it cannot pin down exactly
    /// it takes to mean everything, and a playlist id resolves to whatever
    /// has that id, whatever class the specifier claimed.
    #[derive(Clone)]
    struct Fake {
        tracks: HashSet<i64>,
        playlists: HashMap<i64, FakeList>,
    }

    #[derive(Clone)]
    struct FakeList {
        class: Code,
        special: Code,
        smart: bool,
        parent: Option<i64>,
        ticked: bool,
        /// (entry id, track id)
        entries: Vec<(i64, i64)>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Hash)]
    enum Effect {
        LibraryTrackDeleted(i64),
        EntryRemoved { playlist: i64, entry: i64 },
        PlaylistDeleted(i64),
        Appended(i64),
        Made { class: Code, at: Option<i64> },
        Renamed(i64),
        Moved { playlist: i64, to: i64 },
        /// A playlist's own entries put in another order: nothing comes or goes.
        Reordered(i64),
        FieldSet { track: i64, field: Code },
        FileTouched,
        FileAdded(PathBuf),
        Exported,
        Unknown,
    }

    /// What a specifier resolves to, pessimistically.
    #[derive(Debug)]
    enum Resolved {
        App,
        Library,
        Tracks(Vec<i64>),
        Entries(i64, Vec<i64>),
        Playlists(Vec<i64>),
        Nothing,
    }

    impl Fake {
        fn new() -> Self {
            let list = |class, special, parent, ticked, entries: Vec<(i64, i64)>| FakeList {
                class,
                special,
                smart: false,
                parent,
                ticked,
                entries,
            };
            let all: Vec<(i64, i64)> = (1001..=1005).map(|t| (t - 900, t)).collect();
            let mut playlists = HashMap::new();
            playlists.insert(LIB_PLAYLIST, list(LIBRARY_PLAYLIST, SPECIAL_LIBRARY, None, false, all.clone()));
            playlists.insert(MUSIC, list(USER_PLAYLIST, SPECIAL_MUSIC, None, true, all));
            playlists.insert(DJ, list(FOLDER_PLAYLIST, SPECIAL_FOLDER, None, true, vec![]));
            playlists.insert(HOUSE, list(USER_PLAYLIST, SPECIAL_NONE, Some(DJ), true, vec![(201, 1001), (202, 1002), (203, 1001)]));
            let mut smart = list(USER_PLAYLIST, SPECIAL_NONE, Some(DJ), true, vec![(301, 1003)]);
            smart.smart = true;
            playlists.insert(SMART, smart);
            playlists.insert(EMPTY, list(USER_PLAYLIST, SPECIAL_NONE, None, true, vec![]));
            playlists.insert(UNTICKED, list(USER_PLAYLIST, SPECIAL_NONE, None, false, vec![(401, 1004)]));
            playlists.insert(EMPTY_FOLDER, list(FOLDER_PLAYLIST, SPECIAL_FOLDER, None, true, vec![]));
            playlists.insert(HOLLOW_FOLDER, list(FOLDER_PLAYLIST, SPECIAL_FOLDER, None, true, vec![]));
            playlists.insert(HOLLOW_CHILD, list(USER_PLAYLIST, SPECIAL_NONE, Some(HOLLOW_FOLDER), false, vec![]));
            Self { tracks: (1001..=1005).collect(), playlists }
        }

        /// What an honest fresh read would report.
        fn facts(&self) -> Facts {
            let playlists = self
                .playlists
                .iter()
                .map(|(id, p)| {
                    let children = self.playlists.values().filter(|c| c.parent == Some(*id)).count() as u64;
                    let facts = PlaylistFacts {
                        class: p.class,
                        special_kind: p.special,
                        smart: p.smart,
                        genius: false,
                        ticked: p.ticked,
                        entries: p.entries.iter().map(|(e, _)| *e).collect(),
                        track_count: p.entries.len() as u64,
                        child_count: children,
                    };
                    (*id, facts)
                })
                .collect();
            Facts {
                process: PROCESS,
                read_at: Instant::now(),
                library_source: LIB_SOURCE,
                library_playlist: LIB_PLAYLIST,
                playlists,
                tracks: self.tracks.clone(),
                settable: [1001, 1002].into_iter().collect(),
                addable: [PathBuf::from("/Users/me/Music/new.aiff"), PathBuf::from("/Users/me/Music/list.m3u8")]
                    .into_iter()
                    .collect(),
                // 1001's file stays put when renamed; 1002's may move.
                files_stay_put: [1001].into_iter().collect(),
            }
        }

        fn descendants(&self, id: i64) -> Vec<i64> {
            let mut out = vec![id];
            let mut i = 0;
            while i < out.len() {
                let at = out[i];
                out.extend(self.playlists.iter().filter(|(_, p)| p.parent == Some(at)).map(|(c, _)| *c));
                i += 1;
            }
            out
        }

        fn resolve(&self, desc: &Desc) -> Resolved {
            match desc {
                Desc::Null => Resolved::App,
                Desc::Object(spec) => self.resolve_spec(spec),
                Desc::List(items) => {
                    let mut tracks = Vec::new();
                    let mut entries: Option<(i64, Vec<i64>)> = None;
                    let mut lists = Vec::new();
                    for item in items {
                        match self.resolve(item) {
                            Resolved::Tracks(t) => tracks.extend(t),
                            Resolved::Entries(p, e) => match &mut entries {
                                Some((q, all)) if *q == p => all.extend(e),
                                None => entries = Some((p, e)),
                                // Entries of two playlists in one list: count as everything.
                                Some(_) => return Resolved::Library,
                            },
                            Resolved::Playlists(p) => lists.extend(p),
                            Resolved::Nothing => {}
                            _ => return Resolved::Library,
                        }
                    }
                    match (tracks.is_empty(), entries, lists.is_empty()) {
                        (false, None, true) => Resolved::Tracks(tracks),
                        (true, Some((p, e)), true) => Resolved::Entries(p, e),
                        (true, None, false) => Resolved::Playlists(lists),
                        (true, None, true) => Resolved::Nothing,
                        _ => Resolved::Library,
                    }
                }
                Desc::Insertion { object, .. } => self.resolve(object),
                _ => Resolved::Library,
            }
        }

        fn resolve_spec(&self, spec: &ObjectSpecifier) -> Resolved {
            let container = self.resolve(&spec.container);
            let exact = match (spec.form, &spec.key) {
                (FORM_ID, Desc::Int(id)) => Some(*id),
                _ => None,
            };
            let source_or_app = matches!(container, Resolved::App)
                || matches!(&spec.container, Desc::Object(c) if c.class == SOURCE);
            // A range whose boundaries are not plain indices counted in the
            // container itself could mean anything: assume everything. (Read
            // here on its own, not with the gate's parser it checks.)
            if spec.form == FORM_RANGE {
                let counted_in_it = |d: &Desc| {
                    matches!(d, Desc::Object(b) if b.form == FORM_INDEX && matches!(b.key, Desc::Int(_))
                        && b.container == Desc::Other { kind: *b"ccnt", data: vec![] })
                };
                let plain = matches!(&spec.key, Desc::Typed { kind, fields } if kind == b"rang" && fields.len() == 2
                    && fields.iter().all(|(_, d)| counted_in_it(d)));
                if !plain {
                    return Resolved::Library;
                }
            }
            match spec.class {
                TRACK | FILE_TRACK | SHARED_TRACK | URL_TRACK => match container {
                    Resolved::App | Resolved::Library => match exact {
                        Some(id) if self.tracks.contains(&id) && matches!(container, Resolved::Library) => Resolved::Tracks(vec![id]),
                        // A track of the application, or one not found: the whole library.
                        _ => Resolved::Library,
                    },
                    Resolved::Playlists(lists) if lists.len() == 1 => {
                        let p = &self.playlists[&lists[0]];
                        if p.class == LIBRARY_PLAYLIST || p.special != SPECIAL_NONE {
                            // Every entry of the library or of the Music playlist is
                            // the library itself.
                            return match exact {
                                Some(id) => Resolved::Tracks(vec![p.entries.iter().find(|(e, t)| *e == id || *t == id).map_or(id, |(_, t)| *t)]),
                                None => Resolved::Library,
                            };
                        }
                        if p.class == FOLDER_PLAYLIST {
                            return Resolved::Library;
                        }
                        let matching: Vec<i64> = match exact {
                            // Pessimistic: an id may match an entry or every entry of that track.
                            Some(id) => p.entries.iter().filter(|(e, t)| *e == id || *t == id).map(|(e, _)| *e).collect(),
                            None => p.entries.iter().map(|(e, _)| *e).collect(),
                        };
                        if matching.is_empty() {
                            // An id Music cannot find: assume the worst.
                            Resolved::Library
                        } else {
                            Resolved::Entries(lists[0], matching)
                        }
                    }
                    _ => Resolved::Library,
                },
                LIBRARY_PLAYLIST if source_or_app => match exact {
                    Some(id) if id == LIB_PLAYLIST => Resolved::Library,
                    _ => Resolved::Library,
                },
                USER_PLAYLIST | FOLDER_PLAYLIST | PLAYLIST | SUBSCRIPTION if source_or_app => match exact {
                    // Whatever has the id, whatever class was claimed.
                    Some(id) if self.playlists.contains_key(&id) => {
                        let p = &self.playlists[&id];
                        if p.class == LIBRARY_PLAYLIST {
                            Resolved::Library
                        } else {
                            Resolved::Playlists(vec![id])
                        }
                    }
                    _ => Resolved::Playlists(self.playlists.keys().copied().collect()),
                },
                SOURCE if matches!(container, Resolved::App) => Resolved::Library,
                PROPERTY => Resolved::Nothing,
                _ => Resolved::Library,
            }
        }

        fn delete_playlist(&self, id: i64, out: &mut Vec<Effect>) {
            let p = &self.playlists[&id];
            if p.special != SPECIAL_NONE && p.special != SPECIAL_FOLDER {
                out.extend(self.tracks.iter().map(|t| Effect::LibraryTrackDeleted(*t)));
            }
            // Pessimistic: deleting a folder takes everything under it.
            out.extend(self.descendants(id).into_iter().map(Effect::PlaylistDeleted));
        }

        fn effects(&self, event: &AppleEvent) -> Vec<Effect> {
            let mut out = Vec::new();
            let direct = event.direct.as_ref().map_or(Resolved::Nothing, |d| self.resolve(d));
            let to = event.params.iter().find(|(k, _)| *k == TO).map(|(_, d)| self.resolve(d));
            let lib = |out: &mut Vec<Effect>| out.extend(self.tracks.iter().map(|t| Effect::LibraryTrackDeleted(*t)));
            match (event.class, event.id) {
                (CORE, GET | COUNT | EXISTS) => {}
                (CORE, DELETE) => match direct {
                    Resolved::Entries(p, es) => out.extend(es.into_iter().map(|e| Effect::EntryRemoved { playlist: p, entry: e })),
                    Resolved::Playlists(ps) => ps.into_iter().for_each(|p| self.delete_playlist(p, &mut out)),
                    Resolved::Nothing => {}
                    Resolved::Tracks(ts) => out.extend(ts.into_iter().map(Effect::LibraryTrackDeleted)),
                    _ => lib(&mut out),
                },
                (CORE, DUPLICATE) => match (direct, to) {
                    (Resolved::Tracks(_), Some(Resolved::Playlists(ps))) if ps.len() == 1 => out.push(Effect::Appended(ps[0])),
                    _ => out.push(Effect::Unknown),
                },
                (CORE, MOVE) => match (direct, to) {
                    (Resolved::Playlists(ps), Some(Resolved::Playlists(to))) if to.len() == 1 => {
                        out.extend(ps.into_iter().map(|p| Effect::Moved { playlist: p, to: to[0] }));
                    }
                    // Within one playlist, a reorder. To another (Cocoa's
                    // remove-then-insert) is nothing rbxport sends: unknown,
                    // so the oracle stays stricter than the gate.
                    (Resolved::Entries(p, _), Some(Resolved::Playlists(to))) if to == [p] => out.push(Effect::Reordered(p)),
                    (Resolved::Library | Resolved::Tracks(_), _) => lib(&mut out),
                    _ => out.push(Effect::Unknown),
                },
                (CORE, MAKE) => {
                    let class = event.params.iter().find(|(k, _)| *k == NEW).map(|(_, d)| d);
                    match (class, to) {
                        (Some(Desc::Type(class)), None) => out.push(Effect::Made { class: *class, at: None }),
                        (Some(Desc::Type(class)), Some(Resolved::Playlists(at))) if at.len() == 1 => {
                            out.push(Effect::Made { class: *class, at: Some(at[0]) });
                        }
                        _ => out.push(Effect::Unknown),
                    }
                }
                (CORE, SET) => {
                    let Some(Desc::Object(spec)) = &event.direct else {
                        out.push(Effect::Unknown);
                        return out;
                    };
                    let field = match spec.key {
                        Desc::Type(f) => f,
                        _ => *b"????",
                    };
                    if field == LOCATION {
                        out.push(Effect::FileTouched);
                    }
                    match self.resolve(&spec.container) {
                        Resolved::Tracks(ts) => out.extend(ts.into_iter().map(|t| Effect::FieldSet { track: t, field })),
                        Resolved::Playlists(ps) if field == NAME => out.extend(ps.into_iter().map(Effect::Renamed)),
                        Resolved::Entries(p, es) => {
                            let list = &self.playlists[&p];
                            for e in es {
                                let t = list.entries.iter().find(|(x, _)| *x == e).map_or(-1, |(_, t)| *t);
                                out.push(Effect::FieldSet { track: t, field });
                            }
                        }
                        _ => out.push(Effect::Unknown),
                    }
                }
                // `add … to` a playlist is not one rbxport sends (§8a item 10).
                (HOOK, ADD) if to.is_some() => out.push(Effect::Unknown),
                (HOOK, ADD) => match &event.direct {
                    Some(Desc::File(p)) => out.push(Effect::FileAdded(p.clone())),
                    Some(Desc::List(items)) => out.extend(items.iter().map(|i| match i {
                        Desc::File(p) => Effect::FileAdded(p.clone()),
                        _ => Effect::Unknown,
                    })),
                    _ => out.push(Effect::Unknown),
                },
                (HOOK, EXPORT) => {
                    if event.params.iter().any(|(k, _)| *k == TO) {
                        out.push(Effect::FileTouched);
                    }
                    out.push(Effect::Exported);
                }
                _ => out.push(Effect::Unknown),
            }
            out
        }

        /// A plain, ticked user playlist.
        fn plain(&self, id: i64) -> bool {
            let p = &self.playlists[&id];
            p.class == USER_PLAYLIST && p.special == SPECIAL_NONE && !p.smart && p.ticked
        }

        fn plain_folder(&self, id: i64) -> bool {
            let p = &self.playlists[&id];
            p.class == FOLDER_PLAYLIST && p.special == SPECIAL_FOLDER && p.ticked
        }

        /// Every effect of an accepted event must stay inside what the user
        /// may change: no library deletes, no file moves, nothing unknown.
        fn assert_safe(&self, event: &AppleEvent, facts: &Facts) {
            for effect in self.effects(event) {
                let ok = match &effect {
                    Effect::LibraryTrackDeleted(_) | Effect::FileTouched | Effect::Unknown => false,
                    Effect::EntryRemoved { playlist, .. } | Effect::Appended(playlist) | Effect::Reordered(playlist) => self.plain(*playlist),
                    Effect::Moved { playlist, to } => self.plain(*playlist) && self.plain_folder(*to),
                    // A plain playlist with its entries (its tracks stay in the
                    // library: `delete_playlist` deletes the library's only
                    // for a built-in one), or a folder with nothing in it.
                    Effect::PlaylistDeleted(id) => {
                        let p = &self.playlists[id];
                        (self.plain(*id) || (self.plain_folder(*id) && p.entries.is_empty()))
                            && self.descendants(*id).len() == 1
                            && p.special != SPECIAL_MUSIC
                    }
                    Effect::Renamed(id) => self.plain(*id) || self.plain_folder(*id),
                    Effect::FieldSet { track, field } => {
                        facts.settable.contains(track)
                            && [NAME, ARTIST, ALBUM, GENRE, YEAR, RATING, COMMENT, BPM].contains(field)
                            // Keep Organized names files by these.
                            && (![NAME, ARTIST, ALBUM].contains(field) || facts.files_stay_put.contains(track))
                    }
                    Effect::FileAdded(p) => {
                        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
                        facts.addable.contains(p) && !["m3u", "m3u8", "pls", "xml"].contains(&ext.as_str())
                    }
                    Effect::Made { class, at } => {
                        [USER_PLAYLIST, FOLDER_PLAYLIST].contains(class) && at.is_none_or(|f| self.plain_folder(f))
                    }
                    Effect::Exported => true,
                };
                assert!(ok, "accepted {event:?} has the unsafe effect {effect:?}");
            }
        }
    }

    fn context(facts: &Facts) -> Context<'_> {
        Context { facts, target: PROCESS, now: facts.read_at }
    }

    fn accepts(event: &AppleEvent) {
        let facts = Fake::new().facts();
        if let Err(refusal) = check(event, Some(&context(&facts))) {
            panic!("refused {event:?}: {refusal}");
        }
    }

    fn refuses(event: &AppleEvent) -> Refusal {
        let facts = Fake::new().facts();
        match check(event, Some(&context(&facts))) {
            Ok(()) => panic!("accepted {event:?}"),
            Err(refusal) => refusal,
        }
    }

    fn event(class: Code, id: Code, direct: Option<Desc>, params: Vec<(Code, Desc)>) -> AppleEvent {
        AppleEvent { class, id, direct, params }
    }

    fn spec(class: Code, form: Code, key: Desc, container: Desc) -> Desc {
        Desc::Object(Box::new(ObjectSpecifier { class, form, key, container }))
    }

    fn all_key() -> Desc {
        build::all()
    }

    /// Reads through [`check_read`], changes through [`check_change`]: a
    /// change with no facts is refused as one.
    fn check(event: &AppleEvent, context: Option<&Context<'_>>) -> Result<(), Refusal> {
        if is_read(event) {
            return check_read(event).map(|_| ());
        }
        check_change(event, context.ok_or(Refusal::NoFacts)?).map(|_| ())
    }

    #[test]
    fn what_rbxport_builds_is_accepted_and_safe() {
        let fake = Fake::new();
        let facts = fake.facts();
        let events = vec![
            build::remove_entry(HOUSE, 202),
            build::remove_entry(HOUSE, 203),
            build::append(LIB_PLAYLIST, 1003, HOUSE),
            build::append(LIB_PLAYLIST, 1005, EMPTY),
            build::delete_playlist(EMPTY),
            build::delete_empty_folder(EMPTY_FOLDER),
            build::make(USER_PLAYLIST, "New", None),
            build::make(FOLDER_PLAYLIST, "Crates", Some(DJ)),
            build::rename(build::user_playlist(HOUSE), "HOUSE 2"),
            build::rename(build::folder(DJ), "DJ sets"),
            build::move_into(EMPTY, DJ),
            build::set_track_field(LIB_PLAYLIST, 1001, RATING, Desc::Int(80)),
            build::set_track_field(LIB_PLAYLIST, 1002, COMMENT, Desc::Text(String::new())),
            build::set_track_field(LIB_PLAYLIST, 1001, BPM, Desc::Int(124)),
            build::add_file(Path::new("/Users/me/Music/new.aiff")),
            build::export_xml(build::user_playlist(HOUSE)),
            build::export_xml(build::by_id(LIBRARY_PLAYLIST, LIB_PLAYLIST, Desc::Null)),
            // Through the library source instead of the application.
            event(CORE, DELETE, Some(by_id(TRACK, 202, by_id(USER_PLAYLIST, HOUSE, by_id(SOURCE, LIB_SOURCE, Desc::Null)))), vec![]),
            event(CORE, DUPLICATE, Some(build::library_track(LIB_PLAYLIST, 1003)), vec![(TO, Desc::Insertion { object: Box::new(build::user_playlist(HOUSE)), position: END })]),
            // HOUSE holds 3 entries.
            build::move_range(HOUSE, 1, 2),
            build::move_range(HOUSE, 3, 3),
            build::move_range(HOUSE, 1, 3),
        ];
        for e in &events {
            accepts(e);
            fake.assert_safe(e, &facts);
        }
    }

    #[test]
    fn reads_pass_without_facts_and_mutations_do_not() {
        let read = build::get(spec(PROPERTY, FORM_PROPERTY, Desc::Type(NAME), spec(TRACK, FORM_INDEX, all_key(), build::user_playlist(HOUSE))));
        assert!(check(&read, None).is_ok());
        let count = event(CORE, COUNT, Some(spec(TRACK, FORM_INDEX, all_key(), build::user_playlist(HOUSE))), vec![(NEW, Desc::Type(TRACK))]);
        assert!(check(&count, None).is_ok());
        assert_eq!(check(&build::remove_entry(HOUSE, 202), None).unwrap_err(), Refusal::NoFacts);
        // A read with a stray parameter is not one rbxport sends.
        let odd = event(CORE, GET, Some(build::user_playlist(HOUSE)), vec![(DATA, Desc::Int(1))]);
        assert!(check(&odd, None).is_err());
        // Reads name only ids, names and kinds: not artwork data, lyrics or a
        // whole object, which can make Music fetch or work.
        for property in [*b"pPCT", *b"pLyr", *b"pRaw", *b"pALL", LOCATION, RATING] {
            let read = build::get(build::property(property, build::user_playlist(HOUSE)));
            assert_eq!(check(&read, None).unwrap_err(), Refusal::Shape("read"), "{property:?}");
        }
        assert!(check(&build::get(build::user_playlist(HOUSE)), None).is_err());
        let file = build::get(build::property(NAME, Desc::File(PathBuf::from("/x"))));
        assert!(check(&file, None).is_err());
    }

    #[test]
    fn deleting_a_track_from_the_library_is_refused_in_every_spelling() {
        let lib = by_id(LIBRARY_PLAYLIST, LIB_PLAYLIST, Desc::Null);
        let source = by_id(SOURCE, LIB_SOURCE, Desc::Null);
        let cases = vec![
            // track id N of library playlist
            by_id(TRACK, 1001, lib.clone()),
            // track id N of the application: library-wide
            by_id(TRACK, 1001, Desc::Null),
            by_id(TRACK, 1001, source.clone()),
            by_id(*b"cFlT", 1001, Desc::Null),
            // every track, of anything
            spec(TRACK, FORM_INDEX, all_key(), lib.clone()),
            spec(TRACK, FORM_INDEX, all_key(), Desc::Null),
            spec(TRACK, FORM_INDEX, all_key(), build::user_playlist(HOUSE)),
            // by index, name, whose, range
            spec(TRACK, FORM_INDEX, Desc::Int(1), build::user_playlist(HOUSE)),
            spec(TRACK, FORM_NAME, Desc::Text("Song".into()), build::user_playlist(HOUSE)),
            spec(TRACK, FORM_TEST, Desc::Other { kind: *b"cmpd", data: vec![] }, build::user_playlist(HOUSE)),
            spec(TRACK, FORM_WHOSE, Desc::Other { kind: *b"whos", data: vec![] }, build::user_playlist(HOUSE)),
            spec(TRACK, FORM_RANGE, Desc::Other { kind: *b"rang", data: vec![] }, build::user_playlist(HOUSE)),
            build::entry_range(HOUSE, 1, 2),
            spec(TRACK, FORM_RELATIVE, Desc::Enum(*b"next"), build::user_playlist(HOUSE)),
            // the built-in Music playlist, a user playlist of special kind Music
            build::entry(MUSIC, 101),
            // a user playlist specifier that is really the library playlist
            by_id(TRACK, 101, build::user_playlist(LIB_PLAYLIST)),
            // the library playlist and the source themselves
            lib.clone(),
            source,
            by_id(USER_PLAYLIST, MUSIC, Desc::Null),
            // a user playlist specifier that is really a folder: its tracks are its children's
            by_id(TRACK, 201, build::user_playlist(DJ)),
            // a playlist reached through something other than the top
            by_id(TRACK, 201, by_id(USER_PLAYLIST, HOUSE, build::folder(DJ))),
            by_id(TRACK, 201, by_id(USER_PLAYLIST, HOUSE, by_id(SOURCE, 99, Desc::Null))),
            // an id the read did not list, and a track id where an entry id goes
            build::entry(HOUSE, 999),
            build::entry(HOUSE, 1001),
            // smart and unticked playlists
            build::entry(SMART, 301),
            build::entry(UNTICKED, 401),
            // a list with one bad item
            Desc::List(vec![build::entry(HOUSE, 201), by_id(TRACK, 1001, lib)]),
            Desc::List(vec![]),
            // an id that is not an integer
            spec(TRACK, FORM_ID, Desc::Text("201".into()), build::user_playlist(HOUSE)),
            Desc::Other { kind: *b"obj ", data: vec![1, 2, 3] },
        ];
        let fake = Fake::new();
        for target in cases {
            let e = event(CORE, DELETE, Some(target), vec![]);
            refuses(&e);
            // Had it been sent, the pessimistic fake says what could have happened.
            let _ = fake.effects(&e);
        }
    }

    #[test]
    fn plain_playlists_with_their_entries_and_folders_with_no_playlists_are_deleted() {
        // A plain, ticked playlist goes with its entries: they stay in the library.
        accepts(&build::delete_playlist(HOUSE));
        accepts(&build::delete_playlist(EMPTY));
        assert_eq!(refuses(&build::delete_empty_folder(DJ)), Refusal::NotEmpty(DJ));
        // No tracks, but a playlist inside: deleting it would delete that playlist.
        assert_eq!(refuses(&build::delete_empty_folder(HOLLOW_FOLDER)), Refusal::NotEmpty(HOLLOW_FOLDER));
        // A folder named as a playlist, and a playlist named as a folder.
        assert_eq!(refuses(&build::delete_playlist(EMPTY_FOLDER)), Refusal::NotWritable(EMPTY_FOLDER));
        assert_eq!(refuses(&build::delete_empty_folder(EMPTY)), Refusal::NotWritable(EMPTY));
        // Built-in, smart and unticked playlists are never deleted.
        refuses(&build::delete_playlist(MUSIC));
        refuses(&build::delete_playlist(SMART));
        refuses(&build::delete_playlist(HOLLOW_CHILD));
    }

    #[test]
    fn set_touches_only_the_synced_fields_never_a_file() {
        for field in [LOCATION, ENABLED, *b"pHat", *b"pSfa", *b"pPIS", *b"pSpK", *b"pPlP", *b"pvis"] {
            assert_eq!(refuses(&build::set_track_field(LIB_PLAYLIST, 1001, field, Desc::Int(1))), Refusal::Field(field));
        }
        assert_eq!(refuses(&build::set_track_field(LIB_PLAYLIST, 1001, RATING, Desc::Int(101))), Refusal::Value(RATING));
        assert_eq!(refuses(&build::set_track_field(LIB_PLAYLIST, 1001, RATING, Desc::Text("5".into()))), Refusal::Value(RATING));
        assert_eq!(refuses(&build::set_track_field(LIB_PLAYLIST, 1001, NAME, Desc::Text("  ".into()))), Refusal::Value(NAME));
        // A track outside the ticked playlists.
        assert_eq!(refuses(&build::set_track_field(LIB_PLAYLIST, 1005, RATING, Desc::Int(20))), Refusal::UnknownTrack(1005));
        // Title, artist and album only for a track whose file stays put: Keep
        // Organized would move 1002's.
        accepts(&build::set_track_field(LIB_PLAYLIST, 1001, ARTIST, Desc::Text("A".into())));
        for field in [NAME, ARTIST, ALBUM] {
            assert_eq!(refuses(&build::set_track_field(LIB_PLAYLIST, 1002, field, Desc::Text("A".into()))), Refusal::MovesFile(1002));
        }
        accepts(&build::set_track_field(LIB_PLAYLIST, 1002, GENRE, Desc::Text("House".into())));
        // Through an entry, the application, every track.
        refuses(&event(CORE, SET, Some(build::property(RATING, build::entry(HOUSE, 201))), vec![(DATA, Desc::Int(20))]));
        refuses(&event(CORE, SET, Some(build::property(RATING, by_id(TRACK, 1001, Desc::Null))), vec![(DATA, Desc::Int(20))]));
        refuses(&event(
            CORE,
            SET,
            Some(build::property(RATING, spec(TRACK, FORM_INDEX, all_key(), by_id(LIBRARY_PLAYLIST, LIB_PLAYLIST, Desc::Null)))),
            vec![(DATA, Desc::Int(0))],
        ));
        // Playlists: name only, and only writable ones.
        assert_eq!(refuses(&event(CORE, SET, Some(build::property(*b"pShf", build::user_playlist(HOUSE))), vec![(DATA, Desc::Bool(true))])), Refusal::Field(*b"pShf"));
        refuses(&build::rename(build::user_playlist(SMART), "x"));
        refuses(&build::rename(build::user_playlist(MUSIC), "x"));
        refuses(&build::rename(build::user_playlist(HOUSE), ""));
        // No value, or a second one.
        refuses(&event(CORE, SET, Some(build::property(RATING, build::library_track(LIB_PLAYLIST, 1001))), vec![]));
        refuses(&event(
            CORE,
            SET,
            Some(build::property(RATING, build::library_track(LIB_PLAYLIST, 1001))),
            vec![(DATA, Desc::Int(1)), (DATA, Desc::Int(2))],
        ));
    }

    #[test]
    fn other_mutations_keep_to_their_one_shape() {
        // duplicate: a playlist or source as the source, or to anything but a writable playlist.
        refuses(&event(CORE, DUPLICATE, Some(build::user_playlist(HOUSE)), vec![(TO, build::user_playlist(EMPTY))]));
        refuses(&event(CORE, DUPLICATE, Some(build::library_track(LIB_PLAYLIST, 1001)), vec![(TO, by_id(LIBRARY_PLAYLIST, LIB_PLAYLIST, Desc::Null))]));
        refuses(&build::append(LIB_PLAYLIST, 1001, SMART));
        refuses(&build::append(LIB_PLAYLIST, 1001, DJ));
        refuses(&build::append(LIB_PLAYLIST, 9999, HOUSE));
        // A list of tracks: Music refuses it, and so does the check.
        let list = Desc::List(vec![build::library_track(LIB_PLAYLIST, 1003), build::library_track(LIB_PLAYLIST, 1004)]);
        assert_eq!(refuses(&event(CORE, DUPLICATE, Some(list), vec![(TO, build::user_playlist(HOUSE))])), Refusal::Shape("duplicate source"));
        refuses(&event(CORE, DUPLICATE, Some(build::library_track(LIB_PLAYLIST, 1001)), vec![]));
        refuses(&event(CORE, DUPLICATE, Some(build::entry(HOUSE, 201)), vec![(TO, build::user_playlist(EMPTY))]));
        // move: folders stay put; only into a writable folder.
        refuses(&event(CORE, MOVE, Some(build::folder(EMPTY_FOLDER)), vec![(TO, build::folder(DJ))]));
        refuses(&event(CORE, MOVE, Some(build::user_playlist(EMPTY)), vec![(TO, by_id(SOURCE, LIB_SOURCE, Desc::Null))]));
        refuses(&build::move_into(SMART, DJ));
        refuses(&build::move_into(EMPTY, HOUSE));
        // make: a plain playlist or folder with a name, nothing else.
        refuses(&build::make(LIBRARY_PLAYLIST, "x", None));
        refuses(&build::make(*b"cSuP", "x", None));
        refuses(&build::make(USER_PLAYLIST, " ", None));
        refuses(&build::make(USER_PLAYLIST, "x", Some(HOUSE)));
        refuses(&event(
            CORE,
            MAKE,
            None,
            vec![(NEW, Desc::Type(USER_PLAYLIST)), (PROPERTIES, Desc::Record(vec![(NAME, Desc::Text("x".into())), (*b"pSmt", Desc::Bool(true))]))],
        ));
        // add: never a playlist or library file, even one listed as addable.
        assert_eq!(refuses(&build::add_file(Path::new("/Users/me/Music/list.m3u8"))), Refusal::File(PathBuf::from("/Users/me/Music/list.m3u8")));
        // add: only allowlisted files, never to a playlist.
        assert_eq!(refuses(&build::add_file(Path::new("/Users/me/Music"))), Refusal::File(PathBuf::from("/Users/me/Music")));
        let mut to_playlist = build::add_file(Path::new("/Users/me/Music/new.aiff"));
        to_playlist.params.push((TO, build::user_playlist(HOUSE)));
        refuses(&to_playlist);
        // export: never to a file.
        let mut to_file = build::export_xml(build::user_playlist(HOUSE));
        to_file.params.push((TO, Desc::File(PathBuf::from("/tmp/x.xml"))));
        refuses(&to_file);
        refuses(&event(HOOK, EXPORT, Some(build::user_playlist(HOUSE)), vec![(EXPORT_AS, Desc::Enum(*b"kM38"))]));
    }

    /// `tracks first thru last of <container>`, its boundaries counted in
    /// `of` (the current container when rbxport builds it).
    fn range(class: Code, first: Desc, last: Desc, of: &Desc, container: Desc) -> Desc {
        let boundary = |i: Desc| spec(class, FORM_INDEX, i, of.clone());
        spec(class, FORM_RANGE, Desc::Typed { kind: FORM_RANGE, fields: vec![(RANGE_START, boundary(first)), (RANGE_STOP, boundary(last))] }, container)
    }

    fn ccnt() -> Desc {
        Desc::Other { kind: CURRENT_CONTAINER, data: vec![] }
    }

    fn to_end(of: Desc) -> Desc {
        Desc::Insertion { object: Box::new(of), position: END }
    }

    #[test]
    fn a_range_move_keeps_to_its_one_shape() {
        let house = || build::user_playlist(HOUSE);
        let moving = |direct: Desc, to: Desc| event(CORE, MOVE, Some(direct), vec![(TO, to)]);
        let tracks = |first: i64, last: i64, of: Desc| range(TRACK, Desc::Int(first), Desc::Int(last), &ccnt(), of);
        let lib = by_id(LIBRARY_PLAYLIST, LIB_PLAYLIST, Desc::Null);
        let cases = vec![
            // A list of entries (Music refuses it, -1708), every entry, a test.
            moving(Desc::List(vec![build::entry(HOUSE, 201), build::entry(HOUSE, 202)]), to_end(house())),
            moving(spec(TRACK, FORM_INDEX, all_key(), house()), to_end(house())),
            moving(spec(TRACK, FORM_TEST, Desc::Other { kind: *b"cmpd", data: vec![] }, house()), to_end(house())),
            // One entry by id or by index.
            moving(build::entry(HOUSE, 201), to_end(house())),
            moving(spec(TRACK, FORM_INDEX, Desc::Int(3), house()), to_end(house())),
            // Positions Music silently treats as the end (R2–R4).
            moving(tracks(1, 2, house()), Desc::Insertion { object: Box::new(house()), position: *b"bgng" }),
            moving(tracks(1, 2, house()), Desc::Insertion { object: Box::new(build::entry(HOUSE, 203)), position: *b"befo" }),
            moving(tracks(1, 2, house()), Desc::Insertion { object: Box::new(build::entry(HOUSE, 203)), position: *b"afte" }),
            // The library, the Music playlist, a folder, smart and unticked playlists.
            moving(tracks(1, 2, lib.clone()), to_end(house())),
            moving(tracks(1, 2, lib.clone()), to_end(lib.clone())),
            moving(tracks(1, 2, build::user_playlist(MUSIC)), to_end(build::user_playlist(MUSIC))),
            moving(tracks(1, 1, build::user_playlist(DJ)), to_end(build::user_playlist(DJ))),
            moving(tracks(1, 1, build::folder(DJ)), to_end(build::folder(DJ))),
            moving(tracks(1, 1, build::user_playlist(SMART)), to_end(build::user_playlist(SMART))),
            moving(tracks(1, 1, build::user_playlist(UNTICKED)), to_end(build::user_playlist(UNTICKED))),
            // To another playlist, or to P itself rather than its end.
            moving(tracks(1, 2, house()), to_end(build::user_playlist(EMPTY))),
            moving(tracks(1, 2, house()), house()),
            // Boundaries by id, or counted in another container.
            moving(spec(TRACK, FORM_RANGE, Desc::Typed { kind: FORM_RANGE, fields: vec![(RANGE_START, build::entry(HOUSE, 201)), (RANGE_STOP, build::entry(HOUSE, 202))] }, house()), to_end(house())),
            moving(range(TRACK, Desc::Int(1), Desc::Int(2), &lib, house()), to_end(house())),
            moving(range(TRACK, Desc::Int(1), Desc::Int(2), &house(), house()), to_end(house())),
            moving(range(TRACK, Desc::Int(1), Desc::Int(2), &Desc::Null, house()), to_end(house())),
            // Text indices; a range record with a missing or extra field.
            moving(range(TRACK, Desc::Text("1".into()), Desc::Text("2".into()), &ccnt(), house()), to_end(house())),
            moving(spec(TRACK, FORM_RANGE, Desc::Typed { kind: FORM_RANGE, fields: vec![(RANGE_START, spec(TRACK, FORM_INDEX, Desc::Int(1), ccnt()))] }, house()), to_end(house())),
            moving(spec(TRACK, FORM_RANGE, Desc::Other { kind: *b"rang", data: vec![] }, house()), to_end(house())),
            // Another class of track, and playlists of the source.
            moving(range(*b"cFlT", Desc::Int(1), Desc::Int(2), &ccnt(), house()), to_end(house())),
            moving(range(PLAYLIST, Desc::Int(1), Desc::Int(3), &ccnt(), by_id(SOURCE, LIB_SOURCE, Desc::Null)), to_end(build::folder(DJ))),
            // Through a folder rather than the top.
            moving(tracks(1, 2, by_id(USER_PLAYLIST, HOUSE, build::folder(DJ))), to_end(house())),
        ];
        for e in &cases {
            assert!(!matches!(refuses(e), Refusal::OutOfRange { .. }), "{e:?}");
        }
        // Bounds: HOUSE holds 3.
        for (first, last) in [(0, 1), (-1, 2), (2, 1), (1, 4), (4, 4), (0, 0)] {
            let refusal = refuses(&build::move_range(HOUSE, first, last));
            assert_eq!(refusal, Refusal::OutOfRange { playlist: HOUSE, first, last, count: 3 });
        }
        // Hidden cloud-only entries count: the facts' Apple Event count wins.
        let mut facts = Fake::new().facts();
        facts.playlists.get_mut(&HOUSE).unwrap().track_count = 4;
        assert!(check(&build::move_range(HOUSE, 2, 4), Some(&context(&facts))).is_ok());
        // Extra or missing parameters.
        let mut extra = build::move_range(HOUSE, 1, 2);
        extra.params.push((DATA, Desc::Int(1)));
        assert_eq!(refuses(&extra), Refusal::Shape("parameters"));
        let mut twice = build::move_range(HOUSE, 1, 2);
        twice.params.push(twice.params[0].clone());
        refuses(&twice);
        let mut none = build::move_range(HOUSE, 1, 2);
        none.params.clear();
        refuses(&none);
        // Deleting a range is refused too.
        refuses(&event(CORE, DELETE, Some(build::entry_range(HOUSE, 1, 2)), vec![]));
    }

    #[test]
    fn commands_rbxport_never_sends_are_refused() {
        let commands: [(&[u8; 4], &[u8; 4]); 23] = [
            (b"aevt", b"quit"),
            (b"aevt", b"odoc"),
            (b"aevt", b"pdoc"),
            (b"aevt", b"oapp"),
            (b"GURL", b"GURL"),
            (b"core", b"save"),
            (b"core", b"clos"),
            (b"misc", b"slct"),
            (b"hook", b"Conv"),
            (b"hook", b"Dwnl"),
            (b"hook", b"Rfrs"),
            (b"hook", b"Play"),
            (b"hook", b"Revl"),
            (b"hook", b"Srch"),
            (b"hook", b"Stop"),
            (b"hook", b"Paus"),
            (b"hook", b"Next"),
            (b"hook", b"Prev"),
            (b"hook", b"PlPs"),
            (b"hook", b"Back"),
            (b"hook", b"Fast"),
            (b"hook", b"Rwnd"),
            (b"misc", b"dosc"),
        ];
        for (class, id) in commands {
            let e = event(*class, *id, Some(build::user_playlist(HOUSE)), vec![]);
            assert_eq!(refuses(&e), Refusal::Command { class: *class, id: *id });
            assert!(check(&e, None).is_err());
        }
    }

    #[test]
    fn facts_must_be_fresh_and_from_the_same_music() {
        let facts = Fake::new().facts();
        let e = build::remove_entry(HOUSE, 202);
        let relaunched = Context { facts: &facts, target: MusicProcess { pid: 700, launched_ms: 2_000 }, now: facts.read_at };
        assert_eq!(check(&e, Some(&relaunched)).unwrap_err(), Refusal::WrongProcess);
        let late = Context { facts: &facts, target: PROCESS, now: facts.read_at + MAX_FACT_AGE + Duration::from_millis(1) };
        assert_eq!(check(&e, Some(&late)).unwrap_err(), Refusal::StaleFacts);
        // One entry per event: a list is refused, as Music refuses it.
        let list = Desc::List(vec![build::entry(HOUSE, 201), build::entry(HOUSE, 203)]);
        assert_eq!(refuses(&event(CORE, DELETE, Some(list), vec![])), Refusal::Shape("delete target"));
    }

    /// A small deterministic generator, so the random cases repeat exactly.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
        fn pick<T: Clone>(&mut self, from: &[T]) -> T {
            from[self.below(from.len())].clone()
        }
    }

    const CLASSES: [Code; 10] = [TRACK, USER_PLAYLIST, FOLDER_PLAYLIST, LIBRARY_PLAYLIST, SOURCE, *b"cPly", *b"cFlT", *b"cSuP", PROPERTY, *b"capp"];
    const FORMS: [Code; 7] = [FORM_ID, FORM_INDEX, FORM_NAME, FORM_TEST, FORM_RANGE, FORM_WHOSE, FORM_PROPERTY];
    const IDS: [i64; 22] = [1, 2, 3, 10, 11, 12, 13, 14, 15, 16, 17, 101, 201, 202, 203, 301, 401, 1001, 1002, 1003, 1005, 9999];
    const FIELDS: [Code; 10] = [NAME, RATING, COMMENT, BPM, YEAR, LOCATION, ENABLED, *b"pHat", ARTIST, *b"pSpK"];
    const EVENTS: [(Code, Code); 14] = [
        (CORE, DELETE),
        (CORE, DUPLICATE),
        (CORE, MOVE),
        (CORE, MAKE),
        (CORE, SET),
        (HOOK, ADD),
        (HOOK, EXPORT),
        (CORE, GET),
        (CORE, COUNT),
        (HOOK, *b"Conv"),
        (HOOK, *b"Dwnl"),
        (*b"aevt", *b"quit"),
        (CORE, *b"save"),
        (*b"misc", *b"slct"),
    ];

    fn random_desc(rng: &mut Rng, depth: u32) -> Desc {
        match rng.below(if depth == 0 { 6 } else { 11 }) {
            0 => Desc::Null,
            1 => Desc::Int(rng.pick(&IDS)),
            2 => Desc::Text(rng.pick(&["", "x", "HOUSE"]).to_owned()),
            3 => Desc::Type(rng.pick(&FIELDS)),
            4 => all_key(),
            5 => Desc::File(PathBuf::from(rng.pick(&["/Users/me/Music/new.aiff", "/Users/me/Music", "/tmp/x"]))),
            6 => Desc::List((0..rng.below(3)).map(|_| random_spec(rng, depth - 1)).collect()),
            7 => Desc::Insertion { object: Box::new(random_spec(rng, depth - 1)), position: rng.pick(&[END, *b"bgng", *b"befo"]) },
            8 => Desc::Record(vec![(rng.pick(&FIELDS), random_desc(rng, depth - 1))]),
            9 => Desc::Typed { kind: rng.pick(&[*b"cmpd", *b"logi", *b"reco"]), fields: vec![(rng.pick(&FIELDS), random_desc(rng, depth - 1))] },
            _ => random_spec(rng, depth - 1),
        }
    }

    fn random_spec(rng: &mut Rng, depth: u32) -> Desc {
        let class = rng.pick(&CLASSES);
        let form = rng.pick(&FORMS);
        let key = match rng.below(4) {
            // A range's key: boundaries counted in the current container or in
            // something else, by index or by anything.
            _ if form == FORM_RANGE && rng.below(3) != 0 => {
                let of = if rng.below(3) == 0 { random_desc(rng, 0) } else { ccnt() };
                let mut bound = || spec(rng.pick(&CLASSES[..3]), rng.pick(&[FORM_INDEX, FORM_ID]), Desc::Int(rng.pick(&[-1, 0, 1, 2, 3, 4, 201])), of.clone());
                let (first, last) = (bound(), bound());
                Desc::Typed { kind: FORM_RANGE, fields: vec![(RANGE_START, first), (RANGE_STOP, last)] }
            }
            0 | 1 => Desc::Int(rng.pick(&IDS)),
            2 => Desc::Type(rng.pick(&FIELDS)),
            _ => random_desc(rng, 0),
        };
        let container = if depth == 0 || rng.below(3) == 0 {
            if rng.below(4) == 0 {
                by_id(SOURCE, LIB_SOURCE, Desc::Null)
            } else {
                Desc::Null
            }
        } else {
            random_spec(rng, depth - 1)
        };
        spec(class, form, key, container)
    }

    fn random_event(rng: &mut Rng) -> AppleEvent {
        let (class, id) = rng.pick(&EVENTS);
        let direct = (rng.below(5) != 0).then(|| random_desc(rng, 3));
        let keys = [TO, DATA, NEW, PROPERTIES, EXPORT_AS];
        let params = (0..rng.below(3)).map(|_| (rng.pick(&keys), random_desc(rng, 2))).collect();
        event(class, id, direct, params)
    }

    /// Changes one piece of an event: a code, an id, a form, a container.
    fn mutate_desc(rng: &mut Rng, desc: &mut Desc) {
        match desc {
            Desc::Object(spec) => match rng.below(6) {
                0 => spec.class = rng.pick(&CLASSES),
                1 => spec.form = rng.pick(&FORMS),
                2 => spec.key = Desc::Int(rng.pick(&IDS)),
                3 => spec.container = random_desc(rng, 2),
                4 => spec.container = Desc::Null,
                _ => mutate_desc(rng, &mut spec.container),
            },
            Desc::List(items) if !items.is_empty() => {
                let i = rng.below(items.len());
                mutate_desc(rng, &mut items[i]);
            }
            Desc::Insertion { object, position } => {
                if rng.below(4) == 0 {
                    *position = rng.pick(&[END, *b"bgng", *b"befo", *b"afte"]);
                } else {
                    mutate_desc(rng, object);
                }
            }
            Desc::Record(fields) if !fields.is_empty() => fields[0].0 = rng.pick(&FIELDS),
            Desc::Typed { fields, .. } if !fields.is_empty() => {
                let i = rng.below(fields.len());
                mutate_desc(rng, &mut fields[i].1);
            }
            other => *other = random_desc(rng, 2),
        }
    }

    fn mutate(rng: &mut Rng, event: &mut AppleEvent) {
        match rng.below(5) {
            0 => {
                let (class, id) = rng.pick(&EVENTS);
                event.class = class;
                event.id = id;
            }
            1 if !event.params.is_empty() => {
                let i = rng.below(event.params.len());
                mutate_desc(rng, &mut event.params[i].1);
            }
            2 => event.params.push(([TO, DATA, NEW][rng.below(3)], random_desc(rng, 2))),
            _ => {
                if let Some(direct) = &mut event.direct {
                    mutate_desc(rng, direct);
                }
            }
        }
    }

    /// Hundreds of thousands of random events, and mutants of the events
    /// rbxport builds: every one the check lets through must be safe even
    /// against a Music that resolves anything vague as everything.
    #[test]
    fn nothing_accepted_can_delete_from_the_library_against_a_pessimistic_music() {
        let fake = Fake::new();
        let facts = fake.facts();
        let ctx = context(&facts);
        let valid = [
            build::remove_entry(HOUSE, 201),
            build::append(LIB_PLAYLIST, 1003, HOUSE),
            build::delete_playlist(EMPTY),
            build::delete_playlist(HOUSE),
            build::delete_empty_folder(EMPTY_FOLDER),
            build::make(USER_PLAYLIST, "New", Some(DJ)),
            build::rename(build::user_playlist(HOUSE), "H"),
            build::move_into(EMPTY, DJ),
            build::move_range(HOUSE, 1, 2),
            build::set_track_field(LIB_PLAYLIST, 1001, RATING, Desc::Int(60)),
            build::add_file(Path::new("/Users/me/Music/new.aiff")),
            build::export_xml(build::user_playlist(HOUSE)),
        ];
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let mut accepted: HashMap<(Code, Code), usize> = HashMap::new();
        for round in 0..300_000 {
            let candidate = if round % 2 == 0 {
                random_event(&mut rng)
            } else {
                let mut e = rng.pick(&valid);
                for _ in 0..=rng.below(3) {
                    mutate(&mut rng, &mut e);
                }
                e
            };
            if check(&candidate, Some(&ctx)).is_ok() {
                // The two kinds of move are counted apart.
                let id = if candidate.id == MOVE && is_range(candidate.direct.as_ref()) { *b"rang" } else { candidate.id };
                *accepted.entry((candidate.class, id)).or_default() += 1;
                fake.assert_safe(&candidate, &facts);
            }
        }
        // The mutants must reach every accepting path of the gate, or the test
        // proves little: reads do not count.
        for kind in [(CORE, DELETE), (CORE, DUPLICATE), (CORE, MOVE), (CORE, *b"rang"), (CORE, MAKE), (CORE, SET), (HOOK, ADD), (HOOK, EXPORT)] {
            let n = accepted.get(&kind).copied().unwrap_or(0);
            assert!(n >= 20, "only {n} {}{} changes were accepted", show(kind.0), show(kind.1));
        }
    }

    /// The fake is the oracle above, so it must itself see the danger: each
    /// of these, were it let through, deletes from the library or touches a file.
    #[test]
    fn the_pessimistic_music_sees_a_library_delete() {
        let fake = Fake::new();
        let lib = by_id(LIBRARY_PLAYLIST, LIB_PLAYLIST, Desc::Null);
        let unsafe_events = [
            event(CORE, DELETE, Some(by_id(TRACK, 1001, lib.clone())), vec![]),
            event(CORE, DELETE, Some(by_id(TRACK, 1001, Desc::Null)), vec![]),
            event(CORE, DELETE, Some(build::entry(MUSIC, 101)), vec![]),
            event(CORE, DELETE, Some(build::entry(HOUSE, 999_999)), vec![]),
            event(CORE, DELETE, Some(spec(TRACK, FORM_INDEX, all_key(), lib.clone())), vec![]),
            event(CORE, DELETE, Some(build::user_playlist(MUSIC)), vec![]),
            event(CORE, DELETE, Some(build::folder(DJ)), vec![]),
            event(CORE, DELETE, Some(build::user_playlist(9999)), vec![]),
            build::set_track_field(LIB_PLAYLIST, 1001, LOCATION, Desc::File(PathBuf::from("/x"))),
            event(HOOK, *b"Conv", Some(build::library_track(LIB_PLAYLIST, 1001)), vec![]),
            // A range of the library, or of the Music playlist, moved into HOUSE.
            event(CORE, MOVE, Some(range(TRACK, Desc::Int(1), Desc::Int(2), &ccnt(), lib.clone())), vec![(TO, to_end(build::user_playlist(HOUSE)))]),
            event(CORE, MOVE, Some(range(TRACK, Desc::Int(1), Desc::Int(2), &ccnt(), build::user_playlist(MUSIC))), vec![(TO, to_end(build::user_playlist(HOUSE)))]),
        ];
        let facts = fake.facts();
        for e in &unsafe_events {
            let caught = std::panic::catch_unwind(|| fake.assert_safe(e, &facts));
            assert!(caught.is_err(), "the fake missed {e:?}");
            assert!(check(e, Some(&context(&facts))).is_err(), "the check let through {e:?}");
        }
    }
}
