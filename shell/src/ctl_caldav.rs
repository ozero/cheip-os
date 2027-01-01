//! Calendar accounts: when they sync, and the event sheet's changes to
//! their events. The sync itself is `calsync`; this runs it in the
//! background and brings the results to the screen.
//!
//! Never with the screen off, never without Calendar's Network permission.

use chrono::Local;
use std::cell::RefCell;
use slint::ComponentHandle;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex, MutexGuard};

use crate::calcache::Item;
use crate::calsync::{self, Applied, Change, Desk, Pause};
use crate::caldav::Found;
use crate::controller::{self, Shared, REMIND_MINUTES};
use crate::dav::DavError;
use crate::i18n::{tr, trf};
use crate::store::{Account, Data, Event, Store};

/// Accounts sync when the Calendar opens after this many seconds...
pub const STALE_OPEN: i64 = 300;
/// ...and by themselves, screen on, after this many
const STALE_AUTO: i64 = 1800;
/// After a change on the phone: more may follow
const WAIT_MS: u64 = 3000;

static BUSY: AtomicBool = AtomicBool::new(false);
/// A sync could not run, or was cut short: the screen was off, the vault
/// locked or the permission missing. `catch_up` looks at once when that is
/// over. True at first: a change may wait from before the shell started
static LATER: AtomicBool = AtomicBool::new(true);
static TURNS: Mutex<Turns> = Mutex::new(Turns { now: BTreeSet::new(), again: BTreeMap::new(), held: BTreeSet::new(), cut: BTreeSet::new(), brakes: BTreeMap::new(), renewed: BTreeSet::new() });

/// Which accounts sync now, and which come after
#[derive(Default)]
struct Turns {
    /// in the sync that runs
    now: BTreeSet<String>,
    /// asked for meanwhile: account, and whether to say what goes wrong
    again: BTreeMap<String, bool>,
    /// just added: not before their calendars' old files are gone
    held: BTreeSet<String>,
    /// theirs did not run, or not to the end: they are the first to come
    cut: BTreeSet<String>,
    /// not by themselves before this
    brakes: BTreeMap<String, Brake>,
    /// got a new password while the sync that runs still has the old one
    renewed: BTreeSet<String>,
}

/// Holds back an account's next automatic sync after one that did not go
/// well. A sync the user asks for always goes
#[derive(Debug, Clone, Copy, PartialEq)]
struct Brake {
    why: Pause,
    /// failures in a row
    fails: u32,
    /// `clock` seconds
    until: u64,
}

/// The first wait after a failure, doubled each time, up to the longest
const WAIT_FIRST: u64 = 300;
const WAIT_MOST: u64 = 3600;
/// More than this a server cannot ask for
const WAIT_ASKED: u64 = 6 * 3600;

/// What starts a sync
#[derive(Debug, Clone, Copy, PartialEq)]
enum By {
    /// "Sync now", "Refresh"
    User,
    /// something was just changed on the phone
    Change,
    Itself,
}

/// Seconds that only go forward: a clock that is set changes nothing. The
/// time the phone sleeps counts too
fn clock() -> u64 {
    #[cfg(all(feature = "native", target_os = "linux"))]
    {
        let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts) } == 0 {
            return ts.tv_sec as u64;
        }
    }
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_secs()
}

impl Turns {
    /// The user asks for one that waits already: now it says what goes wrong
    fn louder(&mut self, id: &str) {
        if let Some(loud) = self.again.get_mut(id) {
            *loud = true;
        }
    }
    fn ask(&mut self, ids: Vec<String>, loud: bool) {
        for id in ids {
            *self.again.entry(id).or_default() |= loud;
        }
    }
    /// Syncs, or will by itself
    fn has(&self, id: &str) -> bool {
        self.now.contains(id) || self.again.contains_key(id) || self.held.contains(id)
    }
    /// How a sync of `id` ended. `asked`: seconds the server wants to be
    /// left alone, 0 when it did not say
    fn ended(&mut self, id: &str, how: Pause, asked: u64, now: u64) {
        // that was the old password: the next one has the new one
        if self.renewed.remove(id) && how == Pause::Password {
            self.brakes.remove(id);
            return;
        }
        let fails = self.brakes.get(id).map_or(0, |b| b.fails);
        let (fails, wait) = match how {
            Pause::None => {
                self.brakes.remove(id);
                return;
            }
            Pause::Short => (0, WAIT_FIRST),
            Pause::Failed => (fails + 1, (WAIT_FIRST << fails.min(8)).min(WAIT_MOST).max(asked.min(WAIT_ASKED))),
            Pause::Password => (fails + 1, 0),
        };
        self.brakes.insert(id.into(), Brake { why: how, fails, until: now + wait });
    }
    /// It has a new password: what went wrong with the old one is over
    fn new_pass(&mut self, id: &str) {
        self.brakes.remove(id);
        if self.now.contains(id) {
            self.renewed.insert(id.into());
        }
    }
    /// May it sync now?
    fn may(&self, id: &str, by: By, now: u64) -> bool {
        let Some(b) = self.brakes.get(id).filter(|_| by != By::User) else { return true };
        match b.why {
            Pause::None => true,
            Pause::Short => by == By::Change || now >= b.until,
            Pause::Failed => now >= b.until,
            Pause::Password => false,
        }
    }
    /// Those of `ids` that may sync now. The others come by themselves when
    /// their wait is over
    fn let_go(&mut self, ids: Vec<String>, by: By, now: u64) -> Vec<String> {
        let (go, wait): (Vec<_>, Vec<_>) = ids.into_iter().partition(|id| self.may(id, by, now));
        self.cut.extend(wait);
        go
    }
    /// The accounts whose turn it is with nobody asking: a sync that was
    /// cut, a change that waits, or none for long
    fn look(&self, d: &Data, time: i64, now: u64) -> Vec<String> {
        let mut ids = due(d, STALE_AUTO, time);
        ids.extend(d.accounts.iter().filter(|a| a.cal && self.cut.contains(&a.id) && !ids.contains(&a.id)).map(|a| a.id.clone()).collect::<Vec<_>>());
        ids.retain(|id| !self.has(id) && self.may(id, By::Itself, now));
        ids
    }
    /// Those of `ids` that may sync, out of the accounts there are
    fn ready(&self, ids: Vec<String>, accounts: &[Account]) -> Vec<String> {
        ids.into_iter().filter(|id| !self.held.contains(id) && accounts.iter().any(|a| a.id == *id)).collect()
    }
    /// The next ones, and whether to say what goes wrong
    fn next(&mut self, accounts: &[Account], now: u64) -> (Vec<String>, bool) {
        let mut again = std::mem::take(&mut self.again);
        // a change made while one ran: that one took it, or says when next
        let by = |loud: bool| if loud { By::User } else { By::Change };
        again.retain(|id, loud| {
            let may = self.may(id, by(*loud), now);
            if !may {
                self.cut.insert(id.clone());
            }
            may
        });
        let ids = self.ready(again.keys().cloned().collect(), accounts);
        let loud = ids.iter().any(|id| again.remove(id) == Some(true));
        (ids, loud)
    }
}

/// From one message to the next
const TOAST_MS: i64 = 3000;
/// A sync writes a calendar's file a moment before its list: how long, and
/// how often, a change waits for the two to agree
const STALE_MS: u64 = 500;
const TRIES: u32 = 10;

const NO_PERM: &str = "The Network permission is off for Calendar in Settings > Apps";

/// May the accounts sync? Without the Calendar app nobody would see their
/// events, and its data went with it
fn allowed() -> bool {
    !controller::removed("calendar") && crate::perms::allowed("calendar", "net")
}

fn no_pass() -> String {
    tr("Enter the password again: Settings > Accounts > Change password")
}

pub fn busy() -> bool {
    BUSY.load(Ordering::SeqCst)
}

fn turns() -> MutexGuard<'static, Turns> {
    TURNS.lock().unwrap_or_else(|e| e.into_inner())
}

/// This account syncs now, or is about to
pub fn syncing(account: &str) -> bool {
    turns().has(account)
}

/// The user asks for a sync that waits for its turn already
pub fn louder(account: &str) {
    turns().louder(account);
}

/// The account has a new password: what went wrong with the old one is over
pub fn new_pass(account: &str) {
    turns().new_pass(account);
}

/// No sync of this account until `release`
pub fn hold(account: &str) {
    let mut t = turns();
    t.held.insert(account.into());
    // after "Erase all data" the ids start again
    t.brakes.remove(account);
    t.renewed.remove(account);
    t.cut.remove(account);
}

/// ...and its first one. Call it with the state free
pub fn release(st: &Shared, account: &str) {
    turns().held.remove(account);
    sync_account(st, account, false);
    // it did not start (no permission, screen off): no wheel stays
    if !syncing(account) {
        if let Some(ui) = controller::ui_handle() {
            crate::ctl_accounts::synced(&ui);
        }
    }
}

fn standby() -> bool {
    #[cfg(feature = "native")]
    return crate::ctl_wl::standby();
    #[cfg(not(feature = "native"))]
    false
}

/// The zone the phone's clock times are in. One without a name we can use
/// only happens with no zone set, and then the clock is UTC
fn zone() -> String {
    crate::system::timezone_set().filter(|z| z.parse::<chrono_tz::Tz>().is_ok()).unwrap_or_else(|| "UTC".into())
}

fn stamp() -> String {
    chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string()
}

/// The running shell
struct Ui;

impl Desk for Ui {
    fn with<R: Send + 'static>(&self, f: impl FnOnce(&mut Store) -> R + Send + 'static) -> Option<R> {
        let (tx, rx) = mpsc::channel();
        slint::invoke_from_event_loop(move || {
            let Some(st) = controller::shared() else { return };
            let Ok(mut s) = st.try_borrow_mut() else { return };
            let r = f(&mut s.store);
            drop(s);
            let _ = tx.send(r);
        })
        .ok()?;
        rx.recv().ok()
    }
    fn go_on(&self) -> bool {
        let on = !standby() && allowed();
        if !on {
            LATER.store(true, Ordering::SeqCst);
        }
        on
    }
    fn allowed(&self) -> bool {
        allowed()
    }
    fn load(&self, cal: &str) -> Option<Vec<Item>> {
        crate::calcache::load(cal)
    }
    fn save(&self, cal: &str, items: &[Item]) -> bool {
        crate::calcache::save(cal, items)
    }
    fn forget(&self, cals: &[String]) {
        crate::calcache::forget(cals);
    }
    fn show(&self) {
        let _ = slint::invoke_from_event_loop(show);
    }
}

fn show() {
    let (Some(ui), Some(st)) = (controller::ui_handle(), controller::shared()) else { return };
    if let Ok(s) = st.try_borrow() {
        controller::push_calendar(&ui, &s);
    }
    crate::ctl_accounts::synced(&ui);
}

/// What is still to be told: each says what became of a change, so none
/// may push another away or go by with nobody looking
#[derive(Default)]
struct Toasts {
    list: VecDeque<String>,
    /// when the last one came up, in ms
    last: Option<i64>,
}

impl Toasts {
    fn add(&mut self, text: String) {
        if !self.list.contains(&text) {
            self.list.push_back(text);
        }
    }
    /// The one to show now. `seen`: somebody can read it
    fn next(&mut self, now: i64, seen: bool) -> Option<String> {
        // a clock set back must not hold them for hours
        if !seen || self.last.is_some_and(|t| (0..TOAST_MS).contains(&(now - t))) {
            return None;
        }
        let t = self.list.pop_front()?;
        self.last = Some(now);
        Some(t)
    }
}

thread_local! {
    static TOASTS: RefCell<Toasts> = RefCell::default();
    /// The event in the sheet, as it was when it opened
    static OPENED: RefCell<Option<Event>> = const { RefCell::new(None) };
}

fn say(toasts: Vec<String>) {
    let _ = slint::invoke_from_event_loop(move || toasts.into_iter().for_each(tell));
}

/// `text` is in the user's language already, or is one `toast` translates
pub fn tell(text: String) {
    TOASTS.with(|t| t.borrow_mut().add(text));
    pump();
}

/// The next message, if it is time. Also from the shell's clock, each
/// second: no timer of its own. Not on the lock screen: titles are private
pub fn pump() {
    let Some(ui) = controller::ui_handle() else { return };
    let sh = ui.global::<crate::Shell>();
    let seen = !sh.get_screen_off() && sh.get_screen() != crate::ScreenId::Lock && !standby();
    if let Some(t) = TOASTS.with(|t| t.borrow_mut().next(Local::now().timestamp_millis(), seen)) {
        controller::toast(&ui, &t);
    }
}

fn toast(text: &str) {
    if let Some(ui) = controller::ui_handle() {
        controller::toast(&ui, text);
    }
}

/// The accounts with their passwords, and those that have none. `open`: the
/// vault is; locked, nobody knows
fn with_pass(there: Vec<Account>, open: bool, pass: impl Fn(&str) -> Option<String>) -> (Vec<(Account, String)>, Vec<String>) {
    let (mut jobs, mut none) = (Vec::new(), Vec::new());
    for a in there {
        match pass(&a.id) {
            Some(p) => jobs.push((a, p)),
            None if open => none.push(a.id),
            None => {}
        }
    }
    (jobs, none)
}

fn vault_open() -> bool {
    #[cfg(feature = "native")]
    return crate::vault::unlocked();
    #[cfg(not(feature = "native"))]
    false
}

/// Says on the accounts that their password must be written again. False:
/// they say so already
fn ask_pass(s: &mut Store, ids: &[String]) -> bool {
    let text = no_pass();
    let mut new = false;
    for a in s.data.accounts.iter_mut().filter(|a| ids.contains(&a.id) && a.error != text) {
        a.error = text.clone();
        new = true;
    }
    new
}

/// What an account is called in a message
fn called(a: &Account) -> &str {
    if a.label.is_empty() { &a.user } else { &a.label }
}

/// The accounts used for the Calendar whose last good sync is `older`
/// seconds ago (0: all), and those with a change to send. One in the future
/// was written while the clock was wrong
fn due(d: &Data, older: i64, now: i64) -> Vec<String> {
    let wait = unsent(d);
    d.accounts.iter().filter(|a| a.cal && (older == 0 || now - a.last_sync >= older || a.last_sync > now || wait.contains(&a.id))).map(|a| a.id.clone()).collect()
}

/// The accounts that did not get what they wait for: a change to send, or
/// their first sync. The delete that is half a move is not one: it waits for
/// the copy, and its account's turn comes with that
fn unsent(d: &Data) -> Vec<String> {
    let has = |id: &str| d.account_cals.iter().any(|c| c.account == id && d.pending.iter().any(|p| p.cal == c.id && p.moved.is_none()));
    d.accounts.iter().filter(|a| a.cal && (a.last_sync == 0 || has(&a.id))).map(|a| a.id.clone()).collect()
}

/// One account, now
pub fn sync_account(st: &Shared, account: &str, loud: bool) {
    start(st, vec![account.to_string()], if loud { By::User } else { By::Itself }, true);
}

/// Every account last synced over `older` seconds ago (0: all). `loud`: the
/// user asked, say what goes wrong
pub fn sync_all(st: &Shared, older: i64, loud: bool) {
    let Ok(s) = st.try_borrow() else { return };
    let ids = due(&s.store.data, older, Local::now().timestamp());
    drop(s);
    start(st, ids, if loud { By::User } else { By::Itself }, loud);
}

/// Is it time to look for accounts to sync? `later`: one could not run, or
/// not to the end. `minute`: once a minute. `free`: the phone is in use,
/// unlocked, and the Calendar may use the network
fn time_to_look(later: bool, minute: bool, free: impl Fn() -> bool, busy: bool) -> bool {
    (later || minute) && !busy && free()
}

/// From the shell's clock, each second it ticks: the accounts whose turn it
/// is. At once when the phone is in use again after a sync could not run,
/// else once a minute
pub fn catch_up(ui: &crate::AppWindow, st: &Shared) {
    thread_local! { static TICK: std::cell::Cell<u32> = const { std::cell::Cell::new(0) }; }
    let n = TICK.with(|t| t.replace(t.get().wrapping_add(1)));
    let free = || !standby() && ui.global::<crate::Shell>().get_screen() != crate::ScreenId::Lock && vault_open() && allowed();
    if !time_to_look(LATER.load(Ordering::SeqCst), n % 60 == 59, free, busy()) {
        return;
    }
    let Ok(s) = st.try_borrow() else { return };
    LATER.store(false, Ordering::SeqCst);
    let ids = {
        let mut t = turns();
        let ids = t.look(&s.store.data, Local::now().timestamp(), clock());
        // those that still have to wait stay
        t.cut.retain(|id| !ids.contains(id) && s.store.data.accounts.iter().any(|a| a.id == *id));
        ids
    };
    drop(s);
    start(st, ids, By::Itself, true);
}

/// Something was changed on the phone: it goes up in a few seconds
pub fn changed(st: &Shared) {
    thread_local! { static WAIT: RefCell<Option<slint::Timer>> = const { RefCell::new(None) }; }
    let st = st.clone();
    let t = slint::Timer::default();
    t.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(WAIT_MS), move || {
        let ids = match st.try_borrow() {
            Ok(s) => due(&s.store.data, 0, 0),
            Err(_) => return changed(&st),
        };
        start(&st, ids, By::Change, true);
    });
    WAIT.with(|w| *w.borrow_mut() = Some(t));
}

/// These could not run now: `catch_up` starts them
fn put_off(ids: impl IntoIterator<Item = String>) {
    turns().cut.extend(ids);
    LATER.store(true, Ordering::SeqCst);
}

/// Syncs these accounts, one at a time. `must`: when a sync is running
/// already, once more after it
fn start(st: &Shared, mut ids: Vec<String>, by: By, must: bool) {
    let loud = by == By::User;
    ids = turns().let_go(ids, by, clock());
    if ids.is_empty() {
        return;
    }
    if !allowed() {
        put_off(ids);
        if loud {
            if controller::removed("calendar") {
                toast(&tr("Calendar is not installed. Get it again from the Store"));
            } else {
                toast(NO_PERM);
            }
        }
        return;
    }
    // what waits in the queue goes up when the screen is back on
    if standby() {
        put_off(ids);
        return;
    }
    if BUSY.swap(true, Ordering::SeqCst) {
        if must {
            turns().ask(ids, loud);
        }
        return;
    }
    let there: Vec<Account> = match st.try_borrow() {
        Ok(s) => {
            let ids = turns().ready(ids, &s.store.data.accounts);
            s.store.data.accounts.iter().filter(|a| ids.contains(&a.id)).cloned().collect()
        }
        Err(_) => Vec::new(),
    };
    // removed meanwhile, or its turn comes by itself: nothing to say
    if there.is_empty() {
        BUSY.store(false, Ordering::SeqCst);
        return;
    }
    // asked first: an unlock in between must not look like a lost password
    let open = vault_open();
    let names: BTreeMap<String, String> = there.iter().map(|a| (a.id.clone(), called(a).to_string())).collect();
    let (jobs, none) = with_pass(there, open, crate::accounts::pass);
    if !none.is_empty() {
        for id in &none {
            turns().ended(id, Pause::Password, 0, clock());
        }
        if let Ok(mut s) = st.try_borrow_mut() {
            if ask_pass(&mut s.store, &none) {
                s.store.save();
            }
        }
        if let Some(ui) = controller::ui_handle() {
            crate::ctl_accounts::synced(&ui);
        }
        if loud {
            none.iter().for_each(|id| tell(format!("{}: {}", names[id], no_pass())));
        }
    }
    // the passwords are in the vault: still locked until the first unlock
    if jobs.is_empty() {
        BUSY.store(false, Ordering::SeqCst);
        if none.is_empty() {
            put_off(names.into_keys());
            if loud {
                toast("Unlock the phone to update your calendars");
            }
        }
        return;
    }
    turns().now = jobs.iter().map(|(a, _)| a.id.clone()).collect();
    if let Some(ui) = controller::ui_handle() {
        crate::ctl_cal::show_busy(&ui);
        crate::ctl_accounts::synced(&ui);
    }
    crate::bg(move || {
        let _end = End;
        run(jobs, loud);
    });
}

#[cfg(feature = "native")]
fn run(jobs: Vec<(Account, String)>, loud: bool) {
    let zone = zone();
    let mut more = BTreeSet::new();
    let mut jobs = jobs.into_iter();
    while let Some((a, pass)) = jobs.next() {
        if !Ui.go_on() {
            put_off(std::iter::once(a.id).chain(jobs.map(|j| j.0.id)));
            break;
        }
        more.remove(&a.id);
        let http = crate::dav::Basic::new(a.user.clone(), pass, calsync::server_url(&a.server));
        let now = Local::now();
        let mut out = calsync::run_guarded(&http, &Ui, &a.id, &zone, now.date_naive(), now.timestamp());
        if let Some(e) = out.error.as_ref().filter(|_| loud) {
            out.toasts.push(format!("{}: {e}", called(&a)));
        }
        say(out.toasts);
        more.extend(out.more);
        if out.error.is_none() && !Ui.go_on() {
            // the screen went off in the middle
            put_off([a.id.clone()]);
        }
        {
            let mut t = turns();
            t.ended(&a.id, out.next, http.wait.load(Ordering::Relaxed), clock());
            t.now.remove(&a.id);
        }
        let _ = slint::invoke_from_event_loop(|| {
            if let Some(ui) = controller::ui_handle() {
                crate::ctl_accounts::synced(&ui);
            }
        });
    }
    // the second half of a move to another account
    turns().ask(more.into_iter().collect(), false);
}

#[cfg(not(feature = "native"))]
fn run(_jobs: Vec<(Account, String)>, _loud: bool) {}

/// The end of a sync, however it ended: the next one can start
struct End;

impl Drop for End {
    fn drop(&mut self) {
        // before the next one can start and write its own
        {
            let mut t = turns();
            t.now.clear();
            t.renewed.clear();
        }
        BUSY.store(false, Ordering::SeqCst);
        let _ = slint::invoke_from_event_loop(|| {
            if let Some(ui) = controller::ui_handle() {
                crate::ctl_cal::show_busy(&ui);
            }
            if let Some(st) = controller::shared() {
                let next = st.try_borrow().map(|s| turns().next(&s.store.data.accounts, clock()));
                if let Ok((ids, loud)) = next {
                    start(&st, ids, if loud { By::User } else { By::Change }, true);
                }
            }
            if let Some(ui) = controller::ui_handle() {
                crate::ctl_accounts::synced(&ui);
            }
        });
    }
}

/// Looks for an account's calendars before it is added. `done` is called
/// on the interface thread, with words for the user when it fails. Keep
/// `calsync::server_url(&server)` as the account's server
pub fn check(server: String, user: String, pass: String, done: impl FnOnce(Result<Found, String>) + Send + 'static) {
    if !crate::perms::allowed("calendar", "net") {
        return done(Err(tr(NO_PERM)));
    }
    crate::bg(move || {
        let r = find(&server, user, pass).map_err(|e| calsync::error_text(&e));
        let _ = slint::invoke_from_event_loop(move || done(r));
    });
}

#[cfg(feature = "native")]
fn find(server: &str, user: String, pass: String) -> Result<Found, DavError> {
    let site = calsync::server_url(server);
    crate::caldav::discover(&crate::dav::Basic::new(user, pass, site.clone()), &site)
}

#[cfg(not(feature = "native"))]
fn find(_server: &str, _user: String, _pass: String) -> Result<Found, DavError> {
    Err(DavError::Net(String::new()))
}

// ---- the event sheet ----

/// Words for an event put into an account's calendar on a day the phone
/// does not show of it. Err: too long ago, it stays where it is. Ok(None):
/// nothing to say
fn far(date: &str, title: &str, today: chrono::NaiveDate) -> Result<Option<String>, String> {
    let (from, to) = crate::ctl_cal::window(today);
    match date.parse::<chrono::NaiveDate>() {
        Ok(d) if d < from => Err(trf("“%1” is too old for an account's calendar: only the last %2 days are shown. Nothing was changed.", &[title, &(today - from).num_days().to_string()])),
        Ok(d) if d > to => Ok(Some(trf("“%1” goes to the server. This phone shows it from %2 days before.", &[title, &(to - today).num_days().to_string()]))),
        _ => Ok(None),
    }
}

/// An account's calendar would not show this day on the phone any more
pub fn too_old(date: &str) -> bool {
    far(date, "", Local::now().date_naive()).is_err()
}

/// `far` for a new event, once it is saved in `cal`
pub fn far_away(cal: &str, date: &str, title: &str) -> Option<String> {
    if cal.is_empty() { None } else { far(date, title, Local::now().date_naive()).ok()? }
}

/// A new event in an account's calendar. False: not possible, keep it on
/// the phone. The caller saves, then `changed`
pub fn add(s: &mut Store, cal: &str, date: &str, time: &str, title: &str, remind: i32) -> bool {
    calsync::add_event(s, cal, date, time, title, remind, &zone(), &stamp())
}

/// The sheet's Save for a new event. False: it is on the phone, though
/// `cal` was picked. The caller saves the store
pub fn add_new(s: &mut Store, cal: &str, date: &str, time: &str, title: &str, remind: i32) -> bool {
    // one from long ago would leave the phone after the next sync
    let there = cal.is_empty() || (!too_old(date) && add(s, cal, date, time, title, remind));
    if there {
        s.data.prefs.insert("cal_last".into(), cal.into());
    }
    if cal.is_empty() || !there {
        s.add_event_full(date, time, title, remind);
    }
    there
}

/// The sheet's reminder choice for an event: one that is none of the
/// choices shows as the first
fn choice(e: &Event) -> usize {
    REMIND_MINUTES.iter().position(|m| *m == e.remind).unwrap_or(0)
}

/// The sheet opens on this event, with this time (None: all day) and title.
/// What is saved or deleted later is this one, whatever a sync does in the
/// meantime. Gives its calendar and reminder choice as they are in the
/// store: the list may be older, and Save would take the difference for a
/// change. None: the event is gone
pub fn open_event(s: &Store, id: i64, time: Option<&str>, title: &str) -> Option<(String, i32)> {
    let e = s.data.events.iter().find(|e| e.id == id).map(|e| shown(e, time, title));
    let now = e.as_ref().map(|e| (e.cal.clone(), choice(e) as i32));
    OPENED.with(|o| *o.borrow_mut() = e);
    now
}

/// The sheet opens on a new event
pub fn open_new() {
    OPENED.with(|o| *o.borrow_mut() = None);
}

/// The calendar of the event in the sheet (None: a new event), and `choice`,
/// the one picked for it. When a sync put the event somewhere else since the
/// sheet opened (`undo_move`), the sheet goes with it, and so does a choice
/// that was only where it was: just what the user picked is a move
pub fn opened_cal(d: &crate::store::Data, choice: &str) -> (Option<String>, String) {
    OPENED.with(|o| {
        let mut o = o.borrow_mut();
        let Some(was) = o.as_mut() else { return (None, choice.into()) };
        let mut choice = choice.to_string();
        // the phone's own events have no address, only their id
        let there = |e: &Event| (&e.cal, &e.href, &e.uid) == (&was.cal, &was.href, &was.uid) && (e.id == was.id || !was.cal.is_empty());
        if !d.events.iter().any(there) {
            if let Some(now) = d.events.iter().find(|e| e.id == was.id) {
                if choice == was.cal {
                    choice = now.cal.clone();
                }
                (was.cal, was.href, was.uid) = (now.cal.clone(), now.href.clone(), now.uid.clone());
            }
        }
        (Some(was.cal.clone()), choice)
    })
}

/// The event with what the list showed of it: that may be older. One that
/// was all day there and has a time now was at 00:00, as the sheet shows it
fn shown(e: &Event, time: Option<&str>, title: &str) -> Event {
    let all_day = e.all_day && time.is_none();
    let time = if all_day { &e.time } else { time.unwrap_or("00:00") };
    Event { time: time.into(), all_day, title: title.into(), ..e.clone() }
}

fn opened(id: i64) -> Option<Event> {
    OPENED.with(|o| o.borrow().clone()).filter(|e| e.id == id)
}

/// What the sheet says against the event it was opened on
fn touched(was: &Event, time: &str, title: &str, remind: i32, cal: &str) -> Option<Change> {
    let picked = remind.clamp(0, 3) as usize;
    let remind = (choice(was) != picked).then(|| REMIND_MINUTES[picked]);
    Change::touched(was, time, title, remind, cal)
}

/// The event sheet's Save. `cal`: the calendar chosen, "" on this phone
pub fn save_event(id: i64, time: &str, title: &str, remind: i32, cal: &str) {
    // not there any more: `change` says so
    let Some(was) = opened(id) else { return change(None, Change::Delete, TRIES) };
    if let Some(ch) = touched(&was, time, title, remind, cal) {
        change(Some(was), ch, TRIES);
    }
}

/// Its delete button
pub fn delete_event(id: i64) {
    change(opened(id), Change::Delete, TRIES);
}

fn gone_text() -> String {
    tr("This event is no longer there")
}

/// What comes next for a change the user made in the sheet
#[derive(Debug, PartialEq)]
enum Act {
    /// Work it out for the event as it is now
    Work(Box<Event>),
    /// The same later, with this many tries left
    Again(u32),
    /// Not possible: the words for the user
    Say(String),
    Done,
}

/// Can `ch`, made on `was` (None: the list no longer had it when the sheet
/// opened), be made on the event as it is now? Whatever stands in the way
/// is said
fn plan(s: &Store, was: Option<&Event>, ch: &Change, today: chrono::NaiveDate) -> Act {
    let gone = || Act::Say(gone_text());
    let Some(was) = was else { return gone() };
    match calsync::find(s, was, ch) {
        // a series by now, or a calendar the user may only read
        calsync::Found::Event(e) if s.event_readonly(&e) => Act::Say(trf("“%1” can no longer be changed on this phone.", &[&was.title])),
        calsync::Found::Event(e) => match ch {
            Change::Save { cal: Some(to), .. } if !to.is_empty() => far(&e.date, &e.title, today).map_or_else(Act::Say, |_| Act::Work(e)),
            _ => Act::Work(e),
        },
        calsync::Found::Conflict => Act::Say(trf("“%1” was changed on the server. The server copy is kept.", &[&was.title])),
        // without its calendar it was not the server that deleted it
        calsync::Found::Gone if s.data.account_cals.iter().any(|c| c.id == was.cal) => Act::Say(trf("“%1” was deleted on the server.", &[&was.title])),
        calsync::Found::Gone => gone(),
    }
}

/// After an attempt. `busy`: a sync is running. It ends with the file and
/// the list agreeing, so only tries after it count
fn after(done: Applied, tries: u32, busy: bool) -> Act {
    match done {
        Applied::Done => Act::Done,
        Applied::Stale if busy => Act::Again(tries),
        Applied::Stale if tries > 1 => Act::Again(tries - 1),
        Applied::Stale | Applied::Refused => Act::Say(tr("This event could not be changed. Update your calendars and try again")),
    }
}

/// `after`, done
fn go_on(done: Applied, was: Event, ch: Change, tries: u32) {
    match after(done, tries, busy()) {
        Act::Again(left) => slint::Timer::single_shot(std::time::Duration::from_millis(STALE_MS), move || change(Some(was), ch, left)),
        Act::Say(text) => {
            show();
            tell(text);
        }
        Act::Work(_) | Act::Done => {}
    }
}

/// Works the change out (an account's event in the background: its text is
/// in the calendar's file), then puts it in the list and the queue. If a
/// sync changed the event in between, again, `tries` times at most
fn change(was: Option<Event>, ch: Change, tries: u32) {
    let Some(st) = controller::shared() else { return };
    let Ok(s) = st.try_borrow() else {
        return match was {
            Some(was) => go_on(Applied::Stale, was, ch, tries),
            None => tell(gone_text()),
        };
    };
    let act = plan(&s.store, was.as_ref(), &ch, Local::now().date_naive());
    let (e, was) = match (act, was) {
        (Act::Work(e), Some(was)) => (*e, was),
        (Act::Say(text), _) => {
            drop(s);
            show();
            return tell(text);
        }
        _ => return,
    };
    let wait = calsync::waiting(&s.store, &e);
    let to = match &ch {
        Change::Save { cal, .. } => s.store.data.account_cals.iter().find(|c| Some(&c.id) == cal.as_ref()).cloned(),
        Change::Delete => None,
    };
    drop(s);
    // the phone's own: no file to read, done at once
    if e.cal.is_empty() {
        let ready = calsync::prepare(&e, None, &ch, to.as_ref(), &zone(), &stamp(), false);
        return finish(was, e, wait, ch, ready, tries);
    }
    crate::bg(move || {
        let base = match &wait {
            Some((_, body, etag)) => Some((etag.clone(), body.clone())),
            None => crate::calcache::load(&e.cal).and_then(|v| v.into_iter().find(|i| i.href == e.href)).and_then(|i| Some((i.etag, i.raw?))),
        };
        let ready = calsync::prepare(&e, base.as_ref(), &ch, to.as_ref(), &zone(), &stamp(), wait.is_some());
        let _ = slint::invoke_from_event_loop(move || finish(was, e, wait, ch, ready, tries));
    });
}

fn finish(was: Event, e: Event, wait: calsync::Waiting, ch: Change, ready: calsync::Prepared, tries: u32) {
    let Some(st) = controller::shared() else { return };
    let Ok(mut s) = st.try_borrow_mut() else { return go_on(Applied::Stale, was, ch, tries) };
    let done = match ready {
        calsync::Prepared::Ready(r) => calsync::commit(&mut s.store, &e, &wait, *r),
        calsync::Prepared::Stale => Applied::Stale,
        calsync::Prepared::Refused => Applied::Refused,
    };
    let sends = !s.store.data.pending.is_empty();
    if done == Applied::Done {
        s.store.save();
    }
    drop(s);
    if done == Applied::Done {
        show();
        if ch == Change::Delete {
            toast(&tr("Event deleted"));
        }
        if let Change::Save { cal: Some(to), .. } = &ch {
            far_away(to, &e.date, &e.title).into_iter().for_each(tell);
        }
        if sends {
            changed(&st);
        }
    }
    go_on(done, was, ch, tries);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_message_at_a_time_and_only_when_seen() {
        let mut t = Toasts::default();
        for x in ["a", "b", "a", "c"] {
            t.add(x.into());
        }
        assert_eq!(t.next(1000, false), None, "the screen is off");
        assert_eq!(t.next(1000, true).as_deref(), Some("a"));
        assert_eq!(t.next(3999, true), None, "the last one is still up");
        assert_eq!(t.next(4000, true).as_deref(), Some("b"));
        assert_eq!(t.next(9000, false), None);
        assert_eq!(t.next(100, true).as_deref(), Some("c"), "the clock was set back");
        assert_eq!(t.next(99000, true), None);
    }

    fn today() -> chrono::NaiveDate {
        "2026-12-26".parse().unwrap()
    }
    fn accounts(ids: &[&str]) -> Vec<Account> {
        ids.iter().map(|id| Account { id: id.to_string(), cal: true, ..Default::default() }).collect()
    }
    fn ids(l: &[&str]) -> Vec<String> {
        l.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn one_account_syncs_while_another_waits() {
        let mut t = Turns { now: ids(&["a1"]).into_iter().collect(), ..Default::default() };
        assert!(t.has("a1"));
        assert!(!t.has("a2"), "a1's sync is not a2's");
        t.ask(ids(&["a2"]), true);
        t.ask(ids(&["a2"]), false);
        assert!(t.has("a2"), "its turn comes");
        t.now.clear();
        assert_eq!(t.next(&accounts(&["a1", "a2"]), 0), (ids(&["a2"]), true), "asked for out loud once is enough");
        assert!(!t.has("a1"));
        assert_eq!(t.next(&accounts(&["a1", "a2"]), 0), (vec![], false));
    }

    #[test]
    fn a_removed_account_has_no_turn() {
        let mut t = Turns::default();
        t.ask(ids(&["a1"]), true);
        assert_eq!(t.next(&accounts(&["a2"]), 0), (vec![], false));
        // nor does its loudness go to another
        t.ask(ids(&["a1"]), true);
        t.ask(ids(&["a2"]), false);
        assert_eq!(t.next(&accounts(&["a2"]), 0), (ids(&["a2"]), false));
    }

    #[test]
    fn a_new_account_waits_for_its_old_files_to_go() {
        let mut t = Turns::default();
        t.held.insert("a2".into());
        assert_eq!(t.ready(ids(&["a1", "a2"]), &accounts(&["a1", "a2"])), ["a1"]);
        assert!(t.has("a2"), "it syncs by itself, soon");
        t.held.remove("a2");
        assert_eq!(t.ready(ids(&["a1", "a2"]), &accounts(&["a1", "a2"])), ["a1", "a2"]);
    }

    #[test]
    fn the_sheet_keeps_what_the_list_showed() {
        let mut s = Store::memory(crate::store::Data::default());
        let id = s.add_event_full("2026-12-28", "14:00", "New title", 30);
        open_event(&s, id, Some("09:00"), "Title");
        let e = opened(id).unwrap();
        assert_eq!((e.time.as_str(), e.title.as_str(), e.date.as_str()), ("09:00", "Title", "2026-12-28"));
        assert!(opened(id + 1).is_none());
        open_event(&s, 99, Some("09:00"), "Title");
        assert!(opened(id).is_none() && opened(99).is_none());
    }

    #[test]
    fn the_sheet_opens_on_the_stored_event() {
        let (mut s, _) = with_event();
        // the list was drawn with the event in a1/c1, no reminder; a sync has
        // put it back on the phone since, with one
        let id = s.data.events[0].id;
        let e = &mut s.data.events[0];
        e.cal.clear();
        e.href.clear();
        e.remind = 60;
        let (cal, remind) = open_event(&s, id, Some("09:00"), "A").expect("it is there");
        assert_eq!((cal.as_str(), remind), ("", 2));
        let was = opened(id).unwrap();
        assert_eq!(touched(&was, "09:00", "A", remind, &cal), None, "nothing was touched: no move");
        assert_eq!(touched(&was, "09:00", "B", remind, &cal), Some(save_title("B")));
        // gone: the list's own values stand
        assert_eq!(open_event(&s, 99, Some("09:00"), "A"), None);
        open_event(&s, id, Some("09:00"), "A");
        assert_eq!(opened_cal(&s.data, "").0.as_deref(), Some(""));
        open_new();
        assert_eq!(opened_cal(&s.data, "a1/c1"), (None, "a1/c1".to_string()));
    }

    #[test]
    fn an_all_day_event_that_got_a_time() {
        let (mut s, _) = with_event();
        let id = s.data.events[0].id;
        // the list still says "All day", the sheet shows 00:00
        open_event(&s, id, None, "A");
        let was = opened(id).unwrap();
        assert_eq!(touched(&was, "00:00", "A", 0, "a1/c1"), None, "nothing was touched");
        let title = touched(&was, "00:00", "B", 0, "a1/c1").unwrap();
        assert!(matches!(plan(&s, Some(&was), &title, today()), Act::Work(_)), "the time is no conflict");
        let time = touched(&was, "14:00", "A", 0, "a1/c1").unwrap();
        assert!(matches!(plan(&s, Some(&was), &time, today()), Act::Say(_)), "this one is");
        assert!(matches!(plan(&s, Some(&was), &Change::Delete, today()), Act::Say(_)), "not the event that was seen");
        // it stayed all day
        put(&mut s, |e| (e.all_day, e.time, e.end) = (true, String::new(), String::new()));
        open_event(&s, id, None, "A");
        let was = opened(id).unwrap();
        assert_eq!(touched(&was, "00:00", "A", 0, "a1/c1"), None);
        assert!(matches!(plan(&s, Some(&was), &Change::Delete, today()), Act::Work(_)));
        // the other way round: the list has a time that is no more
        open_event(&s, id, Some("09:00"), "A");
        let was = opened(id).unwrap();
        assert_eq!(touched(&was, "09:00", "A", 0, "a1/c1"), None);
        let time = touched(&was, "14:00", "A", 0, "a1/c1").unwrap();
        assert!(matches!(plan(&s, Some(&was), &time, today()), Act::Say(_)), "not dropped without a word");
    }

    #[test]
    fn the_sheet_follows_an_event_that_was_put_back() {
        let (mut s, _) = with_event();
        s.add_account(Account { cal: true, ..Default::default() });
        let _ = s.set_account_cals("a2", &[crate::caldav::RemoteCal { href: "https://two.example.test/c/".into(), name: "Home".into(), writable: true, ..Default::default() }]);
        let id = s.data.events[0].id;
        let row = |s: &Store, choice: &str| {
            let (own, id) = opened_cal(&s.data, choice);
            crate::calview::picked(&s.data, &id, own.as_deref())
        };
        open_event(&s, id, Some("09:00"), "A");
        assert_eq!(row(&s, "a1/c1").name, "Work");
        // its calendar goes, the move is undone: it is in the other account
        s.data.account_cals.retain(|c| c.id != "a1/c1");
        let e = &mut s.data.events[0];
        (e.cal, e.href, e.uid) = ("a2/c2".into(), "https://two.example.test/c/b.ics".into(), "b".into());
        let now = row(&s, "a1/c1");
        assert_eq!((now.id.as_str(), now.name.as_str()), ("a2/c2", "Home"));
        assert_eq!(row(&s, &now.id), now, "and stays so");
        let was = opened(id).unwrap();
        assert_eq!(touched(&was, "09:00", "A", 0, &now.id), None, "no move");
        // the phone really picked: before or after it was put back
        assert_eq!(row(&s, "").name, "On this phone");
        assert_eq!(touched(&was, "09:00", "A", 0, ""), Some(Change::Save { time: None, title: None, remind: None, cal: Some(String::new()) }));
        // put back on the phone
        open_event(&s, id, Some("09:00"), "A");
        let e = &mut s.data.events[0];
        (e.cal, e.href, e.uid) = Default::default();
        let now = row(&s, "a2/c2");
        assert_eq!((now.id.as_str(), now.name.as_str()), ("", "On this phone"));
        assert_eq!(touched(&opened(id).unwrap(), "09:00", "A", 0, ""), None);
        // and from there to an account, with another event on the phone
        s.add_event_full("2026-12-28", "09:00", "Other", 0);
        let e = &mut s.data.events[0];
        (e.cal, e.href, e.uid) = ("a2/c2".into(), "https://two.example.test/c/b.ics".into(), "b".into());
        assert_eq!(row(&s, "").name, "Home");
        // gone: nothing to follow
        s.data.events.clear();
        assert_eq!(row(&s, "a2/c2").id, "a2/c2");
    }

    #[test]
    fn the_last_calendar_is_one_that_took_the_event() {
        let (mut s, _) = with_event();
        let last = |s: &Store| s.data.prefs.get("cal_last").cloned();
        s.data.account_cals[0].writable = false;
        assert!(!add_new(&mut s, "a1/c1", "2026-12-28", "11:00", "New", 0));
        assert_eq!(last(&s), None);
        assert_eq!(s.data.events.last().unwrap().cal, "", "kept on the phone");
        s.data.account_cals[0].writable = true;
        assert!(add_new(&mut s, "a1/c1", "2026-12-28", "11:00", "New", 0));
        assert_eq!(last(&s).as_deref(), Some("a1/c1"));
        assert_eq!(s.data.events.last().unwrap().cal, "a1/c1");
        assert!(!add_new(&mut s, "a9/c9", "2026-12-28", "11:00", "New", 0));
        assert_eq!(last(&s).as_deref(), Some("a1/c1"));
        assert!(add_new(&mut s, "", "2026-12-28", "11:00", "New", 0));
        assert_eq!(last(&s).as_deref(), Some(""));
    }

    #[test]
    fn asking_for_a_waiting_account_makes_it_loud() {
        let mut t = Turns::default();
        t.ask(ids(&["a1"]), false);
        t.louder("a1");
        t.louder("a2");
        assert_eq!(t.next(&accounts(&["a1", "a2"]), 0), (ids(&["a1"]), true), "and asks for no other");
    }

    #[test]
    fn what_waits_is_due_however_fresh_the_last_sync() {
        let mut s = Store::memory(Data::default());
        for _ in 0..3 {
            let id = s.add_account(Account { cal: true, last_sync: 1000, ..Default::default() });
            let _ = s.set_account_cals(&id, &[crate::caldav::RemoteCal { href: format!("https://{id}.example.test/c/"), name: "Home".into(), writable: true, ..Default::default() }]);
        }
        assert!(unsent(&s.data).is_empty());
        assert!(due(&s.data, 300, 1100).is_empty());
        s.queue(crate::store::Pending { cal: "a2/c2".into(), href: "https://a2.example.test/c/1.ics".into(), op: "put".into(), ..Default::default() });
        assert_eq!(unsent(&s.data), ["a2"]);
        assert_eq!(due(&s.data, 300, 1100), ["a2"], "a change does not wait for the others to get old");
        assert_eq!(due(&s.data, 300, 1300), ["a1", "a2", "a3"]);
        assert_eq!(due(&s.data, 0, 1100), ["a1", "a2", "a3"]);
        // the old half of a move waits for the new one, not for a sync
        s.data.pending[0].moved = Some(Box::new(crate::store::Move { cal: "a3/c3".into(), href: "https://a3.example.test/c/1.ics".into(), event: with_event().1, change: None }));
        assert!(unsent(&s.data).is_empty() && due(&s.data, 300, 1100).is_empty());
        s.data.pending[0].moved = None;
        // synced while the clock was ahead
        s.data.accounts[0].last_sync = 9000;
        assert_eq!(due(&s.data, 300, 1100), ["a1", "a2"]);
        s.data.accounts[0].last_sync = 1000;
        // added while the screen was off: never synced
        s.data.accounts[2].last_sync = 0;
        assert_eq!(unsent(&s.data), ["a2", "a3"]);
        // not used for the Calendar
        s.data.accounts[1].cal = false;
        assert_eq!((unsent(&s.data), due(&s.data, 300, 1100)), (ids(&["a3"]), ids(&["a3"])));
    }

    #[test]
    fn a_sync_that_failed_waits() {
        let mut t = Turns::default();
        assert!(t.may("a1", By::Itself, 0));
        // each time twice as long, up to an hour
        let mut now = 1000;
        for wait in [300, 600, 1200, 2400, 3600, 3600, 3600] {
            t.ended("a1", Pause::Failed, 0, now);
            assert!(!t.may("a1", By::Itself, now + wait - 1) && !t.may("a1", By::Change, now + wait - 1), "{wait}");
            assert!(t.may("a1", By::User, now) && t.may("a2", By::Itself, now));
            now += wait;
            assert!(t.may("a1", By::Itself, now));
        }
        // well again: from the start
        t.ended("a1", Pause::None, 0, now);
        assert!(t.may("a1", By::Itself, now));
        // as long as the server asks, within reason
        t.ended("a1", Pause::Failed, 900, now);
        assert!(!t.may("a1", By::Itself, now + 899) && t.may("a1", By::Itself, now + 900));
        t.ended("a1", Pause::Failed, u64::MAX, now);
        assert!(t.may("a1", By::Itself, now + 6 * 3600));
        for _ in 0..100 {
            t.ended("a1", Pause::Failed, 0, now);
        }
        // a wrong password is not tried again until the user does something
        t.ended("a1", Pause::Password, 0, now);
        assert!(!t.may("a1", By::Itself, now + 1_000_000) && !t.may("a1", By::Change, now + 1_000_000) && t.may("a1", By::User, now));
        // nothing failed, but it waits: a new change does not
        t.ended("a2", Pause::Short, 0, now);
        assert!(!t.may("a2", By::Itself, now + 299) && t.may("a2", By::Change, now) && t.may("a2", By::Itself, now + 300));
        // a new password while the old one was still in use
        t.now.insert("a3".into());
        t.new_pass("a3");
        t.ended("a3", Pause::Password, 0, now);
        assert!(t.may("a3", By::Change, now) && t.may("a3", By::Itself, now), "the next one goes");
        t.ended("a3", Pause::Password, 0, now);
        assert!(!t.may("a3", By::Itself, now), "the new one is wrong too");
        t.new_pass("a3");
        t.now.remove("a3");
        assert!(t.may("a3", By::Itself, now));
        // what may not go now is not forgotten
        assert_eq!(t.let_go(ids(&["a2", "a3"]), By::Itself, now), ["a3"]);
        assert!(t.cut.contains("a2") && !t.cut.contains("a3"));
        // nor do they get past it as the next ones after another sync
        t.ask(ids(&["a1", "a2"]), false);
        assert_eq!(t.next(&accounts(&["a1", "a2"]), now), (ids(&["a2"]), false));
        t.ask(ids(&["a1"]), true);
        assert_eq!(t.next(&accounts(&["a1", "a2"]), now), (ids(&["a1"]), true));
    }

    #[test]
    fn who_comes_when_the_phone_is_in_use_again() {
        let time = 1_000_000;
        let mut s = Store::memory(Data::default());
        for last_sync in [time - 100, time - 100, time - 1800, time - 100] {
            let id = s.add_account(Account { cal: true, last_sync, ..Default::default() });
            let _ = s.set_account_cals(&id, &[crate::caldav::RemoteCal { href: format!("https://{id}.example.test/c/"), name: "Home".into(), writable: true, ..Default::default() }]);
        }
        let mut t = Turns::default();
        assert_eq!(t.look(&s.data, time, 0), ["a3"], "none for half an hour");
        // cut in the middle, however fresh the last one was
        t.cut.insert("a1".into());
        t.cut.insert("a9".into());
        assert_eq!(t.look(&s.data, time, 0), ["a3", "a1"]);
        s.queue(crate::store::Pending { cal: "a2/c2".into(), href: "https://a2.example.test/c/1.ics".into(), op: "put".into(), ..Default::default() });
        assert_eq!(t.look(&s.data, time, 0), ["a2", "a3", "a1"]);
        // the server refuses: a change that waits is not tried each minute
        t.ended("a2", Pause::Failed, 0, 0);
        assert_eq!((t.look(&s.data, time, 60), t.look(&s.data, time, 300)), (ids(&["a3", "a1"]), ids(&["a2", "a3", "a1"])));
        // it syncs already
        t.now.insert("a3".into());
        assert_eq!(t.look(&s.data, time, 60), ["a1"]);
    }

    #[test]
    fn when_to_look() {
        let look = |later, minute, free, busy| time_to_look(later, minute, || free, busy);
        assert!(look(true, false, true, false), "at once after the screen comes back");
        assert!(look(false, true, true, false), "and once a minute");
        assert!(!look(false, false, true, false));
        assert!(!look(true, true, false, false), "screen off, locked, not allowed");
        assert!(!look(true, true, true, true), "one runs");
        let asked = std::cell::Cell::new(false);
        time_to_look(false, false, || { asked.set(true); true }, false);
        assert!(!asked.get(), "most seconds it costs nothing");
    }

    #[test]
    fn a_day_the_phone_does_not_show() {
        let (mut s, _) = with_event();
        let days = |n: i64| (today() + chrono::Duration::days(n)).to_string();
        assert_eq!((far(&days(-90), "A", today()), far(&days(400), "A", today())), (Ok(None), Ok(None)));
        assert_eq!(far(&days(401), "A", today()), Ok(Some("“A” goes to the server. This phone shows it from 400 days before.".into())));
        let old = "“Old” is too old for an account's calendar: only the last 90 days are shown. Nothing was changed.";
        // the phone's own event, into the account
        let id = s.add_event_full(&days(-91), "09:00", "Old", 0);
        let was = s.data.events.iter().find(|e| e.id == id).unwrap().clone();
        let to = |cal: &str| Change::Save { time: None, title: None, remind: None, cal: Some(cal.into()) };
        assert_eq!(plan(&s, Some(&was), &to("a1/c1"), today()), Act::Say(old.into()));
        assert!(matches!(plan(&s, Some(&was), &save_title("B"), today()), Act::Work(_)), "it can still be changed here");
        assert!(matches!(plan(&s, Some(&was), &to(""), today()), Act::Work(_)));
        // a new one stays on the phone
        assert!(!add_new(&mut s, "a1/c1", "2001-01-01", "09:00", "New", 0));
        assert_eq!(s.data.events.last().unwrap().cal, "");
        assert_eq!(far_away("", "2099-01-01", "A"), None);
        assert!(far_away("a1/c1", "2099-01-01", "A").is_some());
    }

    #[test]
    fn a_missing_password_is_not_a_locked_phone() {
        let there = || accounts(&["a1", "a2"]);
        let pass = |id: &str| (id == "a1").then(|| "p".to_string());
        let names = |v: Vec<(Account, String)>| v.into_iter().map(|(a, _)| a.id).collect::<Vec<_>>();
        let (jobs, none) = with_pass(there(), true, pass);
        assert_eq!((names(jobs), none), (ids(&["a1"]), ids(&["a2"])));
        let (jobs, none) = with_pass(there(), false, |_| None);
        assert_eq!((names(jobs), none), (vec![], vec![]), "locked: nobody knows");
        let mut s = Store::memory(crate::store::Data { accounts: there(), ..Default::default() });
        assert!(ask_pass(&mut s, &ids(&["a2"])));
        assert_eq!(s.data.accounts[1].error, "Enter the password again: Settings > Accounts > Change password");
        assert_eq!(s.data.accounts[0].error, "");
        assert!(!ask_pass(&mut s, &ids(&["a2"])), "said already");
    }

    fn save_title(t: &str) -> Change {
        Change::Save { time: None, title: Some(t.into()), remind: None, cal: None }
    }

    /// An account with one calendar, and "A" in it as the server has it
    fn with_event() -> (Store, Event) {
        let mut s = Store::memory(crate::store::Data::default());
        s.add_account(Account { cal: true, ..Default::default() });
        let _ = s.set_account_cals("a1", &[crate::caldav::RemoteCal { href: "https://dav.example.test/c/".into(), name: "Work".into(), writable: true, ..Default::default() }]);
        put(&mut s, |_| {});
        let e = s.data.events[0].clone();
        (s, e)
    }
    fn put(s: &mut Store, f: impl Fn(&mut crate::ics::IcsEvent)) {
        let mut e = crate::ics::IcsEvent { uid: "a".into(), date: "2026-12-28".into(), time: "09:00".into(), end: "10:00".into(), title: "A".into(), ..Default::default() };
        f(&mut e);
        s.set_account_events("a1/c1", &[("https://dav.example.test/c/a.ics".into(), e)]);
    }

    #[test]
    fn every_change_is_made_or_answered() {
        let text = |a: Act| match a {
            Act::Say(t) => t,
            a => panic!("{a:?}"),
        };
        for ch in [save_title("B"), Change::Delete] {
            let (mut s, was) = with_event();
            assert_eq!(plan(&s, Some(&was), &ch, today()), Act::Work(Box::new(was.clone())));
            // a series now, longer than a day, or no right to write there
            let only = "“A” can no longer be changed on this phone.";
            put(&mut s, |e| e.repeats = true);
            assert_eq!(text(plan(&s, Some(&was), &ch, today())), only);
            put(&mut s, |e| e.multi_day = true);
            assert_eq!(text(plan(&s, Some(&was), &ch, today())), only);
            put(&mut s, |_| {});
            s.data.account_cals[0].writable = false;
            assert_eq!(text(plan(&s, Some(&was), &ch, today())), only);
            s.data.account_cals[0].writable = true;
            // the same thing changed there
            put(&mut s, |e| e.title = "Theirs".into());
            assert_eq!(text(plan(&s, Some(&was), &ch, today())), "“A” was changed on the server. The server copy is kept.");
            s.set_account_events("a1/c1", &[]);
            assert_eq!(text(plan(&s, Some(&was), &ch, today())), "“A” was deleted on the server.");
            let _ = s.remove_account("a1");
            assert_eq!(text(plan(&s, Some(&was), &ch, today())), "This event is no longer there");
            // gone before the sheet opened
            assert_eq!(text(plan(&s, None, &ch, today())), "This event is no longer there");
        }
    }

    #[test]
    fn a_change_is_tried_again_but_not_for_ever() {
        let failed = Act::Say("This event could not be changed. Update your calendars and try again".into());
        assert_eq!(after(Applied::Done, TRIES, false), Act::Done);
        assert_eq!(after(Applied::Refused, TRIES, true), failed, "no use in trying again");
        let (mut left, mut n) = (TRIES, 1);
        while let Act::Again(t) = after(Applied::Stale, left, false) {
            (left, n) = (t, n + 1);
        }
        assert_eq!(n, TRIES);
        assert_eq!(after(Applied::Stale, left, false), failed);
        assert_eq!(after(Applied::Stale, left, true), Act::Again(left), "not while a sync runs");
    }

    #[test]
    fn accounts_that_are_due() {
        let a = |id: &str, last_sync, cal| Account { id: id.into(), last_sync, cal, ..Default::default() };
        let v = Data { accounts: vec![a("a1", 1000, true), a("a2", 100, true), a("a3", 0, false)], ..Default::default() };
        assert_eq!(due(&v, 300, 1200), ["a2"]);
        assert_eq!(due(&v, 200, 1200), ["a1", "a2"]);
        assert_eq!(due(&v, 0, 0), ["a1", "a2"], "contacts only: not ours");
    }
}
