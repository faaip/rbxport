//! The one place Apple Events to Music leave rbxport
//! (docs/plans/music-app-live-link.md, S1, S10, §8c item 3).
//!
//! [`send_read`] takes a [`CheckedRead`], which only
//! [`check_read`](crate::music_firewall::check_read) makes, so the compiler
//! holds this module to reads (`get`, `count`, `exists`). A
//! [`CheckedChange`], which only
//! [`check_change`](crate::music_firewall::check_change) makes, is sent by
//! `send_change`, which the edit pipeline reaches through one call
//! (`music_link`'s `Env::send`), and the sandbox spikes in test builds.
//!
//! Events go to one Music process by its pid, the one the facts were read
//! from, never to "Music" by name: a relaunched Music does not receive an
//! event built for the old one.

#[cfg(not(target_os = "macos"))]
use crate::error::{AppError, AppResult, ErrorKind};
#[allow(unused_imports, reason = "named in the docs above")]
use crate::music_firewall::{CheckedChange, CheckedRead};
#[cfg(not(target_os = "macos"))]
use crate::music_firewall::{Desc, MusicProcess};

/// How long a read may take before it counts as failed.
pub const READ_TIMEOUT_SECONDS: f64 = 10.0;

#[cfg(target_os = "macos")]
pub use native::{describe, music_process, music_version, send_change, send_read};

#[cfg(target_os = "macos")]
mod native {
    #![allow(
        unsafe_code,
        reason = "NSURL path construction and descriptor bytes go through objc2's unsafe constructors"
    )]

    use std::path::PathBuf;

    use objc2::rc::Retained;
    use objc2_app_kit::NSRunningApplication;
    use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventSendOptions, NSData, NSString, NSURL};

    use super::READ_TIMEOUT_SECONDS;
    use crate::error::{AppError, AppResult, ErrorKind};
    use crate::music_firewall::code::DIRECT;
    use crate::music_firewall::{AppleEvent, CheckedChange, CheckedRead, Code, Desc, MusicProcess, ObjectSpecifier};

    const MUSIC: &str = "com.apple.Music";

    fn os(code: Code) -> u32 {
        u32::from_be_bytes(code)
    }

    fn code(value: u32) -> Code {
        value.to_be_bytes()
    }

    const NULL: Code = *b"null";
    const LONG: Code = *b"long";
    const SHORT: Code = *b"shor";
    /// typeUInt32: how Music answers `id`.
    const UINT32: Code = *b"magn";
    const SINT64: Code = *b"comp";
    const UINT64: Code = *b"ucom";
    const UTXT: Code = *b"utxt";
    const UTF8: Code = *b"utf8";
    const TEXT: Code = *b"TEXT";
    const BOOL: Code = *b"bool";
    const TRUE: Code = *b"true";
    const FALSE: Code = *b"fals";
    const ENUM: Code = *b"enum";
    const TYPE: Code = *b"type";
    const FURL: Code = *b"furl";
    const LIST: Code = *b"list";
    const RECORD: Code = *b"reco";
    const OBJECT: Code = *b"obj ";
    const INSERTION: Code = *b"insl";
    const WANT: Code = *b"want";
    const FORM: Code = *b"form";
    const SELD: Code = *b"seld";
    const FROM: Code = *b"from";
    const KOBJ: Code = *b"kobj";
    const KPOS: Code = *b"kpos";
    const ERROR_NUMBER: Code = *b"errn";
    const ERROR_TEXT: Code = *b"errs";

    fn record<'d>(fields: impl IntoIterator<Item = (Code, &'d Desc)>) -> Option<Retained<NSAppleEventDescriptor>> {
        let out = NSAppleEventDescriptor::recordDescriptor();
        for (key, value) in fields {
            let value = encode(value)?;
            out.setDescriptor_forKeyword(&value, os(key));
        }
        Some(out)
    }

    fn pairs(fields: &[(Code, Desc)]) -> impl Iterator<Item = (Code, &Desc)> {
        fields.iter().map(|(key, value)| (*key, value))
    }

    /// The descriptor for `desc`, or `None` for a value Apple Events cannot
    /// carry as built (an integer wider than 32 bits, a path that is no URL).
    pub(super) fn encode(desc: &Desc) -> Option<Retained<NSAppleEventDescriptor>> {
        Some(match desc {
            Desc::Null => NSAppleEventDescriptor::nullDescriptor(),
            Desc::Int(value) => NSAppleEventDescriptor::descriptorWithInt32(i32::try_from(*value).ok()?),
            Desc::Text(text) => NSAppleEventDescriptor::descriptorWithString(&NSString::from_str(text)),
            Desc::Bool(value) => NSAppleEventDescriptor::descriptorWithBoolean(u8::from(*value)),
            Desc::Enum(value) => NSAppleEventDescriptor::descriptorWithEnumCode(os(*value)),
            Desc::Type(value) => NSAppleEventDescriptor::descriptorWithTypeCode(os(*value)),
            Desc::File(path) => {
                let path = NSString::from_str(path.to_str()?);
                NSAppleEventDescriptor::descriptorWithFileURL(&NSURL::fileURLWithPath(&path))
            }
            Desc::List(items) => {
                let out = NSAppleEventDescriptor::listDescriptor();
                for item in items {
                    // Index 0 appends.
                    let item = encode(item)?;
                    out.insertDescriptor_atIndex(&item, 0);
                }
                out
            }
            Desc::Record(fields) => record(pairs(fields))?,
            Desc::Object(spec) => {
                let (want, form) = (Desc::Type(spec.class), Desc::Enum(spec.form));
                record([(WANT, &want), (FORM, &form), (SELD, &spec.key), (FROM, &spec.container)])?
                    .coerceToDescriptorType(os(OBJECT))?
            }
            Desc::Insertion { object, position } => {
                let position = Desc::Enum(*position);
                record([(KOBJ, &**object), (KPOS, &position)])?.coerceToDescriptorType(os(INSERTION))?
            }
            Desc::Typed { kind, fields } => record(pairs(fields))?.coerceToDescriptorType(os(*kind))?,
            Desc::Other { kind, data } => {
                NSAppleEventDescriptor::descriptorWithDescriptorType_data(os(*kind), Some(&NSData::with_bytes(data)))?
            }
        })
    }

    fn fields(desc: &NSAppleEventDescriptor) -> Vec<(Code, Desc)> {
        (1..=desc.numberOfItems())
            .filter_map(|i| {
                let key = desc.keywordForDescriptorAtIndex(i);
                desc.descriptorAtIndex(i).map(|d| (code(key), decode(&d)))
            })
            .collect()
    }

    fn keyed(desc: &NSAppleEventDescriptor, key: Code) -> Desc {
        desc.descriptorForKeyword(os(key)).map_or(Desc::Null, |d| decode(&d))
    }

    /// The value a descriptor carries, as [`Desc`]: exactly the inverse of
    /// [`encode`] for what rbxport builds, and `Other` for the rest.
    pub(super) fn decode(desc: &NSAppleEventDescriptor) -> Desc {
        let kind = code(desc.descriptorType());
        match kind {
            NULL => Desc::Null,
            LONG | SHORT => Desc::Int(i64::from(desc.int32Value())),
            UINT32 | SINT64 | UINT64 => {
                let bytes = desc.data().to_vec();
                let value = match (kind, bytes.as_slice().try_into(), bytes.as_slice().try_into()) {
                    (UINT32, Ok(four), _) => Some(i64::from(u32::from_ne_bytes(four))),
                    (SINT64, _, Ok(eight)) => Some(i64::from_ne_bytes(eight)),
                    (UINT64, _, Ok(eight)) => i64::try_from(u64::from_ne_bytes(eight)).ok(),
                    _ => None,
                };
                value.map_or(Desc::Other { kind, data: bytes }, Desc::Int)
            }
            UTXT | UTF8 | TEXT => Desc::Text(desc.stringValue().map(|s| s.to_string()).unwrap_or_default()),
            BOOL | TRUE | FALSE => Desc::Bool(desc.booleanValue() != 0),
            ENUM => Desc::Enum(code(desc.enumCodeValue())),
            TYPE => Desc::Type(code(desc.typeCodeValue())),
            FURL => match desc.fileURLValue().and_then(|url| url.path()) {
                Some(path) => Desc::File(PathBuf::from(path.to_string())),
                None => Desc::Other { kind, data: desc.data().to_vec() },
            },
            LIST => Desc::List((1..=desc.numberOfItems()).filter_map(|i| desc.descriptorAtIndex(i)).map(|d| decode(&d)).collect()),
            RECORD => Desc::Record(fields(desc)),
            OBJECT => {
                let class = match keyed(desc, WANT) {
                    Desc::Type(c) => c,
                    _ => *b"????",
                };
                let form = match keyed(desc, FORM) {
                    Desc::Enum(c) | Desc::Type(c) => c,
                    _ => *b"????",
                };
                Desc::Object(Box::new(ObjectSpecifier { class, form, key: keyed(desc, SELD), container: keyed(desc, FROM) }))
            }
            INSERTION => match keyed(desc, KPOS) {
                Desc::Enum(position) => Desc::Insertion { object: Box::new(keyed(desc, KOBJ)), position },
                _ => Desc::Other { kind, data: desc.data().to_vec() },
            },
            _ if desc.isRecordDescriptor() => Desc::Typed { kind, fields: fields(desc) },
            _ => Desc::Other { kind, data: desc.data().to_vec() },
        }
    }

    /// The Apple Event for `event`, addressed to one Music process.
    pub(super) fn build(event: &AppleEvent, to: MusicProcess) -> Option<Retained<NSAppleEventDescriptor>> {
        let target = NSAppleEventDescriptor::descriptorWithProcessIdentifier(to.pid);
        // kAutoGenerateReturnID and kAnyTransactionID.
        let out = NSAppleEventDescriptor::appleEventWithEventClass_eventID_targetDescriptor_returnID_transactionID(
            os(event.class),
            os(event.id),
            Some(&target),
            -1,
            0,
        );
        // The attributes AppleScript sends with every event: no subject, and
        // its default considerations. Music handled `duplicate` worse without
        // them (-1708 where AppleScript got -10006, 2026-11-13).
        out.setAttributeDescriptor_forKeyword(&NSAppleEventDescriptor::nullDescriptor(), os(*b"subj"));
        out.setAttributeDescriptor_forKeyword(&NSAppleEventDescriptor::descriptorWithInt32(65_536), os(*b"csig"));
        if let Some(direct) = &event.direct {
            let direct = encode(direct)?;
            out.setParamDescriptor_forKeyword(&direct, os(DIRECT));
        }
        for (key, value) in &event.params {
            let value = encode(value)?;
            out.setParamDescriptor_forKeyword(&value, os(*key));
        }
        Some(out)
    }

    /// The event as it would be sent, in `AEPrint` form, for the person
    /// approving it to read.
    pub fn describe(change: &CheckedChange<'_>) -> String {
        build(change.event(), change.target()).map_or_else(|| "(an event that cannot be built)".to_owned(), |e| format!("{e:?}"))
    }

    /// The running Music, if there is one. Never launches it.
    pub fn music_process() -> Option<MusicProcess> {
        let apps = NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(MUSIC));
        let app = apps.iter().find(|app| !app.isTerminated())?;
        let pid = app.processIdentifier();
        // Milliseconds since 1970: positive and far below u64's range.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a launch date in ms since 1970")]
        let launched_ms = (app.launchDate()?.timeIntervalSince1970().max(0.0) * 1000.0) as u64;
        (pid > 0).then_some(MusicProcess { pid, launched_ms })
    }

    /// The running Music's own version (`CFBundleShortVersionString`), read
    /// from its bundle; None without a running Music.
    pub fn music_version() -> Option<String> {
        let apps = NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(MUSIC));
        let app = apps.iter().find(|app| !app.isTerminated())?;
        let bundle = app.bundleURL()?.path()?.to_string();
        let info = std::path::Path::new(&bundle).join("Contents/Info.plist");
        let out = std::process::Command::new("/usr/bin/plutil")
            .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
            .arg(&info)
            .output()
            .ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }

    /// Sends a read to one Music process and answers its result.
    pub fn send_read(read: &CheckedRead<'_>, to: MusicProcess) -> AppResult<Desc> {
        send(read.event(), to, READ_TIMEOUT_SECONDS, "read")
    }

    /// Sends one change that passed the firewall. Music must still be the
    /// process the change was checked against.
    pub fn send_change(change: &CheckedChange<'_>) -> AppResult<Desc> {
        send(change.event(), change.target(), 30.0, "change")
    }

    fn send(event: &AppleEvent, to: MusicProcess, timeout: f64, what: &str) -> AppResult<Desc> {
        if music_process() != Some(to) {
            return Err(AppError::new(ErrorKind::Conflict, "Music was quit or relaunched since it was read."));
        }
        let apple_event = build(event, to)
            .ok_or_else(|| AppError::new(ErrorKind::Internal, format!("The {what} for Music could not be built.")))?;
        let options = NSAppleEventSendOptions::WaitForReply | NSAppleEventSendOptions::NeverInteract;
        let reply = apple_event.sendEventWithOptions_timeout_error(options, timeout).map_err(|e| {
            AppError::new(ErrorKind::Conflict, format!("Music did not answer a {what}."))
                .with_detail(format!("{} ({})", e.localizedDescription(), e.code()))
        })?;
        if let Some(number) = reply.paramDescriptorForKeyword(os(ERROR_NUMBER)) {
            let text = reply.paramDescriptorForKeyword(os(ERROR_TEXT)).and_then(|t| t.stringValue()).map(|s| s.to_string());
            // errAENoSuchObject: what was named does not exist.
            let kind = if number.int32Value() == -1728 { ErrorKind::NotFound } else { ErrorKind::Conflict };
            return Err(AppError::new(kind, format!("{} {what}.", super::REFUSED))
                .with_detail(format!("error {}{}", number.int32Value(), text.map(|t| format!(": {t}")).unwrap_or_default())));
        }
        Ok(reply.paramDescriptorForKeyword(os(DIRECT)).map_or(Desc::Null, |d| decode(&d)))
    }
}

/// How an error Music answered begins: Music handled the event and said
/// no. A send that failed or timed out is worded otherwise, as Music may
/// still be working on it.
pub(crate) const REFUSED: &str = "Music refused a";

/// Whether `e` is Music's own answer to an event, not a failed or timed-out
/// send.
pub fn answered_with_error(e: &crate::error::AppError) -> bool {
    e.message.starts_with(REFUSED)
}

#[cfg(not(target_os = "macos"))]
pub fn music_process() -> Option<MusicProcess> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn music_version() -> Option<String> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn describe(_change: &CheckedChange<'_>) -> String {
    String::new()
}

#[cfg(not(target_os = "macos"))]
pub fn send_change(_change: &CheckedChange<'_>) -> AppResult<Desc> {
    Err(AppError::new(ErrorKind::NotFound, "Music.app exists only on macOS."))
}

#[cfg(not(target_os = "macos"))]
pub fn send_read(_read: &CheckedRead<'_>, _to: MusicProcess) -> AppResult<Desc> {
    Err(AppError::new(ErrorKind::NotFound, "Music.app exists only on macOS."))
}

#[cfg(all(test, target_os = "macos"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::native::{build, decode, encode};
    use super::*;
    use crate::music_firewall::build as ops;
    use crate::music_firewall::code::*;
    use crate::music_firewall::{check_change, check_read, AppleEvent, Context, Desc, Facts, MusicProcess};
    use objc2_foundation::NSAppleEventDescriptor;
    use std::path::PathBuf;

    fn facts(process: MusicProcess, playlists: std::collections::HashMap<i64, crate::music_firewall::PlaylistFacts>) -> Facts {
        Facts {
            process,
            read_at: std::time::Instant::now(),
            library_source: 1,
            library_playlist: 2,
            playlists,
            tracks: std::collections::HashSet::new(),
            settable: std::collections::HashSet::new(),
            addable: std::collections::HashSet::new(),
            files_stay_put: std::collections::HashSet::new(),
        }
    }

    fn round_trip(desc: &Desc) {
        let encoded = encode(desc).unwrap_or_else(|| panic!("{desc:?} did not encode"));
        assert_eq!(&decode(&encoded), desc);
    }

    /// What the firewall checks is what is sent: every shape rbxport builds
    /// comes back out of its descriptor unchanged.
    #[test]
    fn descriptors_round_trip_exactly() {
        let whose = Desc::Typed {
            kind: *b"cmpd",
            fields: vec![
                (*b"relo", Desc::Enum(*b"=   ")),
                (*b"obj1", ops::property(*b"pPIS", Desc::Other { kind: *b"exmn", data: vec![] })),
                (*b"obj2", Desc::Text("251AD03BCF256AC1".into())),
            ],
        };
        let cases = [
            Desc::Null,
            Desc::Int(-7),
            Desc::Int(i64::from(i32::MAX)),
            Desc::Text("Café ☕ / HOUSE".into()),
            Desc::Bool(true),
            Desc::Bool(false),
            Desc::Enum(XML),
            Desc::Type(USER_PLAYLIST),
            Desc::File(PathBuf::from("/Users/me/Music/a b.aiff")),
            Desc::List(vec![ops::entry(11, 201), ops::entry(11, 203)]),
            Desc::Record(vec![(NAME, Desc::Text("x".into()))]),
            ops::library_track(2, 1001),
            ops::property(RATING, ops::library_track(2, 1001)),
            ops::by_id(TRACK, 5, ops::by_id(USER_PLAYLIST, 9, ops::by_id(SOURCE, 1, Desc::Null))),
            Desc::Insertion { object: Box::new(ops::user_playlist(11)), position: END },
            Desc::Object(Box::new(crate::music_firewall::ObjectSpecifier {
                class: USER_PLAYLIST,
                form: FORM_TEST,
                key: whose,
                container: ops::by_id(SOURCE, 1, Desc::Null),
            })),
            ops::all(),
            // A range of entries, its boundaries counted in the current container.
            ops::entry_range(11, 2, 3),
        ];
        for case in &cases {
            round_trip(case);
        }
        assert!(encode(&Desc::Int(i64::from(i32::MAX) + 1)).is_none());
        // `every` carries kAEAll exactly as the system encodes the ordinal:
        // a byte-order slip here made Music answer "no such object".
        let system = NSAppleEventDescriptor::descriptorWithEnumCode(u32::from_be_bytes(*b"all "));
        assert_eq!(encode(&ops::all()).unwrap().data().to_vec(), system.data().to_vec());
        // Music answers `id` as typeUInt32, and may answer wider integers.
        let answered = |kind: &[u8; 4], bytes: &[u8]| {
            decode(&NSAppleEventDescriptor::descriptorWithDescriptorType_data(u32::from_be_bytes(*kind), Some(&objc2_foundation::NSData::with_bytes(bytes))).unwrap())
        };
        assert_eq!(answered(b"magn", &61u32.to_ne_bytes()), Desc::Int(61));
        assert_eq!(answered(b"magn", &u32::MAX.to_ne_bytes()), Desc::Int(i64::from(u32::MAX)));
        assert_eq!(answered(b"comp", &(-5i64).to_ne_bytes()), Desc::Int(-5));
        assert_eq!(answered(b"ucom", &u64::MAX.to_ne_bytes()), Desc::Other { kind: *b"ucom", data: u64::MAX.to_ne_bytes().to_vec() });
    }

    #[test]
    fn a_built_event_carries_its_parameters_and_its_one_target() {
        let event = ops::append(2, 1001, 11);
        let built = build(&event, MusicProcess { pid: 4242, launched_ms: 1 }).unwrap();
        assert_eq!(built.eventClass(), u32::from_be_bytes(CORE));
        assert_eq!(built.eventID(), u32::from_be_bytes(DUPLICATE));
        let decoded = AppleEvent {
            class: CORE,
            id: DUPLICATE,
            direct: built.paramDescriptorForKeyword(u32::from_be_bytes(*b"----")).map(|d| decode(&d)),
            params: vec![(TO, decode(&built.paramDescriptorForKeyword(u32::from_be_bytes(TO)).unwrap()))],
        };
        assert_eq!(decoded, event);
        let target = built.attributeDescriptorForKeyword(u32::from_be_bytes(*b"addr")).unwrap();
        assert_eq!(target.descriptorType(), u32::from_be_bytes(*b"kpid"));
        // AppleScript's attributes, as Music expects them.
        let subject = built.attributeDescriptorForKeyword(u32::from_be_bytes(*b"subj")).unwrap();
        assert_eq!(subject.descriptorType(), u32::from_be_bytes(*b"null"));
        assert_eq!(built.attributeDescriptorForKeyword(u32::from_be_bytes(*b"csig")).unwrap().int32Value(), 65_536);
    }

    /// A change that passed the firewall can be described, bound to the
    /// process it was checked against, and has no way to be sent.
    #[test]
    fn a_checked_change_is_described_for_its_one_process() {
        let facts = facts(MusicProcess { pid: 4242, launched_ms: 1 }, std::collections::HashMap::new());
        let event = ops::make(USER_PLAYLIST, "New", None);
        let context = Context { facts: &facts, target: facts.process, now: facts.read_at };
        let change = check_change(&event, &context).unwrap();
        assert_eq!(change.target(), facts.process);
        let printed = describe(&change);
        assert!(printed.contains("crel"), "{printed}");
        // A read is the only thing `send_read` takes, and a change is not one.
        assert!(check_read(&event).is_err());
    }

    /// `send` refuses a change checked against any process but the running
    /// Music before building it. The process here cannot exist (no process
    /// has pid -1), so nothing reaches Music whether it is open or not.
    #[test]
    fn a_change_for_another_music_process_is_never_sent() {
        let mut playlists = std::collections::HashMap::new();
        playlists.insert(
            9,
            crate::music_firewall::PlaylistFacts { class: USER_PLAYLIST, special_kind: SPECIAL_NONE, ticked: true, ..Default::default() },
        );
        let facts = facts(MusicProcess { pid: -1, launched_ms: 0 }, playlists);
        let event = ops::rename(ops::user_playlist(9), "never sent");
        let context = Context { facts: &facts, target: facts.process, now: facts.read_at };
        let change = check_change(&event, &context).unwrap();
        let refused = send_change(&change).unwrap_err();
        assert!(refused.message.contains("quit or relaunched"), "{refused:?}");
    }
}
