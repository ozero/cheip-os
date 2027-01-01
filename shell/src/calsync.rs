//! Two-way sync of an account's calendars: the queue of the phone's
//! changes goes up first (to the calendars that are still there), then what
//! changed on the server comes down.
//!
//! Three rules hold everywhere: a change made on the phone is dropped only
//! when the server has it, or has something newer that was read; nothing on
//! the server is overwritten or deleted unless it is the version the change
//! was made on; an event leaves the phone only when the server says so.
//!
//! Runs in the background. The store lives on the interface thread, so
//! every look at it goes through `Desk::with`, never held during network or
//! disk work. No interface code here: see `ctl_caldav`.

use crate::calcache::{self, Item};
use crate::caldav::{self, Known, RemoteCal, SyncIn};
use crate::dav::{join, request, DavError, Http, Resp};
use crate::i18n::{tr, trf};
use crate::ics::{self, IcsEvent};
use crate::store::{Account, AccountCal, Event, Move, Pending, Store};
use chrono::{Duration, NaiveDate, NaiveTime};
use std::collections::{BTreeSet, HashSet};
use std::hash::{Hash, Hasher};

/// The phone, as the sync sees it
pub trait Desk {
    /// Runs `f` on the store, where the store lives. None: the shell is
    /// closing, stop
    fn with<R: Send + 'static>(&self, f: impl FnOnce(&mut Store) -> R + Send + 'static) -> Option<R>;
    /// False when the screen went off or the Network permission was taken
    /// away: stop before the next request
    fn go_on(&self) -> bool;
    /// False without the Calendar app or its permission: then a calendar
    /// that is being read stops between two requests too. When only the
    /// screen went off it is read to its end, or a big one never would be
    fn allowed(&self) -> bool {
        true
    }
    /// `calcache`, for one calendar
    fn load(&self, cal: &str) -> Option<Vec<Item>>;
    fn save(&self, cal: &str, items: &[Item]) -> bool;
    fn forget(&self, cals: &[String]);
    /// The events changed: draw them again
    fn show(&self);
}

/// The server, for as long as the user lets the Calendar talk to it
struct Allowed<'a, D: Desk>(&'a dyn Http, &'a D);

impl<D: Desk> Http for Allowed<'_, D> {
    fn send(&self, method: &str, url: &str, headers: &[(&str, &str)], body: &str) -> Result<Resp, String> {
        if self.1.allowed() { self.0.send(method, url, headers, body) } else { Err("not allowed any more".into()) }
    }
    fn auth(&self) -> Option<String> {
        self.0.auth()
    }
    fn site(&self) -> Option<String> {
        self.0.site()
    }
}

/// "delete" in `Pending::sent`
const DELETE: &str = "delete";

fn is_delete(p: &Pending) -> bool {
    p.op == "delete"
}

/// The words for an error, for the user
pub fn error_text(e: &DavError) -> String {
    match e {
        DavError::Auth => tr("Wrong username or password"),
        DavError::NeedsHttps => tr("This server needs https://"),
        DavError::NotFound => tr("No calendars found at this address"),
        DavError::Full => tr("The server is full"),
        // Net is also an answer nobody can read, or one that stopped halfway
        DavError::Net(why) if no_network(why) => tr("No network"),
        DavError::Net(_) | DavError::TooBig | DavError::Status(_) => tr("The server did not answer"),
    }
}

/// ureq's words for "never got through" (`ureq::ErrorKind`)
fn no_network(why: &str) -> bool {
    matches!(why, "Dns Failed" | "Connection Failed")
}

// ---- one change up ----

#[derive(Debug, Clone, PartialEq)]
pub enum Upload {
    /// The new etag; empty when the server did not give one (always, for a delete)
    Done { etag: String },
    /// 412: not the version the change was made on
    Conflict,
    /// 404, 410
    Gone,
    Auth,
    /// The server does not want this change
    Refused(u16),
    Full,
    /// Not now: keep it, try at the next sync
    Retry(DavError),
}

/// An etag good for `If-Match`: a weak one is none
fn strong(etag: &str) -> &str {
    if etag.starts_with("W/") { "" } else { etag }
}

/// Which version of the event `uid` is in `raw`, what the user sees of it,
/// and after the last `#` what they do not see (`ics::unseen`, as a number:
/// if it ever comes out different, an event is kept, not lost). The version
/// alone is not enough: some apps change an event and leave its number and
/// stamp alone. Empty: not there
fn ident(raw: &str, uid: &str) -> String {
    let Some(v) = ics::version(raw, uid) else { return String::new() };
    let mut h = std::hash::DefaultHasher::new();
    ics::unseen(raw, uid).hash(&mut h);
    format!("{v}{}#{:x}", seen(raw, uid).unwrap_or_default(), h.finish())
}

/// An `ident` without the part nobody sees: an edit leaves that as it is
fn visible(ident: &str) -> &str {
    ident.rsplit_once('#').map_or(ident, |x| x.0)
}

/// What the user sees of the single event `uid`, to compare
fn seen(raw: &str, uid: &str) -> Option<String> {
    let e = single(raw, uid)?;
    Some(format!("={:?}", (e.date, e.time, e.end, e.all_day, e.title, e.place, e.alarm.unwrap_or(0))))
}

/// Sends one change. A put goes with `If-None-Match: *` when new, else
/// with `If-Match`. One with no etag was compared with the server's copy
/// just before (`Run::send`), and must at least still be there
pub fn upload(http: &dyn Http, cal_url: &str, p: &Pending) -> Upload {
    let url = join(cal_url, &p.href);
    let etag = strong(&p.etag_seen);
    let known = !etag.is_empty();
    let etag = if etag.starts_with('"') { etag.to_string() } else { format!("\"{etag}\"") };
    let r = if is_delete(p) {
        let h = [("If-Match", etag.as_str())];
        request(http, "DELETE", &url, None, "", if known { &h } else { &[] })
    } else {
        let when = match (p.is_new, known) {
            (true, _) => ("If-None-Match", "*"),
            (false, true) => ("If-Match", etag.as_str()),
            (false, false) => ("If-Match", "*"),
        };
        // a text that came inside XML has lost its CRs; iCalendar wants them
        let body = p.body.replace("\r\n", "\n").replace('\n', "\r\n");
        request(http, "PUT", &url, None, &body, &[("Content-Type", "text/calendar; charset=utf-8"), when])
    };
    let path = |u: &str| url::Url::parse(u).map(|u| u.path().to_string()).unwrap_or_default();
    match r {
        // sent on to a sign-in page, which says 200 to anything
        Ok((at, r)) if r.etag.is_empty() && path(&at) != path(&url) => Upload::Retry(DavError::Status(302)),
        Ok((_, r)) => Upload::Done { etag: strong(&r.etag).to_string() },
        // saved; only the answer's text was too long
        Err(DavError::TooBig) => Upload::Done { etag: String::new() },
        Err(DavError::Auth) => Upload::Auth,
        Err(DavError::NotFound | DavError::Status(410)) => Upload::Gone,
        Err(DavError::Full) => Upload::Full,
        Err(DavError::Status(412)) => Upload::Conflict,
        Err(e @ DavError::Status(..=399 | 408 | 423 | 425 | 429 | 500..)) => Upload::Retry(e),
        Err(DavError::Status(s)) => Upload::Refused(s),
        Err(e @ (DavError::NeedsHttps | DavError::Net(_))) => Upload::Retry(e),
    }
}

/// What to do after an answer
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Next {
    pub toast: Option<String>,
    pub step: Step,
    /// Accounts with a held delete that can go now
    pub more: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Step {
    /// On to the next change
    #[default]
    Go,
    /// Send this one again: it was changed in the queue
    Again,
    /// Read the server's copy of its href, then `settle`. Nothing was
    /// dropped yet
    Read(Why),
    /// Dropped: the server's copy of its href is to be fetched
    Fetch,
    /// It did not work this time: it stays in the queue. Whether the
    /// others are still sent depends on the error (`Run::trouble`)
    Keep(DavError),
}

/// Why the server's copy is needed
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Why {
    /// 412
    Changed,
    /// 404 on an edit
    Missing,
    /// an edit of a version we have no etag for, not sent yet
    Check,
}

fn say(text: String) -> Next {
    Next { toast: Some(text), ..Default::default() }
}

/// The change waiting for the same resource (a newer one than `item`)
fn newer<'a>(s: &'a mut Store, item: &Pending) -> Option<&'a mut Pending> {
    s.data.pending.iter_mut().find(|p| p.cal == item.cal && p.href == item.href)
}

fn is_waiting(s: &Store, seq: i64) -> bool {
    s.data.pending.iter().any(|p| p.seq == seq)
}

/// The answer to `item` (as it was when sent) into the store. Pure: the
/// caller saves
pub fn decide(s: &mut Store, item: &Pending, up: &Upload) -> Next {
    match up {
        Upload::Done { etag } => done(s, item, etag),
        // deleted already: what we wanted
        Upload::Gone if is_delete(item) => done(s, item, ""),
        // no such calendar any more
        Upload::Gone if item.is_new => refused(s, item),
        Upload::Refused(_) => refused(s, item),
        Upload::Conflict => Next { step: Step::Read(Why::Changed), ..Default::default() },
        Upload::Gone => Next { step: Step::Read(Why::Missing), ..Default::default() },
        Upload::Auth => Next { step: Step::Keep(DavError::Auth), ..Default::default() },
        Upload::Full => Next { step: Step::Keep(DavError::Full), ..Default::default() },
        Upload::Retry(e) => Next { step: Step::Keep(e.clone()), ..Default::default() },
    }
}

fn done(s: &mut Store, item: &Pending, etag: &str) -> Next {
    // the copy of a moved event is there: the old one can go
    let more = if is_delete(item) { Vec::new() } else { s.release_move(&item.cal, &item.href) };
    let next = Next { more, ..Default::default() };
    if s.pending_done(item.seq) {
        return next;
    }
    // changed again while it was being sent: that one goes on from here
    let Some(w) = newer(s, item) else { return next };
    if is_delete(item) {
        if is_delete(w) {
            let seq = w.seq;
            s.pending_done(seq);
            return next;
        }
        as_new(w);
        w.told = false;
    } else {
        w.is_new = false;
        w.told = false;
        w.etag_seen = etag.into();
        if etag.is_empty() {
            // what was sent is how we know our own version; and it is
            // there, so "not found" means somebody deleted it
            w.base = "sent".into();
        } else {
            w.base.clear();
            w.tried = false;
            w.sent.clear();
        }
        // moved away meanwhile: if it comes back, this is in it already
        if let Some(m) = &mut w.moved {
            m.change = None;
        }
    }
    next
}

/// The server has nothing under this address
fn as_new(w: &mut Pending) {
    (w.is_new, w.tried) = (true, false);
    w.etag_seen.clear();
    w.base.clear();
    w.sent.clear();
}

fn cal_name(s: &Store, id: &str) -> String {
    s.data.account_cals.iter().find(|c| c.id == id).map(|c| c.name.clone()).unwrap_or_default()
}

/// A change the server does not take. A new event stays, as the phone's own
fn refused(s: &mut Store, item: &Pending) -> Next {
    if !is_waiting(s, item.seq) {
        return Next::default(); // a newer one goes up by itself
    }
    if let Some(n) = move_back(s, &item.cal, &item.href) {
        return n;
    }
    s.pending_done(item.seq);
    if !item.is_new {
        return Next { toast: Some(trf("“%1” could not be changed on the server.", &[&item.title])), step: Step::Fetch, ..Default::default() };
    }
    let name = cal_name(s, &item.cal);
    to_phone(s, item);
    say(trf("“%1” could not be saved to %2. It is kept on this phone.", &[&item.title, &name]))
}

/// `undo_move`, with the words for it. What waits for the event goes up
/// where it is now
fn move_back(s: &mut Store, cal: &str, href: &str) -> Option<Next> {
    let name = cal_name(s, cal);
    let e = s.undo_move(cal, href)?;
    let more = s.data.account_cals.iter().filter(|c| c.id == e.cal).map(|c| c.account.clone()).collect();
    Some(Next { more, ..say(trf("“%1” could not be moved to %2. It is back in %3.", &[&e.title, &name, &cal_name(s, &e.cal)])) })
}

/// The event of a change becomes the phone's own
fn to_phone(s: &mut Store, item: &Pending) {
    for e in s.data.events.iter_mut().filter(|e| e.cal == item.cal && e.href == item.href) {
        e.cal.clear();
        e.href.clear();
    }
}

/// The server's copy of a change's resource, next to what the phone knows
#[derive(Debug, Clone, PartialEq)]
pub enum Seen {
    /// Not there. `ours`: our own delete, or it never was
    Nothing { ours: bool },
    /// The version we sent, or the one the change was made on. `body` is
    /// the change made on that very text, `base` its `ident`
    Ours { etag: String, body: String, base: String },
    /// Another event under the same address
    Stranger,
    /// Somebody else's version
    Theirs,
}

/// The one single event `uid` of a resource
fn single(raw: &str, uid: &str) -> Option<IcsEvent> {
    let day = NaiveDate::default();
    let mut v: Vec<IcsEvent> = ics::parse(raw, day, day).events.into_iter().filter(|e| e.uid == uid && !e.repeats && !e.multi_day).collect();
    if v.len() == 1 { v.pop() } else { None }
}

/// `body`'s event written into the server's own text, so that what the
/// server or another app added stays
fn onto(raw: &str, body: &str, uid: &str, zone: &str) -> Option<String> {
    let (was, mut e) = (single(raw, uid)?, single(body, uid)?);
    e.alarm = Some(if e.alarm == was.alarm { ics::KEEP_ALARM } else { e.alarm.unwrap_or(0) });
    ics::patch_event(raw, &e, zone)
}

/// Whose is the server's copy? Only the change itself says so (`base`,
/// `sent`): the phone's file may hold somebody else's version by now
pub fn look(item: &Pending, copy: Option<&(String, String)>, zone: &str) -> Seen {
    let Some((etag, raw)) = copy else {
        let never = item.is_new || (item.etag_seen.is_empty() && item.base.is_empty());
        return Seen::Nothing { ours: never || item.sent.iter().any(|x| x == DELETE) };
    };
    let base = ident(raw, &item.uid);
    if base.is_empty() {
        return if item.is_new { Seen::Stranger } else { Seen::Theirs };
    }
    let etag = etag.clone();
    if is_delete(item) {
        // nothing goes that was not there when the user deleted it
        let ours = item.sent.contains(&base) || item.base == base;
        return if ours { Seen::Ours { etag, body: String::new(), base } } else { Seen::Theirs };
    }
    let ours = item.sent.iter().chain([&item.base]).any(|x| visible(x) == visible(&base));
    // what we sent with the server's own stamp on it, or already what the
    // phone wants to say: no conflict
    let fields = seen(raw, &item.uid);
    let same = fields.as_ref().is_some_and(|f| item.sent.contains(f)) || (fields.is_some() && fields == seen(&item.body, &item.uid));
    match onto(raw, &item.body, &item.uid, zone) {
        Some(body) if ours || same => Seen::Ours { etag, body, base },
        _ => Seen::Theirs,
    }
}

/// After the server's copy was read. `again`: may the change be sent once
/// more in this sync? If not it waits for the next one. Pure, as `decide`
pub fn settle(s: &mut Store, item: &Pending, seen: Seen, why: Why, again: bool) -> Next {
    if !is_waiting(s, item.seq) {
        return Next::default(); // a newer one goes up by itself
    }
    let retry = Next { step: if again { Step::Again } else { Step::Go }, ..Default::default() };
    match seen {
        Seen::Nothing { .. } if is_delete(item) => done(s, item, ""),
        Seen::Nothing { ours: true } => {
            if let Some(w) = newer(s, item) {
                as_new(w);
                // "it is there already", and it is not: nothing we can do.
                // Say so, once
                if item.is_new && !again && !w.told {
                    w.told = true;
                    return say(trf("The server does not take “%1” yet. It is kept on this phone and tried again.", &[&item.title]));
                }
            }
            retry
        }
        Seen::Nothing { ours: false } => {
            s.pending_done(item.seq);
            s.data.events.retain(|e| !(e.cal == item.cal && e.href == item.href));
            say(trf("“%1” was deleted on the server.", &[&item.title]))
        }
        // twice "not found", and it is there: the server does not want it
        Seen::Ours { .. } if why == Why::Missing && !again => {
            s.pending_done(item.seq);
            say(trf("“%1” could not be changed on the server.", &[&item.title]))
        }
        Seen::Ours { etag, body, base } => {
            let mut toast = None;
            if let Some(w) = newer(s, item) {
                w.is_new = false;
                w.etag_seen = etag;
                w.body = body;
                w.base = base;
                // "not that version" twice, and it is: say so, once
                if why == Why::Changed && !again && !w.told {
                    w.told = true;
                    toast = Some(if is_delete(item) { trf("The server does not delete “%1” yet. It is tried again.", &[&item.title]) } else { trf("The server does not take “%1” yet. It is kept on this phone and tried again.", &[&item.title]) });
                }
            }
            // a moved event's copy got there after all
            let more = if is_delete(item) { Vec::new() } else { s.release_move(&item.cal, &item.href) };
            Next { more, toast, ..retry }
        }
        Seen::Stranger => {
            // the address is taken: ours goes under a new one
            let uid = ics::new_uid();
            let base = item.href.rsplit_once('/').map(|x| x.0).unwrap_or_default();
            let href = format!("{base}/{uid}.ics");
            for e in s.data.events.iter_mut().filter(|e| e.cal == item.cal && e.href == item.href) {
                e.href = href.clone();
                e.uid = uid.clone();
            }
            s.follow_move(&item.cal, &item.href, &item.cal, &href);
            if let Some(w) = newer(s, item) {
                w.body = ics::set_uid(&w.body, &w.uid, &uid);
                w.uid = uid;
                w.href = href;
                w.tried = false;
                w.sent.clear();
            }
            retry
        }
        Seen::Theirs => {
            s.pending_done(item.seq);
            // under our own UID: a moved event's copy, changed there since
            let more = if is_delete(item) { Vec::new() } else { s.release_move(&item.cal, &item.href) };
            let text = if why == Why::Missing { "“%1” could not be changed on the server." } else { "“%1” was changed on the server. The server copy is kept." };
            Next { more, ..say(trf(text, &[&item.title])) }
        }
    }
}

// ---- a whole account ----

/// Most events shown from one calendar
fn cap() -> usize {
    crate::ctl_cal::MAX_LINK_EVENTS
}

/// The events of a calendar's window, from the server's texts. Over the
/// cap the ones furthest from today are left out
fn expand(items: &[Item], (from, to): (NaiveDate, NaiveDate), today: NaiveDate) -> Vec<(String, IcsEvent)> {
    let (a, b) = (from.to_string(), to.to_string());
    let mut v: Vec<(String, IcsEvent)> = Vec::new();
    for i in items {
        let Some(raw) = &i.raw else { continue };
        v.extend(ics::parse(raw, from, to).events.into_iter().filter(|e| e.date >= a && e.date <= b).map(|e| (i.href.clone(), e)));
        // not all in memory first: the files say how many
        if v.len() > 4 * cap() {
            ics::nearest(&mut v, cap(), today, |(_, e)| &e.date);
        }
    }
    if v.len() > cap() {
        ics::nearest(&mut v, cap(), today, |(_, e)| &e.date);
    }
    v
}

fn put_item(items: &mut Vec<Item>, new: Item) {
    match items.iter_mut().find(|i| i.href == new.href) {
        Some(i) => *i = new,
        None => items.push(new),
    }
}

#[derive(Debug, Default)]
pub struct Outcome {
    /// What the user has to know about their changes
    pub toasts: Vec<String>,
    /// Also in `Account::error`
    pub error: Option<String>,
    /// Other accounts that have something to send now
    pub more: BTreeSet<String>,
    /// When the next automatic sync may come
    pub next: Pause,
}

/// How a sync ended, for the next one that nobody asks for
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Pause {
    /// Well, or it was only cut short: as usual
    #[default]
    None,
    /// Something waits though nothing failed: not at once again
    Short,
    /// It failed: later and later
    Failed,
    /// The password is wrong: not before the user did something about it
    Password,
}

/// Why one calendar could not be brought up to date
enum Fail {
    Server(DavError),
    /// its file could not be written
    Disk,
}

/// Why a part of the sync ended early
enum End {
    /// The screen is off, the permission is gone or the shell is closing:
    /// nobody's fault, no message
    Quiet,
    /// No use in going on with this account
    Stop(String),
}

struct Run<'a, D: Desk> {
    http: &'a dyn Http,
    desk: &'a D,
    account: &'a str,
    zone: &'a str,
    today: NaiveDate,
    toasts: Vec<String>,
    /// calendars with changes sent or dropped: to draw again in any case
    touched: BTreeSet<String>,
    /// something could not be kept: not a good sync, but not an error
    partial: bool,
    /// the first thing that went wrong without stopping the account
    first: Option<String>,
    /// an answer was cut off: the second time, the connection is gone
    broken: bool,
    /// other accounts with something to send now
    more: BTreeSet<String>,
    /// a change was for a calendar that is not there: list them again
    lost: bool,
    /// when it began (Unix seconds)
    at: i64,
    /// something to draw again
    news: bool,
    /// the server did not take the password
    refused: bool,
}

/// One account, once: the list of calendars, the queue, each calendar.
/// `zone`: the phone's IANA zone. `at`: when it began (Unix seconds)
pub fn run_account<D: Desk>(http: &dyn Http, desk: &D, account: &str, zone: &str, today: NaiveDate, at: i64) -> Outcome {
    let mut r = Run { http, desk, account, zone, today, toasts: Vec::new(), touched: BTreeSet::new(), partial: false, first: None, broken: false, more: BTreeSet::new(), lost: false, at, news: false, refused: false };
    let end = r.all();
    // what the server's copy won is true on the screen as well
    for cal in std::mem::take(&mut r.touched) {
        r.redraw(&cal);
    }
    let (partial, id) = (r.partial, account.to_string());
    r.more.remove(account);
    let error = match end {
        Ok(()) => r.first,
        Err(End::Stop(e)) => Some(e),
        Err(End::Quiet) => return Outcome { toasts: r.toasts, error: None, more: r.more, next: Pause::None },
    };
    let (e, news) = (error.clone(), r.news || !r.toasts.is_empty());
    let waits = desk.with(move |s| {
        // removed in the meantime: nothing to write
        let Some(a) = s.data.accounts.iter_mut().find(|a| a.id == id) else { return false };
        match e {
            Some(e) => a.error = e,
            None if partial => {}
            None => {
                a.error.clear();
                a.last_sync = at;
            }
        }
        s.save();
        let cals: HashSet<&str> = s.data.account_cals.iter().filter(|c| c.account == id).map(|c| c.id.as_str()).collect();
        // one that was sent already, or whose calendar is missing. A newer
        // change has its own turn
        s.data.pending.iter().any(|p| cals.contains(p.cal.as_str()) && p.moved.is_none() && (p.tried || p.told || s.data.account_cals.iter().any(|c| c.id == p.cal && c.missing_since != 0)))
    });
    if news {
        desk.show();
    }
    let next = match &error {
        Some(_) if r.refused => Pause::Password,
        Some(_) => Pause::Failed,
        None if waits == Some(true) || partial => Pause::Short,
        None => Pause::None,
    };
    Outcome { toasts: r.toasts, error, more: r.more, next }
}

/// `run_account`, for data nobody thought of: a panic in it is an error of
/// this account, and the others go on
pub fn run_guarded<D: Desk>(http: &dyn Http, desk: &D, account: &str, zone: &str, today: NaiveDate, at: i64) -> Outcome {
    // nothing is shared with the part that stopped: the store changes in
    // whole steps, on another thread
    let run = std::panic::AssertUnwindSafe(|| run_account(http, desk, account, zone, today, at));
    std::panic::catch_unwind(run).unwrap_or_else(|_| {
        let (id, text) = (account.to_string(), tr("Something in this account could not be read"));
        let e = text.clone();
        desk.with(move |s| {
            if let Some(a) = s.data.accounts.iter_mut().find(|a| a.id == id) {
                a.error = e;
                s.save();
            }
        });
        desk.show();
        Outcome { error: Some(text), next: Pause::Failed, ..Default::default() }
    })
}

impl<D: Desk> Run<'_, D> {
    fn check(&self) -> Result<(), End> {
        if self.desk.go_on() { Ok(()) } else { Err(End::Quiet) }
    }

    fn with<R: Send + 'static>(&self, f: impl FnOnce(&mut Store) -> R + Send + 'static) -> Result<R, End> {
        self.desk.with(f).ok_or(End::Quiet)
    }

    /// Something failed. No connection, a wrong password, a full or busy
    /// server: the rest would fail as well, stop. Anything else is this
    /// one's own trouble: remember it for the account, and go on
    fn trouble(&mut self, e: DavError) -> Result<(), End> {
        let cut = matches!(&e, DavError::Net(w) if w == "Network Error");
        let stop = match &e {
            DavError::Auth | DavError::Full | DavError::NeedsHttps | DavError::Status(429 | 503) => true,
            DavError::Net(w) => no_network(w) || (cut && self.broken),
            _ => false,
        };
        self.broken |= cut;
        self.refused |= e == DavError::Auth;
        // here it is a calendar or an event, not the address of the account
        let text = if e == DavError::NotFound { tr("The server did not answer") } else { error_text(&e) };
        if stop {
            return Err(End::Stop(text));
        }
        self.first.get_or_insert(text);
        Ok(())
    }

    fn tell(&mut self, all: Vec<Next>) {
        for n in all {
            self.toasts.extend(n.toast);
            self.more.extend(n.more);
        }
    }

    fn all(&mut self) -> Result<(), End> {
        // first where to: Nextcloud takes changes for a calendar in its
        // trash too, and they would be gone with it. Without a list to go
        // by, nothing is sent
        self.check()?;
        if self.list_calendars()? {
            self.send_queue()?;
        }
        if self.lost {
            self.check()?;
            self.list_calendars()?;
        }
        let id = self.account.to_string();
        let cals: Vec<(String, bool)> = self.with(move |s| s.data.account_cals.iter().filter(|c| c.account == id && c.missing_since == 0).map(|c| (c.id.clone(), c.shown)).collect())?;
        for (cal, shown) in cals {
            if !shown && !self.touched.contains(&cal) {
                continue;
            }
            self.check()?;
            match self.sync_calendar(&cal)? {
                Ok(()) => {
                    self.touched.remove(&cal);
                }
                Err(Fail::Disk) => {
                    self.first.get_or_insert(tr("The calendar could not be saved on the phone"));
                }
                Err(Fail::Server(e)) => self.trouble(e)?,
            }
        }
        Ok(())
    }

    // -- up --

    fn send_queue(&mut self) -> Result<(), End> {
        let back = self.with(|s| {
            let n = undo_lost_moves(s);
            if !n.is_empty() {
                s.save();
            }
            n
        })?;
        self.tell(back);
        let mut had: HashSet<i64> = HashSet::new();
        loop {
            let (id, not) = (self.account.to_string(), had.clone());
            let next = self.with(move |s| {
                let cals: HashSet<&str> = s.data.account_cals.iter().filter(|c| c.account == id && c.missing_since == 0).map(|c| c.id.as_str()).collect();
                // half a move waits for the other half
                let free = s.data.pending.iter().filter(|p| p.moved.is_none() && !not.contains(&p.seq) && cals.contains(p.cal.as_str()));
                free.min_by_key(|p| p.seq).map(|p| (p.seq, p.cal.clone()))
            })?;
            let Some((seq, cal)) = next else { return Ok(()) };
            had.insert(seq);
            self.touched.insert(cal);
            self.send(seq)?;
        }
    }

    /// One change, with at most one more try after the server's copy was read
    fn send(&mut self, seq: i64) -> Result<(), End> {
        let (mut again, mut checked) = (true, false);
        loop {
            self.check()?;
            let found = self.with(move |s| {
                let p = s.data.pending.iter().find(|p| p.seq == seq)?.clone();
                let url = s.data.account_cals.iter().find(|c| c.id == p.cal)?.href.clone();
                Some((p, url))
            })?;
            // changed or removed since: a newer one has its own turn
            let Some((item, url)) = found else { return Ok(()) };
            // no etag: is it still the version the change was made on? For a
            // delete only if we know which that was
            let known = !is_delete(&item) || !item.base.is_empty() || item.sent.iter().any(|x| x != DELETE);
            let why = if !item.is_new && strong(&item.etag_seen).is_empty() && known && !checked {
                checked = true;
                Why::Check
            } else {
                if !self.mark(&item)? {
                    return Ok(());
                }
                let mut up = self.put_or_delete(&url, &item);
                // "no such calendar" can be a 409 as well (RFC 4918, 9.7.1)
                if up == Upload::Refused(409) {
                    match caldav::read(self.http, &url, &item.href) {
                        Ok(_) => {}
                        Err(DavError::NotFound) => {
                            self.lost = true;
                            return Ok(());
                        }
                        Err(e) => up = Upload::Retry(e),
                    }
                }
                let it = item.clone();
                let next = self.with(move |s| {
                    let n = decide(s, &it, &up);
                    s.save();
                    n
                })?;
                self.toasts.extend(next.toast);
                self.more.extend(next.more);
                match next.step {
                    Step::Read(why) => why,
                    Step::Keep(e) => return self.trouble(e),
                    Step::Fetch => {
                        // only to be sure: the phone's file has the server's
                        // last version, and shows it from now on
                        if let Ok(copy) = caldav::read(self.http, &url, &item.href) {
                            self.keep_copy(&item, copy.as_ref());
                        }
                        self.redraw(&item.cal);
                        return Ok(());
                    }
                    Step::Go | Step::Again => return Ok(()),
                }
            };
            // nothing is dropped before the server's copy is here
            let copy = match caldav::read(self.http, &url, &item.href) {
                Ok(c) => c,
                // the calendar itself is gone: the change waits, and the
                // list of calendars, next, says what is still there
                Err(DavError::NotFound) => {
                    self.lost = true;
                    return Ok(());
                }
                Err(e) => return self.trouble(e),
            };
            let seen = look(&item, copy.as_ref(), self.zone);
            self.keep_copy(&item, copy.as_ref());
            let (more, cal) = (again || why == Why::Check, item.cal.clone());
            let next = self.with(move |s| {
                let n = settle(s, &item, seen, why, more);
                s.save();
                n
            })?;
            self.more.extend(next.more);
            if next.step != Step::Again {
                // the server's version on the screen at once: until then the
                // event cannot be changed (`prepare`)
                if next.toast.is_some() {
                    self.redraw(&cal);
                }
                self.toasts.extend(next.toast);
                return Ok(());
            }
            if why != Why::Check {
                again = false;
            }
        }
    }

    /// On the card before it is sent: "the server may have this". False
    /// when it is no longer waiting
    fn mark(&self, item: &Pending) -> Result<bool, End> {
        let seq = item.seq;
        let what = if is_delete(item) { vec![DELETE.to_string()] } else { [ident(&item.body, &item.uid)].into_iter().filter(|i| !i.is_empty()).chain(seen(&item.body, &item.uid)).collect() };
        self.with(move |s| {
            s.pending_tried(seq);
            let Some(p) = s.data.pending.iter_mut().find(|p| p.seq == seq) else { return false };
            for w in what {
                if !p.sent.contains(&w) {
                    p.sent.push(w);
                }
            }
            s.save();
            true
        })
    }

    /// `upload`, and the phone's file brought up to it before the change
    /// leaves the queue: the old text would bring the old event back
    fn put_or_delete(&self, url: &str, item: &Pending) -> Upload {
        let mut up = upload(self.http, url, item);
        // Nextcloud says "not found" too when the user may not delete it
        if up == Upload::Gone && is_delete(item) {
            match caldav::read(self.http, url, &item.href) {
                Ok(Some(_)) => up = Upload::Refused(404),
                Ok(None) | Err(DavError::NotFound) => {}
                Err(e) => up = Upload::Retry(e),
            }
        }
        let Upload::Done { etag } = &up else {
            if up == Upload::Gone && is_delete(item) {
                self.keep_copy(item, None);
            }
            return up;
        };
        if is_delete(item) {
            self.keep_copy(item, None);
            return up;
        }
        self.keep_copy(item, Some(&(etag.clone(), item.body.clone())));
        if !etag.is_empty() {
            return up;
        }
        // no etag: often the server changed the text. The file gets what is
        // there now; a newer change looks for itself (`Why::Check`)
        if let Ok(Some(copy)) = caldav::read(self.http, url, &item.href) {
            self.keep_copy(item, Some(&copy));
        }
        up
    }

    /// The server's copy of one resource into the calendar's file. A file
    /// that is not there stays so: with one resource in it, it would look
    /// complete
    fn keep_copy(&self, item: &Pending, copy: Option<&(String, String)>) {
        let Some(mut items) = self.desk.load(&item.cal) else { return };
        match copy {
            Some((etag, raw)) => put_item(&mut items, Item { href: item.href.clone(), etag: etag.clone(), raw: Some(raw.clone()) }),
            None => items.retain(|i| i.href != item.href),
        }
        // not written: the sync that follows gets it again, it is newer
        // than the stored token
        let _ = self.desk.save(&item.cal, &items);
        self.drop_leftover(&item.cal);
    }

    /// A file written after its calendar was removed or erased
    fn drop_leftover(&self, cal: &str) {
        let id = cal.to_string();
        if self.desk.with(move |s| s.data.account_cals.iter().any(|c| c.id == id)) == Some(false) {
            self.desk.forget(&[cal.to_string()]);
        }
    }

    // -- down --

    /// The account's calendars as the server has them now. False when it
    /// does not say: the known ones will do to read, but not to send
    fn list_calendars(&mut self) -> Result<bool, End> {
        let id = self.account.to_string();
        let found = self.with(move |s| {
            let a: Account = s.data.accounts.iter().find(|a| a.id == id)?.clone();
            Some((a, s.data.account_cals.iter().any(|c| c.account == id)))
        })?;
        let Some((a, any)) = found else { return Err(End::Quiet) };
        let list = if a.home.is_empty() {
            caldav::discover(self.http, &server_url(&a.server)).map(|f| (f.calendars, Some((f.principal, f.home))))
        } else {
            caldav::list(self.http, &a.home).map(|l| (l, None))
        };
        let (list, places) = match list {
            Ok(x) => x,
            // without any calendar this is what the user has to know
            Err(e) if !any => {
                self.refused |= e == DavError::Auth;
                self.first.get_or_insert(error_text(&e));
                return Ok(false);
            }
            Err(e) => return self.trouble(e).map(|_| false),
        };
        // a bad answer, or the last calendar was deleted: no telling which
        if list.is_empty() && any {
            self.first.get_or_insert(tr("The server lists no calendars for this account"));
            return Ok(false);
        }
        let (id, at) = (self.account.to_string(), self.at);
        let (stale, told, held, new) = self.with(move |s| {
            let was = (s.data.accounts.clone(), s.data.account_cals.clone(), s.data.pending.len());
            if let (Some((principal, home)), Some(a)) = (places, s.data.accounts.iter_mut().find(|a| a.id == id)) {
                (a.principal, a.home) = (principal, home);
            }
            let told = keep_waiting(s, &id, &list, at);
            let stale = s.set_account_cals(&id, &list);
            let new = (&was.0, &was.1, was.2) != (&s.data.accounts, &s.data.account_cals, s.data.pending.len());
            if new {
                s.save();
            }
            let held = s.data.account_cals.iter().any(|c| c.account == id && c.missing_since != 0);
            (stale, told, held, new)
        })?;
        // not a good sync: something still waits
        self.partial |= held;
        self.news |= new;
        self.tell(told);
        if !stale.is_empty() {
            self.desk.forget(&stale);
        }
        Ok(true)
    }

    fn window(&self) -> (NaiveDate, NaiveDate) {
        crate::ctl_cal::window(self.today)
    }

    fn sync_calendar(&mut self, id: &str) -> Result<Result<(), Fail>, End> {
        let cal = id.to_string();
        let found = self.with(move |s| {
            let c = s.data.account_cals.iter().find(|c| c.id == cal)?.clone();
            let waiting: Vec<String> = s.data.pending.iter().filter(|p| p.cal == cal).map(|p| p.href.clone()).collect();
            Some((c, waiting))
        })?;
        let Some((mut cal, waiting)) = found else { return Ok(Ok(())) };
        let mut items = match self.desk.load(id) {
            Some(v) => v,
            None => {
                // with the old token the events of before would never come
                let i = id.to_string();
                self.with(move |s| {
                    if let Some(c) = s.data.account_cals.iter_mut().find(|c| c.id == i) {
                        c.forget_sync();
                        s.save();
                    }
                })?;
                cal.forget_sync();
                Vec::new()
            }
        };
        let mut known: Vec<Known> = items.iter().map(|i| Known { href: i.href.clone(), etag: i.etag.clone(), has_raw: i.raw.is_some() }).collect();
        // a new event whose answer was lost comes back under our own href
        let have: HashSet<&str> = items.iter().map(|i| i.href.as_str()).collect();
        known.extend(waiting.into_iter().filter(|h| !have.contains(h.as_str())).map(|href| Known { href, ..Default::default() }));

        let (from, to) = self.window();
        let today = self.today.to_string();
        let mut ask = SyncIn { cal: &cal.href, ctag: &cal.ctag, sync_token: &cal.sync_token, known: &known, from, to, daily: cal.last_daily != today };
        let http = Allowed(self.http, self.desk);
        let mut out = caldav::sync(&http, &ask);
        if out.as_ref().is_err_and(|e| *e == DavError::TooBig) && !ask.daily {
            // too many changes for one answer: the window instead, once
            ask.daily = true;
            out = caldav::sync(&http, &ask);
        }
        let daily = ask.daily;
        // nothing was kept of it: it comes with the next one
        if !self.desk.allowed() {
            return Err(End::Quiet);
        }
        let out = match out {
            Ok(o) => o,
            Err(e) => return Ok(Err(Fail::Server(e))),
        };
        // nothing new, for the same day and zone: what the phone shows is
        // right, and only the token may be another
        if out.unchanged && !daily && cal.zone == self.zone && !self.touched.contains(id) {
            if (&out.ctag, &out.sync_token) != (&cal.ctag, &cal.sync_token) {
                self.with(move |s| {
                    if !same_state(s, &cal) {
                        return;
                    }
                    if let Some(c) = s.data.account_cals.iter_mut().find(|c| c.id == cal.id) {
                        (c.ctag, c.sync_token) = (out.ctag, out.sync_token);
                        s.save();
                    }
                })?;
            }
            return Ok(Ok(()));
        }
        calcache::apply(&mut items, &out);
        // erased or removed in the meantime: its data must not come back
        let start = cal.clone();
        if !self.with(move |s| same_state(s, &start))? {
            self.partial = true;
            return Ok(Ok(()));
        }
        // the file first: a new token with old texts would lose events
        if !self.desk.save(id, &items) {
            self.drop_leftover(id);
            return Ok(Err(Fail::Disk));
        }
        let events = expand(&items, (from, to), self.today);
        drop(items);
        // that can take a while: the Calendar went, its data stays away
        if !self.desk.allowed() {
            self.desk.forget(&[id.to_string()]);
            return Err(End::Quiet);
        }
        let zone = self.zone.to_string();
        let kept = self.with(move |s| {
            if !same_state(s, &cal) {
                return false;
            }
            s.set_account_events(&cal.id, &events);
            if let Some(c) = s.data.account_cals.iter_mut().find(|c| c.id == cal.id) {
                c.ctag = out.ctag;
                c.sync_token = out.sync_token;
                c.zone = zone;
                if daily && out.complete {
                    c.last_daily = today;
                }
            }
            s.save();
            true
        })?;
        if kept {
            self.desk.show();
        } else {
            self.partial = true;
            self.desk.forget(&[id.to_string()]);
        }
        Ok(Ok(()))
    }

    /// A calendar's events from its file, without the network
    fn redraw(&self, id: &str) {
        let Some(items) = self.desk.load(id) else { return };
        let events = expand(&items, self.window(), self.today);
        let id = id.to_string();
        self.desk.with(move |s| {
            s.set_account_events(&id, &events);
            s.save();
        });
        self.desk.show();
    }
}

/// Is the calendar still there, and where this sync found it? An erase
/// starts it again from nothing
fn same_state(s: &Store, was: &AccountCal) -> bool {
    s.data.account_cals.iter().any(|c| c.id == was.id && c.sync_token == was.sync_token && c.ctag == was.ctag && c.last_daily == was.last_daily)
}

/// A held delete whose copy waits nowhere (it should not happen): the
/// event comes back, rather than be lost or wait for good
fn undo_lost_moves(s: &mut Store) -> Vec<Next> {
    let copies: Vec<(String, String)> = s.data.pending.iter().filter_map(|p| p.moved.as_ref()).map(|m| (m.cal.clone(), m.href.clone())).collect();
    let mut back = Vec::new();
    for (cal, href) in copies {
        if s.data.pending.iter().any(|p| p.cal == cal && p.href == href && !is_delete(p)) {
            continue;
        }
        back.extend(move_back(s, &cal, &href));
    }
    back
}

/// A second list without a calendar says it is gone only this many seconds
/// after the first: a fault of the server can last a while
const MISSING: i64 = 300;

/// What waits for calendars the server no longer lists. At first it is held
/// (`AccountCal::missing_since`): one list can be wrong. When a later one
/// says the same, the events stay, as the phone's own, or go back to where
/// they were moved from. `at`: now
fn keep_waiting(s: &mut Store, account: &str, list: &[RemoteCal], at: i64) -> Vec<Next> {
    if list.is_empty() {
        return Vec::new();
    }
    let mut gone: Vec<String> = Vec::new();
    for c in s.data.account_cals.iter_mut().filter(|c| c.account == account && !list.iter().any(|r| r.href == c.href)) {
        if !s.data.pending.iter().any(|p| p.cal == c.id) || (c.missing_since != 0 && at - c.missing_since >= MISSING) {
            c.missing_since = 0;
            gone.push(c.id.clone());
        } else if c.missing_since == 0 || at < c.missing_since {
            // never 0: that is "there"
            c.missing_since = at.max(1);
        }
    }
    let left = |s: &Store, p: &Pending| say(trf("“%1” could not be removed from %2: that calendar is no longer on the server.", &[&p.title, &cal_name(s, &p.cal)]));
    let mut out = Vec::new();
    // moved out of one: the copy is all there is now
    let (olds, rest): (Vec<Pending>, _) = std::mem::take(&mut s.data.pending).into_iter().partition(|p| p.moved.is_some() && gone.contains(&p.cal));
    s.data.pending = rest;
    // a copy that is given up as well has words of its own
    out.extend(olds.iter().filter(|p| p.moved.as_ref().is_some_and(|m| !gone.contains(&m.cal))).map(|p| left(s, p)));
    let items: Vec<Pending> = s.data.pending.iter().filter(|p| gone.contains(&p.cal)).cloned().collect();
    for p in &items {
        if p.is_new {
            out.push(refused(s, p));
        } else if s.pending_done(p.seq) {
            out.push(if is_delete(p) {
                left(s, p)
            } else {
                to_phone(s, p);
                say(trf("The calendar of “%1” is no longer on the server. The event is kept on this phone.", &[&p.title]))
            });
        }
    }
    out
}

/// The server as typed, as a full address: https:// when none is given, no
/// name or password in it
pub fn server_url(typed: &str) -> String {
    let t = typed.trim();
    let full = if t.contains("://") { t.to_string() } else { format!("https://{t}") };
    match url::Url::parse(&full) {
        Ok(mut u) => {
            let _ = u.set_username("");
            let _ = u.set_password(None);
            u.to_string()
        }
        Err(_) => full,
    }
}

// ---- changes made on the phone ----

/// What the user did in the event sheet
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// Only what was touched. `remind`: minutes. `cal`: the calendar
    /// chosen, empty for the phone's own
    Save { time: Option<String>, title: Option<String>, remind: Option<i32>, cal: Option<String> },
    Delete,
}

impl Change {
    /// What the sheet says now against the event as it was opened. None:
    /// nothing was touched
    pub fn touched(was: &Event, time: &str, title: &str, remind: Option<i32>, cal: &str) -> Option<Change> {
        let differs = |now: &str, before: &str| (now != before).then(|| now.to_string());
        let ch = Change::Save {
            // an all-day event has no time: the sheet shows 00:00
            time: if was.all_day { None } else { differs(time, &was.time) },
            title: differs(title.trim(), was.title.trim()),
            remind: remind.filter(|r| *r != was.remind),
            cal: differs(cal, &was.cal),
        };
        (ch != Change::Save { time: None, title: None, remind: None, cal: None }).then_some(ch)
    }
}

/// The event the sheet was opened on, as it is now
#[derive(Debug, Clone, PartialEq)]
pub enum Found {
    Event(Box<Event>),
    /// The server changed the same thing: it wins
    Conflict,
    Gone,
}

/// Finds it by what the server knows it by, or by its id when the phone
/// gave it another place since. Both have to agree with what the user saw
/// as far as `ch` goes: a field the server changed as well is the server's,
/// and only the event that was seen is deleted
pub fn find(s: &Store, was: &Event, ch: &Change) -> Found {
    let same = |e: &&Event| !was.cal.is_empty() && e.cal == was.cal && e.href == was.href && e.uid == was.uid;
    let events = &s.data.events;
    let now = events.iter().find(|e| same(e) && e.id == was.id).or_else(|| events.iter().find(same)).or_else(|| events.iter().find(|e| e.id == was.id));
    let Some(now) = now else { return Found::Gone };
    let both = |mine: &Option<String>, before: &str, now: &str| mine.as_ref().is_some_and(|m| now != before && now != m);
    let conflict = match ch {
        Change::Save { time, title, remind, .. } => both(time, &was.time, &now.time) || both(title, &was.title, &now.title) || remind.is_some_and(|r| now.remind != was.remind && now.remind != r),
        Change::Delete => (&was.date, &was.time, &was.end, was.all_day, &was.title, &was.place) != (&now.date, &now.time, &now.end, now.all_day, &now.title, &now.place),
    };
    if conflict { Found::Conflict } else { Found::Event(Box::new(now.clone())) }
}

/// `prepare`'s answer
#[derive(Debug, Clone, PartialEq)]
pub enum Prepared {
    Ready(Box<Ready>),
    /// The phone's file is ahead of the list: again in a moment
    Stale,
    Refused,
}

/// A change worked out in the background, for `commit`
#[derive(Debug, Clone, PartialEq)]
pub struct Ready {
    /// The event as it becomes. None: deleted
    event: Option<Event>,
    /// The text to send to `event.cal`
    body: String,
    /// The version of the old resource it was made on
    etag: String,
    base: String,
}

/// The change waiting for an event: which one, its text and etag
pub type Waiting = Option<(i64, String, String)>;

pub fn waiting(s: &Store, e: &Event) -> Waiting {
    s.data.pending.iter().find(|p| !e.cal.is_empty() && p.cal == e.cal && p.href == e.href).map(|p| (p.seq, p.body.clone(), p.etag_seen.clone()))
}

fn hm(t: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(t, "%H:%M").ok()
}

/// `minutes` after `t`, on the same day: an event into the next one could
/// no longer be changed on the phone
fn later(t: NaiveTime, minutes: i64) -> String {
    match t.overflowing_add_signed(Duration::minutes(minutes)) {
        (e, 0) => e.format("%H:%M").to_string(),
        _ => "23:59".into(),
    }
}

/// The end moves with the start: the event stays as long as it was
fn moved_end(start: &str, end: &str, new_start: &str) -> String {
    match (hm(start), hm(end), hm(new_start)) {
        (Some(a), Some(b), Some(n)) if b > a => later(n, (b - a).num_minutes()),
        _ => end.to_string(),
    }
}

fn to_ics(e: &Event, alarm: i32) -> IcsEvent {
    IcsEvent { uid: e.uid.clone(), date: e.date.clone(), time: e.time.clone(), end: e.end.clone(), all_day: e.all_day, title: e.title.clone(), place: e.place.clone(), alarm: Some(alarm), ..Default::default() }
}

fn new_href(cal: &AccountCal, uid: &str) -> String {
    format!("{}/{uid}.ics", cal.href.trim_end_matches('/'))
}

/// Works out a change to `e`. `base`: the text the phone has for it (etag,
/// raw), from the queue or the calendar's file; not needed for the phone's
/// own events. `to`: the calendar chosen, when it is an account's. Refused:
/// it cannot be done, change nothing. `queued`: `base` is a waiting change
pub fn prepare(e: &Event, base: Option<&(String, String)>, ch: &Change, to: Option<&AccountCal>, zone: &str, stamp: &str, queued: bool) -> Prepared {
    // the file is written before the list: what the user sees is not yet
    // what the file says
    if let Some((_, raw)) = base.filter(|_| !queued && !e.cal.is_empty()) {
        let shown = single(raw, &e.uid).is_some_and(|i| {
            let remind = if i.all_day { 0 } else { i.alarm.unwrap_or(0) };
            (&i.date, &i.time, &i.end, i.all_day, &i.title, &i.place, remind) == (&e.date, &e.time, &e.end, e.all_day, &e.title, &e.place, e.remind)
        });
        if !shown {
            return Prepared::Stale;
        }
    }
    match work_out(e, base, ch, to, zone, stamp) {
        Some(r) => Prepared::Ready(Box::new(r)),
        None => Prepared::Refused,
    }
}

fn work_out(e: &Event, base: Option<&(String, String)>, ch: &Change, to: Option<&AccountCal>, zone: &str, stamp: &str) -> Option<Ready> {
    let ours = e.cal.is_empty();
    let etag = base.map(|b| b.0.clone()).unwrap_or_default();
    let version = base.map(|b| ident(&b.1, &e.uid)).unwrap_or_default();
    if !ours && base.is_none() {
        return None;
    }
    let Change::Save { time, title, remind, cal } = ch else {
        return Some(Ready { event: None, body: String::new(), etag, base: version });
    };
    let time = time.as_ref().unwrap_or(&e.time);
    let title = title.as_ref().unwrap_or(&e.title);
    let cal = cal.as_ref().unwrap_or(&e.cal);
    let mut n = Event { title: title.clone(), remind: remind.unwrap_or(e.remind), reminded: false, ..e.clone() };
    // an all-day event stays one: the sheet has no switch for it
    if !e.all_day {
        n.time = time.clone();
        n.end = moved_end(&e.time, &e.end, time);
    }
    let mut body = String::new();
    if !ours {
        body = ics::patch_event(&base?.1, &to_ics(&n, remind.unwrap_or(ics::KEEP_ALARM)), zone)?;
    }
    if *cal != e.cal {
        n.href.clear();
        n.cal = cal.clone();
        if !cal.is_empty() {
            let to = to.filter(|c| c.id == *cal)?;
            n.uid = ics::new_uid();
            if ours && n.end.is_empty() {
                n.end = hm(&n.time).map(|t| later(t, 60)).unwrap_or_default();
            }
            n.href = new_href(to, &n.uid);
            body = if ours { ics::write_event(&to_ics(&n, n.remind), zone, stamp) } else { ics::set_uid(&body, &e.uid, &n.uid) };
        }
    }
    Some(Ready { event: Some(n), body, etag, base: version })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Applied {
    Done,
    /// The event or its waiting change is not what `prepare` saw: again
    Stale,
    /// Not possible (any more). Nothing changed
    Refused,
}

/// Puts a prepared change into the list and the queue. `was` and `wait`:
/// the event and its waiting change as `prepare` saw them
pub fn commit(s: &mut Store, was: &Event, wait: &Waiting, r: Ready) -> Applied {
    let Some(at) = s.data.events.iter().position(|e| e.id == was.id) else { return Applied::Stale };
    let now = &s.data.events[at];
    if s.event_readonly(now) {
        return Applied::Refused;
    }
    if (Event { reminded: was.reminded, ..now.clone() }) != *was || waiting(s, was) != *wait {
        return Applied::Stale;
    }
    let to = r.event.as_ref().map(|e| e.cal.clone()).unwrap_or_default();
    let stays = r.event.is_some() && to == was.cal;
    if !to.is_empty() && !s.data.account_cals.iter().any(|c| c.id == to && c.writable) {
        return Applied::Refused;
    }
    let before = s.data.events[at].clone();
    // what waited for the old one, if the move has to be undone
    let change = s.data.pending.iter().find(|p| !was.cal.is_empty() && p.cal == was.cal && p.href == was.href && !is_delete(p)).cloned();
    let copy = r.event.as_ref().filter(|e| !e.cal.is_empty()).map(|e| (e.cal.clone(), e.href.clone()));
    if let Some(e) = r.event.as_ref().filter(|e| !e.cal.is_empty()) {
        // the new one before the old one goes
        let own = was.cal.is_empty() || change.as_ref().is_some_and(|c| c.own && c.is_new);
        let p = Pending { own, cal: to, href: e.href.clone(), op: "put".into(), uid: e.uid.clone(), etag_seen: if stays { r.etag.clone() } else { String::new() }, body: r.body, title: e.title.clone(), is_new: !stays, base: if stays { r.base.clone() } else { String::new() }, ..Default::default() };
        if !s.queue(p) {
            return Applied::Refused;
        }
    }
    if !stays && !was.cal.is_empty() {
        // what was held back for this one: for the next copy then, or for
        // none when it is deleted or the phone's own now
        match &copy {
            Some((cal, href)) => s.follow_move(&was.cal, &was.href, cal, href),
            None => {
                s.release_move(&was.cal, &was.href);
            }
        }
        let moved = copy.map(|(cal, href)| Box::new(Move { cal, href, event: before, change }));
        let p = Pending { cal: was.cal.clone(), href: was.href.clone(), op: DELETE.into(), uid: was.uid.clone(), etag_seen: r.etag, title: was.title.clone(), base: r.base, moved, ..Default::default() };
        // cannot fail: the event is not read only, so its calendar is there
        if !s.queue(p) {
            return Applied::Refused;
        }
    }
    match r.event {
        Some(e) => s.data.events[at] = e,
        None => {
            s.data.events.remove(at);
        }
    }
    Applied::Done
}

/// A new event in an account's calendar. False, and nothing added, when
/// the calendar is not there or cannot be written
pub fn add_event(s: &mut Store, cal: &str, date: &str, time: &str, title: &str, remind: i32, zone: &str, stamp: &str) -> bool {
    let Some(c) = s.data.account_cals.iter().find(|c| c.id == cal && c.writable).cloned() else { return false };
    let uid = ics::new_uid();
    let e = Event { cal: c.id.clone(), href: new_href(&c, &uid), uid, remind, end: hm(time).map(|t| later(t, 60)).unwrap_or_default(), ..Event::new(date, time, title) };
    let body = ics::write_event(&to_ics(&e, remind), zone, stamp);
    if !s.queue(Pending { cal: c.id, href: e.href.clone(), op: "put".into(), uid: e.uid.clone(), body, title: title.into(), is_new: true, ..Default::default() }) {
        return false;
    }
    let id = s.add_event_full(date, time, title, remind);
    if let Some(x) = s.data.events.iter_mut().find(|x| x.id == id) {
        *x = Event { id, ..e };
    }
    true
}

#[cfg(test)]
mod tests;
