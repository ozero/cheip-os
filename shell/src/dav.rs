//! Plain WebDAV over HTTP: requests with redirects followed by hand, and
//! the multistatus replies read into flat entries. No interface code;
//! CalDAV (and later CardDAV) build on it. The types compile in every
//! build; only the network (`Basic`) and the XML reader need `native`.

/// One HTTP answer, whatever the status
#[derive(Debug, Clone, Default)]
pub struct Resp {
    pub status: u16,
    pub location: String,
    pub etag: String,
    pub body: String,
    /// the body was over `MAX_BODY`: `body` is left empty, never cut
    pub too_big: bool,
}

/// Sends one request, without following redirects
pub trait Http {
    fn send(&self, method: &str, url: &str, headers: &[(&str, &str)], body: &str) -> Result<Resp, String>;
    /// The `Authorization` value. `request` adds it only to URLs
    /// `same_site` with `site()`
    fn auth(&self) -> Option<String> {
        None
    }
    /// The account's server: the only site that gets `auth()`. None: the
    /// first URL of each `request`
    fn site(&self) -> Option<String> {
        None
    }
}

/// Basic auth with ureq. The password lives here only while a sync runs
pub struct Basic {
    pub user: String,
    pub pass: String,
    /// the account's server URL: the password goes to this site only
    pub site: String,
    /// how long the server asked to be left alone (`Retry-After`, seconds):
    /// the last time it did
    pub wait: std::sync::atomic::AtomicU64,
}

impl Basic {
    pub fn new(user: String, pass: String, site: String) -> Self {
        Basic { user, pass, site, wait: Default::default() }
    }
    /// `Basic base64(user:pass)`
    pub fn header(&self) -> String {
        format!("Basic {}", base64(format!("{}:{}", self.user, self.pass).as_bytes()))
    }
}

/// Most of a reply we read: a big calendar is a few MB
pub const MAX_BODY: u64 = 8 * 1024 * 1024;

/// The whole body, or None when it is over `max` bytes
#[cfg_attr(not(feature = "native"), allow(dead_code))]
fn read_body(r: impl std::io::Read, max: u64) -> std::io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    let mut b = Vec::new();
    r.take(max + 1).read_to_end(&mut b)?;
    Ok((b.len() as u64 <= max).then_some(b))
}

#[cfg(feature = "native")]
impl Http for Basic {
    fn send(&self, method: &str, url: &str, headers: &[(&str, &str)], body: &str) -> Result<Resp, String> {
        // the same timeout as the calendar links (ctl_cal::fetch)
        let agent = ureq::AgentBuilder::new().redirects(0).timeout(std::time::Duration::from_secs(30)).user_agent("CheipOS (calendar)").build();
        let mut req = agent.request(method, url);
        for (k, v) in headers {
            req = req.set(k, v);
        }
        let r = if body.is_empty() && matches!(method, "GET" | "HEAD" | "DELETE") { req.call() } else { req.send_string(body) };
        let r = match r {
            Ok(r) => r,
            Err(ureq::Error::Status(_, r)) => r,
            Err(e) => return Err(e.kind().to_string()),
        };
        let status = r.status();
        let location = r.header("Location").unwrap_or("").to_string();
        if matches!(status, 429 | 503) {
            // the form with a date is rare: then as if it said nothing
            let secs = r.header("Retry-After").and_then(|v| v.trim().parse().ok()).unwrap_or(0);
            self.wait.store(secs, std::sync::atomic::Ordering::Relaxed);
        }
        let etag = r.header("ETag").unwrap_or("").to_string();
        let b = read_body(r.into_reader(), MAX_BODY).map_err(|e| e.to_string())?;
        let too_big = b.is_none();
        Ok(Resp { status, location, etag, body: String::from_utf8_lossy(&b.unwrap_or_default()).into_owned(), too_big })
    }
    fn auth(&self) -> Option<String> {
        Some(self.header())
    }
    fn site(&self) -> Option<String> {
        Some(self.site.clone())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum DavError {
    /// 401: wrong name or password
    Auth,
    /// plain http:// to a host that is not this machine
    NeedsHttps,
    NotFound,
    /// 507: the account is full
    Full,
    /// an answer over `MAX_BODY`
    TooBig,
    Status(u16),
    Net(String),
}

/// One `response` of a multistatus. Only the props of the 200 propstat
/// are read
#[derive(Debug, Clone, Default)]
pub struct Entry {
    pub href: String,
    /// the 200 propstat, else the response's own status (404: deleted, in
    /// a sync report)
    pub status: u16,
    /// the response's own status, 0 when it has only propstats. In a sync
    /// report only a 404 here means deleted (RFC 6578)
    pub own_status: u16,
    /// the server had trouble with it, or with some of its props: what is
    /// not here may well be there
    pub failed: bool,
    pub etag: String,
    pub ctag: String,
    pub sync_token: String,
    pub name: String,
    /// `#RRGGBB`, or empty
    pub color: String,
    pub is_calendar: bool,
    pub has_vevent: bool,
    pub writable: bool,
    /// `calendar-data`
    pub data: String,
    pub principal: String,
    pub home: String,
}

#[derive(Debug, Clone, Default)]
pub struct Multi {
    pub entries: Vec<Entry>,
    /// the new token of a sync report
    pub sync_token: String,
}

const NS_DAV: &str = "DAV:";
const NS_CAL: &str = "urn:ietf:params:xml:ns:caldav";
const NS_CS: &str = "http://calendarserver.org/ns/";
const NS_APPLE: &str = "http://apple.com/ns/ical/";

/// A status that says nothing of what is there: later it may be fine
#[cfg(feature = "native")]
fn not_now(status: u16) -> bool {
    matches!(status, 408 | 423 | 425 | 429 | 500..)
}

/// `HTTP/1.1 404 Not Found` -> 404
fn status_code(line: &str) -> u16 {
    line.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0)
}

/// Apple's `#RRGGBBAA` (or `#RRGGBB`) -> `#RRGGBB`
fn colour(v: &str) -> String {
    let v = v.trim();
    let hex = v.strip_prefix('#').unwrap_or("");
    if hex.len() >= 6 && hex.is_char_boundary(6) && hex[..6].chars().all(|c| c.is_ascii_hexdigit()) {
        format!("#{}", &hex[..6])
    } else {
        String::new()
    }
}

#[cfg(feature = "native")]
pub fn parse_multi(xml: &str) -> Result<Multi, String> {
    use roxmltree::Node;
    fn is(n: &Node, ns: &str, name: &str) -> bool {
        n.is_element() && n.tag_name().name() == name && n.tag_name().namespace() == Some(ns)
    }
    fn child<'a, 'i>(n: &Node<'a, 'i>, ns: &str, name: &str) -> Option<Node<'a, 'i>> {
        n.children().find(|c| is(c, ns, name))
    }
    /// all the text inside, CDATA included
    fn text(n: &Node) -> String {
        n.descendants().filter(|d| d.is_text()).filter_map(|d| d.text()).collect()
    }
    fn href_in(n: &Node) -> String {
        child(n, NS_DAV, "href").map(|h| text(&h).trim().to_string()).unwrap_or_default()
    }

    let doc = roxmltree::Document::parse(xml).map_err(|e| e.to_string())?;
    let root = doc.root_element();
    if !is(&root, NS_DAV, "multistatus") {
        return Err("not a DAV multistatus".into());
    }
    let mut out = Multi::default();
    for n in root.children().filter(|c| c.is_element()) {
        if is(&n, NS_DAV, "sync-token") {
            out.sync_token = text(&n).trim().to_string();
            continue;
        }
        if !is(&n, NS_DAV, "response") {
            continue;
        }
        let mut e = Entry { href: href_in(&n), has_vevent: true, writable: true, ..Default::default() };
        let mut first = 0;
        for ps in n.children().filter(|c| is(c, NS_DAV, "propstat")) {
            let code = child(&ps, NS_DAV, "status").map(|s| status_code(&text(&s))).unwrap_or(0);
            if first == 0 {
                first = code;
            }
            e.failed |= not_now(code);
            if code != 200 {
                continue;
            }
            e.status = 200;
            let Some(prop) = child(&ps, NS_DAV, "prop") else { continue };
            for p in prop.children().filter(|c| c.is_element()) {
                let t = || text(&p).trim().to_string();
                match (p.tag_name().namespace().unwrap_or(""), p.tag_name().name()) {
                    (NS_DAV, "getetag") => e.etag = t(),
                    (NS_DAV, "sync-token") => e.sync_token = t(),
                    (NS_DAV, "displayname") => e.name = t(),
                    (NS_DAV, "resourcetype") => e.is_calendar = child(&p, NS_CAL, "calendar").is_some(),
                    (NS_DAV, "current-user-principal") => e.principal = href_in(&p),
                    (NS_DAV, "current-user-privilege-set") => {
                        e.writable = p.descendants().any(|d| is(&d, NS_DAV, "write") || is(&d, NS_DAV, "write-content") || is(&d, NS_DAV, "all"));
                    }
                    (NS_CS, "getctag") => e.ctag = t(),
                    (NS_APPLE, "calendar-color") => e.color = colour(&t()),
                    (NS_CAL, "supported-calendar-component-set") => {
                        e.has_vevent = p.children().any(|c| is(&c, NS_CAL, "comp") && c.attribute("name").is_some_and(|v| v.eq_ignore_ascii_case("VEVENT")));
                    }
                    (NS_CAL, "calendar-data") => e.data = text(&p),
                    (NS_CAL, "calendar-home-set") => e.home = href_in(&p),
                    _ => {}
                }
            }
        }
        e.own_status = child(&n, NS_DAV, "status").map(|s| status_code(&text(&s))).unwrap_or(0);
        e.failed |= not_now(e.own_status);
        if e.status == 0 {
            e.status = if e.own_status != 0 { e.own_status } else { first };
        }
        out.entries.push(e);
    }
    Ok(out)
}

#[cfg(not(feature = "native"))]
pub fn parse_multi(_xml: &str) -> Result<Multi, String> {
    Err("DAV is not available in this build".into())
}

/// `(scheme, host)`, parsed the way ureq parses it (WHATWG, `url` crate):
/// a hand parser that disagrees with ureq could send the password elsewhere
fn split(url: &str) -> Option<(String, String)> {
    let u = url::Url::parse(url.trim()).ok()?;
    let host = u.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    Some((u.scheme().to_string(), host))
}

/// `href` (absolute, `//host/...`, `/path` or relative) against `base`
pub fn join(base: &str, href: &str) -> String {
    let href = href.trim();
    if href.is_empty() {
        return base.to_string();
    }
    match url::Url::parse(base.trim()).and_then(|b| b.join(href)) {
        Ok(u) => u.to_string(),
        Err(_) => href.to_string(),
    }
}

/// Hosts that may share one password: the same host, or both under a
/// preset's domain (iCloud and Fastmail move accounts between hosts)
pub fn same_site(a: &str, b: &str) -> bool {
    let (Some((_, ha)), Some((_, hb))) = (split(a), split(b)) else { return false };
    if ha.is_empty() || hb.is_empty() {
        return false;
    }
    if ha == hb {
        return true;
    }
    ["icloud.com", "fastmail.com"].iter().any(|d| {
        let under = |h: &str| h == *d || h.ends_with(&format!(".{d}"));
        under(&ha) && under(&hb)
    })
}

/// https, or plain http to this machine only
fn allowed(url: &str) -> bool {
    match split(url) {
        Some((s, _)) if s == "https" => true,
        Some((s, h)) if s == "http" => h == "localhost" || h == "127.0.0.1",
        _ => false,
    }
}

const HOPS: usize = 5;

/// One DAV request. Redirects are followed by hand (at most 5), with the
/// same method and body. The password goes only to URLs `same_site` with
/// the account (`http.site()`, else `url`), on every hop including the
/// first: an href from the server never gets it by itself. A redirect off
/// that site stops with its status. Returns the final URL with the answer
pub fn request(http: &dyn Http, method: &str, url: &str, depth: Option<&str>, body: &str, extra: &[(&str, &str)]) -> Result<(String, Resp), DavError> {
    let auth = http.auth();
    let site = http.site().unwrap_or_else(|| url.to_string());
    let mut at = url.to_string();
    let mut hop = 0;
    loop {
        if !allowed(&at) {
            return Err(DavError::NeedsHttps);
        }
        let mut h: Vec<(&str, &str)> = Vec::new();
        if !body.is_empty() && !extra.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
            h.push(("Content-Type", "application/xml; charset=utf-8"));
        }
        if let Some(d) = depth {
            h.push(("Depth", d));
        }
        h.extend_from_slice(extra);
        if let Some(a) = auth.as_deref() {
            if same_site(&site, &at) {
                h.push(("Authorization", a));
            }
        }
        let r = http.send(method, &at, &h, body).map_err(DavError::Net)?;
        match r.status {
            301 | 302 | 307 | 308 => {
                let next = join(&at, &r.location);
                if r.location.trim().is_empty() || hop >= HOPS || !same_site(&site, &next) {
                    return Err(DavError::Status(r.status));
                }
                hop += 1;
                at = next;
            }
            401 => return Err(DavError::Auth),
            404 => return Err(DavError::NotFound),
            507 => return Err(DavError::Full),
            s if s >= 400 => return Err(DavError::Status(s)),
            _ if r.too_big => return Err(DavError::TooBig),
            _ => return Ok((at, r)),
        }
    }
}

/// Standard base64 with padding, for the Basic header
fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                s.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn fixture(name: &str) -> String {
        let p = format!("{}/src/testdata/dav/{}", env!("CARGO_MANIFEST_DIR"), name);
        std::fs::read_to_string(&p).unwrap_or_else(|_| panic!("{p}"))
    }

    #[cfg(feature = "native")]
    #[test]
    fn a_server_that_asks_for_time() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for head in ["503 Service Unavailable\r\nRetry-After: 900", "200 OK\r\nRetry-After: 7", "429 Too Many Requests\r\nRetry-After: Fri, 01 Jan 2027 00:00:00 GMT"] {
                let (mut c, _) = l.accept().unwrap();
                let _ = c.read(&mut [0; 4096]);
                write!(c, "HTTP/1.1 {head}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            }
        });
        let b = Basic::new("test".into(), "x".into(), url.clone());
        let ask = || {
            let status = b.send("GET", &url, &[], "").unwrap().status;
            (status, b.wait.load(std::sync::atomic::Ordering::Relaxed))
        };
        assert_eq!(ask(), (503, 900));
        assert_eq!(ask(), (200, 900), "only a refusal counts");
        assert_eq!(ask(), (429, 0), "a date is as if it said nothing");
    }

    fn by_href<'a>(m: &'a Multi, end: &str) -> &'a Entry {
        m.entries.iter().find(|e| e.href.ends_with(end)).unwrap_or_else(|| panic!("{end}"))
    }

    /// Answers from a list (status, location) in order, and records
    /// every call: method, url, headers
    struct Fake {
        answers: RefCell<Vec<(u16, String)>>,
        calls: RefCell<Vec<(String, String, Vec<(String, String)>)>>,
    }

    impl Fake {
        fn new(answers: &[(u16, &str)]) -> Self {
            Fake {
                answers: RefCell::new(answers.iter().rev().map(|(s, l)| (*s, l.to_string())).collect()),
                calls: RefCell::new(Vec::new()),
            }
        }
        fn auth_on(&self, i: usize) -> bool {
            self.calls.borrow()[i].2.iter().any(|(k, v)| k.eq_ignore_ascii_case("authorization") && !v.is_empty())
        }
    }

    impl Http for Fake {
        fn send(&self, method: &str, url: &str, headers: &[(&str, &str)], _body: &str) -> Result<Resp, String> {
            self.calls.borrow_mut().push((method.into(), url.into(), headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()));
            let (status, location) = self.answers.borrow_mut().pop().unwrap_or((200, String::new()));
            Ok(Resp { status, location, ..Default::default() })
        }
        fn auth(&self) -> Option<String> {
            Some("Basic dGVzdDp4".into())
        }
    }

    #[test]
    fn multi_reads_nextcloud_calendars() {
        let m = parse_multi(&fixture("nextcloud-calendars.xml")).unwrap();
        let p = by_href(&m, "/calendars/test/personal/");
        assert!(p.is_calendar);
        assert_eq!(p.status, 200);
        assert_eq!(p.name, "Personal");
        assert_eq!(p.color, "#00679e");
        assert_eq!(p.ctag, "http://sabre.io/ns/sync/2");
        assert_eq!(p.sync_token, "http://sabre.io/ns/sync/2");
        assert!(p.has_vevent);
        assert!(p.writable);
        let b = by_href(&m, "/contact_birthdays/");
        assert!(b.is_calendar);
        assert_eq!(b.name, "Contact birthdays");
        assert!(!b.writable);
        for end in ["/calendars/test/", "/inbox/", "/outbox/", "/trashbin/"] {
            assert!(!by_href(&m, end).is_calendar, "{end}");
        }
        // the 404 propstat of the home does not blank or fill anything
        assert_eq!(by_href(&m, "/calendars/test/").name, "");
    }

    #[test]
    fn multi_reads_radicale_calendars_and_query() {
        let m = parse_multi(&fixture("radicale-calendars.xml")).unwrap();
        let p = by_href(&m, "/test/personal/");
        assert!(p.is_calendar && p.has_vevent && p.writable);
        assert_eq!(p.color, "#3A87AD");
        let t = by_href(&m, "/test/tasks/");
        assert!(t.is_calendar);
        assert!(!t.has_vevent);
        assert_eq!(t.color, "");
        assert!(!by_href(&m, "/test/").is_calendar);
        let q = parse_multi(&fixture("radicale-query.xml")).unwrap();
        assert_eq!(q.entries.len(), 1);
        assert!(q.entries[0].etag.starts_with("\"f59df3"));
        assert!(q.entries[0].data.contains("SUMMARY:Dentist"));
    }

    #[test]
    fn multi_reads_icloud_colour_and_tasks() {
        let m = parse_multi(&fixture("icloud-calendars.xml")).unwrap();
        let h = by_href(&m, "/calendars/home/");
        assert!(h.is_calendar && h.has_vevent);
        assert_eq!(h.color, "#FF2968");
        assert_eq!(h.name, "Home");
        let r = by_href(&m, "/calendars/reminders/");
        assert!(r.is_calendar);
        assert!(!r.has_vevent);
        assert!(!by_href(&m, "/calendars/inbox/").is_calendar);
    }

    #[test]
    fn principal_and_home() {
        let m = parse_multi(&fixture("nextcloud-principal.xml")).unwrap();
        assert_eq!(m.entries[0].principal, "/remote.php/dav/principals/users/test/");
        let m = parse_multi(&fixture("nextcloud-home.xml")).unwrap();
        assert_eq!(m.entries[0].home, "/remote.php/dav/calendars/test/");
        let m = parse_multi(&fixture("icloud-principal.xml")).unwrap();
        assert_eq!(m.entries[0].principal, "https://p42-caldav.icloud.com/1234567890/principal/");
        assert_eq!(m.entries[0].home, "https://p42-caldav.icloud.com:443/1234567890/calendars/");
    }

    #[test]
    fn read_only_from_privileges() {
        let m = parse_multi(&fixture("fastmail-calendars.xml")).unwrap();
        let shared = by_href(&m, "/a1b2c3d4-shared/");
        assert!(shared.is_calendar);
        assert!(!shared.writable);
        // no component set: events allowed
        assert!(shared.has_vevent);
        let own = by_href(&m, "/Default/");
        assert!(own.writable && own.has_vevent);
        assert_eq!(own.color, "#3a429c");
    }

    #[test]
    fn sync_initial_and_multiget() {
        let m = parse_multi(&fixture("nextcloud-sync-initial.xml")).unwrap();
        assert_eq!(m.entries.len(), 3);
        assert!(m.entries.iter().all(|e| e.status == 200 && e.etag.starts_with('"')));
        assert_eq!(m.sync_token, "http://sabre.io/ns/sync/4");
        let g = parse_multi(&fixture("nextcloud-multiget.xml")).unwrap();
        assert!(g.entries[0].data.contains("SUMMARY:Standup (moved)"));
        assert_eq!(g.entries[0].etag, "\"0ccd2fe5eb43fdfccfb715a39f132d79\"");
    }

    #[test]
    fn sync_delta_has_deleted_href() {
        let m = parse_multi(&fixture("nextcloud-sync-delta.xml")).unwrap();
        assert_eq!(m.entries.len(), 2);
        assert_eq!(by_href(&m, "/nc-2.ics").status, 404);
        assert_eq!(by_href(&m, "/nc-1.ics").status, 200);
        assert_eq!(m.sync_token, "http://sabre.io/ns/sync/6");
    }

    #[test]
    fn namespaces_by_uri_not_prefix() {
        // DAV: under a made-up prefix; a "displayname" in another namespace is not ours
        let x = r#"<x:multistatus xmlns:x="DAV:" xmlns:d="urn:other"><x:response><x:href>/a/</x:href>
            <x:propstat><x:prop><d:displayname>Wrong</d:displayname><x:displayname>Right</x:displayname></x:prop>
            <x:status>HTTP/1.1 200 OK</x:status></x:propstat></x:response></x:multistatus>"#;
        let m = parse_multi(x).unwrap();
        assert_eq!(m.entries[0].name, "Right");
        assert!(parse_multi("<multistatus/>").is_err());
        assert!(parse_multi("not xml").is_err());
    }

    #[test]
    fn redirect_keeps_auth_only_on_same_suffix() {
        let f = Fake::new(&[(301, "https://p42-caldav.icloud.com/x"), (207, "")]);
        let (url, r) = request(&f, "PROPFIND", "https://caldav.icloud.com/", Some("0"), "<x/>", &[]).unwrap();
        assert_eq!(url, "https://p42-caldav.icloud.com/x");
        assert_eq!(r.status, 207);
        assert_eq!(f.calls.borrow().len(), 2);
        assert_eq!(f.calls.borrow()[1].0, "PROPFIND");
        assert!(f.auth_on(0) && f.auth_on(1));

        let f = Fake::new(&[(301, "https://evil.example/")]);
        let e = request(&f, "PROPFIND", "https://caldav.icloud.com/", Some("0"), "", &[]);
        assert!(matches!(e, Err(DavError::Status(301))));
        assert_eq!(f.calls.borrow().len(), 1);
        assert!(f.calls.borrow().iter().all(|c| !c.1.contains("evil")));

        // relative Location, same host
        let f = Fake::new(&[(308, "/dav/"), (200, "")]);
        let (url, _) = request(&f, "GET", "https://example.test/.well-known/caldav", None, "", &[]).unwrap();
        assert_eq!(url, "https://example.test/dav/");
        assert!(f.auth_on(1));

        // at most 5 hops
        let f = Fake::new(&[(302, "/a"); 7]);
        assert!(matches!(request(&f, "GET", "https://example.test/", None, "", &[]), Err(DavError::Status(302))));
        assert_eq!(f.calls.borrow().len(), 6);

        // a redirect down to http is refused
        let f = Fake::new(&[(301, "http://example.test/")]);
        assert!(matches!(request(&f, "GET", "https://example.test/", None, "", &[]), Err(DavError::NeedsHttps)));
    }

    #[test]
    fn backslash_location_is_refused() {
        // WHATWG (ureq): the host is evil.example, not p42-caldav.icloud.com
        let f = Fake::new(&[(301, "https://evil.example\\@p42-caldav.icloud.com/")]);
        let e = request(&f, "PROPFIND", "https://caldav.icloud.com/", Some("0"), "", &[]);
        assert!(matches!(e, Err(DavError::Status(301))));
        assert_eq!(f.calls.borrow().len(), 1);
        assert!(!same_site("https://caldav.icloud.com/", "https://evil.example\\@p42-caldav.icloud.com/"));
        assert!(!same_site("https://caldav.icloud.com/", "https://evil.example\\.icloud.com/"));
    }

    #[test]
    fn auth_never_sent_off_account_site() {
        struct OnSite(Fake);
        impl Http for OnSite {
            fn send(&self, m: &str, u: &str, h: &[(&str, &str)], b: &str) -> Result<Resp, String> {
                self.0.send(m, u, h, b)
            }
            fn auth(&self) -> Option<String> {
                self.0.auth()
            }
            fn site(&self) -> Option<String> {
                Some("https://caldav.fastmail.com/".into())
            }
        }
        let f = OnSite(Fake::new(&[(207, ""), (207, ""), (301, "https://evil.example/y")]));
        // an href from the server on another host: sent, without the password
        request(&f, "PROPFIND", "https://evil.example/x", Some("1"), "", &[]).unwrap();
        assert!(!f.0.auth_on(0));
        // on the account's site (or its preset domain) the password goes
        request(&f, "PROPFIND", "https://dav.fastmail.com/dav/", Some("1"), "", &[]).unwrap();
        assert!(f.0.auth_on(1));
        // and a redirect from there off the site is not followed
        assert!(matches!(request(&f, "GET", "https://caldav.fastmail.com/", None, "", &[]), Err(DavError::Status(301))));
        assert_eq!(f.0.calls.borrow().len(), 3);
    }

    #[test]
    fn http_refused_but_localhost_ok() {
        let f = Fake::new(&[]);
        assert!(matches!(request(&f, "PROPFIND", "http://example.test/", None, "", &[]), Err(DavError::NeedsHttps)));
        assert!(f.calls.borrow().is_empty());
        assert!(request(&f, "PROPFIND", "http://localhost:5232/", Some("1"), "<x/>", &[]).is_ok());
        assert!(request(&f, "PROPFIND", "http://127.0.0.1/", None, "", &[]).is_ok());
        assert_eq!(f.calls.borrow().len(), 2);
        let c = &f.calls.borrow()[0];
        assert!(c.2.iter().any(|(k, v)| k == "Depth" && v == "1"));
        assert!(c.2.iter().any(|(k, _)| k == "Content-Type"));
        assert!(matches!(request(&f, "GET", "ftp://example.test/", None, "", &[]), Err(DavError::NeedsHttps)));
    }

    #[test]
    fn extra_headers_win_over_defaults() {
        let f = Fake::new(&[(201, "")]);
        request(&f, "PUT", "https://example.test/a.ics", None, "BEGIN:VCALENDAR", &[("Content-Type", "text/calendar; charset=utf-8"), ("If-None-Match", "*")]).unwrap();
        let c = &f.calls.borrow()[0];
        let ct: Vec<_> = c.2.iter().filter(|(k, _)| k.eq_ignore_ascii_case("content-type")).collect();
        assert_eq!(ct.len(), 1);
        assert!(ct[0].1.starts_with("text/calendar"));
        assert!(c.2.iter().any(|(k, v)| k == "If-None-Match" && v == "*"));
    }

    #[test]
    fn status_mapping() {
        for (code, want) in [(401u16, "Auth"), (404, "NotFound"), (507, "Full"), (500, "Status(500)"), (412, "Status(412)")] {
            let f = Fake::new(&[(code, "")]);
            let got = match request(&f, "GET", "https://example.test/", None, "", &[]) {
                Err(DavError::Auth) => "Auth".to_string(),
                Err(DavError::NotFound) => "NotFound".to_string(),
                Err(DavError::Full) => "Full".to_string(),
                Err(DavError::Status(s)) => format!("Status({s})"),
                other => format!("{:?}", other.map(|(u, r)| (u, r.status))),
            };
            assert_eq!(got, want);
        }
        struct Down;
        impl Http for Down {
            fn send(&self, _: &str, _: &str, _: &[(&str, &str)], _: &str) -> Result<Resp, String> {
                Err("timed out".into())
            }
        }
        assert!(matches!(request(&Down, "GET", "https://example.test/", None, "", &[]), Err(DavError::Net(_))));
    }

    #[test]
    fn too_big_is_an_error_not_a_cut_body() {
        assert_eq!(read_body(&b"12345"[..], 5).unwrap().as_deref(), Some(&b"12345"[..]));
        assert_eq!(read_body(&b"123456"[..], 5).unwrap(), None);
        struct Big(u16);
        impl Http for Big {
            fn send(&self, _: &str, _: &str, _: &[(&str, &str)], _: &str) -> Result<Resp, String> {
                Ok(Resp { status: self.0, too_big: true, ..Default::default() })
            }
        }
        assert_eq!(request(&Big(207), "REPORT", "https://example.test/", None, "", &[]).unwrap_err(), DavError::TooBig);
        // the status says more than the size
        assert_eq!(request(&Big(401), "REPORT", "https://example.test/", None, "", &[]).unwrap_err(), DavError::Auth);
    }

    #[test]
    fn own_status_is_not_the_propstat_one() {
        let x = r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/a</d:href><d:status>HTTP/1.1 404 Not Found</d:status></d:response>
            <d:response><d:href>/b</d:href><d:propstat><d:prop><d:getetag/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat></d:response></d:multistatus>"#;
        let m = parse_multi(x).unwrap();
        assert_eq!((m.entries[0].status, m.entries[0].own_status), (404, 404));
        assert_eq!((m.entries[1].status, m.entries[1].own_status), (404, 0));
    }

    #[test]
    fn join_and_same_site() {
        assert_eq!(join("https://example.test/dav/cal/", "/x/y.ics"), "https://example.test/x/y.ics");
        assert_eq!(join("https://example.test:8443/dav/cal/", "/x/"), "https://example.test:8443/x/");
        assert_eq!(join("https://example.test/dav/cal/", "e.ics"), "https://example.test/dav/cal/e.ics");
        assert_eq!(join("https://example.test/dav/cal", "e.ics"), "https://example.test/dav/e.ics");
        assert_eq!(join("https://example.test/a/", "https://other.test/b"), "https://other.test/b");
        assert_eq!(join("https://example.test/a/", "//other.test/b"), "https://other.test/b");
        assert_eq!(join("https://example.test/a/", ""), "https://example.test/a/");
        assert!(same_site("https://caldav.icloud.com/", "https://p42-caldav.icloud.com:443/x"));
        assert!(same_site("https://caldav.fastmail.com/dav/", "https://dav.fastmail.com/"));
        assert!(same_site("https://Example.test/a", "https://example.test:443/b"));
        assert!(same_site("https://user@example.test/a", "https://example.test/b"));
        assert!(!same_site("https://caldav.icloud.com/", "https://evil.example/"));
        assert!(!same_site("https://caldav.icloud.com/", "https://icloud.com.evil.example/"));
        assert!(!same_site("https://cloud.example.test/", "https://evil.test/"));
        assert!(!same_site("https://fakeicloud.com/", "https://caldav.icloud.com/"));
    }

    #[test]
    fn auth_header_is_basic() {
        let b = Basic::new("test".into(), "x".into(), "https://example.test/".into());
        assert_eq!(b.auth().as_deref(), Some("Basic dGVzdDp4"));
        let b = Basic::new("Aladdin".into(), "open sesame".into(), String::new());
        assert_eq!(b.auth().as_deref(), Some("Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ=="));
    }
}
