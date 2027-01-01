//! Automatic sleep. The shell knows nothing about the hardware: a device that
//! can suspend ships a helper (run as root through cheip-helper).
//!
//!   helper <seconds>    sleep, at most this long; returns once awake again
//!
//! The shell decides when nothing of its own needs the phone awake (screen off
//! and left alone, no call, ringing or music) and when it must be awake again
//! (alarm, timer, calendar reminder). The helper looks after the rest (cable,
//! sound of other programs, ...) and may refuse; it is asked again later.
use crate::controller::{ui_handle, Shared};
use crate::*;
use slint::ComponentHandle;
use std::cell::Cell;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

const HELPER: &str = "/usr/libexec/cheip/cheip-sleep";

/// This phone can sleep with the screen off (its device ships the helper)
pub fn available() -> bool {
    Path::new(HELPER).exists()
}
/// Screen off and nothing happening for this long before sleeping
const QUIET_SECS: u64 = 30;
/// Awake again this long before something is due
const MARGIN_SECS: i64 = 30;
/// Not worth sleeping for less
const MIN_SECS: i64 = 60;
/// Never longer than this in one go (the battery level gets looked at)
const MAX_SECS: i64 = 3600;

/// The helper is running
static ASLEEP: AtomicBool = AtomicBool::new(false);
/// The helper came back: count the quiet time again from now
static CAME_BACK: AtomicBool = AtomicBool::new(false);
/// When it came back (ms)
static BACK_AT: AtomicU64 = AtomicU64::new(0);

/// Out of sleep, but the screen may not show anything yet: some panels and
/// touch drivers take seconds to come back
pub fn waking() -> bool {
    let back = BACK_AT.load(Ordering::Relaxed);
    ASLEEP.load(Ordering::SeqCst) || back > 0 && crate::keys::mono_ms() - back < 2000
}

/// The modem made quiet for the sleep (modem::set_quiet)
static QUIET: AtomicBool = AtomicBool::new(false);

/// The modem's new state, quiet or not, or None to leave it: quiet just
/// before the first sleep, back once the screen is on. Not between two
/// sleeps with the screen off (the helper may refuse every half minute)
pub fn quiet_change(quiet: bool, screen_off: bool, sleeping: bool) -> Option<bool> {
    if !quiet && screen_off && sleeping {
        Some(true)
    } else if quiet && !screen_off {
        Some(false)
    } else {
        None
    }
}

/// Something of the shell's that sleep would stop
fn busy(ui: &AppWindow, st: &Shared) -> bool {
    let Ok(s) = st.try_borrow() else { return true };
    // switched off in Settings > System (on by default where available)
    if s.store.data.prefs.get("autosleep").is_some_and(|v| v == "0") {
        return true;
    }
    let in_use = !s.screen_off || s.call.is_some() || s.ring_timer.is_some();
    drop(s);
    in_use
        || ui.global::<Clock>().get_ringing()
        || ui.global::<Files>().get_playing()
        || ui.global::<Sys>().get_update_progress() >= 0.0
        || crate::controller::kept_android()
        // guiding with the screen off still needs the GPS and the voice;
        // music, radio and Novagram calls play with the screen off too
        || ui.global::<Maps>().get_navigating()
        || ui.global::<Audio>().get_active() && (ui.global::<Audio>().get_own() || ui.global::<Audio>().get_playing())
        || ui.global::<Nova>().get_call_on()
        || ui.global::<Nova>().get_call_incoming()
}

/// Seconds until the next thing that must happen on time
fn due_in(st: &Shared) -> Option<i64> {
    let now = chrono::Utc::now().timestamp();
    let Ok(s) = st.try_borrow() else { return Some(0) };
    let alarm = crate::ctl_clock::next_due(&s.store.data.alarms);
    let reminder = crate::controller::next_reminder(&s.store.data);
    alarm.into_iter().chain(reminder).min().map(|t| t - now)
}

pub fn timer(ui: &AppWindow, st: &Shared) -> slint::Timer {
    let t = slint::Timer::default();
    if !st.borrow().live || !Path::new(HELPER).exists() {
        return t;
    }
    let st = st.clone();
    let quiet: Cell<Option<u64>> = Cell::new(None);
    t.start(slint::TimerMode::Repeated, Duration::from_secs(5), move || {
        let Some(ui) = ui_handle() else { return };
        if ASLEEP.load(Ordering::SeqCst) {
            return;
        }
        if CAME_BACK.swap(false, Ordering::SeqCst) {
            quiet.set(None);
        }
        // the GPS and the signal back as soon as the screen is on
        let (screen_off, gps, xtra) = st.try_borrow().map(|s| (s.screen_off, s.toggle_on("gps"), s.xtra_on())).unwrap_or((true, false, false));
        if quiet_change(QUIET.load(Ordering::SeqCst), screen_off, false) == Some(false) {
            QUIET.store(false, Ordering::SeqCst);
            std::thread::spawn(move || crate::modem::set_quiet(false, gps));
            // a phone that slept for days: the satellite data may be old
            if gps {
                crate::modem::xtra_refresh(xtra);
            }
        }
        if busy(&ui, &st) {
            quiet.set(None);
            return;
        }
        let now = crate::keys::mono_secs();
        let since = quiet.get().unwrap_or(now);
        quiet.set(Some(since));
        let last = crate::keys::LAST_ACTIVITY.load(Ordering::Relaxed);
        if now.saturating_sub(since.max(last)) < QUIET_SECS {
            return;
        }
        let secs = match due_in(&st) {
            Some(d) if d - MARGIN_SECS < MIN_SECS => return,
            Some(d) => (d - MARGIN_SECS).min(MAX_SECS),
            None => MAX_SECS,
        };
        let quiet_now = quiet_change(QUIET.load(Ordering::SeqCst), true, true) == Some(true);
        QUIET.store(true, Ordering::SeqCst);
        ASLEEP.store(true, Ordering::SeqCst);
        std::thread::spawn(move || {
            // done before the sleep: on the same thread
            if quiet_now {
                crate::modem::set_quiet(true, gps);
            }
            crate::system::helper(&["sleep", &secs.to_string()]);
            BACK_AT.store(crate::keys::mono_ms(), Ordering::Relaxed);
            CAME_BACK.store(true, Ordering::SeqCst);
            ASLEEP.store(false, Ordering::SeqCst);
        });
    });
    t
}

#[cfg(test)]
mod tests {
    use super::quiet_change;

    #[test]
    fn quiet_before_the_first_sleep_only() {
        assert_eq!(quiet_change(false, true, true), Some(true));
        assert_eq!(quiet_change(true, true, true), None);
    }

    #[test]
    fn stays_quiet_while_the_screen_is_off() {
        assert_eq!(quiet_change(true, true, false), None);
        assert_eq!(quiet_change(false, true, false), None);
    }

    #[test]
    fn back_when_the_screen_is_on() {
        assert_eq!(quiet_change(true, false, false), Some(false));
        assert_eq!(quiet_change(false, false, false), None);
    }
}
