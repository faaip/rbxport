//! Keeps the Mac from idle-sleeping while a USB export writes.
//!
//! macOS counts only keyboard and mouse input towards idle sleep, not disk
//! I/O, so a long sync on a Mac set to sleep after a minute is put to sleep
//! part-way: hours lost and a stick left needing recovery. While any export
//! holds an [`Awake`] (each [`crate::commands`] export reservation does, and a
//! format while it erases), the
//! app runs a user-initiated activity: idle system sleep is held off and App
//! Nap leaves the writer alone. The display still sleeps, and closing the lid
//! or choosing Sleep still sleeps the Mac.
//!
//! Purely advisory: nothing here gates or changes a write or a recovery. A
//! sync that moves nothing for [`STALL`] (a hung stick) lets the Mac sleep
//! again until it moves. Progress is shared: one stick still moving keeps the
//! Mac awake while another hangs.

use std::sync::OnceLock;

use parking_lot::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How long an export may go without progress before the Mac may sleep again.
pub const STALL: Duration = Duration::from_secs(10 * 60);
/// How often the watchdog looks for a stall.
const CHECK_EVERY: Duration = Duration::from_secs(30);

/// What holds the Mac awake: the real one, or a counter in tests.
trait Power: Send {
    fn begin(&mut self);
    fn end(&mut self);
}

struct State<P: Power> {
    power: P,
    holders: usize,
    held: bool,
    last_progress: Instant,
    /// Whether a watchdog thread is running.
    watching: bool,
}

impl<P: Power> State<P> {
    fn hold(&mut self, now: Instant) {
        self.holders += 1;
        self.last_progress = now;
        self.engage("keeping the Mac awake while exporting");
    }

    fn release(&mut self) {
        self.holders = self.holders.saturating_sub(1);
        if self.holders == 0 && self.disengage() {
            tracing::info!("the Mac may sleep again: no export is running");
        }
    }

    fn progressed(&mut self, now: Instant) {
        self.last_progress = now;
        if self.holders > 0 {
            self.engage("an export moved again: keeping the Mac awake");
        }
    }

    fn engage(&mut self, why: &str) {
        if !self.held {
            self.power.begin();
            self.held = true;
            tracing::info!(exports = self.holders, "{why}");
        }
    }

    /// Whether it was held.
    fn disengage(&mut self) -> bool {
        let was = std::mem::replace(&mut self.held, false);
        if was {
            self.power.end();
        }
        was
    }

    /// Lets the Mac sleep once nothing has moved for [`STALL`].
    ///
    /// Returns whether the watchdog should keep running: while anything
    /// holds the guard.
    fn check(&mut self, now: Instant) -> bool {
        if now.saturating_duration_since(self.last_progress) >= STALL && self.disengage() {
            tracing::warn!(minutes = STALL.as_secs() / 60, "no export progress: the Mac may sleep until it moves again");
        }
        self.holders > 0
    }
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code, reason = "the activity token crosses threads, and ending it is an unsafe Foundation call")]
mod mac {
    use objc2::rc::Retained;
    use objc2::runtime::{NSObjectProtocol, ProtocolObject};
    use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

    /// The running activity's token.
    #[derive(Default)]
    pub struct Activity(Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>);

    // SAFETY: the token is an opaque object only handed back to
    // `-[NSProcessInfo endActivity:]`, which may be called from any thread;
    // it is only touched under the state's mutex.
    unsafe impl Send for Activity {}

    impl super::Power for Activity {
        fn begin(&mut self) {
            if self.0.is_none() {
                let reason = NSString::from_str("rbxport is syncing music to USB");
                self.0 = Some(NSProcessInfo::processInfo().beginActivityWithOptions_reason(NSActivityOptions::UserInitiated, &reason));
            }
        }

        fn end(&mut self) {
            if let Some(token) = self.0.take() {
                // SAFETY: `token` is what `beginActivityWithOptions:reason:` returned.
                unsafe { NSProcessInfo::processInfo().endActivity(&token) };
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod mac {
    /// Elsewhere the app does not hold the computer awake.
    #[derive(Default)]
    pub struct Activity;

    impl super::Power for Activity {
        fn begin(&mut self) {}
        fn end(&mut self) {}
    }
}

fn state() -> MutexGuard<'static, State<mac::Activity>> {
    static STATE: OnceLock<Mutex<State<mac::Activity>>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(State { power: mac::Activity::default(), holders: 0, held: false, last_progress: Instant::now(), watching: false })).lock()
}

/// Held for as long as an export runs; the last one dropped lets the Mac sleep.
#[must_use = "the Mac may sleep as soon as this is dropped"]
pub struct Awake(());

impl Awake {
    pub fn hold() -> Self {
        let start_watchdog = {
            let mut state = state();
            state.hold(Instant::now());
            !std::mem::replace(&mut state.watching, true)
        };
        if start_watchdog {
            let watchdog = std::thread::Builder::new().name("awake-watchdog".into()).spawn(|| loop {
                std::thread::sleep(CHECK_EVERY);
                let mut state = state();
                // Ends with the last holder; a later first holder starts another.
                if !state.check(Instant::now()) {
                    state.watching = false;
                    break;
                }
            });
            if let Err(error) = watchdog {
                state().watching = false;
                tracing::warn!(%error, "could not start the export stall watchdog");
            }
        }
        Self(())
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        state().release();
    }
}

/// Tells the guard an export moved, so a stall it let sleep is held off again.
pub fn progressed() {
    state().progressed(Instant::now());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Counter {
        begins: usize,
        ends: usize,
    }

    impl Power for Counter {
        fn begin(&mut self) {
            self.begins += 1;
        }
        fn end(&mut self) {
            self.ends += 1;
        }
    }

    fn fresh(now: Instant) -> State<Counter> {
        State { power: Counter::default(), holders: 0, held: false, last_progress: now, watching: false }
    }

    #[test]
    fn held_from_the_first_export_to_the_last() {
        let now = Instant::now();
        let mut state = fresh(now);
        state.hold(now);
        state.hold(now);
        assert_eq!((state.power.begins, state.power.ends), (1, 0), "one activity for two exports");
        state.release();
        assert!(state.held, "the other export still runs");
        state.release();
        assert_eq!((state.power.begins, state.power.ends, state.held), (1, 1, false));
        state.release();
        assert_eq!(state.power.ends, 1, "an extra release never ends twice");
    }

    #[test]
    fn a_stall_lets_the_mac_sleep_until_the_export_moves_again() {
        let start = Instant::now();
        let mut state = fresh(start);
        state.hold(start);
        assert!(state.check(start + Duration::from_secs(STALL.as_secs() - 1)));
        assert!(state.held, "still moving recently");
        assert!(state.check(start + STALL), "the export still runs");
        assert_eq!((state.held, state.power.ends), (false, 1));
        state.progressed(start + STALL + Duration::from_secs(5));
        assert_eq!((state.held, state.power.begins), (true, 2));
        state.release();
        assert_eq!((state.held, state.power.ends), (false, 2));
        assert!(!state.check(start + STALL * 3), "the watchdog stops with the last export");
    }

    #[test]
    fn progress_with_no_export_running_holds_nothing() {
        let now = Instant::now();
        let mut state = fresh(now);
        state.progressed(now);
        assert_eq!((state.held, state.power.begins), (false, 0));
    }

    #[test]
    fn progress_keeps_a_long_export_held() {
        let start = Instant::now();
        let mut state = fresh(start);
        state.hold(start);
        for minute in 1..=60 {
            let now = start + Duration::from_secs(minute * 60);
            state.progressed(now);
            assert!(state.check(now));
        }
        assert_eq!((state.held, state.power.begins, state.power.ends), (true, 1, 0));
    }
}
