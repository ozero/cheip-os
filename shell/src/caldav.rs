//! CalDAV on top of `dav`: find an account's calendars, and learn what
//! changed in one calendar since the last sync. Network in, plain data
//! out: nothing here touches the store, the screen or the permissions.
//!
//! Hrefs given out are absolute URLs. An href the caller already knows
//! comes back exactly as the caller wrote it, however the server spells it.

use crate::dav::{join, parse_multi, request, DavError, Entry, Http, Multi};
use chrono::{Duration, NaiveDate};
use std::collections::{BTreeMap, HashMap, HashSet};

/// A calendar on the server
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RemoteCal {
    pub href: String,
    pub name: String,
    /// `#RRGGBB`, or empty
    pub color: String,
    pub ctag: String,
    pub sync_token: String,
    pub writable: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Found {
    pub principal: String,
    pub home: String,
    pub calendars: Vec<RemoteCal>,
}

/// A resource the phone has seen
#[derive(Debug, Clone, Default)]
pub struct Known {
    pub href: String,
    pub etag: String,
    /// its text is kept on the phone (it touches the window)
    pub has_raw: bool,
}

pub struct SyncIn<'a> {
    /// the calendar's absolute URL
    pub cal: &'a str,
    pub ctag: &'a str,
    pub sync_token: &'a str,
    pub known: &'a [Known],
    /// the window of dates, both included
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// ask for the whole window even when a token is stored: events move
    /// into the window without changing on the server
    pub daily: bool,
}

/// What to change on the phone. A resource that is in none of the lists
/// stays as it is
#[derive(Debug, Clone, Default)]
pub struct SyncOut {
    /// (href, etag, raw)
    pub fetched: Vec<(String, String, String)>,
    /// (href, etag) outside the window: keep no text for these
    pub index: Vec<(String, String)>,
    /// Gone from the server, OR no longer in the window: do not tell the
    /// user these were deleted, and do not drop queued edits for them
    pub removed: Vec<String>,
    /// To store for the next sync, always (also when `unchanged`). When
    /// not `complete`, `sync_token` is the old one (empty if there was
    /// none, or the server refused it) and `ctag` may be empty: the next
    /// sync then covers the same changes again
    pub ctag: String,
    pub sync_token: String,
    /// The server named no change at all. Not the same as nothing to fetch:
    /// the phone's file can be ahead of the list on the screen, when the
    /// shell stopped between the two
    pub unchanged: bool,
    /// False when the server left out a resource it was asked for, or its
    /// list of the window was cut short or in doubt. Only a complete
    /// daily pass counts as done
    pub complete: bool,
}

const PRINCIPAL: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:current-user-principal/></d:prop></d:propfind>"#;

const HOME: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><c:calendar-home-set/></d:prop></d:propfind>"#;

const CALENDARS: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:cs="http://calendarserver.org/ns/" xmlns:a="http://apple.com/ns/ical/"><d:prop><d:resourcetype/><d:displayname/><a:calendar-color/><cs:getctag/><d:sync-token/><c:supported-calendar-component-set/><d:current-user-privilege-set/></d:prop></d:propfind>"#;

const STATE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:" xmlns:cs="http://calendarserver.org/ns/"><d:prop><d:sync-token/><cs:getctag/></d:prop></d:propfind>"#;

/// {from} and {to}: `YYYYMMDD`
const WINDOW: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<c:calendar-query xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><d:getetag/></d:prop><c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VEVENT"><c:time-range start="{from}T000000Z" end="{to}T000000Z"/></c:comp-filter></c:comp-filter></c:filter></c:calendar-query>"#;

const DELTA: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:sync-collection xmlns:d="DAV:"><d:sync-token>{token}</d:sync-token><d:sync-level>1</d:sync-level><d:prop><d:getetag/></d:prop></d:sync-collection>"#;

const MULTIGET: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<c:calendar-multiget xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><d:getetag/><c:calendar-data/></d:prop>{hrefs}</c:calendar-multiget>"#;

/// Resources asked for in one multiget
const GROUP: usize = 50;
/// Parts of one truncated sync report read in one go
const MAX_PARTS: usize = 50;

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// A request that answers with a multistatus. Anything else (a sign-in
/// page, a reply cut short) is an error, never an empty list
fn ask(http: &dyn Http, method: &str, url: &str, depth: &str, body: &str) -> Result<(String, Multi), DavError> {
    let (at, r) = request(http, method, url, Some(depth), body, &[])?;
    let m = parse_multi(&r.body).map_err(|e| DavError::Net(format!("unreadable answer: {e}")))?;
    Ok((at, m))
}

// ---- discovery ----

/// The account's calendars, from the address the user typed (RFC 6764)
pub fn discover(http: &dyn Http, server: &str) -> Result<Found, DavError> {
    let mut places = vec![server.to_string(), join(server, "/.well-known/caldav")];
    if url::Url::parse(server.trim()).is_ok_and(|u| u.path() == "/") {
        places.push(join(server, "/remote.php/dav/"));
    }
    // why it failed, when that says more than "nothing here"
    let mut why = DavError::NotFound;
    for place in places {
        let (at, r) = match request(http, "PROPFIND", &place, Some("0"), PRINCIPAL, &[]) {
            Ok(x) => x,
            Err(e @ (DavError::Auth | DavError::Net(_))) => return Err(e),
            Err(e) => {
                if e == DavError::NeedsHttps || matches!(e, DavError::Status(429 | 500..)) {
                    why = e;
                }
                continue;
            }
        };
        // a plain web page answers too: not a DAV place, try the next
        let entries = parse_multi(&r.body).map(|m| m.entries).unwrap_or_default();
        let Some(p) = entries.iter().find(|e| !e.principal.is_empty()) else { continue };
        let principal = join(&at, &p.principal);
        let (at, m) = ask(http, "PROPFIND", &principal, "0", HOME)?;
        let home = m.entries.iter().find(|e| !e.home.is_empty()).map(|e| join(&at, &e.home)).ok_or(DavError::NotFound)?;
        let calendars = list(http, &home)?;
        if calendars.is_empty() {
            return Err(DavError::NotFound);
        }
        return Ok(Found { principal, home, calendars });
    }
    Err(why)
}

/// The calendars under `home` that hold events. All of them, or an error:
/// one that is not in the list is taken for gone
pub fn list(http: &dyn Http, home: &str) -> Result<Vec<RemoteCal>, DavError> {
    let (at, m) = ask(http, "PROPFIND", home, "1", CALENDARS)?;
    if m.entries.iter().any(|e| e.failed && !e.is_calendar) {
        return Err(DavError::Net("a part of the list is missing".into()));
    }
    let cals = m.entries.into_iter().filter(|e| e.is_calendar && e.has_vevent);
    Ok(cals
        .map(|e| RemoteCal { href: join(&at, &e.href), name: e.name, color: e.color, ctag: e.ctag, sync_token: e.sync_token, writable: e.writable })
        .collect())
}

// ---- one calendar ----

/// Does the resource show on any day from `from` to `to`?
pub fn in_window(raw: &str, from: NaiveDate, to: NaiveDate) -> bool {
    let (a, b) = (from.to_string(), to.to_string());
    crate::ics::parse(raw, from, to).events.iter().any(|e| e.date >= a && e.date <= b)
}

/// The path of a URL as sent on the wire, with its query
fn path(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(u) => u[url::Position::BeforePath..url::Position::AfterQuery].to_string(),
        Err(_) => url.to_string(),
    }
}

/// Resources by `Sync::key`: the href for the caller, and the etag
type Wanted = BTreeMap<String, (String, String)>;

struct Sync<'a> {
    http: &'a dyn Http,
    s: &'a SyncIn<'a>,
    known: HashMap<String, &'a Known>,
    /// the calendar's own key, without the last slash
    own: String,
}

impl<'a> Sync<'a> {
    fn new(http: &'a dyn Http, s: &'a SyncIn<'a>) -> Self {
        let mut c = Sync { http, s, known: HashMap::new(), own: String::new() };
        c.own = c.key(s.cal).trim_end_matches('/').to_string();
        c.known = s.known.iter().map(|k| (c.key(&k.href), k)).collect();
        c
    }

    /// One name for a resource however it is written: a path or a full
    /// URL, `@` or `%40`. A `%2F` stays apart from a real slash
    fn key(&self, href: &str) -> String {
        let p = path(&join(self.s.cal, href)).replace("%2F", "%252F").replace("%2f", "%252F");
        percent_encoding::percent_decode_str(&p).decode_utf8_lossy().into_owned()
    }

    /// (key, href for the caller), or None for the calendar itself and
    /// for collections inside it
    fn member(&self, href: &str) -> Option<(String, String)> {
        let key = self.key(href);
        if href.is_empty() || key.ends_with('/') || key == self.own {
            return None;
        }
        let href = self.known.get(&key).map(|k| k.href.clone()).unwrap_or_else(|| join(self.s.cal, href));
        Some((key, href))
    }

    /// The phone already has this very version
    fn have(&self, key: &str, etag: &str) -> bool {
        !etag.is_empty() && self.known.get(key).is_some_and(|k| k.has_raw && k.etag == etag)
    }

    fn report(&self, body: &str, depth: &str) -> Result<Multi, DavError> {
        Ok(ask(self.http, "REPORT", self.s.cal, depth, body)?.1)
    }

    /// The calendar's token and ctag now
    fn state(&self) -> Result<Entry, DavError> {
        let (_, m) = ask(self.http, "PROPFIND", self.s.cal, "0", STATE)?;
        Ok(m.entries.into_iter().next().unwrap_or_default())
    }

    /// Reads the wanted resources into `out`. False when the server left
    /// some without an answer: those are in no list. A group too big for
    /// one answer is asked for in halves; a resource too big by itself
    /// goes to `index`, so that it does not hold up the rest for good
    fn fetch(&self, want: &Wanted, out: &mut SyncOut) -> Result<bool, DavError> {
        let mut all = true;
        let want: Vec<_> = want.iter().collect();
        let mut groups: Vec<&[_]> = want.chunks(GROUP).rev().collect();
        while let Some(group) = groups.pop() {
            let hrefs: String = group.iter().map(|(_, (href, _))| format!("<d:href>{}</d:href>", escape(&path(href)))).collect();
            let mut left: HashMap<&str, &(String, String)> = group.iter().map(|(k, v)| (k.as_str(), *v)).collect();
            let m = match self.report(&MULTIGET.replace("{hrefs}", &hrefs), "1") {
                Err(DavError::TooBig) => {
                    if let [(_, one)] = group {
                        out.index.push((*one).clone());
                    } else {
                        let (a, b) = group.split_at(group.len() / 2);
                        groups.extend([b, a]);
                    }
                    continue;
                }
                r => r?,
            };
            for e in m.entries {
                let key = self.key(&e.href);
                let read = e.status == 200 && !e.data.trim().is_empty();
                if !read && !matches!(e.own_status, 404 | 410) {
                    continue;
                }
                let Some((href, listed)) = left.remove(key.as_str()) else { continue };
                let etag = if e.etag.is_empty() { listed.clone() } else { e.etag };
                if !read {
                    out.removed.push(href.clone());
                } else if in_window(&e.data, self.s.from, self.s.to) {
                    out.fetched.push((href.clone(), etag, e.data));
                } else {
                    out.index.push((href.clone(), etag));
                }
            }
            all &= left.is_empty();
        }
        Ok(all)
    }

    /// The changes since the stored token (RFC 6578). None: the token is
    /// no good, use the window
    fn delta(&self) -> Result<Option<SyncOut>, DavError> {
        let mut token = self.s.sync_token.to_string();
        // the last word on each resource; no etag: deleted
        let mut seen: BTreeMap<String, (String, Option<String>)> = BTreeMap::new();
        for _ in 0..MAX_PARTS {
            let m = match self.report(&DELTA.replace("{token}", &escape(&token)), "0") {
                Err(DavError::Status(400 | 403 | 409 | 410 | 412)) => return Ok(None),
                r => r?,
            };
            // 507: there is more, from the new token on
            let mut more = false;
            for e in m.entries {
                if e.status == 507 {
                    more = true;
                } else if let Some((key, href)) = self.member(&e.href) {
                    seen.insert(key, (href, (e.own_status != 404).then_some(e.etag)));
                }
            }
            let moved = !m.sync_token.is_empty() && m.sync_token != token;
            if moved {
                token = m.sync_token;
            }
            if !more {
                break;
            }
            if !moved {
                return Ok(None);
            }
        }
        // when the parts never end, the last token is a good place to go
        // on from at the next sync
        let mut out = SyncOut { ctag: self.s.ctag.to_string(), unchanged: seen.is_empty(), ..Default::default() };
        let (mut want, mut gone) = (Wanted::new(), Wanted::new());
        for (key, (href, etag)) in seen {
            match etag {
                None => {
                    gone.insert(key, (href, String::new()));
                }
                Some(etag) if !self.have(&key, &etag) => {
                    want.insert(key, (href, etag));
                }
                Some(_) => {}
            }
        }
        out.complete = self.fetch(&want, &mut out)?;
        // Nextcloud also says "deleted" of one that was put back under the
        // same address since: asked for once more by name. When it says
        // nothing of one, or does not take the question, what the report
        // said is true
        match self.fetch(&gone, &mut out) {
            // not now
            Err(e @ DavError::Status(408 | 423 | 425 | 429)) => return Err(e),
            Ok(_) | Err(DavError::NotFound | DavError::Status(400..=499)) => {}
            Err(e) => return Err(e),
        }
        let there: HashSet<&String> = out.fetched.iter().map(|x| &x.0).chain(out.index.iter().map(|x| &x.0)).collect();
        out.removed = gone.into_values().map(|x| x.0).filter(|h| !there.contains(h)).chain(std::mem::take(&mut out.removed)).collect();
        out.removed.sort();
        out.removed.dedup();
        out.sync_token = if out.complete { token } else { self.s.sync_token.to_string() };
        Ok(Some(out))
    }

    /// The whole window, compared with what the phone has. `now` was read
    /// before: a change made in the meantime comes again next time.
    /// `keep` is the token to go back to if something is missing
    fn window(&self, now: Entry, keep: &str) -> Result<SyncOut, DavError> {
        // a day more on each side: the server may see all-day events in
        // another time zone
        let day = |d: NaiveDate| d.format("%Y%m%d").to_string();
        let body = WINDOW.replace("{from}", &day(self.s.from - Duration::days(1))).replace("{to}", &day(self.s.to + Duration::days(2)));
        let mut whole = true;
        let mut here = HashSet::new();
        let mut want = Wanted::new();
        for e in self.report(&body, "1")?.entries {
            if e.status == 507 {
                whole = false;
            } else if let Some((key, href)) = self.member(&e.href) {
                if !self.have(&key, &e.etag) {
                    want.insert(key.clone(), (href, e.etag));
                }
                here.insert(key);
            }
        }
        let mut out = SyncOut::default();
        let mut gone: Vec<_> = self.known.iter().filter(|(key, k)| k.has_raw && !here.contains(*key)).collect();
        gone.sort_by_key(|(key, _)| *key);
        // not one event listed: do not take the server's word for it, ask
        // for each by name
        let doubt = whole && here.is_empty() && !gone.is_empty();
        if doubt {
            want.extend(gone.iter().map(|(key, k)| (key.to_string(), (k.href.clone(), k.etag.clone()))));
        } else if whole {
            out.removed.extend(gone.iter().map(|(_, k)| k.href.clone()));
        }
        let mut all = self.fetch(&want, &mut out)?;
        if doubt && !out.fetched.is_empty() {
            whole = false;
        } else if doubt && !all {
            // Nextcloud leaves the missing ones out of its answer: one of
            // each group is asked for by its own address
            let told: HashSet<&String> = out.removed.iter().chain(out.index.iter().map(|x| &x.0)).collect();
            let left: Vec<String> = gone.iter().map(|(_, k)| &k.href).filter(|h| !told.contains(h)).cloned().collect();
            all = true;
            for href in left.iter().step_by(GROUP) {
                all = all && missing(self.http, href)?;
            }
            if all {
                out.removed.extend(left);
            }
        }
        whole &= all;
        out.complete = whole;
        if whole {
            out.sync_token = now.sync_token;
            out.ctag = now.ctag;
        } else {
            // no ctag: the next sync must not take this one for complete
            out.sync_token = keep.to_string();
        }
        Ok(out)
    }

    fn run(&self) -> Result<SyncOut, DavError> {
        let s = self.s;
        if s.daily {
            return self.window(self.state()?, s.sync_token);
        }
        if !s.sync_token.is_empty() {
            return match self.delta()? {
                Some(out) => Ok(out),
                None => self.window(self.state()?, ""),
            };
        }
        let now = self.state()?;
        if !s.ctag.is_empty() && now.ctag == s.ctag {
            return Ok(SyncOut { ctag: now.ctag, sync_token: now.sync_token, unchanged: true, complete: true, ..Default::default() });
        }
        self.window(now, "")
    }
}

/// Does the server say that there is nothing at this address?
fn missing(http: &dyn Http, url: &str) -> Result<bool, DavError> {
    match request(http, "GET", url, None, "", &[]) {
        Err(DavError::NotFound | DavError::Status(410)) => Ok(true),
        Ok(_) | Err(DavError::TooBig) => Ok(false),
        Err(e) => Err(e),
    }
}

/// One resource as the server has it now: (etag, raw). None: it is not
/// there. An answer that says neither is an error; so is a calendar that
/// is itself gone (`NotFound`)
pub fn read(http: &dyn Http, cal: &str, href: &str) -> Result<Option<(String, String)>, DavError> {
    let url = join(cal, href);
    let body = MULTIGET.replace("{hrefs}", &format!("<d:href>{}</d:href>", escape(&path(&url))));
    let (_, m) = ask(http, "REPORT", cal, "1", &body)?;
    if let Some(e) = m.entries.iter().find(|e| e.status == 200 && !e.data.trim().is_empty()) {
        return Ok(Some((e.etag.clone(), e.data.clone())));
    }
    // Nextcloud leaves a missing one out of the answer
    if m.entries.iter().any(|e| matches!(e.own_status, 404 | 410)) || (m.entries.is_empty() && missing(http, &url)?) {
        return Ok(None);
    }
    Err(DavError::Net("no answer for the resource".into()))
}

/// What changed in one calendar. With a token only the changes are asked
/// for; without one (first sync, a token the server forgot, a server with
/// no tokens) and once a day, the events of the window
pub fn sync(http: &dyn Http, s: &SyncIn) -> Result<SyncOut, DavError> {
    Sync::new(http, s).run()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dav::Resp;
    use std::cell::{Cell, RefCell};

    const CAL: &str = "https://cloud.example.test/remote.php/dav/calendars/test/personal/";
    const DIR: &str = "/remote.php/dav/calendars/test/personal/";

    fn fixture(name: &str) -> String {
        let p = format!("{}/src/testdata/dav/{}", env!("CARGO_MANIFEST_DIR"), name);
        std::fs::read_to_string(&p).unwrap_or_else(|_| panic!("{p}"))
    }

    #[derive(Clone, Debug)]
    struct Call {
        method: String,
        url: String,
        depth: String,
        body: String,
    }

    /// As a body: the server sent more than we read
    const TOO_BIG: &str = "(too big)";

    type Answer = Result<(u16, String), String>;

    /// Answers through a function of the call, and records every call
    struct Fake<'a> {
        answer: Box<dyn Fn(&Call) -> Answer + 'a>,
        calls: RefCell<Vec<Call>>,
    }

    impl<'a> Fake<'a> {
        fn new(answer: impl Fn(&Call) -> Answer + 'a) -> Self {
            Fake { answer: Box::new(answer), calls: RefCell::new(Vec::new()) }
        }
        /// The kind of each call, in order
        fn kinds(&self) -> Vec<&'static str> {
            self.calls.borrow().iter().map(kind).collect()
        }
        fn body(&self, i: usize) -> String {
            self.calls.borrow()[i].body.clone()
        }
        fn urls(&self) -> Vec<String> {
            self.calls.borrow().iter().map(|c| c.url.clone()).collect()
        }
    }

    impl Http for Fake<'_> {
        fn send(&self, method: &str, url: &str, headers: &[(&str, &str)], body: &str) -> Result<Resp, String> {
            let depth = headers.iter().find(|(k, _)| *k == "Depth").map(|(_, v)| v.to_string()).unwrap_or_default();
            let c = Call { method: method.into(), url: url.into(), depth, body: body.into() };
            // no server would read it otherwise
            if method != "GET" {
                roxmltree::Document::parse(body).unwrap_or_else(|e| panic!("{e}: {body}"));
            }
            self.calls.borrow_mut().push(c.clone());
            let (status, body) = (self.answer)(&c)?;
            let too_big = body == TOO_BIG;
            Ok(Resp { status, body: if too_big { String::new() } else { body }, too_big, ..Default::default() })
        }
    }

    fn kind(c: &Call) -> &'static str {
        match c.method.as_str() {
            "PROPFIND" => "props",
            "GET" => "file",
            "REPORT" if c.body.contains("sync-collection") => "delta",
            "REPORT" if c.body.contains("calendar-multiget") => "multiget",
            "REPORT" if c.body.contains("calendar-query") => "query",
            _ => "?",
        }
    }

    fn multi(inner: &str) -> Answer {
        Ok((207, format!(r#"<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:cs="http://calendarserver.org/ns/">{inner}</d:multistatus>"#)))
    }
    fn tag(href: &str, etag: &str) -> String {
        format!("<d:response><d:href>{href}</d:href><d:propstat><d:prop><d:getetag>{etag}</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>")
    }
    fn bare(href: &str, status: u16) -> String {
        format!("<d:response><d:href>{href}</d:href><d:status>HTTP/1.1 {status} X</d:status></d:response>")
    }
    fn token(t: &str) -> String {
        format!("<d:sync-token>{t}</d:sync-token>")
    }
    fn props(tok: &str, ctag: &str) -> Answer {
        multi(&format!("<d:response><d:href>{DIR}</d:href><d:propstat><d:prop><d:sync-token>{tok}</d:sync-token><cs:getctag>{ctag}</cs:getctag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"))
    }
    fn vevent(day: &str) -> String {
        format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:x\r\nDTSTART;VALUE=DATE:{day}\r\nSUMMARY:X\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n")
    }
    fn data(href: &str, etag: &str, day: &str) -> String {
        format!("<d:response><d:href>{href}</d:href><d:propstat><d:prop><d:getetag>{etag}</d:getetag><c:calendar-data>{}</c:calendar-data></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>", vevent(day))
    }
    /// The hrefs a multiget asks for
    fn asked(c: &Call) -> Vec<String> {
        c.body.split("<d:href>").skip(1).map(|p| p.split("</d:href>").next().unwrap().to_string()).collect()
    }
    /// Every href asked for, on a day inside the window
    fn all_data(c: &Call) -> Answer {
        multi(&asked(c).iter().map(|h| data(h, "new", "20261215")).collect::<String>())
    }

    /// ...but b.ics, which is not there
    fn data_but_b(c: &Call) -> Answer {
        multi(&asked(c).iter().map(|h| if h.ends_with("/b.ics") { bare(h, 404) } else { data(h, "new", "20261215") }).collect::<String>())
    }

    fn url(name: &str) -> String {
        format!("{CAL}{name}")
    }
    fn known(name: &str, etag: &str, has_raw: bool) -> Known {
        Known { href: url(name), etag: etag.into(), has_raw }
    }
    fn day(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }
    fn input<'a>(ctag: &'a str, sync_token: &'a str, known: &'a [Known]) -> SyncIn<'a> {
        SyncIn { cal: CAL, ctag, sync_token, known, from: day("2026-09-27"), to: day("2028-01-30"), daily: false }
    }
    fn hrefs(o: &SyncOut) -> Vec<&str> {
        o.fetched.iter().map(|f| f.0.as_str()).collect()
    }

    // ---- discovery ----

    #[test]
    fn discover_nextcloud() {
        let f = Fake::new(|c| match c.url.as_str() {
            "https://cloud.example.test/remote.php/dav/" => Ok((207, fixture("nextcloud-principal.xml"))),
            u if u.ends_with("/principals/users/test/") => Ok((207, fixture("nextcloud-home.xml"))),
            u if u.ends_with("/calendars/test/") => Ok((207, fixture("nextcloud-calendars.xml"))),
            u => panic!("{u}"),
        });
        let r = discover(&f, "https://cloud.example.test/remote.php/dav/").unwrap();
        assert_eq!(f.kinds(), ["props"; 3]);
        assert_eq!(f.calls.borrow().iter().map(|c| c.depth.clone()).collect::<Vec<_>>(), ["0", "0", "1"]);
        assert_eq!(r.principal, "https://cloud.example.test/remote.php/dav/principals/users/test/");
        assert_eq!(r.home, "https://cloud.example.test/remote.php/dav/calendars/test/");
        assert_eq!(r.calendars.len(), 2);
        let p = &r.calendars[0];
        assert_eq!((p.href.as_str(), p.name.as_str(), p.color.as_str(), p.writable), (CAL, "Personal", "#00679e", true));
        assert_eq!(p.sync_token, "http://sabre.io/ns/sync/2");
        assert_eq!(p.ctag, "http://sabre.io/ns/sync/2");
        assert!(!r.calendars[1].writable);
    }

    #[test]
    fn discover_icloud_hops_host() {
        let f = Fake::new(|c| match c.url.as_str() {
            "https://caldav.icloud.com/" | "https://p42-caldav.icloud.com/1234567890/principal/" => Ok((207, fixture("icloud-principal.xml"))),
            "https://p42-caldav.icloud.com/1234567890/calendars/" => Ok((207, fixture("icloud-calendars.xml"))),
            u => panic!("{u}"),
        });
        let r = discover(&f, "https://caldav.icloud.com/").unwrap();
        assert_eq!(r.principal, "https://p42-caldav.icloud.com/1234567890/principal/");
        assert_eq!(r.calendars.len(), 1);
        assert_eq!(r.calendars[0].name, "Home");
        assert_eq!(r.calendars[0].href, "https://p42-caldav.icloud.com/1234567890/calendars/home/");
    }

    /// The Nextcloud answers, with the principal only at `at`
    fn nextcloud_at<'a>(at: &'a str, other: u16) -> Fake<'a> {
        Fake::new(move |c| match c.url.as_str() {
            u if u == at => Ok((207, fixture("nextcloud-principal.xml"))),
            u if u.ends_with("/principals/users/test/") => Ok((207, fixture("nextcloud-home.xml"))),
            u if u.ends_with("/calendars/test/") => Ok((207, fixture("nextcloud-calendars.xml"))),
            _ => Ok((other, "<html>hello</html>".into())),
        })
    }

    #[test]
    fn discover_falls_back_to_well_known() {
        // not found, not allowed, a web page: all mean "not here"
        for other in [404, 405, 200] {
            let f = nextcloud_at("https://cloud.example.test/.well-known/caldav", other);
            assert_eq!(discover(&f, "https://cloud.example.test/").unwrap().calendars.len(), 2);
            assert_eq!(f.urls()[1], "https://cloud.example.test/.well-known/caldav");
            assert_eq!(f.urls().len(), 4);
        }
    }

    #[test]
    fn discover_tries_the_nextcloud_path_on_a_bare_host() {
        let at = "https://cloud.example.test/remote.php/dav/";
        let f = nextcloud_at(at, 404);
        assert!(discover(&f, "https://cloud.example.test").is_ok());
        assert_eq!(f.urls()[2], at);
        let f = nextcloud_at(at, 404);
        assert_eq!(discover(&f, "https://cloud.example.test/dav/").unwrap_err(), DavError::NotFound);
        assert_eq!(f.urls().len(), 2);
    }

    #[test]
    fn discover_errors() {
        // a wrong password or no network stops at once
        let f = Fake::new(|_| Ok((401, String::new())));
        assert_eq!(discover(&f, "https://cloud.example.test/").unwrap_err(), DavError::Auth);
        assert_eq!(f.urls().len(), 1);
        let f = Fake::new(|_| Err("timed out".into()));
        assert!(matches!(discover(&f, "https://cloud.example.test/"), Err(DavError::Net(_))));
        assert_eq!(f.urls().len(), 1);
        for code in [429, 503] {
            let f = Fake::new(move |_| Ok((code, String::new())));
            assert_eq!(discover(&f, "https://cloud.example.test/").unwrap_err(), DavError::Status(code));
        }
        let f = Fake::new(|_| Ok((404, String::new())));
        assert_eq!(discover(&f, "http://cloud.example.test/").unwrap_err(), DavError::NeedsHttps);
        assert!(f.urls().is_empty());
        // an account with no calendars
        let f = Fake::new(|c| match c.depth.as_str() {
            "1" => multi(""),
            _ => Ok((207, fixture("icloud-principal.xml"))),
        });
        assert_eq!(discover(&f, "https://caldav.icloud.com/").unwrap_err(), DavError::NotFound);
    }

    // ---- the window path ----

    #[test]
    fn first_sync_uses_time_range() {
        let f = Fake::new(|c| match kind(c) {
            "props" => props("t1", "c1"),
            "query" => multi(&(tag(DIR, "x") + &tag(&format!("{DIR}a.ics"), "1") + &tag(&format!("{DIR}far.ics"), "1"))),
            "multiget" => multi(&(data(&format!("{DIR}a.ics"), "1", "20261215") + &data(&format!("{DIR}far.ics"), "1", "20300101"))),
            k => panic!("{k}"),
        });
        let o = sync(&f, &input("", "", &[])).unwrap();
        // the token is read before the query: a change in between comes
        // again with the next sync instead of being lost
        assert_eq!(f.kinds(), ["props", "query", "multiget"]);
        assert_eq!(f.calls.borrow()[0].depth, "0");
        assert_eq!(f.calls.borrow()[1].depth, "1");
        assert!(f.body(1).contains(r#"<c:comp-filter name="VCALENDAR"><c:comp-filter name="VEVENT">"#), "{}", f.body(1));
        // a day more on each side, for the time zones
        assert!(f.body(1).contains(r#"time-range start="20260926T000000Z" end="20280201T000000Z""#), "{}", f.body(1));
        assert!(f.calls.borrow().iter().all(|c| !c.body.contains("sync-collection")));
        assert_eq!(hrefs(&o), [url("a.ics")]);
        assert_eq!(o.index, [(url("far.ics"), "1".to_string())]);
        assert_eq!((o.sync_token.as_str(), o.ctag.as_str(), o.unchanged), ("t1", "c1", false));
    }

    #[test]
    fn window_compares_etags() {
        let k = [known("same.ics", "1", true), known("changed.ics", "1", true), known("noraw.ics", "1", false), known("gone.ics", "1", true), known("old.ics", "1", false)];
        let f = Fake::new(|c| match kind(c) {
            "props" => props("", "c2"),
            "query" => multi(&[("same", "1"), ("changed", "2"), ("noraw", "1"), ("new", "1")].map(|(n, e)| tag(&format!("{DIR}{n}.ics"), e)).concat()),
            _ => all_data(c),
        });
        let o = sync(&f, &input("c1", "", &k)).unwrap();
        assert_eq!(f.kinds(), ["props", "query", "multiget"]);
        assert_eq!(hrefs(&o), [url("changed.ics"), url("new.ics"), url("noraw.ics")]);
        // old.ics has no text here: it is only outside the window
        assert_eq!(o.removed, [url("gone.ics")]);
        assert_eq!((o.ctag.as_str(), o.sync_token.as_str()), ("c2", ""));
    }

    #[test]
    fn daily_pass_fetches_new_in_window() {
        let k = [known("a.ics", "1", false), known("b.ics", "1", true)];
        let f = Fake::new(|c| match kind(c) {
            "props" => props("t1", "c1"),
            "query" => multi(&(tag(&format!("{DIR}a.ics"), "1") + &tag(&format!("{DIR}b.ics"), "1"))),
            "multiget" => all_data(c),
            k => panic!("{k}"),
        });
        let o = sync(&f, &SyncIn { daily: true, ..input("c1", "t1", &k) }).unwrap();
        assert!(o.complete);
        assert_eq!(hrefs(&o), [url("a.ics")]);
        assert!(o.removed.is_empty() && o.index.is_empty());
        assert_eq!(o.sync_token, "t1");
    }

    #[test]
    fn ctag_unchanged_does_nothing() {
        let k = [known("a.ics", "1", true)];
        let f = Fake::new(|_| props("", "c1"));
        let o = sync(&f, &input("c1", "", &k)).unwrap();
        assert!(o.unchanged && o.complete && o.removed.is_empty());
        assert_eq!(o.ctag, "c1");
        assert_eq!(f.kinds(), ["props"]);
    }

    // ---- the token path ----

    #[test]
    fn delta_sync_fetches_changed_and_drops_deleted() {
        let k = [known("nc-1.ics", "\"old\"", true), known("nc-2.ics", "\"2\"", true), known("nc-3.ics", "\"3\"", true)];
        let f = Fake::new(|c| match kind(c) {
            "delta" => Ok((207, fixture("nextcloud-sync-delta.xml"))),
            "multiget" => Ok((207, fixture("nextcloud-multiget.xml"))),
            k => panic!("{k}"),
        });
        let o = sync(&f, &input("", "http://sabre.io/ns/sync/4?a&b", &k)).unwrap();
        assert_eq!(f.kinds(), ["delta", "multiget", "multiget"], "what was deleted is asked for once more");
        assert!(f.body(0).contains("<d:sync-token>http://sabre.io/ns/sync/4?a&amp;b</d:sync-token>"));
        assert_eq!(asked(&f.calls.borrow()[1]), [format!("{DIR}nc-1.ics")]);
        assert_eq!(hrefs(&o), [url("nc-1.ics")]);
        assert_eq!(o.fetched[0].1, "\"0ccd2fe5eb43fdfccfb715a39f132d79\"");
        assert!(o.fetched[0].2.contains("SUMMARY:Standup (moved)"));
        assert_eq!(o.removed, [url("nc-2.ics")]);
        assert_eq!(o.sync_token, "http://sabre.io/ns/sync/6");
    }

    #[test]
    fn empty_delta_is_unchanged() {
        let k = [known("a.ics", "1", true)];
        let f = Fake::new(|_| multi(&token("t2")));
        let o = sync(&f, &input("", "t1", &k)).unwrap();
        assert!(o.unchanged && o.removed.is_empty());
        assert_eq!(o.sync_token, "t2");
        assert_eq!(f.kinds(), ["delta"]);
    }

    #[test]
    fn bad_token_falls_back_to_full() {
        for code in [400, 403, 409, 410, 412] {
            let f = Fake::new(|c| match kind(c) {
                "delta" => Ok((code, String::new())),
                "props" => props("t9", "c9"),
                "query" => multi(&tag(&format!("{DIR}a.ics"), "1")),
                _ => all_data(c),
            });
            let o = sync(&f, &input("", "t1", &[])).unwrap();
            assert_eq!(f.kinds(), ["delta", "props", "query", "multiget"], "{code}");
            assert!(f.body(2).contains("time-range"));
            assert_eq!(o.sync_token, "t9");
        }
    }

    #[test]
    fn other_errors_are_returned() {
        for (code, want) in [(401, DavError::Auth), (500, DavError::Status(500)), (503, DavError::Status(503)), (507, DavError::Full), (404, DavError::NotFound)] {
            let f = Fake::new(|_| Ok((code, String::new())));
            assert_eq!(sync(&f, &input("", "t1", &[])).unwrap_err(), want);
            assert_eq!(f.kinds(), ["delta"]);
        }
        let f = Fake::new(|_| Err("timed out".into()));
        assert_eq!(sync(&f, &input("", "t1", &[])).unwrap_err(), DavError::Net("timed out".into()));
        assert_eq!(f.kinds(), ["delta"]);
    }

    #[test]
    fn multiget_in_groups_of_50() {
        let f = Fake::new(|c| match kind(c) {
            "delta" => multi(&((0..120).map(|i| tag(&format!("{DIR}e{i}.ics"), "1")).collect::<String>() + &token("t2"))),
            _ => all_data(c),
        });
        let o = sync(&f, &input("", "t1", &[])).unwrap();
        assert_eq!(f.kinds(), ["delta", "multiget", "multiget", "multiget"]);
        assert_eq!(f.calls.borrow()[1..].iter().map(|c| asked(c).len()).collect::<Vec<_>>(), [50, 50, 20]);
        assert_eq!(o.fetched.len(), 120);
    }

    #[test]
    fn truncated_delta_continues() {
        let k = [known("a.ics", "0", true), known("b.ics", "0", true)];
        let f = Fake::new(|c| match kind(c) {
            "delta" if c.body.contains(">t1<") => multi(&(tag(&format!("{DIR}a.ics"), "1") + &tag(&format!("{DIR}b.ics"), "1") + &bare(DIR, 507) + &token("t2"))),
            // b.ics is deleted in the second part
            "delta" if c.body.contains(">t2<") => multi(&(tag(&format!("{DIR}c.ics"), "1") + &bare(&format!("{DIR}b.ics"), 404) + &token("t3"))),
            "multiget" => data_but_b(c),
            k => panic!("{k}"),
        });
        let o = sync(&f, &input("", "t1", &k)).unwrap();
        assert_eq!(f.kinds(), ["delta", "delta", "multiget", "multiget"]);
        assert_eq!(hrefs(&o), [url("a.ics"), url("c.ics")]);
        assert_eq!(o.removed, [url("b.ics")]);
        assert_eq!(o.sync_token, "t3");
    }

    #[test]
    fn truncated_delta_has_an_end() {
        // always more: stop after a while, and go on from there next time
        let n = std::cell::Cell::new(0);
        let f = Fake::new(|_| {
            n.set(n.get() + 1);
            multi(&(bare(DIR, 507) + &token(&format!("n{}", n.get()))))
        });
        let o = sync(&f, &input("", "t1", &[])).unwrap();
        assert_eq!(f.kinds().len(), MAX_PARTS);
        assert_eq!(o.sync_token, format!("n{MAX_PARTS}"));
        // truncated without a new token: the window instead
        let f = Fake::new(|c| match kind(c) {
            "delta" => multi(&(bare(DIR, 507) + &token("t1"))),
            "props" => props("t5", ""),
            _ => multi(""),
        });
        let o = sync(&f, &input("", "t1", &[])).unwrap();
        assert_eq!(f.kinds(), ["delta", "props", "query"]);
        assert_eq!(o.sync_token, "t5");
    }

    // ---- nothing lost, nothing dropped by mistake ----

    #[test]
    fn failed_window_query_removes_nothing() {
        let k = [known("a.ics", "1", true), known("b.ics", "1", true)];
        let cut = multi(&tag(&format!("{DIR}a.ics"), "1")).unwrap().1.replace("</d:multistatus>", "");
        for body in [String::new(), "<html>sign in</html>".into(), cut] {
            let f = Fake::new(|c| if kind(c) == "props" { props("t2", "c2") } else { Ok((207, body.clone())) });
            assert!(matches!(sync(&f, &input("c1", "", &k)), Err(DavError::Net(_))), "{body}");
        }
    }

    #[test]
    fn empty_window_is_checked_before_removing() {
        // no event listed: each known one is asked for, and only a 404 drops it
        let k = [known("a.ics", "1", true), known("b.ics", "1", true)];
        let f = Fake::new(|c| match kind(c) {
            "props" => props("t2", "c2"),
            "query" => multi(""),
            _ => multi(&asked(c).iter().map(|h| bare(h, 404)).collect::<String>()),
        });
        let o = sync(&f, &input("c1", "", &k)).unwrap();
        assert_eq!(f.kinds(), ["props", "query", "multiget"]);
        assert_eq!(o.removed, [url("a.ics"), url("b.ics")]);
        assert!(o.complete);
        assert_eq!(o.sync_token, "t2");
        // they are all there: the list was wrong, so ask it again next time
        let f = Fake::new(|c| match kind(c) {
            "props" => props("t2", "c2"),
            "query" => multi(""),
            _ => all_data(c),
        });
        let o = sync(&f, &input("c1", "", &k)).unwrap();
        assert!(o.removed.is_empty() && !o.complete);
        assert_eq!((o.sync_token.as_str(), o.ctag.as_str()), ("", ""));
    }

    #[test]
    fn a_missing_one_is_left_out_of_nextclouds_answer() {
        // one: it is asked for by its own address, and only a 404 is a no
        let one = |status| Fake::new(move |c| Ok(if kind(c) == "file" { (status, String::new()) } else { (207, fixture("nextcloud-multiget-missing.xml")) }));
        let f = one(404);
        assert_eq!(read(&f, CAL, &url("a.ics")), Ok(None));
        assert_eq!(f.urls(), [CAL.to_string(), url("a.ics")]);
        assert!(matches!(read(&one(200), CAL, &url("a.ics")), Err(DavError::Net(_))));
        assert_eq!(read(&one(503), CAL, &url("a.ics")), Err(DavError::Status(503)));

        // the whole window: one of each group is asked for
        let k: Vec<Known> = (0..60).map(|i| known(&format!("{i:02}.ics"), "1", true)).collect();
        let all = |status| {
            Fake::new(move |c| match kind(c) {
                "props" => props("t2", "c2"),
                "query" => multi(""),
                "file" => Ok((status, String::new())),
                _ => Ok((207, fixture("nextcloud-multiget-missing.xml"))),
            })
        };
        let f = all(404);
        let o = sync(&f, &input("c1", "", &k)).unwrap();
        assert_eq!(f.kinds(), ["props", "query", "multiget", "multiget", "file", "file"]);
        assert_eq!((o.removed.len(), o.complete, o.sync_token.as_str()), (60, true, "t2"));
        // it is there: the list was wrong
        let o = sync(&all(200), &input("c1", "", &k)).unwrap();
        assert_eq!((o.removed.len(), o.complete, o.sync_token.as_str()), (0, false, ""));
    }

    #[test]
    fn deleted_and_put_back_on_nextcloud() {
        // deleted and put back under the same address since the last sync:
        // the report says 404 for it, but it is there
        let k = [known("u.ics", "1", true)];
        let there = Cell::new(true);
        let f = Fake::new(|c| match kind(c) {
            "delta" => Ok((207, fixture("nextcloud-sync-delta-back.xml"))),
            _ if there.get() => multi(&data(&format!("{DIR}u.ics"), "2", "20261215")),
            _ => Ok((207, fixture("nextcloud-multiget-missing.xml"))),
        });
        let o = sync(&f, &input("", "t1", &k)).unwrap();
        assert_eq!((hrefs(&o), &o.removed), (vec![url("u.ics").as_str()], &vec![url("u-deleted.ics")]));
        assert!(o.complete && o.sync_token.ends_with("/9"));
        // gone for good: left out of the second answer as well
        there.set(false);
        let o = sync(&f, &input("", "t1", &k)).unwrap();
        assert_eq!((o.fetched.len(), o.removed.len(), o.complete), (0, 2, true));
        assert_eq!(f.kinds(), ["delta", "multiget"].repeat(2));
    }

    #[test]
    fn no_second_look_at_what_is_gone() {
        // it does not answer for missing ones: what the report said is true
        let k = [known("u.ics", "1", true)];
        for (status, ok) in [(400, true), (403, true), (404, true), (410, true), (401, false), (408, false), (429, false), (500, false), (503, false), (507, false)] {
            let f = Fake::new(|c| match kind(c) {
                "delta" => Ok((207, fixture("nextcloud-sync-delta-back.xml"))),
                _ => Ok((status, String::new())),
            });
            let o = sync(&f, &input("", "t1", &k));
            assert_eq!(o.is_ok(), ok, "{status}");
            if let Ok(o) = o {
                assert_eq!((o.fetched.len(), o.removed.len(), o.complete), (0, 2, true), "{status}");
            }
        }
        let f = Fake::new(|c| if kind(c) == "delta" { Ok((207, fixture("nextcloud-sync-delta-back.xml"))) } else { Err("Network Error".into()) });
        assert!(sync(&f, &input("", "t1", &k)).is_err());
    }

    #[test]
    fn a_list_with_a_hole_in_it() {
        let cal = |n: &str| format!("<d:response><d:href>{DIR}{n}/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/><c:calendar/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>");
        let half = |status: &str| format!("<d:response><d:href>{DIR}b/</d:href><d:propstat><d:prop><d:displayname>b</d:displayname></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat><d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 {status}</d:status></d:propstat></d:response>");
        for (more, whole) in [
            (String::new(), true),
            (bare(&format!("{DIR}b/"), 404), true),
            (bare(&format!("{DIR}b/"), 403), true),
            (half("404 Not Found"), true),
            (bare(DIR, 507), false),
            (bare(&format!("{DIR}b/"), 500), false),
            (bare(&format!("{DIR}b/"), 503), false),
            (half("500 Internal Server Error"), false),
        ] {
            let f = Fake::new(|_| multi(&(cal("a") + &more)));
            let l = list(&f, CAL);
            assert_eq!(l.as_ref().map(|l| l.len()).ok(), whole.then_some(1), "{more}");
        }
    }

    #[test]
    fn delta_from_radicale() {
        const RAD: &str = "https://rad.example.test/test/personal/";
        let k = ["a.ics", "b.ics"].map(|n| Known { href: format!("{RAD}{n}"), etag: "1".into(), has_raw: true });
        let f = Fake::new(|c| if kind(c) == "delta" { Ok((207, fixture("radicale-sync-delta.xml"))) } else { data_but_b(c) });
        let o = sync(&f, &SyncIn { cal: RAD, ..input("", "t1", &k) }).unwrap();
        assert_eq!((hrefs(&o), &o.removed), (vec![k[0].href.as_str()], &vec![k[1].href.clone()]));
        assert!(o.complete && o.sync_token.ends_with("127a"));
    }

    #[test]
    fn truncated_window_removes_nothing_and_keeps_the_token() {
        let k = [known("a.ics", "1", true), known("b.ics", "1", true)];
        let f = Fake::new(|c| match kind(c) {
            "props" => props("t2", "c2"),
            "query" => multi(&(tag(&format!("{DIR}a.ics"), "1") + &bare(DIR, 507))),
            k => panic!("{k}"),
        });
        let o = sync(&f, &SyncIn { daily: true, ..input("c1", "t1", &k) }).unwrap();
        assert!(o.removed.is_empty() && o.fetched.is_empty() && !o.complete);
        assert_eq!((o.sync_token.as_str(), o.ctag.as_str()), ("t1", ""));
    }

    #[test]
    fn missing_from_multiget_is_asked_again() {
        // b.ics is left out, c.ics fails, d.ics is gone by now, e.ics has no text
        let k = [known("b.ics", "0", true), known("c.ics", "0", true)];
        let answer = |c: &Call| match kind(c) {
            "delta" => multi(&(["a", "b", "c", "d", "e"].map(|n| tag(&format!("{DIR}{n}.ics"), "1")).concat() + &token("t2"))),
            "multiget" => multi(&(data(&format!("{DIR}a.ics"), "1", "20261215") + &bare(&format!("{DIR}c.ics"), 500) + &bare(&format!("{DIR}d.ics"), 404) + &tag(&format!("{DIR}e.ics"), "1"))),
            k => panic!("{k}"),
        };
        let f = Fake::new(answer);
        let o = sync(&f, &input("", "t1", &k)).unwrap();
        assert_eq!(hrefs(&o), [url("a.ics")]);
        assert!(o.index.is_empty());
        assert_eq!(o.removed, [url("d.ics")]);
        // the token stays, so the next report lists them again
        assert_eq!(o.sync_token, "t1");
        assert!(!o.complete);
        // next time: a.ics is known by now and not fetched twice
        let k = [known("a.ics", "1", true), known("b.ics", "0", true), known("c.ics", "0", true)];
        let f = Fake::new(|c| if kind(c) == "delta" { answer(c) } else { all_data(c) });
        let o = sync(&f, &input("", "t1", &k)).unwrap();
        assert_eq!(hrefs(&o), ["b.ics", "c.ics", "d.ics", "e.ics"].map(url));
        assert_eq!(o.sync_token, "t2");
        assert!(o.complete);
        // a first sync with a hole starts over: no token, no ctag
        let f = Fake::new(|c| match kind(c) {
            "props" => props("t2", "c2"),
            "query" => multi(&tag(&format!("{DIR}a.ics"), "1")),
            _ => multi(""),
        });
        let o = sync(&f, &input("", "", &[])).unwrap();
        assert_eq!((o.sync_token.as_str(), o.ctag.as_str()), ("", ""));
    }

    #[test]
    fn incomplete_daily_pass() {
        let k = [known("a.ics", "1", false)];
        let f = Fake::new(|c| match kind(c) {
            "props" => props("t2", "c2"),
            "query" => multi(&tag(&format!("{DIR}a.ics"), "1")),
            _ => multi(""),
        });
        let o = sync(&f, &SyncIn { daily: true, ..input("c1", "t1", &k) }).unwrap();
        assert!(!o.complete && !o.unchanged);
        assert_eq!(o.sync_token, "t1");
    }

    #[test]
    fn too_big_group_is_split() {
        let f = Fake::new(|c| match kind(c) {
            "delta" => multi(&((10..70).map(|i| tag(&format!("{DIR}e{i}.ics"), "1")).collect::<String>() + &token("t2"))),
            _ if asked(c).len() > 13 => Ok((207, TOO_BIG.into())),
            _ => all_data(c),
        });
        let o = sync(&f, &input("", "t1", &[])).unwrap();
        // 50 -> 25 + 25 -> 12 + 13 each, then the last 10
        assert_eq!(f.calls.borrow()[1..].iter().map(|c| asked(c).len()).collect::<Vec<_>>(), [50, 25, 12, 13, 25, 12, 13, 10]);
        assert_eq!(hrefs(&o), (10..70).map(|i| url(&format!("e{i}.ics"))).collect::<Vec<_>>());
        assert!(o.complete && o.index.is_empty());
        assert_eq!(o.sync_token, "t2");
    }

    #[test]
    fn one_too_big_resource_is_only_indexed() {
        let k = [known("b.ics", "0", true)];
        let f = Fake::new(|c| match kind(c) {
            "delta" => multi(&(["a", "b", "c", "d"].map(|n| tag(&format!("{DIR}{n}.ics"), "1")).concat() + &token("t2"))),
            _ if asked(c).iter().any(|h| h.ends_with("/b.ics")) => Ok((207, TOO_BIG.into())),
            _ => all_data(c),
        });
        let o = sync(&f, &input("", "t1", &k)).unwrap();
        assert_eq!(hrefs(&o), ["a.ics", "c.ics", "d.ics"].map(url));
        assert_eq!(o.index, [(url("b.ics"), "1".to_string())]);
        assert!(o.complete && o.removed.is_empty());
        assert_eq!(o.sync_token, "t2");
    }

    #[test]
    fn unreadable_multiget_is_not_split() {
        let f = Fake::new(|c| match kind(c) {
            "delta" => multi(&(["a", "b"].map(|n| tag(&format!("{DIR}{n}.ics"), "1")).concat() + &token("t2"))),
            _ => Ok((200, "<html>sign in</html>".into())),
        });
        assert!(matches!(sync(&f, &input("", "t1", &[])), Err(DavError::Net(_))));
        assert_eq!(f.kinds(), ["delta", "multiget"]);
    }

    #[test]
    fn only_a_response_404_means_deleted() {
        // a.ics has no etag to give, which is not the same as deleted
        let no_etag = |h: &str| format!("<d:response><d:href>{h}</d:href><d:propstat><d:prop><d:getetag/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat></d:response>");
        let k = [known("a.ics", "1", true), known("b.ics", "1", true)];
        let delta = multi(&(no_etag(&format!("{DIR}a.ics")) + &bare(&format!("{DIR}b.ics"), 404) + &token("t2")));
        let f = Fake::new(|c| if kind(c) == "delta" { delta.clone() } else { data_but_b(c) });
        let o = sync(&f, &input("", "t1", &k)).unwrap();
        assert_eq!(hrefs(&o), [url("a.ics")]);
        assert_eq!(o.removed, [url("b.ics")]);
        // the same answer to the multiget does not delete it either
        let f = Fake::new(|c| if kind(c) == "delta" { delta.clone() } else { multi(&no_etag(&asked(c)[0])) });
        let o = sync(&f, &input("", "t1", &k)).unwrap();
        assert_eq!(o.removed, [url("b.ics")]);
        assert!(!o.complete);
    }

    #[test]
    fn deleted_then_changed_across_parts() {
        let k = [known("a.ics", "0", true)];
        let f = Fake::new(|c| match kind(c) {
            "delta" if c.body.contains(">t1<") => multi(&(bare(&format!("{DIR}a.ics"), 404) + &bare(DIR, 507) + &token("t2"))),
            "delta" => multi(&(tag(&format!("{DIR}a.ics"), "2") + &token("t3"))),
            _ => all_data(c),
        });
        let o = sync(&f, &input("", "t1", &k)).unwrap();
        assert_eq!(hrefs(&o), [url("a.ics")]);
        assert!(o.removed.is_empty());
        assert_eq!(o.sync_token, "t3");
    }

    #[test]
    fn leaving_the_window() {
        let k = [known("a.ics", "1", true), known("b.ics", "1", true)];
        // moved to a far day: the delta brings it, only the etag is kept
        let f = Fake::new(|c| match kind(c) {
            "delta" => multi(&(tag(&format!("{DIR}a.ics"), "2") + &token("t2"))),
            _ => multi(&data(&format!("{DIR}a.ics"), "2", "20300101")),
        });
        let o = sync(&f, &input("", "t1", &k)).unwrap();
        assert_eq!(o.index, [(url("a.ics"), "2".to_string())]);
        assert!(o.fetched.is_empty() && o.removed.is_empty());
        // the days went by: the daily pass no longer lists it
        let f = Fake::new(|c| match kind(c) {
            "props" => props("t2", "c2"),
            "query" => multi(&tag(&format!("{DIR}b.ics"), "1")),
            k => panic!("{k}"),
        });
        let o = sync(&f, &SyncIn { daily: true, ..input("c1", "t1", &k) }).unwrap();
        assert_eq!(o.removed, [url("a.ics")]);
        assert!(o.complete && o.fetched.is_empty() && o.index.is_empty());
    }

    #[test]
    fn hrefs_match_however_written() {
        // known as a path with %40, listed absolute with @, fetched as a path
        let k = [known("a%40x.ics", "1", true), known("b.ics", "1", true)];
        let f = Fake::new(|c| match kind(c) {
            "props" => props("t2", "c2"),
            // the calendar itself, without its last slash and absolute
            "query" => multi(&(tag(CAL.trim_end_matches('/'), "9") + &tag(&url("a@x.ics"), "2") + &tag("b.ics", "1") + &tag(&url("n.ics?p=1&amp;q=2"), "1"))),
            _ => multi(&(data(&format!("{DIR}a@x.ics"), "2", "20261215") + &data(&format!("{DIR}n.ics?p=1&amp;q=2"), "1", "20261215"))),
        });
        let o = sync(&f, &input("c1", "", &k)).unwrap();
        assert_eq!(asked(&f.calls.borrow()[2]), [format!("{DIR}a%40x.ics"), format!("{DIR}n.ics?p=1&amp;q=2")]);
        // the caller's own spelling comes back
        assert_eq!(hrefs(&o), [url("a%40x.ics"), url("n.ics?p=1&q=2")]);
        assert!(o.removed.is_empty());
        assert_eq!(o.sync_token, "t2");
    }

    #[test]
    fn window_of_dates() {
        let (from, to) = (day("2026-12-01"), day("2026-12-31"));
        assert!(in_window(&vevent("20261201"), from, to));
        assert!(in_window(&vevent("20261231"), from, to));
        assert!(!in_window(&vevent("20261130"), from, to));
        assert!(!in_window(&vevent("20270101"), from, to));
        // an old series that still goes on
        let series = |rule: &str| vevent("20200106").replace("SUMMARY", &format!("RRULE:{rule}\r\nSUMMARY"));
        assert!(in_window(&series("FREQ=WEEKLY"), from, to));
        assert!(!in_window(&series("FREQ=WEEKLY;COUNT=3"), from, to));
        // a task is not an event
        assert!(!in_window(&vevent("20261215").replace("VEVENT", "VTODO"), from, to));
        assert!(!in_window("", from, to));
    }
}
