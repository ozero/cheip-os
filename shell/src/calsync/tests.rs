use super::*;
use crate::dav::Resp;
use crate::store::Data;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, VecDeque};

const HOME: &str = "https://dav.example.test/cal/";
const URL: &str = "https://dav.example.test/cal/work/";
const CAL: &str = "a1/c1";
/// No zone: times are written as they are, wherever the tests run
const ZONE: &str = "";

fn today() -> NaiveDate {
    "2026-12-26".parse().unwrap()
}
fn href(n: &str) -> String {
    format!("{URL}{n}.ics")
}
/// An event as another app writes it, with a line the phone does not know
fn text(uid: &str, title: &str, stamp: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:{stamp}\r\nDTSTART:20261228T090000\r\nDTEND:20261228T100000\r\nSUMMARY:{title}\r\nX-NOTE:keep me\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n")
}
const OLD: &str = "20261201T080000Z";
const LATER: &str = "20261226T110000Z";

// ---- a small CalDAV server ----

#[derive(Clone, Debug)]
struct Call {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}
impl Call {
    fn header(&self, k: &str) -> &str {
        self.headers.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str()).unwrap_or("")
    }
    fn kind(&self) -> &'static str {
        match self.method.as_str() {
            "PUT" => "put",
            "DELETE" => "delete",
            "GET" => "file",
            "PROPFIND" if self.header("Depth") == "1" => "list",
            "PROPFIND" => "state",
            _ if self.body.contains("sync-collection") => "delta",
            _ if self.body.contains("calendar-query") => "query",
            _ => "get",
        }
    }
}

/// What happens to one request instead of the server's own answer
enum Fault {
    Status(u16),
    /// done on the server, but the answer never comes
    Lost,
    /// never got there
    Down,
    TooBig,
    /// all well: for the ones after it
    None,
}

const HOME_PATH: &str = "/cal/";

#[derive(Default)]
struct Server<'a> {
    items: RefCell<BTreeMap<String, (String, String)>>,
    /// (version, path): what changed when
    log: RefCell<Vec<String>>,
    faults: RefCell<VecDeque<(&'static str, Fault)>>,
    calls: RefCell<Vec<Call>>,
    /// PUT answers carry no etag
    shy: Cell<bool>,
    /// as Nextcloud: nothing is said of a missing resource in a
    /// multiget, and "if it is this version" is a 412 on it, not a 404
    mute: Cell<bool>,
    /// the calendars listed; empty: just "work"
    cals: RefCell<Vec<&'static str>>,
    /// what the next lists have, before `cals` again; empty: nothing
    lists: RefCell<VecDeque<Vec<&'static str>>>,
    /// runs while a request is on its way
    during: RefCell<Option<(&'static str, Box<dyn Fn() + 'a>)>>,
    look: RefCell<Option<Box<dyn Fn(&Call) + 'a>>>,
    /// outside the window: not in the answer to a query
    hidden: RefCell<BTreeSet<String>>,
}

impl Server<'_> {
    fn set(&self, n: &str, raw: &str) -> String {
        let path = format!("/cal/work/{n}.ics");
        self.set_path(&path, raw)
    }
    fn set_path(&self, path: &str, raw: &str) -> String {
        self.log.borrow_mut().push(path.into());
        let etag = format!("\"v{}\"", self.log.borrow().len());
        self.items.borrow_mut().insert(path.into(), (etag.clone(), raw.into()));
        etag
    }
    fn drop_item(&self, n: &str) {
        let path = format!("/cal/work/{n}.ics");
        self.items.borrow_mut().remove(&path);
        self.log.borrow_mut().push(path);
    }
    fn raw(&self, n: &str) -> Option<String> {
        self.items.borrow().get(&format!("/cal/work/{n}.ics")).map(|x| x.1.clone())
    }
    fn fail(&self, kind: &'static str, f: Fault) {
        self.faults.borrow_mut().push_back((kind, f));
    }
    fn kinds(&self) -> Vec<&'static str> {
        self.calls.borrow().iter().map(Call::kind).collect()
    }
    fn count(&self, kind: &str) -> usize {
        self.kinds().iter().filter(|k| **k == kind).count()
    }
    fn puts(&self) -> Vec<(String, String)> {
        self.calls.borrow().iter().filter(|c| c.kind() == "put").map(|c| (c.header("If-Match").into(), c.header("If-None-Match").into())).collect()
    }
    fn answer(&self, c: &Call) -> (u16, String, String) {
        let ok = |inner: String| (207, String::new(), format!(r#"<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:cs="http://calendarserver.org/ns/">{inner}</d:multistatus>"#));
        let prop = |path: &str, p: String| format!("<d:response><d:href>{path}</d:href><d:propstat><d:prop>{p}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>");
        let gone = |path: &str| format!("<d:response><d:href>{path}</d:href><d:status>HTTP/1.1 404 Not Found</d:status></d:response>");
        let n = self.log.borrow().len();
        let now = self.items.borrow().get(&c.path).map(|x| x.0.clone());
        let blocked = (c.header("If-None-Match") == "*" && now.is_some())
            || match c.header("If-Match") {
                "" => false,
                "*" => now.is_none(),
                m => now.as_deref() != Some(m) && (now.is_some() || c.kind() == "put" || self.mute.get()),
            };
        match c.kind() {
            "put" | "delete" if blocked => (412, String::new(), String::new()),
            "put" => {
                let etag = self.set_path(&c.path, &c.body);
                (if now.is_some() { 204 } else { 201 }, if self.shy.get() { String::new() } else { etag }, String::new())
            }
            "file" => (if now.is_some() { 200 } else { 404 }, String::new(), String::new()),
            "delete" if now.is_none() => (404, String::new(), String::new()),
            "delete" => {
                self.items.borrow_mut().remove(&c.path);
                self.log.borrow_mut().push(c.path.clone());
                (204, String::new(), String::new())
            }
            "list" => {
                let names = self.cals.borrow().clone();
                let once = if c.path == HOME_PATH { self.lists.borrow_mut().pop_front() } else { None };
                let names = if let Some(once) = once { once } else if c.path == "/cal2/" { vec!["shared"] } else if names.is_empty() { vec!["work"] } else { names };
                ok(names.iter().map(|n| prop(&format!("{}{n}/", c.path), format!("<d:resourcetype><d:collection/><c:calendar/></d:resourcetype><d:displayname>{n}</d:displayname>"))).collect())
            }
            "state" => ok(prop(&c.path, format!("<d:sync-token>{n}</d:sync-token>"))),
            "query" => ok(self.items.borrow().iter().filter(|(p, _)| p.starts_with(&c.path) && !self.hidden.borrow().contains(*p)).map(|(p, (e, _))| prop(p, format!("<d:getetag>{e}</d:getetag>"))).collect()),
            "delta" => {
                let from: usize = c.body.split("<d:sync-token>").nth(1).unwrap().split('<').next().unwrap().parse().unwrap();
                let changed: BTreeSet<String> = self.log.borrow()[from..].iter().filter(|p| p.starts_with(&c.path)).cloned().collect();
                let each = changed.iter().map(|p| match self.items.borrow().get(p) {
                    Some((e, _)) => prop(p, format!("<d:getetag>{e}</d:getetag>")),
                    None => gone(p),
                });
                ok(each.collect::<String>() + &format!("<d:sync-token>{n}</d:sync-token>"))
            }
            _ => {
                let asked = c.body.split("<d:href>").skip(1).map(|p| p.split("</d:href>").next().unwrap());
                ok(asked
                    .filter(|p| !self.mute.get() || self.items.borrow().contains_key(*p))
                    .map(|p| match self.items.borrow().get(p) {
                        Some((e, raw)) => prop(p, format!("<d:getetag>{e}</d:getetag><c:calendar-data>{raw}</c:calendar-data>")),
                        None => gone(p),
                    })
                    .collect())
            }
        }
    }
}

impl Http for Server<'_> {
    fn send(&self, method: &str, url: &str, headers: &[(&str, &str)], body: &str) -> Result<Resp, String> {
        let path = url::Url::parse(url).unwrap().path().to_string();
        let c = Call { method: method.into(), path, headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), body: body.into() };
        self.calls.borrow_mut().push(c.clone());
        if let Some(f) = self.look.borrow().as_ref() {
            f(&c);
        }
        let first = self.faults.borrow().front().is_some_and(|f| f.0 == c.kind());
        let fault = if first { self.faults.borrow_mut().pop_front().map(|f| f.1) } else { None };
        let (status, etag, body) = match fault {
            Some(Fault::Status(s)) => (s, String::new(), String::new()),
            Some(Fault::Down) => return Err("Connection Failed".into()),
            Some(Fault::TooBig) => return Ok(Resp { status: 207, too_big: true, ..Default::default() }),
            Some(Fault::Lost) => {
                self.answer(&c);
                return Err("Network Error".into());
            }
            Some(Fault::None) | None => self.answer(&c),
        };
        let act = if self.during.borrow().as_ref().is_some_and(|d| d.0 == c.kind()) { self.during.borrow_mut().take() } else { None };
        if let Some((_, f)) = act {
            f();
        }
        Ok(Resp { status, etag, body, ..Default::default() })
    }
}

// ---- a phone ----

struct Phone {
    store: RefCell<Store>,
    files: RefCell<HashMap<String, Vec<Item>>>,
    full: Cell<bool>,
    /// requests looked at before the screen goes off
    left: Cell<i32>,
    /// runs when a calendar's file is written
    saving: RefCell<Option<Box<dyn Fn(&Phone)>>>,
    zone: RefCell<String>,
    /// the clock; a sync comes some minutes after the last
    now: Cell<i64>,
    /// the Calendar was removed
    gone: Cell<bool>,
    /// files written, lists drawn
    writes: Cell<usize>,
    shows: Cell<usize>,
}

impl Desk for Phone {
    fn with<R: Send + 'static>(&self, f: impl FnOnce(&mut Store) -> R + Send + 'static) -> Option<R> {
        Some(f(&mut self.store.borrow_mut()))
    }
    fn go_on(&self) -> bool {
        self.left.set(self.left.get() - 1);
        self.left.get() >= 0 && !self.gone.get()
    }
    fn allowed(&self) -> bool {
        !self.gone.get()
    }
    fn load(&self, cal: &str) -> Option<Vec<Item>> {
        self.files.borrow().get(cal).cloned()
    }
    fn save(&self, cal: &str, items: &[Item]) -> bool {
        if self.full.get() {
            return false;
        }
        self.files.borrow_mut().insert(cal.into(), items.to_vec());
        self.writes.set(self.writes.get() + 1);
        let f = self.saving.borrow_mut().take();
        if let Some(f) = f {
            f(self);
        }
        true
    }
    fn forget(&self, cals: &[String]) {
        self.files.borrow_mut().retain(|k, _| !cals.contains(k));
    }
    fn show(&self) {
        self.shows.set(self.shows.get() + 1);
    }
}

impl Phone {
    fn with_store(mut s: Store) -> Phone {
        s.add_account(Account { kind: "caldav".into(), user: "ada".into(), server: "https://dav.example.test/".into(), home: HOME.into(), cal: true, ..Default::default() });
        let _ = s.set_account_cals("a1", &[RemoteCal { href: URL.into(), name: "Work".into(), writable: true, ..Default::default() }]);
        Phone { store: RefCell::new(s), files: Default::default(), full: Cell::new(false), left: Cell::new(1000), saving: RefCell::new(None), zone: RefCell::new(ZONE.into()), now: Cell::new(0), gone: Cell::new(false), writes: Cell::new(0), shows: Cell::new(0) }
    }
    fn new() -> Phone {
        Self::with_store(Store::memory(Data::default()))
    }
    fn sync(&self, http: &Server) -> Outcome {
        self.sync_as(http, "a1")
    }
    fn sync_as(&self, http: &Server, account: &str) -> Outcome {
        http.calls.borrow_mut().clear();
        self.now.set(self.now.get() + 1000);
        run_account(http, self, account, ZONE, today(), self.now.get())
    }
    fn event(&self, title: &str) -> Event {
        self.store.borrow().data.events.iter().find(|e| e.title == title).unwrap_or_else(|| panic!("no {title}: {:?}", self.titles())).clone()
    }
    fn titles(&self) -> Vec<String> {
        let mut v: Vec<String> = self.store.borrow().data.events.iter().map(|e| e.title.clone()).collect();
        v.sort();
        v
    }
    fn queue(&self) -> Vec<Pending> {
        self.store.borrow().data.pending.clone()
    }
    fn cal(&self) -> AccountCal {
        self.store.borrow().data.account_cals[0].clone()
    }
    fn account(&self) -> Account {
        self.store.borrow().data.accounts[0].clone()
    }
    /// As `ctl_caldav::change`
    fn change(&self, title: &str, ch: Change) -> Applied {
        let was = self.event(title);
        self.change_opened(&was, ch).unwrap()
    }
    /// The sheet's Save on an event opened earlier
    fn save_opened(&self, was: &Event, time: &str, title: &str, cal: &str) -> Result<Applied, Found> {
        self.change_opened(was, Change::touched(was, time, title, None, cal).expect("something touched"))
    }
    fn change_opened(&self, was: &Event, ch: Change) -> Result<Applied, Found> {
        let mut s = self.store.borrow_mut();
        let e = match find(&s, was, &ch) {
            Found::Event(e) => *e,
            f => return Err(f),
        };
        let wait = waiting(&s, &e);
        let base = match &wait {
            Some((_, b, t)) => Some((t.clone(), b.clone())),
            None => self.load(&e.cal).and_then(|v| v.into_iter().find(|i| i.href == e.href)).and_then(|i| Some((i.etag, i.raw?))),
        };
        let to = match &ch {
            Change::Save { cal, .. } => s.data.account_cals.iter().find(|c| Some(&c.id) == cal.as_ref()).cloned(),
            _ => None,
        };
        Ok(match prepare(&e, base.as_ref(), &ch, to.as_ref(), &self.zone.borrow(), LATER, wait.is_some()) {
            Prepared::Ready(r) => commit(&mut s, &e, &wait, *r),
            Prepared::Stale => Applied::Stale,
            Prepared::Refused => Applied::Refused,
        })
    }
    fn rename(&self, from: &str, to: &str) {
        let e = self.event(from);
        assert_eq!(self.change(from, save(&e.time, to, None, &e.cal)), Applied::Done);
    }
    fn delete(&self, title: &str) {
        assert_eq!(self.change(title, Change::Delete), Applied::Done);
    }
    fn add(&self, title: &str) {
        assert!(add_event(&mut self.store.borrow_mut(), CAL, "2026-12-29", "09:00", title, 30, ZONE, LATER));
    }
}

/// A phone and a server that agree on the event "A" (a.ics)
fn synced<'a>() -> (Phone, Server<'a>) {
    let (p, h) = (Phone::new(), Server::default());
    h.set("a", &text("a", "A", OLD));
    let o = p.sync(&h);
    assert_eq!((o.toasts.len(), o.error), (0, None));
    assert_eq!(p.titles(), ["A"]);
    (p, h)
}

/// Phone and server show the same, and nothing waits
fn settled(p: &Phone, h: &Server, titles: &[&str]) {
    assert_eq!(p.titles(), titles, "on the phone");
    let mut there: Vec<String> = h.items.borrow().values().map(|(_, raw)| ics::parse(raw, today(), today()).events[0].title.clone()).collect();
    there.sort();
    assert_eq!(there, titles, "on the server");
    assert!(p.queue().is_empty());
}

// ---- the brief's tests ----

struct Script(RefCell<VecDeque<(u16, &'static str)>>, RefCell<Vec<Call>>);
impl Script {
    fn new(v: &[(u16, &'static str)]) -> Self {
        Script(RefCell::new(v.iter().copied().collect()), Default::default())
    }
}
impl Http for Script {
    fn send(&self, method: &str, url: &str, headers: &[(&str, &str)], body: &str) -> Result<Resp, String> {
        self.1.borrow_mut().push(Call { method: method.into(), path: url.into(), headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), body: body.into() });
        let (status, etag) = self.0.borrow_mut().pop_front().expect("one request too many");
        Ok(Resp { status, etag: etag.into(), ..Default::default() })
    }
}

fn put(n: &str, etag: &str, is_new: bool) -> Pending {
    Pending { cal: CAL.into(), href: href(n), op: "put".into(), uid: n.into(), etag_seen: etag.into(), body: text(n, n, LATER), title: n.into(), is_new, ..Default::default() }
}

#[test]
fn upload_status_mapping() {
    let send = |p: &Pending, status, etag| {
        let h = Script::new(&[(status, etag)]);
        let u = upload(&h, URL, p);
        let c = h.1.borrow()[0].clone();
        (u, c)
    };
    let edit = put("a", "\"1\"", false);
    let (u, c) = send(&edit, 201, "\"2\"");
    assert_eq!(u, Upload::Done { etag: "\"2\"".into() });
    assert_eq!((c.method.as_str(), c.header("If-Match"), c.header("If-None-Match")), ("PUT", "\"1\"", ""));
    assert!(c.header("Content-Type").starts_with("text/calendar"));
    let (_, c) = send(&put("a", "", true), 201, "");
    assert_eq!((c.header("If-Match"), c.header("If-None-Match")), ("", "*"));
    assert_eq!(send(&edit, 204, "W/\"2\"").0, Upload::Done { etag: String::new() }, "a weak etag cannot be used");
    assert_eq!(send(&edit, 412, "").0, Upload::Conflict);
    assert_eq!(send(&edit, 404, "").0, Upload::Gone);
    assert_eq!(send(&edit, 401, "").0, Upload::Auth);
    assert_eq!(send(&edit, 403, "").0, Upload::Refused(403));
    assert_eq!(send(&edit, 507, "").0, Upload::Full);
    for s in [408, 423, 429, 500, 503] {
        assert_eq!(send(&edit, s, "").0, Upload::Retry(DavError::Status(s)));
    }
    let del = Pending { op: DELETE.into(), ..edit.clone() };
    let (_, c) = send(&del, 204, "");
    assert_eq!((c.method.as_str(), c.header("If-Match"), c.body.as_str()), ("DELETE", "\"1\"", ""));
    let (_, c) = send(&Pending { etag_seen: String::new(), ..del }, 204, "");
    assert_eq!(c.header("If-Match"), "");
    // an edit is never sent without a condition
    assert_eq!(send(&put("a", "", false), 204, "").1.header("If-Match"), "*");
}

#[test]
fn a_sign_in_page_is_not_a_saved_event() {
    struct Login;
    impl Http for Login {
        fn send(&self, _: &str, url: &str, _: &[(&str, &str)], _: &str) -> Result<Resp, String> {
            Ok(if url.ends_with("/login") { Resp { status: 200, ..Default::default() } } else { Resp { status: 302, location: "/login".into(), ..Default::default() } })
        }
    }
    assert!(matches!(upload(&Login, URL, &put("a", "", true)), Upload::Retry(_)));
}

#[test]
fn conflict_server_wins_and_queue_continues() {
    let (p, h) = synced();
    p.rename("A", "Mine");
    p.add("New");
    h.set("a", &text("a", "Theirs", LATER));
    let o = p.sync(&h);
    assert_eq!(o.toasts, ["“Mine” was changed on the server. The server copy is kept."]);
    assert_eq!(h.kinds()[..4], ["list", "put", "get", "put"]);
    settled(&p, &h, &["New", "Theirs"]);
}

#[test]
fn refused_new_event_stays_on_phone() {
    let (p, h) = synced();
    p.add("New");
    h.fail("put", Fault::Status(403));
    let o = p.sync(&h);
    assert_eq!(o.toasts, ["“New” could not be saved to work. It is kept on this phone."]);
    let e = p.event("New");
    assert_eq!((e.cal.as_str(), e.href.as_str()), ("", ""));
    assert!(p.queue().is_empty());
    assert_eq!(p.titles(), ["A", "New"]);
    // and stays there
    p.sync(&h);
    assert_eq!(p.titles(), ["A", "New"]);
}

#[test]
fn auth_stops_and_keeps_queue() {
    let (p, h) = synced();
    p.rename("A", "B");
    p.add("New");
    h.fail("put", Fault::Status(401));
    let o = p.sync(&h);
    assert_eq!(h.kinds(), ["list", "put"]);
    assert_eq!(p.queue().len(), 2);
    assert_eq!(o.error.as_deref(), Some("Wrong username or password"));
    assert_eq!(p.account().error, "Wrong username or password");
    // the right password again: all goes up, the error goes
    p.sync(&h);
    settled(&p, &h, &["B", "New"]);
    assert_eq!((p.account().error.as_str(), p.account().last_sync), ("", p.now.get()));
}

// ---- the queue ----

#[test]
fn changes_go_up_and_keep_the_servers_lines() {
    let (p, h) = synced();
    p.rename("A", "B");
    p.add("New");
    assert_eq!(p.titles(), ["B", "New"], "at once");
    p.sync(&h);
    settled(&p, &h, &["B", "New"]);
    let raw = h.raw("a").unwrap();
    assert!(raw.contains("X-NOTE:keep me"));
    assert_eq!(raw.matches('\n').count(), raw.matches("\r\n").count());
    p.delete("B");
    p.sync(&h);
    settled(&p, &h, &["New"]);
    // nothing left to say
    p.sync(&h);
    assert_eq!(h.kinds(), ["list", "delta"]);
    settled(&p, &h, &["New"]);
}

#[test]
fn full_and_no_answer_stop_and_keep() {
    for (fault, error) in [(Fault::Status(507), "The server is full"), (Fault::Status(503), "The server did not answer"), (Fault::Status(429), "The server did not answer"), (Fault::Down, "No network"), (Fault::Lost, "The server did not answer")] {
        let (p, h) = synced();
        p.rename("A", "B");
        let lost = matches!(fault, Fault::Lost);
        h.fail("put", fault);
        assert_eq!(p.sync(&h).error.as_deref(), Some(error));
        // one lost answer is not yet a lost connection
        assert_eq!(h.kinds().len() == 2, !lost);
        assert_eq!((p.queue().len(), p.titles()), (1, vec!["B".to_string()]));
    }
}

#[test]
fn marked_as_tried_on_disk_before_it_is_sent() {
    let dir = std::env::temp_dir().join(format!("cheip-calsync-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let p = Phone::with_store(Store::open(dir.clone()));
    let h = Server::default();
    p.add("New");
    p.store.borrow().save();
    let seen = std::rc::Rc::new(Cell::new(0));
    let (d, n) = (dir.clone(), seen.clone());
    *h.look.borrow_mut() = Some(Box::new(move |c| {
        if c.kind() == "put" {
            let on_disk = Store::open(d.clone());
            assert!(on_disk.data.pending[0].tried && on_disk.data.pending[0].sent.len() == 2);
            n.set(n.get() + 1);
        }
    }));
    p.sync(&h);
    assert_eq!(seen.get(), 1);
    assert!(Store::open(dir.clone()).data.pending.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn edited_during_the_upload() {
    // with an etag in the answer, and without
    for shy in [false, true] {
        let (p, h) = synced();
        let p = std::rc::Rc::new(p);
        h.shy.set(shy);
        p.rename("A", "B");
        let q = p.clone();
        *h.during.borrow_mut() = Some(("put", Box::new(move || q.rename("B", "C"))));
        assert!(p.sync(&h).toasts.is_empty());
        settled(&p, &h, &["C"]);
        assert_eq!(h.puts(), [("\"v1\"".into(), String::new()), ("\"v2\"".into(), String::new())]);
    }
}

#[test]
fn a_new_event_edited_or_deleted_during_the_upload() {
    let p = std::rc::Rc::new(Phone::new());
    let h = Server::default();
    p.add("New");
    let q = p.clone();
    *h.during.borrow_mut() = Some(("put", Box::new(move || q.rename("New", "Newer"))));
    p.sync(&h);
    settled(&p, &h, &["Newer"]);
    p.add("Oops");
    let q = p.clone();
    *h.during.borrow_mut() = Some(("put", Box::new(move || q.delete("Oops"))));
    p.sync(&h);
    settled(&p, &h, &["Newer"]);
}

#[test]
fn put_back_during_the_delete() {
    let (p, h) = synced();
    let p = std::rc::Rc::new(p);
    let e = p.event("A");
    p.delete("A");
    let q = p.clone();
    *h.during.borrow_mut() = Some(("delete", Box::new(move || {
        let mut s = q.store.borrow_mut();
        assert!(s.queue(Pending { body: text("a", "Back", LATER), ..put("a", "\"v1\"", false) }));
        s.data.events.push(Event { title: "Back".into(), ..e.clone() });
    })));
    assert!(p.sync(&h).toasts.is_empty());
    assert_eq!(h.puts(), [(String::new(), "*".into())]);
    settled(&p, &h, &["Back"]);
}

#[test]
fn lost_answer_to_a_new_event() {
    let (p, h) = (Phone::new(), Server::default());
    p.add("New");
    h.fail("put", Fault::Lost);
    p.sync(&h);
    // as it is, or edited in between
    for (last, name) in [(false, "New"), (true, "Newer")] {
        if last {
            p.add("New");
            h.fail("put", Fault::Lost);
            p.sync(&h);
            p.rename("New", name);
        }
        assert!(p.sync(&h).toasts.is_empty());
        settled(&p, &h, &[name]);
        p.delete(name);
        p.sync(&h);
        settled(&p, &h, &[]);
    }
}

#[test]
fn a_new_event_the_server_rewrote_is_still_ours() {
    let (p, h) = (Phone::new(), Server::default());
    p.add("New");
    h.fail("put", Fault::Lost);
    p.sync(&h);
    let (path, (_, raw)) = h.items.borrow().iter().next().map(|(k, v)| (k.clone(), v.clone())).unwrap();
    h.set_path(&path, &raw.replace(LATER, "20261226T235959Z"));
    assert!(p.sync(&h).toasts.is_empty());
    settled(&p, &h, &["New"]);
}

#[test]
fn the_address_of_a_new_event_is_taken() {
    let (p, h) = (Phone::new(), Server::default());
    p.add("New");
    let path = url::Url::parse(&p.queue()[0].href).unwrap().path().to_string();
    h.set_path(&path, &text("other", "Other", OLD));
    assert!(p.sync(&h).toasts.is_empty());
    settled(&p, &h, &["New", "Other"]);
    let e = p.event("New");
    assert!(h.items.borrow().values().any(|(_, raw)| raw.contains(&format!("UID:{}", e.uid))) && e.href.contains(&e.uid));
}

#[test]
fn lost_answer_to_an_edit_and_a_second_edit() {
    let (p, h) = synced();
    p.rename("A", "B");
    h.fail("put", Fault::Lost);
    p.sync(&h);
    p.rename("B", "C");
    // that one does not even get there: the first is still ours
    h.fail("put", Fault::Down);
    p.sync(&h);
    p.rename("C", "D");
    assert!(p.sync(&h).toasts.is_empty());
    assert_eq!(h.kinds()[..4], ["list", "put", "get", "put"]);
    settled(&p, &h, &["D"]);
    assert!(h.raw("a").unwrap().contains("X-NOTE:keep me"));
}

#[test]
fn lost_answer_to_an_edit_then_a_delete() {
    let (p, h) = synced();
    p.rename("A", "B");
    h.fail("put", Fault::Lost);
    p.sync(&h);
    p.delete("B");
    assert!(p.sync(&h).toasts.is_empty());
    settled(&p, &h, &[]);
}

#[test]
fn lost_answer_to_a_delete_and_put_back() {
    // the server says 412 or 404 to an edit of what is gone
    for fault in [None, Some(Fault::Status(404))] {
        let (p, h) = synced();
        let e = p.event("A");
        p.delete("A");
        h.fail("delete", Fault::Lost);
        p.sync(&h);
        assert!(h.raw("a").is_none());
        {
            let mut s = p.store.borrow_mut();
            assert!(s.queue(Pending { body: text("a", "Back", LATER), title: "Back".into(), ..put("a", "\"v1\"", false) }));
            s.data.events.push(Event { title: "Back".into(), ..e });
        }
        if let Some(f) = fault {
            h.fail("put", f);
        }
        assert!(p.sync(&h).toasts.is_empty());
        assert_eq!(h.puts().last().unwrap(), &(String::new(), "*".to_string()));
        settled(&p, &h, &["Back"]);
    }
}

#[test]
fn a_real_conflict_on_a_tried_change() {
    let (p, h) = synced();
    p.rename("A", "B");
    h.fail("put", Fault::Lost);
    p.sync(&h);
    // somebody changes it after our own edit got there
    h.set("a", &text("a", "Theirs", "20261226T120000Z"));
    p.rename("B", "C");
    assert_eq!(p.sync(&h).toasts, ["“C” was changed on the server. The server copy is kept."]);
    settled(&p, &h, &["Theirs"]);
    // and a delete of an old version is no delete
    p.delete("Theirs");
    h.set("a", &text("a", "Newest", "20261226T130000Z"));
    assert_eq!(p.sync(&h).toasts.len(), 1);
    settled(&p, &h, &["Newest"]);
}

#[test]
fn one_retry_in_a_sync() {
    let (p, h) = synced();
    p.rename("A", "B");
    h.fail("put", Fault::Lost);
    p.sync(&h);
    p.rename("B", "C");
    h.fail("put", Fault::Status(412));
    h.fail("put", Fault::Status(412));
    assert_eq!(p.sync(&h).toasts, ["The server does not take “C” yet. It is kept on this phone and tried again."]);
    assert_eq!(h.count("put"), 2);
    assert_eq!((p.queue().len(), p.titles()), (1, vec!["C".to_string()]));
    p.sync(&h);
    settled(&p, &h, &["C"]);
}

#[test]
fn no_etag_never_overwrites_blindly() {
    // the phone's file has no etag for it
    let forget_etag = |p: &Phone| p.files.borrow_mut().get_mut(CAL).unwrap()[0].etag.clear();
    let (p, h) = synced();
    forget_etag(&p);
    p.rename("A", "B");
    assert!(p.sync(&h).toasts.is_empty());
    assert_eq!(h.kinds()[..3], ["list", "get", "put"]);
    assert_eq!(h.puts()[0].0, "\"v1\"");
    settled(&p, &h, &["B"]);

    let (p, h) = synced();
    forget_etag(&p);
    p.rename("A", "B");
    h.set("a", &text("a", "Theirs", LATER));
    assert_eq!(p.sync(&h).toasts.len(), 1);
    assert_eq!(h.count("put"), 0);
    settled(&p, &h, &["Theirs"]);
    // a delete goes without a condition, as nothing says which version
    forget_etag(&p);
    p.delete("Theirs");
    p.sync(&h);
    settled(&p, &h, &[]);
}

#[test]
fn the_servers_copy_wins_only_once_it_is_here() {
    for fault in [Fault::Down, Fault::Status(503)] {
        let (p, h) = synced();
        p.rename("A", "Mine");
        h.set("a", &text("a", "Theirs", LATER));
        h.fail("get", fault);
        let o = p.sync(&h);
        assert!(o.toasts.is_empty() && o.error.is_some());
        assert_eq!(h.kinds(), ["list", "put", "get"]);
        assert_eq!((p.queue().len(), p.titles()), (1, vec!["Mine".to_string()]));
        p.sync(&h);
        settled(&p, &h, &["Theirs"]);
    }
}

#[test]
fn edit_of_an_event_deleted_on_the_server() {
    for fault in [None, Some(Fault::Status(404))] {
        let (p, h) = synced();
        p.rename("A", "B");
        h.drop_item("a");
        if let Some(f) = fault {
            h.fail("put", f);
        }
        assert_eq!(p.sync(&h).toasts, ["“B” was deleted on the server."]);
        settled(&p, &h, &[]);
    }
    // a 404 alone is not enough: the server still has it
    let (p, h) = synced();
    p.rename("A", "B");
    h.fail("put", Fault::Status(404));
    assert!(p.sync(&h).toasts.is_empty());
    settled(&p, &h, &["B"]);
    let (p, h) = synced();
    p.rename("A", "B");
    h.fail("put", Fault::Status(404));
    h.fail("put", Fault::Status(404));
    assert_eq!(p.sync(&h).toasts, ["“B” could not be changed on the server."]);
    settled(&p, &h, &["A"]);
}

#[test]
fn a_refused_edit_or_delete_shows_the_server_again() {
    for delete in [false, true] {
        let (p, h) = synced();
        if delete {
            p.delete("A");
        } else {
            p.rename("A", "B");
        }
        h.fail(if delete { "delete" } else { "put" }, Fault::Status(403));
        assert_eq!(p.sync(&h).toasts.len(), 1);
        settled(&p, &h, &["A"]);
    }
    // also when the account stops right after it
    let (p, h) = synced();
    p.rename("A", "B");
    p.add("New");
    h.fail("put", Fault::Status(403));
    h.fail("put", Fault::Down);
    p.sync(&h);
    assert_eq!(p.titles(), ["A", "New"]);
}

#[test]
fn what_went_up_stays_on_screen_when_the_account_stops() {
    let (p, h) = synced();
    p.rename("A", "B");
    p.add("New");
    h.fail("put", Fault::None);
    h.fail("put", Fault::Down);
    p.sync(&h);
    assert_eq!((h.kinds(), p.queue().len()), (vec!["list", "put", "put"], 1));
    assert_eq!(p.titles(), ["B", "New"], "not the old text from the file");
    assert_eq!(p.files.borrow()[CAL][0].etag, "\"v2\"");
    p.delete("B");
    h.fail("delete", Fault::Status(500));
    p.sync(&h);
    assert_eq!(p.titles(), ["New"]);
    p.sync(&h);
    settled(&p, &h, &["New"]);
}

// ---- coming down ----

#[test]
fn out_of_the_window_is_not_deleted() {
    let (p, h) = synced();
    h.set("c", &text("c", "C", OLD));
    p.sync(&h);
    p.rename("A", "B");
    // still on the server, but no longer in its list of the window
    h.hidden.borrow_mut().insert("/cal/work/a.ics".into());
    p.store.borrow_mut().data.account_cals[0].last_daily.clear();
    h.fail("put", Fault::Status(500));
    assert!(p.sync(&h).toasts.is_empty());
    assert!(!p.files.borrow()[CAL].iter().any(|i| i.href == href("a")));
    assert_eq!((p.queue().len(), p.titles()), (1, vec!["B".to_string(), "C".to_string()]));
}

#[test]
fn a_lost_file_means_a_full_sync() {
    let (p, h) = synced();
    p.files.borrow_mut().clear();
    p.sync(&h);
    assert_eq!(h.kinds(), ["list", "state", "query", "get"]);
    settled(&p, &h, &["A"]);
    assert_eq!(p.files.borrow()[CAL].len(), 1);
}

#[test]
fn no_new_token_without_the_file() {
    let (p, h) = synced();
    let before = p.cal();
    h.set("b", &text("b", "B", OLD));
    p.full.set(true);
    assert_eq!(p.sync(&h).error.as_deref(), Some("The calendar could not be saved on the phone"));
    assert_eq!(p.cal(), before);
    p.full.set(false);
    p.sync(&h);
    settled(&p, &h, &["A", "B"]);
    assert_ne!(p.cal().sync_token, before.sync_token);
}

#[test]
fn the_file_is_written_before_the_token() {
    let (p, h) = synced();
    h.set("b", &text("b", "B", OLD));
    let before = p.cal().sync_token;
    *p.saving.borrow_mut() = Some(Box::new(move |p| assert_eq!(p.cal().sync_token, before)));
    p.sync(&h);
    assert!(p.saving.borrow().is_none());
}

#[test]
fn the_day_is_done_only_when_complete() {
    let (p, h) = synced();
    assert_eq!(p.cal().last_daily, "2026-12-26");
    p.store.borrow_mut().data.account_cals[0].last_daily = "2026-12-25".into();
    // listed, but gone from the answer: a resource with no text
    h.set("b", "");
    p.sync(&h);
    assert_eq!(p.cal().last_daily, "2026-12-25");
    h.set("b", &text("b", "B", OLD));
    p.sync(&h);
    assert_eq!(p.cal().last_daily, "2026-12-26");
}

#[test]
fn a_report_too_big_becomes_a_window_pass_once() {
    let (p, h) = synced();
    h.set("b", &text("b", "B", OLD));
    h.fail("delta", Fault::TooBig);
    assert_eq!(p.sync(&h).error, None);
    assert_eq!(h.kinds()[..4], ["list", "delta", "state", "query"]);
    settled(&p, &h, &["A", "B"]);
    h.fail("delta", Fault::TooBig);
    h.fail("query", Fault::TooBig);
    assert_eq!(p.sync(&h).error.as_deref(), Some("The server did not answer"));
    assert_eq!(h.kinds(), ["list", "delta", "state", "query"]);
}

#[test]
fn calendars_come_and_go() {
    let (p, h) = synced();
    h.cals.borrow_mut().extend(["work", "home"]);
    h.set_path("/cal/home/h.ics", &text("h", "H", OLD));
    // left by a calendar of before with the same id
    p.files.borrow_mut().insert("a1/c2".into(), vec![Item { href: "https://old.test/x.ics".into(), etag: "1".into(), raw: Some(text("x", "X", OLD)) }]);
    p.sync(&h);
    assert_eq!(p.titles(), ["A", "H"]);
    // "work" is gone: a new event for it, added meanwhile, is not lost
    *h.cals.borrow_mut() = vec!["home"];
    let p = std::rc::Rc::new(p);
    let q = p.clone();
    *h.during.borrow_mut() = Some(("list", Box::new(move || q.add("New"))));
    assert!(p.sync(&h).toasts.is_empty());
    assert_eq!(p.sync(&h).toasts, ["“New” could not be saved to work. It is kept on this phone."]);
    assert_eq!(p.titles(), ["H", "New"]);
    assert!(!p.files.borrow().contains_key(CAL));
}

#[test]
fn a_failed_list_uses_the_known_calendars() {
    let (p, h) = synced();
    h.set("b", &text("b", "B", OLD));
    h.fail("list", Fault::Status(500));
    assert_eq!(p.sync(&h).error.as_deref(), Some("The server did not answer"));
    assert_eq!(p.titles(), ["A", "B"]);
    assert_eq!(p.account().error, "The server did not answer", "the calendars came, the list did not");
    assert_eq!(p.sync(&h).error, None);
    assert_eq!(p.account().error, "");
    h.fail("list", Fault::Status(401));
    assert_eq!(p.sync(&h).error.as_deref(), Some("Wrong username or password"));
    assert_eq!(h.kinds(), ["list"]);
}

#[test]
fn removed_or_erased_during_the_sync() {
    // while the server answers, and while the file is written
    for late in [false, true] {
        for remove in [true, false] {
            let (p, h) = synced();
            let p = std::rc::Rc::new(p);
            p.rename("A", "B");
            h.set("b", &text("b", "Other", OLD));
            let act = move |p: &Phone| {
                let mut s = p.store.borrow_mut();
                if remove {
                    let ids = s.remove_account("a1").cals;
                    drop(s);
                    p.forget(&ids);
                } else {
                    s.data.wipe_calendar(false);
                    drop(s);
                    p.files.borrow_mut().clear();
                }
            };
            let q = p.clone();
            *h.during.borrow_mut() = Some(("delta", Box::new(move || {
                if late {
                    *q.saving.borrow_mut() = Some(Box::new(act));
                } else {
                    act(&q);
                }
            })));
            p.sync(&h);
            assert!(p.titles().is_empty(), "late {late} remove {remove}");
            assert!(p.files.borrow().is_empty(), "late {late} remove {remove}");
            assert!(p.queue().is_empty());
            if !remove {
                assert_eq!((p.cal().sync_token.as_str(), p.account().last_sync), ("", 0));
                p.sync(&h);
                settled(&p, &h, &["B", "Other"]);
            }
        }
    }
    // while a change goes up
    let (p, h) = synced();
    let p = std::rc::Rc::new(p);
    p.rename("A", "B");
    let q = p.clone();
    *h.during.borrow_mut() = Some(("put", Box::new(move || {
        let ids = q.store.borrow_mut().remove_account("a1").cals;
        q.forget(&ids);
    })));
    assert!(p.sync(&h).toasts.is_empty());
    assert!(p.titles().is_empty() && p.files.borrow().is_empty());
}

#[test]
fn stops_when_the_screen_goes_off() {
    let (p, h) = synced();
    p.rename("A", "B");
    p.add("New");
    p.left.set(2);
    let o = p.sync(&h);
    assert_eq!((h.kinds(), o.error), (vec!["list", "put"], None));
    assert_eq!(p.queue().len(), 1);
    assert_eq!(p.titles(), ["B", "New"]);
    p.left.set(1000);
    p.sync(&h);
    settled(&p, &h, &["B", "New"]);
}

#[test]
fn hidden_calendars_are_not_read() {
    let (p, h) = synced();
    p.store.borrow_mut().data.account_cals[0].shown = false;
    p.sync(&h);
    assert_eq!(h.kinds(), ["list"]);
}

#[test]
fn a_big_calendar_shows_what_is_near() {
    let day = |n: i64| (today() + Duration::days(n)).format("%Y%m%d").to_string();
    let items: Vec<Item> = (0..3500)
        .map(|i| Item { href: href(&i.to_string()), etag: "1".into(), raw: Some(text(&i.to_string(), "E", OLD).replace("20261228", &day(i % 480 - 80))) })
        .collect();
    let t = std::time::Instant::now();
    let window = crate::ctl_cal::window(today());
    let v = expand(&items[..1000], window, today());
    println!("expanding 1000 events: {:?}", t.elapsed());
    assert_eq!(v.len(), 1000);
    let v = expand(&items, window, today());
    assert_eq!(v.len(), cap());
    let away = |e: &IcsEvent| (e.date.parse::<NaiveDate>().unwrap() - today()).num_days().abs();
    let most = v.iter().map(|(_, e)| away(e)).max().unwrap();
    assert!(v.iter().any(|(_, e)| away(e) == 0) && most < 399, "{most}");
}

// ---- the event sheet ----

fn save(time: &str, title: &str, remind: Option<i32>, cal: &str) -> Change {
    Change::Save { time: Some(time.into()), title: Some(title.into()), remind, cal: Some(cal.into()) }
}

#[test]
fn the_end_moves_with_the_start() {
    assert_eq!(moved_end("09:00", "10:30", "14:00"), "15:30");
    assert_eq!(moved_end("09:00", "12:00", "22:00"), "23:59", "not into the next day");
    assert_eq!(moved_end("09:00", "", "14:00"), "");
    let (p, h) = synced();
    assert_eq!(p.change("A", save("14:00", "A", None, CAL)), Applied::Done);
    assert_eq!((p.event("A").time.as_str(), p.event("A").end.as_str()), ("14:00", "15:00"));
    p.sync(&h);
    assert_eq!((p.event("A").time.as_str(), p.event("A").end.as_str()), ("14:00", "15:00"));
}

#[test]
fn all_day_and_alarms_stay_as_they_are() {
    let (p, h) = synced();
    let alarm = "BEGIN:VALARM\r\nTRIGGER;VALUE=DATE-TIME:20261227T080000Z\r\nACTION:DISPLAY\r\nEND:VALARM\r\nEND:VEVENT";
    h.set("a", &text("a", "Day", LATER).replace("DTSTART:20261228T090000", "DTSTART;VALUE=DATE:20261228").replace("DTEND:20261228T100000", "DTEND;VALUE=DATE:20261229").replace("END:VEVENT", alarm));
    p.sync(&h);
    assert_eq!(p.change("Day", save("00:00", "Free", None, CAL)), Applied::Done);
    p.sync(&h);
    let raw = h.raw("a").unwrap();
    assert!(raw.contains("DTSTART;VALUE=DATE:20261228\r\n") && raw.contains("TRIGGER;VALUE=DATE-TIME:20261227T080000Z") && raw.contains("SUMMARY:Free"));
    assert!(p.event("Free").all_day);
}

#[test]
fn moving_between_calendars() {
    let (p, h) = synced();
    h.cals.borrow_mut().extend(["work", "home"]);
    p.sync(&h);
    // to another one: with all its lines, the new one first
    assert_eq!(p.change("A", save("09:00", "A2", None, "a1/c2")), Applied::Done);
    assert_eq!(p.titles(), ["A2"]);
    p.sync(&h);
    assert_eq!(h.kinds()[..3], ["list", "put", "delete"]);
    settled(&p, &h, &["A2"]);
    let (path, (_, raw)) = h.items.borrow().iter().next().map(|(a, b)| (a.clone(), b.clone())).unwrap();
    assert!(path.starts_with("/cal/home/") && raw.contains("X-NOTE:keep me") && !raw.contains("UID:a\r\n"));
    // to the phone, and back
    assert_eq!(p.change("A2", save("09:00", "A3", None, "")), Applied::Done);
    p.sync(&h);
    assert!(h.items.borrow().is_empty());
    assert_eq!((p.titles(), p.event("A3").cal.as_str()), (vec!["A3".to_string()], ""));
    assert_eq!(p.change("A3", save("09:00", "A4", None, CAL)), Applied::Done);
    p.sync(&h);
    settled(&p, &h, &["A4"]);
}

#[test]
fn every_kind_of_single_event_can_be_changed() {
    let base = text("a", "A", OLD);
    let kinds = [
        base.replace("DTSTART:20261228T090000", "DTSTART;VALUE=DATE:20261228").replace("DTEND:20261228T100000", "DTEND;VALUE=DATE:20261229"),
        base.replace("DTEND:20261228T100000\r\n", ""),
        base.replace("DTEND:20261228T100000", "DURATION:PT45M"),
        base.replace("20261228T090000", "20261228T090000Z").replace("20261228T100000", "20261228T100000Z"),
        base.replace("SUMMARY:A", "SUMMARY:  A\\, b \\n c  \r\nLOCATION: Here "),
        base.replace("SUMMARY:A\r\n", ""),
        base.replace("X-NOTE:keep me", "BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT17M\r\nEND:VALARM"),
    ];
    for raw in kinds {
        let (p, h) = (Phone::new(), Server::default());
        h.set("a", &raw);
        p.sync(&h);
        let e = p.store.borrow().data.events[0].clone();
        assert_eq!(p.save_opened(&e, &e.time, "New", CAL), Ok(Applied::Done), "{raw}");
        assert!(p.sync(&h).toasts.is_empty());
        settled(&p, &h, &["New"]);
    }
}

#[test]
fn what_cannot_be_changed_stays() {
    let (p, _h) = synced();
    let before = (p.titles(), p.queue());
    // no text for it on the phone
    let files = p.files.replace(HashMap::new());
    assert_eq!(p.change("A", save("09:00", "B", None, CAL)), Applied::Refused);
    assert_eq!(p.change("A", Change::Delete), Applied::Refused);
    // not that event's text
    p.files.borrow_mut().insert(CAL.into(), vec![Item { href: href("a"), etag: "1".into(), raw: Some(text("other", "A", OLD)) }]);
    assert_eq!(p.change("A", save("09:00", "B", None, CAL)), Applied::Stale);
    *p.files.borrow_mut() = files;
    // a calendar that is not there
    assert_eq!(p.change("A", save("09:00", "B", None, "a9/c9")), Applied::Refused);
    // read only
    p.store.borrow_mut().data.account_cals[0].writable = false;
    assert_eq!(p.change("A", save("09:00", "B", None, CAL)), Applied::Refused);
    assert_eq!(p.change("A", Change::Delete), Applied::Refused);
    assert!(!add_event(&mut p.store.borrow_mut(), CAL, "2026-12-29", "09:00", "N", 30, ZONE, LATER));
    assert_eq!((p.titles(), p.queue()), before);
}

#[test]
fn a_change_worked_out_on_old_ground_is_done_again() {
    let (p, _h) = synced();
    let e = p.event("A");
    let base = p.files.borrow()[CAL][0].clone();
    let Prepared::Ready(ready) = prepare(&e, Some(&(base.etag, base.raw.unwrap())), &save("09:00", "Slow", None, CAL), None, ZONE, LATER, false) else { panic!() };
    p.rename("A", "Quick");
    assert_eq!(commit(&mut p.store.borrow_mut(), &e, &None, *ready), Applied::Stale);
    assert_eq!(p.titles(), ["Quick"]);
}

#[test]
fn a_calendar_gone_at_the_last_moment() {
    // `queue` says no: the event stays as it was
    let (p, _h) = synced();
    let e = p.event("A");
    let Prepared::Ready(ready) = prepare(&e, Some(&("\"v1\"".into(), text("a", "A", OLD))), &save("09:00", "B", None, CAL), None, ZONE, LATER, false) else { panic!() };
    p.store.borrow_mut().data.account_cals.clear();
    assert_eq!(commit(&mut p.store.borrow_mut(), &e, &None, *ready), Applied::Refused);
    assert_eq!(p.titles(), ["A"]);
}

// ---- the sheet stays open while a sync runs ----

/// "A" opened, then the server has `raw` (None: deleted) and a sync ran
fn opened_then<'a>(raw: Option<String>) -> (Phone, Server<'a>, Event) {
    let (p, h) = synced();
    let was = p.event("A");
    match raw {
        Some(r) => {
            h.set("a", &r);
        }
        None => h.drop_item("a"),
    }
    p.sync(&h);
    (p, h, was)
}
fn at(raw: String, from: &str, to: &str) -> String {
    raw.replace("20261228T090000", from).replace("20261228T100000", to)
}

#[test]
fn a_time_changed_on_the_server_stays_when_only_the_title_was_touched() {
    let (p, h, was) = opened_then(Some(at(text("a", "A", LATER), "20261228T140000", "20261228T150000")));
    assert_eq!(p.save_opened(&was, "09:00", "Mine", CAL), Ok(Applied::Done));
    assert_eq!((p.event("Mine").time.as_str(), p.event("Mine").end.as_str()), ("14:00", "15:00"));
    assert!(p.sync(&h).toasts.is_empty());
    settled(&p, &h, &["Mine"]);
    assert!(h.raw("a").unwrap().contains("T140000"));
}

#[test]
fn the_same_thing_changed_on_both_sides() {
    let (p, h, was) = opened_then(Some(text("a", "Theirs", LATER)));
    assert_eq!(p.save_opened(&was, "09:00", "Mine", CAL), Err(Found::Conflict));
    assert_eq!(p.save_opened(&was, "11:00", "Mine", CAL), Err(Found::Conflict));
    assert!(p.queue().is_empty());
    settled(&p, &h, &["Theirs"]);
    // to the same: no conflict
    assert_eq!(p.save_opened(&was, "11:00", "Theirs", CAL), Ok(Applied::Done));
    p.sync(&h);
    settled(&p, &h, &["Theirs"]);
    assert_eq!(p.event("Theirs").time, "11:00");
}

#[test]
fn different_things_changed_on_both_sides() {
    let (p, h, was) = opened_then(Some(text("a", "Theirs", LATER).replace("X-NOTE", "LOCATION:Hall\r\nX-NOTE")));
    assert_eq!(p.save_opened(&was, "11:00", "A", CAL), Ok(Applied::Done));
    p.sync(&h);
    let e = p.event("Theirs");
    assert_eq!((e.time.as_str(), e.end.as_str(), e.place.as_str()), ("11:00", "12:00", "Hall"));
    settled(&p, &h, &["Theirs"]);
}

#[test]
fn moved_to_another_day_while_open() {
    let (p, h, was) = opened_then(Some(text("a", "A", LATER).replace("20261228T", "20261230T")));
    assert_ne!(p.event("A").id, was.id);
    assert_eq!(p.save_opened(&was, "09:00", "Mine", CAL), Ok(Applied::Done));
    p.sync(&h);
    settled(&p, &h, &["Mine"]);
    assert_eq!(p.event("Mine").date, "2026-12-30");
}

#[test]
fn deleted_while_open() {
    let (p, h, was) = opened_then(None);
    // another event comes: it does not get the old one's place
    h.set("b", &text("b", "Other", OLD));
    p.sync(&h);
    assert_eq!(p.save_opened(&was, "09:00", "Mine", CAL), Err(Found::Gone));
    assert_eq!(p.change_opened(&was, Change::Delete), Err(Found::Gone));
    settled(&p, &h, &["Other"]);
}

#[test]
fn delete_only_what_was_seen() {
    let (p, h, was) = opened_then(Some(at(text("a", "A", LATER), "20261228T140000", "20261228T150000")));
    assert_eq!(p.change_opened(&was, Change::Delete), Err(Found::Conflict));
    settled(&p, &h, &["A"]);
}

#[test]
fn a_new_event_refused_while_open() {
    let (p, h) = synced();
    p.add("New");
    let was = p.event("New");
    h.fail("put", Fault::Status(403));
    p.sync(&h);
    assert_eq!(p.save_opened(&was, "09:00", "Newer", CAL), Ok(Applied::Done));
    assert_eq!(p.event("Newer").cal, "", "it is the phone's now, and only the title was touched");
}

#[test]
fn nothing_touched() {
    let (p, _h) = synced();
    let e = p.event("A");
    assert_eq!(Change::touched(&e, "09:00", " A ", None, CAL), None);
    assert_eq!(Change::touched(&e, "09:00", "B", None, CAL), Some(Change::Save { time: None, title: Some("B".into()), remind: None, cal: None }));
    assert_eq!(Change::touched(&Event { all_day: true, time: String::new(), ..e }, "00:00", "A", None, CAL), None);
}

#[test]
fn a_file_ahead_of_the_list() {
    let (p, _h) = synced();
    p.files.borrow_mut().get_mut(CAL).unwrap()[0] = Item { href: href("a"), etag: "\"v2\"".into(), raw: Some(text("a", "Theirs", LATER)) };
    assert_eq!(p.change("A", save("11:00", "A", None, CAL)), Applied::Stale);
    assert_eq!(p.change("A", Change::Delete), Applied::Stale);
    assert_eq!((p.titles(), p.queue().len()), (vec!["A".to_string()], 0));
}

// ---- moves ----

const HOME_CAL: &str = "a1/c2";

/// "A" in work, and a second calendar "home"
fn two_calendars<'a>() -> (Phone, Server<'a>) {
    let (p, h) = synced();
    h.cals.borrow_mut().extend(["work", "home"]);
    p.sync(&h);
    (p, h)
}
/// ...and one of another account, "shared"
fn two_accounts<'a>() -> (Phone, Server<'a>) {
    let (p, h) = synced();
    {
        let mut s = p.store.borrow_mut();
        s.add_account(Account { kind: "caldav".into(), home: "https://dav.example.test/cal2/".into(), cal: true, ..Default::default() });
    }
    p.sync_as(&h, "a2");
    assert_eq!(p.store.borrow().data.account_cals[1].id, "a2/c2");
    (p, h)
}
fn move_to(p: &Phone, title: &str, cal: &str) {
    let was = p.event(title);
    assert_eq!(p.save_opened(&was, &was.time, title, cal), Ok(Applied::Done));
}
fn there(h: &Server) -> Vec<String> {
    h.items.borrow().keys().map(|k| k.rsplit_once('/').unwrap().0.to_string()).collect()
}

#[test]
fn a_refused_move_is_undone() {
    for status in [403, 404] {
        let (p, h) = two_calendars();
        let before = p.event("A");
        move_to(&p, "A", HOME_CAL);
        h.fail("put", Fault::Status(status));
        assert_eq!(p.sync(&h).toasts, ["“A” could not be moved to home. It is back in work."]);
        assert_eq!(h.count("delete"), 0);
        settled(&p, &h, &["A"]);
        assert_eq!(p.event("A"), before);
        p.sync(&h);
        settled(&p, &h, &["A"]);
    }
}

#[test]
fn a_move_waits_for_its_copy() {
    let (p, h) = two_calendars();
    move_to(&p, "A", HOME_CAL);
    h.fail("put", Fault::Status(500));
    p.sync(&h);
    assert_eq!((h.count("delete"), p.queue().len(), there(&h)), (0, 2, vec!["/cal/work".to_string()]));
    assert_eq!(p.titles(), ["A"]);
    // changed once more: a new number in the queue, the same copy
    p.rename("A", "A2");
    h.fail("put", Fault::Status(500));
    p.sync(&h);
    assert_eq!((h.count("delete"), p.titles()), (0, vec!["A2".to_string()]));
    p.sync(&h);
    settled(&p, &h, &["A2"]);
    assert_eq!(there(&h), ["/cal/home"]);
}

#[test]
fn a_move_to_another_account() {
    let (p, h) = two_accounts();
    move_to(&p, "A", "a2/c2");
    p.sync(&h);
    assert_eq!(h.count("delete"), 0, "the copy is not there yet");
    h.fail("put", Fault::Status(503));
    assert!(p.sync_as(&h, "a2").more.is_empty());
    p.sync(&h);
    assert_eq!((h.count("delete"), there(&h)), (0, vec!["/cal/work".to_string()]));
    let o = p.sync_as(&h, "a2");
    assert_eq!(o.more.into_iter().collect::<Vec<_>>(), ["a1"], "now that one can go");
    p.sync(&h);
    settled(&p, &h, &["A"]);
    assert_eq!(there(&h), ["/cal2/shared"]);
    // refused there
    move_to(&p, "A", CAL);
    h.fail("put", Fault::Status(403));
    p.sync(&h);
    p.sync_as(&h, "a2");
    settled(&p, &h, &["A"]);
    assert_eq!((there(&h), p.event("A").cal), (vec!["/cal2/shared".to_string()], "a2/c2".to_string()));
}

#[test]
fn deleted_after_a_move() {
    // before the copy was sent, and with its answer lost
    for lost in [false, true] {
        let (p, h) = two_calendars();
        move_to(&p, "A", HOME_CAL);
        if lost {
            h.fail("put", Fault::Lost);
            p.sync(&h);
        }
        p.delete("A");
        assert!(p.sync(&h).toasts.is_empty());
        settled(&p, &h, &[]);
    }
}

#[test]
fn moved_again_before_the_copy_was_sent() {
    for (sent, refused) in [(false, false), (false, true), (true, false), (true, true)] {
        let (p, h) = two_accounts();
        h.cals.borrow_mut().extend(["work", "home"]);
        p.sync(&h);
        let home = p.store.borrow().data.account_cals.iter().find(|c| c.name == "home").unwrap().id.clone();
        move_to(&p, "A", &home);
        if sent {
            h.fail("put", Fault::Status(500));
            p.sync(&h);
        }
        move_to(&p, "A", "a2/c2");
        if refused {
            h.fail("put", Fault::Status(403));
        }
        p.sync_as(&h, "a2");
        p.sync(&h);
        settled(&p, &h, &["A"]);
        let end = match (sent, refused) {
            (_, false) => "/cal2/shared",
            // back to where it was before: the first move goes on
            (true, true) => "/cal/home",
            (false, true) => "/cal/work",
        };
        assert_eq!(there(&h), [end], "sent {sent} refused {refused}");
    }
}

#[test]
fn moved_then_taken_back_to_the_phone() {
    let (p, h) = two_calendars();
    move_to(&p, "A", HOME_CAL);
    move_to(&p, "A", "");
    p.sync(&h);
    assert!(there(&h).is_empty() && p.queue().is_empty());
    assert_eq!((p.titles(), p.event("A").cal.as_str()), (vec!["A".to_string()], ""));
    // and from the phone to a calendar that says no
    move_to(&p, "A", HOME_CAL);
    h.fail("put", Fault::Status(403));
    assert_eq!(p.sync(&h).toasts, ["“A” could not be saved to home. It is kept on this phone."]);
    assert_eq!((p.titles(), p.event("A").cal.as_str()), (vec!["A".to_string()], ""));
}

#[test]
fn moved_to_a_calendar_that_goes_away() {
    let (p, h) = two_calendars();
    move_to(&p, "A", HOME_CAL);
    *h.cals.borrow_mut() = vec!["work"];
    assert!(p.sync(&h).toasts.is_empty());
    assert_eq!(p.sync(&h).toasts, ["“A” could not be moved to home. It is back in work."]);
    settled(&p, &h, &["A"]);
    // the account is removed on the phone
    let (p, h) = two_accounts();
    move_to(&p, "A", "a2/c2");
    let _ = p.store.borrow_mut().remove_account("a2");
    assert_eq!(p.event("A").cal, CAL);
    p.sync(&h);
    settled(&p, &h, &["A"]);
}

#[test]
fn a_moved_copy_gets_a_new_address() {
    let (p, h) = two_calendars();
    move_to(&p, "A", HOME_CAL);
    let path = url::Url::parse(&p.event("A").href).unwrap().path().to_string();
    h.set_path(&path, &text("other", "Other", OLD));
    h.fail("put", Fault::None);
    // taken, and the second try does not get there
    h.fail("put", Fault::Status(500));
    p.sync(&h);
    assert_eq!(h.count("delete"), 0);
    p.sync(&h);
    settled(&p, &h, &["A", "Other"]);
    assert_eq!(there(&h), ["/cal/home", "/cal/home"]);
}

#[test]
fn the_phones_own_event_comes_back_when_the_account_is_removed() {
    for steps in 0..3 {
        let (p, _h) = two_calendars();
        p.store.borrow_mut().add_event_full("2026-12-29", "09:00", "Mine", 30);
        move_to(&p, "Mine", CAL);
        if steps > 0 {
            p.rename("Mine", "Mine 2");
        }
        if steps > 1 {
            move_to(&p, "Mine 2", HOME_CAL);
        }
        p.add("New");
        let back = p.store.borrow_mut().remove_account("a1").back;
        let title = if steps == 0 { "Mine" } else { "Mine 2" };
        assert_eq!(back, [p.event(title)]);
        assert_eq!(p.titles(), [title], "what was made in the account goes with it");
        let e = p.event(title);
        assert_eq!((e.cal.as_str(), e.href.as_str()), ("", ""));
        assert!(p.queue().is_empty());
    }
    // once it is on the server it is the account's
    let (p, h) = two_calendars();
    p.store.borrow_mut().add_event_full("2026-12-29", "09:00", "Mine", 30);
    move_to(&p, "Mine", CAL);
    p.sync(&h);
    p.rename("Mine", "Mine 2");
    let _ = p.store.borrow_mut().remove_account("a1");
    assert!(p.titles().is_empty());
}

#[test]
fn a_refused_move_keeps_the_edit_before_it() {
    let (p, h) = two_calendars();
    p.rename("A", "B");
    move_to(&p, "B", HOME_CAL);
    h.fail("put", Fault::Status(403));
    assert_eq!(p.sync(&h).toasts.len(), 1);
    p.sync(&h);
    settled(&p, &h, &["B"]);
    assert_eq!(there(&h), ["/cal/work"]);
}

#[test]
fn moved_while_its_edit_is_on_the_way() {
    for refused in [false, true] {
        let (p, h) = two_calendars();
        let p = std::rc::Rc::new(p);
        p.rename("A", "B");
        let q = p.clone();
        *h.during.borrow_mut() = Some(("put", Box::new(move || move_to(&q, "B", HOME_CAL))));
        if refused {
            h.fail("put", Fault::None);
            h.fail("put", Fault::Status(403));
        }
        p.sync(&h);
        p.sync(&h);
        settled(&p, &h, &["B"]);
        assert_eq!(there(&h), [if refused { "/cal/work" } else { "/cal/home" }]);
    }
}

#[test]
fn edits_made_with_or_after_a_move_go_up_where_it_was() {
    // (the Save that moves it, one after it), and what it is in the end
    let ways = [
        (("09:00", "A"), Some(("09:00", "A2")), ("09:00", "10:00", "A2")),
        (("09:00", "A"), Some(("14:00", "A")), ("14:00", "15:00", "A")),
        (("14:00", "A2"), None, ("14:00", "15:00", "A2")),
        (("14:00", "A"), Some(("14:00", "A3")), ("14:00", "15:00", "A3")),
    ];
    for ((time, title), after, (start, end, last)) in ways {
        for before in [false, true] {
            for gone in [false, true] {
                let (p, h) = two_calendars();
                let mut was = p.event("A");
                if before {
                    // an edit that was waiting already, of the reminder
                    assert_eq!(p.change("A", Change::Save { time: None, title: None, remind: Some(60), cal: None }), Applied::Done);
                    was = p.event("A");
                }
                assert_eq!(p.save_opened(&was, time, title, HOME_CAL), Ok(Applied::Done));
                if let Some((time, new)) = after {
                    let was = p.event(title);
                    assert_eq!(p.save_opened(&was, time, new, HOME_CAL), Ok(Applied::Done));
                }
                if gone {
                    *h.cals.borrow_mut() = vec!["work"];
                    assert!(p.sync(&h).toasts.is_empty());
                } else {
                    h.fail("put", Fault::Status(403));
                }
                assert_eq!(p.sync(&h).toasts, [format!("“{last}” could not be moved to home. It is back in work.")]);
                let e = p.event(last);
                assert_eq!((e.cal.as_str(), e.href.as_str(), e.uid.as_str(), e.time.as_str(), e.end.as_str()), (CAL, was.href.as_str(), "a", start, end));
                settled(&p, &h, &[last]);
                assert_eq!(there(&h), ["/cal/work"]);
                let raw = h.raw("a").unwrap();
                assert!(raw.contains(&format!("T{}00", start.replace(':', ""))) && raw.contains("X-NOTE:keep me") && raw.contains("UID:a\r\n"));
                assert_eq!(raw.contains("PT1H") || raw.contains("PT60M"), before, "{raw}");
                assert_eq!(h.count("delete"), 0);
            }
        }
    }
}

#[test]
fn an_edit_after_a_move_to_another_account() {
    for removed in [false, true] {
        let (p, h) = two_accounts();
        move_to(&p, "A", "a2/c2");
        p.rename("A", "A2");
        if removed {
            let r = p.store.borrow_mut().remove_account("a2");
            assert_eq!(r.cals, ["a2/c2"]);
            assert_eq!(r.back, [p.event("A2")]);
        } else {
            h.fail("put", Fault::Status(403));
            let o = p.sync_as(&h, "a2");
            assert_eq!(o.more.into_iter().collect::<Vec<_>>(), ["a1"], "the edit can go up there");
        }
        assert_eq!(p.event("A2").cal, CAL);
        assert!(p.sync(&h).toasts.is_empty());
        settled(&p, &h, &["A2"]);
    }
}

#[test]
fn an_edit_after_the_second_of_two_moves() {
    let (p, h) = two_accounts();
    h.cals.borrow_mut().extend(["work", "home"]);
    p.sync(&h);
    let home = p.store.borrow().data.account_cals.iter().find(|c| c.name == "home").unwrap().id.clone();
    move_to(&p, "A", &home);
    h.fail("put", Fault::Status(500));
    p.sync(&h);
    move_to(&p, "A", "a2/c2");
    p.rename("A", "A2");
    h.fail("put", Fault::Status(403));
    p.sync_as(&h, "a2");
    assert_eq!(p.event("A2").cal, home);
    p.sync(&h);
    settled(&p, &h, &["A2"]);
    assert_eq!(there(&h), ["/cal/home"]);
}

#[test]
fn an_edit_after_a_second_move_made_while_the_first_was_on_its_way() {
    for refused in [false, true] {
        let (p, h) = two_accounts();
        h.cals.borrow_mut().extend(["work", "home"]);
        p.sync(&h);
        let home = p.store.borrow().data.account_cals.iter().find(|c| c.name == "home").unwrap().id.clone();
        let p = std::rc::Rc::new(p);
        move_to(&p, "A", &home);
        // the copy gets to "home", and is moved on before the answer
        let q = p.clone();
        *h.during.borrow_mut() = Some(("put", Box::new(move || move_to(&q, "A", "a2/c2"))));
        p.sync(&h);
        p.rename("A", "A2");
        h.fail("put", Fault::Status(403));
        p.sync_as(&h, "a2");
        let e = p.event("A2");
        assert_eq!(e.cal, home, "one step back, with the edit");
        assert!(p.queue().iter().all(|w| w.moved.is_none()), "the event is safe in home: the original in work can go");
        if refused {
            h.fail("put", Fault::Status(403));
        }
        p.sync(&h);
        p.sync(&h);
        settled(&p, &h, &[if refused { "A" } else { "A2" }]);
        assert_eq!(there(&h), ["/cal/home"], "refused {refused}");
    }
}

#[test]
fn an_edit_with_the_move_while_another_is_on_its_way() {
    for shy in [false, true] {
        let (p, h) = two_calendars();
        h.shy.set(shy);
        let p = std::rc::Rc::new(p);
        p.rename("A", "B");
        let q = p.clone();
        *h.during.borrow_mut() = Some(("put", Box::new(move || {
            let was = q.event("B");
            assert_eq!(q.save_opened(&was, "14:00", "B2", HOME_CAL), Ok(Applied::Done));
        })));
        h.fail("put", Fault::None);
        h.fail("put", Fault::Status(403));
        assert_eq!(p.sync(&h).toasts.len(), 1);
        settled(&p, &h, &["B2"]);
        assert!(h.raw("a").unwrap().contains("T140000"));
    }
}

#[test]
fn a_server_copy_changed_during_an_undone_move_wins() {
    let (p, h) = two_calendars();
    move_to(&p, "A", HOME_CAL);
    p.rename("A", "A2");
    h.set("a", &text("a", "Theirs", LATER));
    h.fail("put", Fault::Status(403));
    assert_eq!(p.sync(&h).toasts.len(), 2);
    settled(&p, &h, &["Theirs"]);
}

#[test]
fn the_phones_event_keeps_edits_made_after_the_move() {
    let (p, h) = two_calendars();
    p.store.borrow_mut().add_event_full("2026-12-29", "09:00", "Mine", 30);
    let was = p.event("Mine");
    assert_eq!(p.save_opened(&was, "11:00", "Mine 2", CAL), Ok(Applied::Done));
    p.rename("Mine 2", "Mine 3");
    h.fail("put", Fault::Status(403));
    p.sync(&h);
    let e = p.event("Mine 3");
    assert_eq!((e.cal.as_str(), e.time.as_str()), ("", "11:00"));
}

// ---- whose version is it ----

/// Another client moves the event, or adds a note, and leaves SEQUENCE
/// and DTSTAMP alone
fn foreign(h: &Server, from: &str, to: &str) {
    let raw = h.raw("a").unwrap();
    assert!(raw.contains(from), "{raw}");
    h.set("a", &raw.replace(from, to));
}

#[test]
fn a_foreign_edit_with_our_version_is_not_ours() {
    for what in ["retry", "edit", "delete"] {
        for theirs in [("T140000", "T160000"), ("SUMMARY:B", "SUMMARY:Theirs")] {
            let (p, h) = synced();
            let was = p.event("A");
            assert_eq!(p.save_opened(&was, "14:00", "B", CAL), Ok(Applied::Done));
            h.fail("put", Fault::Lost);
            p.sync(&h);
            foreign(&h, theirs.0, theirs.1);
            match what {
                "edit" => p.rename("B", "C"),
                "delete" => p.delete("B"),
                _ => {}
            }
            assert_eq!(p.sync(&h).toasts.len(), 1, "{what}");
            settled(&p, &h, &[if theirs.0 == "T140000" { "B" } else { "Theirs" }]);
            assert!(h.raw("a").unwrap().contains(theirs.1), "{what}");
            assert_eq!(p.event(if theirs.0 == "T140000" { "B" } else { "Theirs" }).time, if theirs.0 == "T140000" { "16:00" } else { "14:00" });
        }
    }
}

#[test]
fn a_delete_never_takes_somebodys_notes_along() {
    for line in ["DESCRIPTION:bring the keys", "ATTENDEE;CN=Bo:mailto:bo@example.test"] {
        for lost in [false, true] {
            let (p, h) = synced();
            if lost {
                p.rename("A", "B");
                h.fail("put", Fault::Lost);
                p.sync(&h);
            }
            let title = if lost { "B" } else { "A" };
            foreign(&h, "X-NOTE", &format!("{line}\r\nX-NOTE"));
            p.delete(title);
            assert_eq!(p.sync(&h).toasts, [format!("“{title}” was changed on the server. The server copy is kept.")]);
            settled(&p, &h, &[title]);
            assert!(h.raw("a").unwrap().contains(line));
        }
    }
    // an edit goes onto their text: nothing is lost
    let (p, h) = synced();
    foreign(&h, "X-NOTE", "DESCRIPTION:bring the keys\r\nX-NOTE");
    p.rename("A", "B");
    assert!(p.sync(&h).toasts.is_empty());
    settled(&p, &h, &["B"]);
    assert!(h.raw("a").unwrap().contains("DESCRIPTION:bring the keys"));
}

#[test]
fn only_an_edit_goes_by_what_the_user_sees() {
    // the server put its own stamp on what we sent, the answer was lost
    let (p, h) = synced();
    p.rename("A", "B");
    h.fail("put", Fault::Lost);
    p.sync(&h);
    foreign(&h, "SEQUENCE:1", "SEQUENCE:7");
    p.delete("B");
    assert_eq!(p.sync(&h).toasts.len(), 1);
    settled(&p, &h, &["B"]);
}

#[test]
fn our_own_version_and_always_412_is_told_once() {
    for delete in [false, true] {
        let (p, h) = synced();
        let kind = if delete { "delete" } else { "put" };
        if delete {
            p.delete("A");
        } else {
            p.rename("A", "B");
        }
        let mut told = Vec::new();
        for _ in 0..3 {
            h.fail(kind, Fault::Status(412));
            h.fail(kind, Fault::Status(412));
            told.extend(p.sync(&h).toasts);
            assert_eq!(p.queue().len(), 1);
        }
        let text = if delete { "The server does not delete “A” yet. It is tried again." } else { "The server does not take “B” yet. It is kept on this phone and tried again." };
        assert_eq!(told, [text]);
        p.sync(&h);
        settled(&p, &h, if delete { &[] } else { &["B"] });
    }
}

#[test]
fn a_file_with_somebody_elses_version_is_no_proof() {
    let (p, h) = synced();
    p.files.borrow_mut().get_mut(CAL).unwrap()[0].etag.clear();
    p.rename("A", "Mine");
    // a sync brought theirs into the file while the change waited
    let raw = text("a", "Theirs", LATER);
    h.set("a", &raw);
    p.files.borrow_mut().get_mut(CAL).unwrap()[0].raw = Some(raw);
    assert_eq!(p.sync(&h).toasts.len(), 1);
    settled(&p, &h, &["Theirs"]);
    // the same for a delete
    p.files.borrow_mut().get_mut(CAL).unwrap()[0].etag.clear();
    p.delete("Theirs");
    h.set("a", &text("a", "Newest", "20261226T130000Z"));
    assert_eq!(p.sync(&h).toasts.len(), 1);
    settled(&p, &h, &["Newest"]);
}

#[test]
fn a_weak_etag_is_none() {
    let edit = put("a", "W/\"1\"", false);
    let h = Script::new(&[(204, "")]);
    upload(&h, URL, &edit);
    assert_eq!(h.1.borrow()[0].header("If-Match"), "*");
    let (p, h) = synced();
    p.files.borrow_mut().get_mut(CAL).unwrap()[0].etag = "W/\"v1\"".into();
    p.rename("A", "B");
    p.sync(&h);
    assert_eq!(h.kinds()[..3], ["list", "get", "put"]);
    settled(&p, &h, &["B"]);
}

#[test]
fn our_own_version_with_the_servers_stamp() {
    let (p, h) = synced();
    p.rename("A", "B");
    h.fail("put", Fault::Lost);
    p.sync(&h);
    // the server wrote its own stamp and number on what we sent
    let raw = h.raw("a").unwrap();
    let v = ics::version(&raw, "a").unwrap();
    let stamp = v.rsplit(' ').next().unwrap().to_string();
    h.set("a", &raw.replace(&stamp, "20270101T000000Z").replace("SEQUENCE:1", "SEQUENCE:7"));
    p.rename("B", "C");
    assert!(p.sync(&h).toasts.is_empty());
    settled(&p, &h, &["C"]);
}

#[test]
fn no_etag_and_somebody_else_between_two_edits() {
    let (p, h) = synced();
    let (p, h) = (std::rc::Rc::new(p), std::rc::Rc::new(h));
    h.shy.set(true);
    p.rename("A", "B");
    let (q, srv) = (p.clone(), h.clone());
    *h.during.borrow_mut() = Some(("put", Box::new(move || {
        q.rename("B", "C");
        // same event for us, one line more
        let raw = srv.raw("a").unwrap();
        srv.set("a", &raw.replace("X-NOTE", "X-MORE:1\r\nX-NOTE").replace("SEQUENCE:1", "SEQUENCE:2"));
    })));
    assert!(p.sync(&h).toasts.is_empty());
    settled(&p, &h, &["C"]);
    assert!(h.raw("a").unwrap().contains("X-MORE:1"));
}

// ---- what stops an account ----

#[test]
fn one_bad_item_does_not_hold_up_the_rest() {
    for status in [500, 502, 423] {
        let (p, h) = synced();
        p.rename("A", "B");
        p.add("New");
        h.set("c", &text("c", "Theirs", OLD));
        h.fail("put", Fault::Status(status));
        let o = p.sync(&h);
        assert_eq!(o.error.as_deref(), Some("The server did not answer"));
        assert_eq!(p.account().error, "The server did not answer");
        assert_eq!((h.count("put"), p.queue().len()), (2, 1));
        assert_eq!(p.titles(), ["B", "New", "Theirs"]);
        assert_eq!(p.sync(&h).error, None);
        settled(&p, &h, &["B", "New", "Theirs"]);
    }
}

#[test]
fn a_failed_read_keeps_one_item_only() {
    let (p, h) = synced();
    p.rename("A", "Mine");
    p.add("New");
    h.set("a", &text("a", "Theirs", LATER));
    h.fail("get", Fault::Status(500));
    let o = p.sync(&h);
    assert!(o.toasts.is_empty() && o.error.is_some());
    assert_eq!((h.count("put"), p.queue().len(), p.titles()), (2, 1, vec!["Mine".to_string(), "New".to_string()]));
    p.sync(&h);
    settled(&p, &h, &["New", "Theirs"]);
}

#[test]
fn a_connection_that_breaks_twice_is_gone() {
    let (p, h) = synced();
    for t in ["N1", "N2", "N3"] {
        p.add(t);
    }
    h.fail("put", Fault::Lost);
    h.fail("put", Fault::Lost);
    assert!(p.sync(&h).error.is_some());
    assert_eq!(h.kinds(), ["list", "put", "put"]);
    assert_eq!(p.queue().len(), 3);
    p.sync(&h);
    settled(&p, &h, &["A", "N1", "N2", "N3"]);
}

// ---- calendars that go away, and the rest ----

#[test]
fn changes_for_a_calendar_that_is_gone() {
    let (p, h) = synced();
    h.set("b", &text("b", "B", OLD));
    h.set("c", &text("c", "C", OLD));
    p.sync(&h);
    p.rename("A", "A2");
    p.delete("B");
    *h.cals.borrow_mut() = vec!["home"];
    assert!(p.sync(&h).toasts.is_empty());
    assert_eq!(p.sync(&h).toasts, ["The calendar of “A2” is no longer on the server. The event is kept on this phone.", "“B” could not be removed from work: that calendar is no longer on the server."]);
    assert_eq!((p.titles(), p.event("A2").cal.as_str()), (vec!["A2".to_string()], ""));
    assert!(p.queue().is_empty());
}

// ---- nothing new ----

#[test]
fn nothing_new_is_no_work() {
    let (p, h) = synced();
    h.set("b", &text("b", "B", OLD));
    h.cals.borrow_mut().extend(["work", "home"]);
    for _ in 0..2 {
        p.sync(&h);
    }
    let did = |f: &dyn Fn()| {
        let saves = p.store.borrow().saves.get();
        (p.writes.set(0), p.shows.set(0));
        f();
        (p.store.borrow().saves.get() - saves, p.writes.get(), p.shows.get())
    };
    assert_eq!(did(&|| assert!(p.sync(&h).error.is_none())), (1, 0, 0), "only when it was");
    assert!(p.account().last_sync > 1000);
    // the new token alone
    h.log.borrow_mut().push("/other/x.ics".into());
    let token = p.cal().sync_token;
    let (saves, writes, shows) = did(&|| assert!(p.sync(&h).error.is_none()));
    assert_ne!(p.cal().sync_token, token);
    assert!(saves <= 3 && (writes, shows) == (0, 0), "{saves} {writes} {shows}");
    // another zone, another day: the times and the window are others
    let again = |zone: &str, day: &str| did(&|| assert!(run_account(&h, &p, "a1", zone, day.parse().unwrap(), 9000).error.is_none())).2;
    assert!(again("Europe/Rome", "2026-12-26") > 0);
    assert_eq!(again("Europe/Rome", "2026-12-26"), 0);
    assert!(again("Europe/Rome", "2026-12-27") > 0);
    assert_eq!(again("Europe/Rome", "2026-12-27"), 0);
}

#[test]
fn a_file_ahead_of_the_list_is_shown() {
    // the shell stopped after the file was written, before the store was
    let (p, h) = synced();
    p.sync(&h);
    let (events, cal) = (p.store.borrow().data.events.clone(), p.cal());
    h.set("b", &text("b", "B", OLD));
    p.sync(&h);
    {
        let mut s = p.store.borrow_mut();
        (s.data.events, s.data.account_cals[0]) = (events, cal);
    }
    assert_eq!(p.titles(), ["A"]);
    p.sync(&h);
    assert_eq!(p.titles(), ["A", "B"]);
}

#[test]
fn an_event_that_comes_back_is_the_servers() {
    let (p, h) = two_calendars();
    let sync = || run_account(&h, &p, "a1", "Europe/Rome", today(), 9000);
    sync();
    move_to(&p, "A", HOME_CAL);
    // the file takes this, the list does not: its delete waits
    h.set("a", &text("a", "Theirs", LATER));
    h.fail("put", Fault::Status(500));
    sync();
    assert_eq!(p.titles(), ["A"]);
    h.fail("put", Fault::Status(403));
    assert_eq!(sync().toasts.len(), 1);
    assert_eq!((p.titles(), p.event("Theirs").cal.as_str()), (vec!["Theirs".to_string()], CAL));
}

#[test]
fn removed_with_the_last_answer() {
    struct Goes<'a>(&'a dyn Http, &'a Phone);
    impl Http for Goes<'_> {
        fn send(&self, method: &str, url: &str, headers: &[(&str, &str)], body: &str) -> Result<Resp, String> {
            let r = self.0.send(method, url, headers, body);
            self.1.gone.set(self.1.gone.get() || body.contains("multiget"));
            r
        }
    }
    // the first sync: no token yet that an erase would have changed
    let (p, h) = (Phone::new(), Server::default());
    h.set("a", &text("a", "A", OLD));
    run_account(&Goes(&h, &p), &p, "a1", ZONE, today(), 9000);
    assert!(p.gone.get());
    assert_eq!((p.titles(), p.files.borrow().len()), (vec![], 0));
}

#[test]
fn removed_while_a_calendar_is_read() {
    /// the Calendar goes with the first REPORT
    struct Goes<'a>(&'a dyn Http, &'a Phone);
    impl Http for Goes<'_> {
        fn send(&self, method: &str, url: &str, headers: &[(&str, &str)], body: &str) -> Result<Resp, String> {
            let r = self.0.send(method, url, headers, body);
            self.1.gone.set(self.1.gone.get() || method == "REPORT");
            r
        }
    }
    let (p, h) = synced();
    h.set("b", &text("b", "B", OLD));
    let (before, token) = (h.kinds().len(), p.cal().sync_token);
    let o = run_account(&Goes(&h, &p), &p, "a1", ZONE, today(), 9000);
    assert_eq!(h.kinds()[before..], ["list", "delta"], "not what is new");
    assert_eq!((o.error, o.next, p.account().error, p.cal().sync_token), (None, Pause::None, String::new(), token));
    // there again
    p.gone.set(false);
    p.sync(&h);
    assert_eq!(p.event("B").title, "B");
}

#[test]
fn a_panic_stops_one_account_only() {
    struct Bad;
    impl Http for Bad {
        fn send(&self, _: &str, _: &str, _: &[(&str, &str)], _: &str) -> Result<Resp, String> {
            panic!("nobody thought of this")
        }
    }
    let (p, h) = two_accounts();
    p.rename("A", "A2");
    let o = run_guarded(&Bad, &p, "a1", ZONE, today(), 9000);
    assert_eq!((o.error.as_deref(), o.next), (Some("Something in this account could not be read"), Pause::Failed));
    assert_eq!(p.account().error, "Something in this account could not be read");
    assert_eq!(p.queue().len(), 1, "the change still waits");
    assert_eq!(run_guarded(&h, &p, "a2", ZONE, today(), 9000).error, None);
    assert_eq!(run_guarded(&h, &p, "a1", ZONE, today(), 9000).error, None);
    settled(&p, &h, &["A2"]);
}

#[test]
fn what_the_next_sync_waits_for() {
    for (fault, next) in [(Fault::Status(401), Pause::Password), (Fault::Status(503), Pause::Failed), (Fault::Status(429), Pause::Failed), (Fault::Status(500), Pause::Failed), (Fault::Down, Pause::Failed), (Fault::Lost, Pause::Failed), (Fault::None, Pause::None)] {
        let (p, h) = synced();
        h.fail("list", fault);
        assert_eq!(p.sync(&h).next, next);
    }
    // the queue and the calendars say it too
    let (p, h) = synced();
    h.fail("delta", Fault::Status(401));
    assert_eq!(p.sync(&h).next, Pause::Password);
    p.rename("A", "A2");
    h.fail("put", Fault::Status(401));
    assert_eq!(p.sync(&h).next, Pause::Password);
    assert_eq!(p.sync(&h).next, Pause::None);
    // a calendar that is missing, a new event the server does not take yet
    let (p, h) = three_waiting();
    h.lists.borrow_mut().push_back(vec!["home"]);
    assert_eq!(p.sync(&h).next, Pause::Short);
    let (p, h) = synced();
    p.add("New");
    h.fail("put", Fault::Status(412));
    h.fail("put", Fault::Status(412));
    assert_eq!(p.sync(&h).next, Pause::Short);
    // the screen went off
    p.left.set(2);
    assert_eq!(p.sync(&h).next, Pause::None);
}

#[test]
fn a_second_look_comes_later() {
    let (p, h) = three_waiting();
    *h.cals.borrow_mut() = vec!["home"];
    let at = |t: i64| run_account(&h, &p, "a1", ZONE, today(), t).toasts.len();
    assert_eq!(at(10_000), 0);
    assert_eq!(at(10_060), 0, "one fault of the server can last a minute");
    assert_eq!(at(10_299), 0);
    // the clock was set back: from there again
    assert_eq!(at(500), 0);
    assert_eq!(at(700), 0);
    assert_eq!(p.queue().len(), 3);
    assert_eq!(at(800), 3);
}

#[test]
fn an_event_with_no_length_moves_as_it_is() {
    let (p, h) = two_calendars();
    h.set("z", &text("z", "Z", OLD).replace("DTEND:20261228T100000", "DTEND:20261228T090000"));
    p.sync(&h);
    assert_eq!(p.event("Z").end, "");
    move_to(&p, "Z", HOME_CAL);
    assert_eq!(p.event("Z").end, "", "the copy has none either");
    p.sync(&h);
    assert_eq!(p.event("Z").end, "");
}

// ---- calendars missing from a list ----

/// The shell starts again: the store as it is on the card
fn restart(p: &Phone) {
    let text = serde_json::to_string(&p.store.borrow().data).unwrap();
    *p.store.borrow_mut() = Store::memory(serde_json::from_str(&text).unwrap());
}

/// "A" and "B" in work, with an edit, a delete and a new event waiting
fn three_waiting<'a>() -> (Phone, Server<'a>) {
    let (p, h) = synced();
    h.set("b", &text("b", "B", OLD));
    p.sync(&h);
    p.rename("A", "A2");
    p.delete("B");
    p.add("New");
    (p, h)
}
fn sent(h: &Server) -> usize {
    h.count("put") + h.count("delete")
}

#[test]
fn a_delete_not_found_and_then_no_look() {
    for moved in [false, true] {
        for f in [Fault::Lost, Fault::Down, Fault::Status(500), Fault::Status(403), Fault::TooBig] {
            let (p, h) = if moved { two_calendars() } else { synced() };
            if moved {
                move_to(&p, "A", HOME_CAL);
            } else {
                p.delete("A");
            }
            h.fail("delete", Fault::Status(404));
            h.fail("get", f);
            let o = p.sync(&h);
            assert!(o.error.is_some() && o.toasts.is_empty(), "{:?}", o.toasts);
            assert_eq!(p.queue().iter().map(|q| q.op.as_str()).collect::<Vec<_>>(), [DELETE], "it is still to be done");
            h.faults.borrow_mut().clear();
            assert!(p.sync(&h).error.is_none());
            settled(&p, &h, if moved { &["A"] } else { &[] });
        }
    }
}

#[test]
fn no_calendar_at_all_in_the_list() {
    let (p, h) = three_waiting();
    for _ in 0..3 {
        h.lists.borrow_mut().push_back(vec![]);
        let o = p.sync(&h);
        assert_eq!((o.error.as_deref(), o.toasts.len()), (Some("The server lists no calendars for this account"), 0));
        assert_eq!(p.account().error, "The server lists no calendars for this account");
        assert_eq!((sent(&h), p.queue().len(), p.titles()), (0, 3, vec!["A2".to_string(), "New".to_string()]));
        restart(&p);
    }
    let o = p.sync(&h);
    assert_eq!((o.error, o.toasts.len()), (None, 0));
    settled(&p, &h, &["A2", "New"]);
}

#[test]
fn missing_from_one_list() {
    let (p, h) = three_waiting();
    for _ in 0..2 {
        h.lists.borrow_mut().push_back(vec!["home"]);
        let o = p.sync(&h);
        assert_eq!((o.error, o.toasts.len()), (None, 0));
        assert_eq!((sent(&h), p.queue().len(), p.titles()), (0, 3, vec!["A2".to_string(), "New".to_string()]));
        restart(&p);
        // a list that fails, or has nothing in it, says neither
        h.fail("list", Fault::Status(500));
        assert!(p.sync(&h).toasts.is_empty());
        h.lists.borrow_mut().push_back(vec![]);
        assert!(p.sync(&h).toasts.is_empty());
        assert_eq!((sent(&h), p.queue().len()), (0, 3));
        // it is back, but the server is busy: the next one missing is
        // a first one again
        h.fail("put", Fault::Status(503));
        assert!(p.sync(&h).toasts.is_empty());
        assert_eq!(p.queue().len(), 3);
    }
    assert!(p.sync(&h).toasts.is_empty());
    settled(&p, &h, &["A2", "New"]);
}

#[test]
fn missing_from_two_lists() {
    let (p, h) = three_waiting();
    *h.cals.borrow_mut() = vec!["home"];
    assert!(p.sync(&h).toasts.is_empty());
    restart(&p);
    // changed again meanwhile: the last one counts
    p.rename("A2", "A3");
    assert_eq!(p.sync(&h).toasts.len(), 3);
    assert_eq!((p.titles(), p.queue().len(), sent(&h)), (vec!["A3".to_string(), "New".to_string()], 0, 0));
    assert!(["A3", "New"].iter().all(|t| p.event(t).cal.is_empty()));
    assert!(!p.files.borrow().contains_key(CAL));
    assert_eq!(p.store.borrow().data.account_cals.iter().map(|c| c.name.clone()).collect::<Vec<_>>(), ["home"]);
}

#[test]
fn two_lists_in_one_sync_count_once() {
    // it goes just after the first list of the sync
    let (p, h) = synced();
    p.rename("A", "A2");
    *h.cals.borrow_mut() = vec!["home"];
    h.lists.borrow_mut().push_back(vec!["work", "home"]);
    h.fail("put", Fault::Status(409));
    h.fail("get", Fault::Status(404));
    assert!(p.sync(&h).toasts.is_empty());
    assert_eq!((h.count("list"), p.queue().len()), (2, 1));
    assert_eq!(p.sync(&h).toasts, ["The calendar of “A2” is no longer on the server. The event is kept on this phone."]);
    // missing already, and another one is found gone while sending
    let (p, h) = two_calendars();
    assert!(add_event(&mut p.store.borrow_mut(), HOME_CAL, "2026-12-29", "09:00", "Other", 30, ZONE, LATER));
    p.rename("A", "A2");
    h.lists.borrow_mut().extend([vec!["home"], vec!["third"]]);
    h.fail("put", Fault::Status(409));
    h.fail("get", Fault::Status(404));
    assert!(p.sync(&h).toasts.is_empty());
    assert_eq!((h.count("list"), p.queue().len()), (2, 2));
    p.sync(&h);
    assert_eq!(p.titles(), ["A2", "Other"]);
    assert!(p.queue().is_empty() && p.event("A2").cal == CAL && p.event("Other").cal == HOME_CAL);
}

#[test]
fn moved_out_of_a_missing_calendar() {
    const TOLD: &str = "“A” could not be removed from work: that calendar is no longer on the server.";
    // the copy got there, or it still waits: the old one stays behind
    for waits in [false, true] {
        let (p, h) = two_calendars();
        *h.cals.borrow_mut() = vec!["home"];
        move_to(&p, "A", HOME_CAL);
        if waits {
            h.fail("put", Fault::Status(500));
        }
        assert!(p.sync(&h).toasts.is_empty());
        assert_eq!(h.count("delete"), 0);
        assert_eq!(p.sync(&h).toasts, [TOLD]);
        assert_eq!((p.titles(), p.queue().len(), p.event("A").cal.as_str()), (vec!["A".to_string()], 0, HOME_CAL));
        assert_eq!(there(&h), ["/cal/home", "/cal/work"]);
    }
    // moved while it was held already, and then it is back
    let (p, h) = two_calendars();
    p.rename("A", "A2");
    h.lists.borrow_mut().push_back(vec!["home"]);
    p.sync(&h);
    move_to(&p, "A2", HOME_CAL);
    assert!(p.sync(&h).toasts.is_empty());
    settled(&p, &h, &["A2"]);
    assert_eq!(there(&h), ["/cal/home"]);
}

#[test]
fn erased_or_removed_while_a_calendar_is_missing() {
    let (p, h) = three_waiting();
    h.lists.borrow_mut().push_back(vec!["home"]);
    p.sync(&h);
    p.store.borrow_mut().data.wipe_calendar(false);
    p.add("Later");
    h.lists.borrow_mut().push_back(vec!["home"]);
    assert!(p.sync(&h).toasts.is_empty(), "the first time since");
    assert_eq!((p.titles(), p.queue().len()), (vec!["Later".to_string()], 1));
    let _ = p.store.borrow_mut().remove_account("a1");
    assert!(p.titles().is_empty() && p.queue().is_empty() && p.store.borrow().data.account_cals.is_empty());
}

#[test]
fn nothing_is_sent_without_a_list() {
    let (p, h) = three_waiting();
    h.fail("list", Fault::Status(500));
    let o = p.sync(&h);
    assert_eq!((o.error.as_deref(), o.toasts.len()), (Some("The server did not answer"), 0));
    assert_eq!((sent(&h), p.queue().len()), (0, 3));
    assert_eq!(p.sync(&h).error, None);
    settled(&p, &h, &["A2", "New"]);
}

#[test]
fn a_409_and_then_no_look() {
    for f in [Fault::Lost, Fault::Status(500), Fault::Status(403)] {
        let (p, h) = synced();
        p.rename("A", "A2");
        h.fail("put", Fault::Status(409));
        h.fail("get", f);
        let o = p.sync(&h);
        assert!(o.error.is_some() && o.toasts.is_empty(), "{:?}", o.toasts);
        assert_eq!((p.queue().len(), p.titles()), (1, vec!["A2".to_string()]));
        assert_eq!(p.sync(&h).error, None);
        settled(&p, &h, &["A2"]);
    }
}

#[test]
fn a_calendar_in_the_servers_trash() {
    // Nextcloud still takes changes for it: they would be gone with it
    let (p, h) = synced();
    h.set("b", &text("b", "B", OLD));
    p.sync(&h);
    p.rename("A", "A2");
    p.delete("B");
    p.add("New");
    *h.cals.borrow_mut() = vec!["home"];
    assert!(p.sync(&h).toasts.is_empty());
    assert_eq!((sent(&h), h.count("list")), (0, 1));
    let o = p.sync(&h);
    assert_eq!(o.toasts, ["The calendar of “A2” is no longer on the server. The event is kept on this phone.", "“B” could not be removed from work: that calendar is no longer on the server.", "“New” could not be saved to work. It is kept on this phone."]);
    assert_eq!((p.titles(), p.queue().len(), o.error), (vec!["A2".to_string(), "New".to_string()], 0, None));
    assert_eq!(h.count("put") + h.count("delete"), 0);
    assert_eq!(h.count("list"), 1);
}

#[test]
fn no_calendar_can_be_a_409() {
    // Radicale, when the list of calendars did not say it before
    let (p, h) = synced();
    p.rename("A", "A2");
    *h.cals.borrow_mut() = vec!["home"];
    h.lists.borrow_mut().push_back(vec!["work", "home"]);
    h.fail("put", Fault::Status(409));
    h.fail("get", Fault::Status(404));
    assert!(p.sync(&h).toasts.is_empty());
    assert_eq!(p.sync(&h).toasts, ["The calendar of “A2” is no longer on the server. The event is kept on this phone."]);
    assert_eq!((p.titles(), p.queue().len()), (vec!["A2".to_string()], 0));
    // the calendar is there: the server does not want the change
    let (p, h) = synced();
    p.rename("A", "A2");
    h.fail("put", Fault::Status(409));
    assert_eq!(p.sync(&h).toasts, ["“A2” could not be changed on the server."]);
    settled(&p, &h, &["A"]);
}

#[test]
fn a_delete_that_is_not_allowed_can_be_a_404() {
    // Nextcloud, a shared calendar that became read only
    let (p, h) = synced();
    p.delete("A");
    h.fail("delete", Fault::Status(404));
    let o = p.sync(&h);
    assert_eq!((o.toasts, o.error), (vec!["“A” could not be changed on the server.".to_string()], None));
    settled(&p, &h, &["A"]);
}

#[test]
fn deleted_on_a_server_that_does_not_say_so() {
    // our own delete, whose answer was lost
    let (p, h) = synced();
    h.mute.set(true);
    p.delete("A");
    h.fail("delete", Fault::Lost);
    p.sync(&h);
    let o = p.sync(&h);
    assert_eq!((o.toasts.len(), o.error), (0, None));
    settled(&p, &h, &[]);
    // somebody else's, while the phone had an edit
    let (p, h) = synced();
    h.mute.set(true);
    p.rename("A", "A2");
    h.drop_item("a");
    let o = p.sync(&h);
    assert_eq!((o.toasts, o.error), (vec!["“A2” was deleted on the server.".to_string()], None));
    settled(&p, &h, &[]);
}

#[test]
fn a_new_event_with_no_place_is_told_once() {
    let (p, h) = synced();
    p.add("New");
    let mut told = Vec::new();
    for _ in 0..3 {
        h.fail("put", Fault::Status(412));
        h.fail("put", Fault::Status(412));
        told.extend(p.sync(&h).toasts);
    }
    assert_eq!(told, ["The server does not take “New” yet. It is kept on this phone and tried again."]);
    assert_eq!((p.titles(), p.queue().len()), (vec!["A".to_string(), "New".to_string()], 1));
    p.sync(&h);
    settled(&p, &h, &["A", "New"]);
}

#[test]
fn a_new_event_refused_but_edited_meanwhile() {
    let (p, h) = synced();
    let p = std::rc::Rc::new(p);
    p.add("New");
    h.fail("put", Fault::Status(403));
    let q = p.clone();
    *h.during.borrow_mut() = Some(("put", Box::new(move || q.rename("New", "Newer"))));
    assert!(p.sync(&h).toasts.is_empty());
    settled(&p, &h, &["A", "Newer"]);
}

#[test]
fn words_and_addresses() {
    assert_eq!(error_text(&DavError::Net("Dns Failed".into())), "No network");
    assert_eq!(error_text(&DavError::Net("unreadable answer: x".into())), "The server did not answer");
    #[cfg(feature = "native")]
    for k in [ureq::ErrorKind::Dns, ureq::ErrorKind::ConnectionFailed] {
        assert!(no_network(&k.to_string()));
    }
    assert_eq!(server_url(" cloud.example.org "), "https://cloud.example.org/");
    assert_eq!(server_url("https://ada:secret@cloud.example.org/dav"), "https://cloud.example.org/dav");
    assert_eq!(server_url("http://cloud.example.org"), "http://cloud.example.org/");
}

// ---- a real server ----

/// A server, and the answer to one kind of request that never comes
#[cfg(feature = "native")]
struct Cut<'a>(&'a crate::dav::Basic, Cell<&'static str>);
#[cfg(feature = "native")]
impl Http for Cut<'_> {
    fn send(&self, method: &str, url: &str, headers: &[(&str, &str)], body: &str) -> Result<Resp, String> {
        let r = self.0.send(method, url, headers, body);
        if self.1.get() == method {
            self.1.set("");
            return Err("Network Error".into());
        }
        r
    }
    fn auth(&self) -> Option<String> {
        self.0.auth()
    }
    fn site(&self) -> Option<String> {
        self.0.site()
    }
}

/// Both ways against a real server, in a calendar of its own that is
/// deleted at the end (on Nextcloud it goes to the trash, and stays
/// there until that is emptied). For a test account that has a calendar already:
/// `CHEIP_DAV_URL=... CHEIP_DAV_USER=... CHEIP_DAV_PASS=... cargo test
/// --no-default-features --features screens --lib live_round_trip --
/// --ignored`. Without the three it does nothing. With `TZ=Europe/Rome`
/// the times have a zone, as on a phone
#[cfg(feature = "native")]
#[test]
#[ignore = "needs a CalDAV server"]
fn live_round_trip() {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let (Some(url), Some(user), Some(pass)) = (var("CHEIP_DAV_URL"), var("CHEIP_DAV_USER"), var("CHEIP_DAV_PASS")) else {
        println!("skipped: CHEIP_DAV_URL, CHEIP_DAV_USER and CHEIP_DAV_PASS are not set");
        return;
    };
    let site = server_url(&url);
    let bad = crate::dav::Basic::new(user.clone(), format!("{pass}x"), site.clone());
    let http = crate::dav::Basic::new(user, pass, site.clone());
    // the other device
    let dev = |method: &str, at: &str, body: &str| {
        let auth = http.header();
        let kind = if method == "PUT" { "text/calendar; charset=utf-8" } else { "application/xml; charset=utf-8" };
        http.send(method, at, &[("Authorization", &auth), ("Content-Type", kind)], body).unwrap()
    };
    let found = caldav::discover(&http, &site).unwrap();
    assert_eq!(caldav::discover(&bad, &site).unwrap_err(), DavError::Auth);
    let cal = format!("{}/cheip-test-{}/", found.home.trim_end_matches('/'), ics::new_uid().split('@').next().unwrap());
    assert_eq!(dev("MKCALENDAR", &cal, "").status, 201);
    // whatever happens, it does not stay
    struct Clean<F: Fn()>(F);
    impl<F: Fn()> Drop for Clean<F> {
        fn drop(&mut self) {
            (self.0)();
        }
    }
    let _clean = Clean(|| {
        dev("DELETE", &cal, "");
    });

    let zone = var("TZ").filter(|z| z.parse::<chrono_tz::Tz>().is_ok()).unwrap_or_else(|| ZONE.into());
    let p = Phone::new();
    *p.zone.borrow_mut() = zone.clone();
    {
        let mut s = p.store.borrow_mut();
        s.data.accounts[0].home = found.home.clone();
        let _ = s.set_account_cals("a1", &caldav::list(&http, &found.home).unwrap());
        for c in s.data.account_cals.iter_mut() {
            c.shown = c.href == cal;
        }
    }
    let id = p.store.borrow().data.account_cals.iter().find(|c| c.shown).expect("the new calendar is listed").id.clone();
    let cut = Cut(&http, Cell::new(""));
    let sync = || {
        p.now.set(p.now.get() + 1000);
        let o = run_account(&cut, &p, "a1", &zone, today(), p.now.get());
        (o.toasts, o.error)
    };
    let fine = (Vec::new(), None);
    let there = |href: &str| Some(dev("GET", href, "")).filter(|r| r.status == 200).map(|r| r.body);
    let settled = |titles: &[&str]| assert_eq!((p.titles(), p.queue().len()), (titles.iter().map(|t| t.to_string()).collect(), 0));
    assert_eq!(sync(), fine);

    // a new event, its answer lost, changed again before the next sync
    assert!(add_event(&mut p.store.borrow_mut(), &id, "2026-12-29", "09:00", "New", 30, &zone, LATER));
    cut.1.set("PUT");
    assert!(sync().1.is_some());
    p.rename("New", "New 2");
    assert_eq!(sync(), fine);
    settled(&["New 2"]);
    let mine = p.event("New 2").href;
    let zones = usize::from(!zone.is_empty());
    let is = |time: &str| {
        let raw = there(&mine).unwrap();
        assert!(raw.contains("SUMMARY:New 2"));
        assert_eq!(raw.matches("BEGIN:VTIMEZONE").count(), zones, "{raw}");
        assert_eq!(single(&raw, &p.event("New 2").uid).unwrap().time, time, "{raw}");
    };
    is("09:00");
    assert_eq!(p.change("New 2", save("14:30", "New 2", None, &id)), Applied::Done);
    assert_eq!(sync(), fine);
    settled(&["New 2"]);
    is("14:30");

    // theirs: comes, is changed here, and keeps its own lines
    let a = format!("{cal}a.ics");
    assert!(dev("PUT", &a, &text("a", "A", OLD)).status < 300);
    assert_eq!(sync(), fine);
    p.rename("A", "A2");
    assert_eq!(sync(), fine);
    let raw = there(&a).unwrap();
    assert!(raw.contains("SUMMARY:A2") && raw.contains("X-NOTE:keep me"), "{raw}");

    // changed on both sides: theirs stays
    p.rename("A2", "Mine");
    assert!(dev("PUT", &a, &text("a", "Theirs", LATER)).status < 300);
    assert_eq!(sync(), (vec!["“Mine” was changed on the server. The server copy is kept.".to_string()], None));
    settled(&["New 2", "Theirs"]);

    // deleted there while it was changed here, and deleted here with the answer lost
    p.rename("Theirs", "Mine");
    assert!(dev("DELETE", &a, "").status < 300);
    p.delete("New 2");
    cut.1.set("DELETE");
    let first = sync();
    assert_eq!(first.0, ["“Mine” was deleted on the server."]);
    assert_eq!(sync(), fine);
    settled(&[]);
    assert_eq!((there(&a), there(&mine)), (None, None));

    // all gone, and the server does not know our token
    assert!(dev("PUT", &a, &text("a", "A", OLD)).status < 300);
    assert_eq!(sync(), fine);
    settled(&["A"]);
    assert!(dev("DELETE", &a, "").status < 300);
    p.store.borrow_mut().data.account_cals.iter_mut().find(|c| c.id == id).unwrap().sync_token = "data:,unknown".into();
    assert_eq!(sync(), fine);
    settled(&[]);
    assert!(!p.store.borrow().data.account_cals.iter().find(|c| c.id == id).unwrap().sync_token.starts_with("data:"));

    // the calendar goes while an event of it waits
    assert!(add_event(&mut p.store.borrow_mut(), &id, "2026-12-29", "09:00", "Kept", 30, &zone, LATER));
    assert!(dev("DELETE", &cal, "").status < 300);
    assert_eq!(sync(), fine);
    assert_eq!(p.queue().len(), 1, "one list can be wrong");
    let (toasts, error) = sync();
    assert!(toasts.len() == 1 && toasts[0].starts_with("“Kept” could not be saved to ") && error.is_none(), "{toasts:?} {error:?}");
    settled(&["Kept"]);
    assert_eq!(p.event("Kept").cal, "");
}
