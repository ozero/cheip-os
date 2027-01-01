//! iCalendar (.ics, RFC 5545): the events of a file or of a calendar link,
//! read into the Calendar's own kind of event.
//!
//! - Times come out in the phone's time zone (`TZID`, UTC and floating
//!   times all handled; Windows zone names from Outlook too).
//! - A repeating event (`RRULE`) becomes one event per day it falls on,
//!   inside a window of dates, so the rest of the Calendar keeps working
//!   with plain dates. `EXDATE` and moved occurrences (`RECURRENCE-ID`) are
//!   followed, cancelled events left out.
//! - An all-day event over several days shows on each of them.
//!
//! Pure text in, events out: no file, no network, no clock.

use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, Offset, TimeZone, Utc, Weekday};
use chrono_tz::{OffsetComponents, OffsetName, Tz};
use std::collections::HashSet;

/// One event as the Calendar keeps it (local dates and times)
#[derive(Debug, Clone, PartialEq, Default)]
pub struct IcsEvent {
    pub uid: String,
    /// YYYY-MM-DD
    pub date: String,
    /// HH:MM, empty when all day
    pub time: String,
    /// HH:MM, empty when not given, all day or on another day
    pub end: String,
    pub all_day: bool,
    pub title: String,
    pub place: String,
    /// Minutes before the start, from the event's first alarm
    pub alarm: Option<i32>,
    /// Comes from a repeating series (RRULE or RDATE) or is an exception
    /// (RECURRENCE-ID) of one
    pub repeats: bool,
    /// Ends on another day, or an all-day event over more than one date
    pub multi_day: bool,
}

#[derive(Debug, Default)]
pub struct Calendar {
    /// X-WR-CALNAME, when the file has one
    pub name: String,
    pub events: Vec<IcsEvent>,
}

/// Most occurrences one repeating event gives
const MAX_REPEATS: usize = 1000;
/// Days of an all-day event shown, at most
const MAX_SPAN: i64 = 31;
/// Most days that repeating and long events of one file give together: past
/// it, the ones nearest to today
const MAX_FILE: usize = 10_000;
/// The longest length, or time before the start, that is believed (minutes)
const MAX_LENGTH: i64 = 10 * 366 * 1440;

/// The events of `text` in the phone's time zone. Single events are all
/// kept; a repeating one gives its occurrences from `from` to `to`
pub fn parse(text: &str, from: NaiveDate, to: NaiveDate) -> Calendar {
    parse_with(text, from, to, &|u| u.with_timezone(&chrono::Local).naive_local())
}

/// A property line: name, parameters, value
#[derive(Debug)]
struct Prop {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Prop {
    fn param(&self, k: &str) -> Option<&str> {
        self.params.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }
}

/// A time as written in the file
#[derive(Debug, Clone, Copy, PartialEq)]
enum When {
    Date(NaiveDate),
    Floating(NaiveDateTime),
    Utc(NaiveDateTime),
    Zoned(NaiveDateTime, Tz),
}

type ToLocal<'a> = &'a dyn Fn(DateTime<Utc>) -> NaiveDateTime;

impl When {
    /// The time as written, in its own zone
    fn wall(&self) -> NaiveDateTime {
        match *self {
            When::Date(d) => d.and_hms_opt(0, 0, 0).unwrap_or_default(),
            When::Floating(n) | When::Utc(n) | When::Zoned(n, _) => n,
        }
    }
    fn is_date(&self) -> bool {
        matches!(self, When::Date(_))
    }
    /// The same kind of time on another day, same clock time
    fn on(&self, d: NaiveDate) -> When {
        match *self {
            When::Date(_) => When::Date(d),
            When::Floating(n) => When::Floating(d.and_time(n.time())),
            When::Utc(n) => When::Utc(d.and_time(n.time())),
            When::Zoned(n, tz) => When::Zoned(d.and_time(n.time()), tz),
        }
    }
    /// In the phone's time zone
    fn local(&self, conv: ToLocal) -> NaiveDateTime {
        match *self {
            When::Date(_) | When::Floating(_) => self.wall(),
            When::Utc(n) => conv(Utc.from_utc_datetime(&n)),
            When::Zoned(n, tz) => instant(n, tz).map_or(n, conv),
        }
    }
}

/// When the clock in `tz` says `n`. A time that does not exist (the hour the
/// clocks go forward) is taken one hour later, as calendars do
fn instant(n: NaiveDateTime, tz: Tz) -> Option<DateTime<Utc>> {
    tz.from_local_datetime(&n).earliest().or_else(|| tz.from_local_datetime(&(n + Duration::hours(1))).earliest()).map(|t| t.with_timezone(&Utc))
}

/// Lines with their continuations joined (a line that starts with a space
/// or a tab goes on the one before)
fn unfold(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in text.split('\n') {
        let l = l.strip_suffix('\r').unwrap_or(l);
        if let (Some(rest), Some(last)) = (l.strip_prefix([' ', '\t']), out.last_mut()) {
            last.push_str(rest);
        } else if !l.is_empty() {
            out.push(l.to_string());
        }
    }
    out
}

fn prop(line: &str) -> Option<Prop> {
    // the value starts at the first ':' outside quotes
    let mut quoted = false;
    let colon = line.char_indices().find(|&(_, c)| {
        if c == '"' {
            quoted = !quoted;
        }
        c == ':' && !quoted
    })?;
    let (head, value) = (&line[..colon.0], &line[colon.0 + 1..]);
    let mut parts = Vec::new();
    let (mut cur, mut quoted) = (String::new(), false);
    for c in head.chars() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => parts.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    parts.push(cur);
    let mut it = parts.into_iter();
    let name = it.next()?.trim().to_ascii_uppercase();
    let params = it.filter_map(|p| p.split_once('=').map(|(k, v)| (k.trim().to_ascii_uppercase(), v.to_string()))).collect();
    Some(Prop { name, params, value: value.to_string() })
}

/// TEXT values: \n, \, \; and \\ back to what they stand for
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(o) => out.push(o),
            None => {}
        }
    }
    out.trim().to_string()
}

/// The zone of a TZID: an IANA name (also behind a prefix, as Mozilla
/// writes them) or one of the Windows names Outlook uses
fn zone(id: &str) -> Option<Tz> {
    let id = id.trim().trim_matches('"');
    if let Ok(t) = id.parse::<Tz>() {
        return Some(t);
    }
    let segs: Vec<&str> = id.split('/').filter(|s| !s.is_empty()).collect();
    for n in [3, 2] {
        if segs.len() >= n {
            if let Ok(t) = segs[segs.len() - n..].join("/").parse::<Tz>() {
                return Some(t);
            }
        }
    }
    let win = match id {
        "UTC" | "Coordinated Universal Time" | "GMT" => "UTC",
        "GMT Standard Time" => "Europe/London",
        "W. Europe Standard Time" => "Europe/Berlin",
        "Romance Standard Time" => "Europe/Paris",
        "Central Europe Standard Time" => "Europe/Budapest",
        "Central European Standard Time" => "Europe/Warsaw",
        "E. Europe Standard Time" => "Europe/Chisinau",
        "FLE Standard Time" => "Europe/Kiev",
        "GTB Standard Time" => "Europe/Bucharest",
        "Russian Standard Time" => "Europe/Moscow",
        "W. Africa Standard Time" => "Africa/Lagos",
        "E. Africa Standard Time" => "Africa/Nairobi",
        "South Africa Standard Time" => "Africa/Johannesburg",
        "Egypt Standard Time" => "Africa/Cairo",
        "Arabian Standard Time" => "Asia/Dubai",
        "India Standard Time" => "Asia/Kolkata",
        "China Standard Time" => "Asia/Shanghai",
        "Tokyo Standard Time" => "Asia/Tokyo",
        "Singapore Standard Time" => "Asia/Singapore",
        "AUS Eastern Standard Time" => "Australia/Sydney",
        "Eastern Standard Time" => "America/New_York",
        "Central Standard Time" => "America/Chicago",
        "Mountain Standard Time" => "America/Denver",
        "Pacific Standard Time" => "America/Los_Angeles",
        "E. South America Standard Time" => "America/Sao_Paulo",
        _ => return None,
    };
    win.parse().ok()
}

/// A year with four digits: far from where dates end, so that a little more
/// or less is always a date
fn sane(d: NaiveDate) -> bool {
    (1..=9999).contains(&d.year())
}

fn when(value: &str, p: &Prop) -> Option<When> {
    let v = value.trim();
    if p.param("VALUE").is_some_and(|x| x.eq_ignore_ascii_case("DATE")) || v.len() == 8 {
        return NaiveDate::parse_from_str(v.get(..8)?, "%Y%m%d").ok().filter(|d| sane(*d)).map(When::Date);
    }
    let (v, utc) = match v.strip_suffix(['Z', 'z']) {
        Some(x) => (x, true),
        None => (v, false),
    };
    let n = NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%S").or_else(|_| NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M")).ok().filter(|n| sane(n.date()))?;
    Some(if utc {
        When::Utc(n)
    } else {
        match p.param("TZID").and_then(zone) {
            Some(tz) => When::Zoned(n, tz),
            None => When::Floating(n),
        }
    })
}

/// A DURATION in minutes (negative: before), as "-PT30M", "P1DT2H", "P1W"
fn minutes(d: &str) -> Option<i64> {
    let d = d.trim();
    let (neg, d) = match d.strip_prefix('-') {
        Some(x) => (true, x),
        None => (false, d.strip_prefix('+').unwrap_or(d)),
    };
    let d = d.strip_prefix(['P', 'p'])?;
    let (mut total, mut num, mut in_time) = (0i64, None::<i64>, false);
    for c in d.chars() {
        match c.to_ascii_uppercase() {
            'T' => in_time = true,
            c if c.is_ascii_digit() => num = Some(num.unwrap_or(0).saturating_mul(10).saturating_add(c as i64 - '0' as i64)),
            u => {
                let n = num.take()?;
                total = total.saturating_add(match (u, in_time) {
                    ('W', _) => n.saturating_mul(7 * 1440),
                    ('D', _) => n.saturating_mul(1440),
                    ('H', true) => n.saturating_mul(60),
                    ('M', true) => n,
                    ('S', true) => n / 60,
                    _ => return None,
                });
            }
        }
    }
    let total = total.min(MAX_LENGTH);
    Some(if neg { -total } else { total })
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

#[derive(Debug)]
struct Rule {
    freq: Freq,
    interval: i64,
    count: Option<usize>,
    until: Option<When>,
    /// (ordinal, day): 0 any, 2 the second, -1 the last
    byday: Vec<(i32, Weekday)>,
    bymonthday: Vec<i32>,
    bymonth: Vec<u32>,
    /// which of the days of a period (a month, mostly): 1 the first, -1 the last
    bysetpos: Vec<i32>,
    /// the day a week starts on
    wkst: Weekday,
}

/// The days BYSETPOS leaves of a week, month or year
struct Period {
    first: NaiveDate,
    last: NaiveDate,
    chosen: HashSet<NaiveDate>,
}

fn weekday(s: &str) -> Option<Weekday> {
    Some(match s {
        "MO" => Weekday::Mon,
        "TU" => Weekday::Tue,
        "WE" => Weekday::Wed,
        "TH" => Weekday::Thu,
        "FR" => Weekday::Fri,
        "SA" => Weekday::Sat,
        "SU" => Weekday::Sun,
        _ => return None,
    })
}

/// The good values of a list in a rule, each once. None when values were
/// given and not one is good: when it repeats is not known then
fn values<T: PartialEq>(list: &str, good: impl Fn(&str) -> Option<T>, order: impl Fn(&T) -> i64) -> Option<Vec<T>> {
    let mut v: Vec<T> = list.split(',').filter_map(|x| good(x.trim())).collect();
    v.sort_by_key(order);
    v.dedup();
    (list.is_empty() || !v.is_empty()).then_some(v)
}

/// "MO", "2TU", "-1FR"
fn day_of_week(s: &str) -> Option<(i32, Weekday)> {
    let (n, w) = s.split_at_checked(s.len().saturating_sub(2))?;
    let n = if n.is_empty() || n == "+" { 0 } else { n.parse().ok().filter(|n: &i32| (1..=53).contains(&n.abs()))? };
    Some((n, weekday(w)?))
}

fn rule(v: &str, tzid: &Prop) -> Option<Rule> {
    let number = |most: i32| move |x: &str| x.parse::<i32>().ok().filter(|n| (-most..=most).contains(n) && *n != 0);
    let mut r = Rule { freq: Freq::Daily, interval: 1, count: None, until: None, byday: vec![], bymonthday: vec![], bymonth: vec![], bysetpos: vec![], wkst: Weekday::Mon };
    let mut freq = None;
    for part in v.split(';') {
        let Some((k, val)) = part.split_once('=') else { continue };
        let val = val.trim().to_ascii_uppercase();
        match k.trim().to_ascii_uppercase().as_str() {
            "FREQ" => {
                freq = Some(match val.as_str() {
                    "DAILY" => Freq::Daily,
                    "WEEKLY" => Freq::Weekly,
                    "MONTHLY" => Freq::Monthly,
                    "YEARLY" => Freq::Yearly,
                    // hourly and finer: not a calendar's kind of repeat
                    _ => return None,
                })
            }
            "INTERVAL" => r.interval = val.parse::<i64>().ok().filter(|n| *n > 0).unwrap_or(1),
            "COUNT" => r.count = val.parse().ok(),
            "UNTIL" => r.until = when(&val, &Prop { name: String::new(), params: tzid.params.clone(), value: String::new() }),
            "BYDAY" => r.byday = values(&val, day_of_week, |(n, w)| (*n as i64) * 7 + w.num_days_from_monday() as i64)?,
            "BYMONTHDAY" => r.bymonthday = values(&val, number(31), |n| *n as i64)?,
            "BYSETPOS" => r.bysetpos = values(&val, number(366), |n| *n as i64)?,
            "WKST" => r.wkst = weekday(&val).unwrap_or(Weekday::Mon),
            "BYMONTH" => r.bymonth = values(&val, |x| x.parse::<u32>().ok().filter(|n| (1..=12).contains(n)), |n| *n as i64)?,
            _ => {}
        }
    }
    r.freq = freq?;
    Some(r)
}

#[cfg(test)]
thread_local! {
    /// values of rules looked at so far
    static STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn days_in_month(d: NaiveDate) -> u32 {
    crate::calendar::days_in_month(d.year(), d.month())
}

impl Rule {
    fn day_ok(&self, d: NaiveDate, start: NaiveDate) -> bool {
        if self.byday.is_empty() && self.bymonthday.is_empty() {
            return d.day() == start.day();
        }
        let dim = days_in_month(d) as i32;
        let nth = ((d.day() - 1) / 7 + 1) as i32;
        let from_end = -((dim - d.day() as i32) / 7 + 1);
        // with both, the day has to be both (a Friday the 13th)
        (self.byday.is_empty() || self.byday.iter().any(|&(n, w)| w == d.weekday() && (n == 0 || n == nth || n == from_end)))
            && (self.bymonthday.is_empty() || self.bymonthday.iter().any(|&v| (v > 0 && d.day() as i32 == v) || (v < 0 && d.day() as i32 == dim + 1 + v)))
    }

    /// The first day of the week of `d`
    fn week(&self, d: NaiveDate) -> NaiveDate {
        d - Duration::days(d.weekday().days_since(self.wkst) as i64)
    }

    /// Does the rule fall on day `d` (s: the first day)? `period`: what
    /// BYSETPOS chose in the last one looked at
    fn hits(&self, d: NaiveDate, s: NaiveDate, period: &mut Option<Period>) -> bool {
        if self.bysetpos.is_empty() {
            return self.day_hits(d, s);
        }
        if let Some(p) = period.as_ref().filter(|p| (p.first..=p.last).contains(&d)) {
            return p.chosen.contains(&d);
        }
        let date = |y, m, day| NaiveDate::from_ymd_opt(y, m, day).unwrap_or(d);
        let (first, last) = match self.freq {
            Freq::Daily => (d, d),
            Freq::Weekly => (self.week(d), self.week(d) + Duration::days(6)),
            Freq::Monthly => (date(d.year(), d.month(), 1), date(d.year(), d.month(), days_in_month(d))),
            Freq::Yearly => (date(d.year(), 1, 1), date(d.year(), 12, 31)),
        };
        let all: Vec<NaiveDate> = first.iter_days().take_while(|x| *x <= last).filter(|x| self.day_hits(*x, s)).collect();
        let at = |p: i32| if p > 0 { Some(p as usize - 1) } else { all.len().checked_sub(p.unsigned_abs() as usize) };
        let chosen: HashSet<NaiveDate> = self.bysetpos.iter().filter_map(|&p| all.get(at(p)?).copied()).collect();
        period.insert(Period { first, last, chosen }).chosen.contains(&d)
    }

    /// `hits`, before BYSETPOS picks some of the days
    fn day_hits(&self, d: NaiveDate, s: NaiveDate) -> bool {
        #[cfg(test)]
        STEPS.with(|n| n.set(n.get() + 1 + self.byday.len() + self.bymonthday.len() + self.bymonth.len()));
        if !self.bymonth.is_empty() && !self.bymonth.contains(&d.month()) {
            return false;
        }
        let months = (d.year() * 12 + d.month0() as i32 - s.year() * 12 - s.month0() as i32) as i64;
        match self.freq {
            Freq::Daily => {
                (d - s).num_days() % self.interval == 0
                    && (self.byday.is_empty() || self.byday.iter().any(|&(_, w)| w == d.weekday()))
                    && (self.bymonthday.is_empty() || self.day_ok(d, s))
            }
            Freq::Weekly => {
                let weeks = (self.week(d) - self.week(s)).num_days() / 7;
                weeks % self.interval == 0 && if self.byday.is_empty() { d.weekday() == s.weekday() } else { self.byday.iter().any(|&(_, w)| w == d.weekday()) }
            }
            Freq::Monthly => months % self.interval == 0 && self.day_ok(d, s),
            Freq::Yearly => {
                (d.year() - s.year()) as i64 % self.interval == 0
                    && (!self.bymonth.is_empty() || d.month() == s.month())
                    && self.day_ok(d, s)
            }
        }
    }
}

/// One VEVENT as read
#[derive(Debug, Default)]
struct Raw {
    uid: String,
    title: String,
    place: String,
    start: Option<When>,
    end: Option<When>,
    duration: Option<i64>,
    rrule: Option<Rule>,
    has_rrule: bool,
    /// days added to the series, or to a single event
    rdates: Vec<When>,
    /// ...also when they could not be read
    has_rdate: bool,
    exdates: Vec<When>,
    recurrence_id: Option<When>,
    cancelled: bool,
    alarm: Option<i32>,
}

fn read(text: &str) -> (String, Vec<Raw>) {
    let mut name = String::new();
    let mut events = Vec::new();
    let mut cur: Option<Raw> = None;
    // nesting inside the event (VALARM), or a part we skip (VTIMEZONE)
    let mut depth: Vec<String> = Vec::new();
    for line in unfold(text) {
        let Some(p) = prop(&line) else { continue };
        match p.name.as_str() {
            "BEGIN" => {
                let what = p.value.trim().to_ascii_uppercase();
                if what == "VEVENT" && cur.is_none() && depth.is_empty() {
                    cur = Some(Raw::default());
                } else if what != "VCALENDAR" {
                    depth.push(what);
                }
                continue;
            }
            "END" => {
                let what = p.value.trim().to_ascii_uppercase();
                if what == "VEVENT" && depth.is_empty() {
                    events.extend(cur.take());
                } else if depth.last() == Some(&what) {
                    depth.pop();
                }
                continue;
            }
            _ => {}
        }
        let Some(e) = cur.as_mut() else {
            if depth.is_empty() && p.name == "X-WR-CALNAME" {
                name = unescape(&p.value);
            }
            continue;
        };
        if let Some(inner) = depth.last() {
            if inner == "VALARM" && p.name == "TRIGGER" && e.alarm.is_none() && p.param("VALUE").is_none_or(|v| v.eq_ignore_ascii_case("DURATION")) {
                e.alarm = minutes(&p.value).map(|m| (-m).max(0) as i32);
            }
            continue;
        }
        match p.name.as_str() {
            "UID" => e.uid = p.value.trim().to_string(),
            "SUMMARY" => e.title = unescape(&p.value),
            "LOCATION" => e.place = unescape(&p.value),
            "DTSTART" => e.start = when(&p.value, &p),
            "DTEND" => e.end = when(&p.value, &p),
            "DURATION" => e.duration = minutes(&p.value),
            "RRULE" => {
                e.has_rrule = true;
                e.rrule = rule(&p.value, &p);
            }
            "RDATE" => {
                e.has_rdate = true;
                e.rdates.extend(p.value.split(',').filter_map(|v| when(v.split('/').next()?, &p)));
            }
            "EXDATE" => e.exdates.extend(p.value.split(',').filter_map(|v| when(v, &p))),
            "RECURRENCE-ID" => e.recurrence_id = when(&p.value, &p),
            "STATUS" => e.cancelled = p.value.trim().eq_ignore_ascii_case("CANCELLED"),
            _ => {}
        }
    }
    (name, events)
}

/// Is `w` the same occurrence as `other` (same day for dates, same moment
/// otherwise)?
fn same(w: &When, other: &When, conv: ToLocal) -> bool {
    if w.is_date() || other.is_date() {
        w.local(conv).date() == other.local(conv).date()
    } else {
        w.local(conv) == other.local(conv)
    }
}

/// The starts of a repeating event that fall from `from` to `to`
fn repeats(r: &Raw, rule: &Rule, start: When, from: NaiveDate, to: NaiveDate, conv: ToLocal) -> Vec<When> {
    let s = start.wall().date();
    let mut out = Vec::new();
    let mut n = 0usize;
    let mut d = s;
    // a day either side: the zone can move an occurrence to the next day
    let last = to + Duration::days(1);
    let mut steps = 0;
    let mut period = None;
    while d <= last && steps < 366 * 80 {
        steps += 1;
        if d == s || rule.hits(d, s, &mut period) {
            let w = start.on(d);
            if let Some(u) = rule.until {
                let past = if u.is_date() || start.is_date() { w.local(conv).date() > u.local(conv).date() } else { w.local(conv) > u.local(conv) };
                if past {
                    break;
                }
            }
            n += 1;
            // the zone moves it by a day at most: long before the window
            // there is no need to know where to
            let day = if (from - d).num_days() > 2 { d } else { w.local(conv).date() };
            if day >= from && day <= to && !r.exdates.iter().any(|x| same(&w, x, conv)) {
                out.push(w);
                if out.len() >= MAX_REPEATS {
                    break;
                }
            }
            if rule.count.is_some_and(|c| n >= c) {
                break;
            }
        }
        d = match d.succ_opt() {
            Some(x) => x,
            None => break,
        };
    }
    out
}

pub(crate) fn parse_with(text: &str, from: NaiveDate, to: NaiveDate, conv: ToLocal) -> Calendar {
    let (name, raws) = read(text);
    // occurrences moved or cancelled one by one: (uid, the occurrence)
    let moved: Vec<(String, When)> = raws.iter().filter_map(|r| Some((r.uid.clone(), r.recurrence_id?))).collect();
    // single events are bounded by the file; one line can give a thousand
    // of the others
    let (mut events, mut many): (Vec<IcsEvent>, Vec<IcsEvent>) = (Vec::new(), Vec::new());
    let today = conv(Utc::now()).date();
    for r in &raws {
        if many.len() > 2 * MAX_FILE {
            nearest(&mut many, MAX_FILE, today, |e| &e.date);
        }
        if r.cancelled {
            continue;
        }
        let Some(start) = r.start else { continue };
        let mut starts = match (&r.rrule, r.recurrence_id) {
            (Some(rule), None) => repeats(r, rule, start, from, to, conv),
            _ => vec![start],
        };
        if r.recurrence_id.is_none() && (r.rrule.is_some() || !r.rdates.is_empty()) {
            for w in r.rdates.iter().filter(|w| (from..=to).contains(&w.local(conv).date())).take(MAX_REPEATS) {
                if !starts.iter().any(|x| same(x, w, conv)) {
                    starts.push(*w);
                }
            }
            starts.retain(|w| !r.exdates.iter().any(|x| same(w, x, conv)) && !moved.iter().any(|(uid, m)| *uid == r.uid && same(w, m, conv)));
        }
        // all day: the days it covers (the end date is the day after)
        let span = match (start, r.end) {
            (When::Date(a), Some(When::Date(b))) => (b - a).num_days().clamp(1, MAX_SPAN),
            (When::Date(_), None) => r.duration.map(|m| (m / 1440).clamp(1, MAX_SPAN)).unwrap_or(1),
            _ => 1,
        };
        let length = match (r.end, r.duration) {
            (Some(e), _) if !start.is_date() => Some(e.local(conv) - start.local(conv)),
            (_, Some(m)) => Some(Duration::minutes(m)),
            _ => None,
        };
        let repeats = r.has_rrule || r.has_rdate || r.recurrence_id.is_some();
        let out = if starts.len() > 1 || span > 1 { &mut many } else { &mut events };
        for w in starts {
            if w.is_date() {
                for k in 0..span {
                    let day = w.wall().date() + Duration::days(k);
                    out.push(IcsEvent { uid: r.uid.clone(), date: day.format("%Y-%m-%d").to_string(), all_day: true, title: r.title.clone(), place: r.place.clone(), alarm: r.alarm, repeats, multi_day: span > 1, ..Default::default() });
                }
            } else {
                let t = w.local(conv);
                let finish = length.and_then(|l| t.checked_add_signed(l)).filter(|e| *e > t);
                let multi_day = finish.is_some_and(|e| e.date() != t.date());
                let end = finish.filter(|e| e.date() == t.date()).map(|e| e.format("%H:%M").to_string()).unwrap_or_default();
                out.push(IcsEvent {
                    uid: r.uid.clone(),
                    date: t.format("%Y-%m-%d").to_string(),
                    time: t.format("%H:%M").to_string(),
                    end,
                    all_day: false,
                    title: r.title.clone(),
                    place: r.place.clone(),
                    alarm: r.alarm,
                    repeats,
                    multi_day,
                });
            }
        }
    }
    if many.len() > MAX_FILE {
        nearest(&mut many, MAX_FILE, today, |e| &e.date);
    }
    events.append(&mut many);
    events.sort_by(|a, b| (&a.date, &a.time).cmp(&(&b.date, &b.time)));
    Calendar { name, events }
}

/// Leaves the `most` of `v` that are nearest to `today`. `date`: YYYY-MM-DD
pub fn nearest<T>(v: &mut Vec<T>, most: usize, today: NaiveDate, date: impl Fn(&T) -> &str) {
    v.sort_by_cached_key(|e| date(e).parse::<NaiveDate>().map(|d| (d - today).num_days().abs()).unwrap_or(i64::MAX));
    v.truncate(most);
}

// ---- writing ----

/// TEXT value: \, ; , and line breaks escaped
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            c => out.push(c),
        }
    }
    out
}

/// A line folded at 75 octets (never inside a character), ending in CRLF
fn fold(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + 8);
    let mut used = 0;
    for c in line.chars() {
        if used + c.len_utf8() > 75 {
            out.push_str("\r\n ");
            used = 1;
        }
        out.push(c);
        used += c.len_utf8();
    }
    out.push_str("\r\n");
    out
}

fn dt_text(n: NaiveDateTime) -> String {
    n.format("%Y%m%dT%H%M%S").to_string()
}

/// DTSTART and DTEND lines (not folded) for `e`. `name` is the TZID to
/// write, if any; `convert` moves the clock times from the first zone
/// (where `e` is written) to the second (the zone of `name`). `length`: of
/// an event that says no end, in minutes; None: it gets no end line
fn time_lines(e: &IcsEvent, name: Option<&str>, convert: Option<(Tz, Tz)>, length: Option<i64>) -> Option<(String, Option<String>)> {
    let day = NaiveDate::parse_from_str(&e.date, "%Y-%m-%d").ok()?;
    if e.all_day {
        let end = day.succ_opt()?;
        return Some((format!("DTSTART;VALUE=DATE:{}", day.format("%Y%m%d")), Some(format!("DTEND;VALUE=DATE:{}", end.format("%Y%m%d")))));
    }
    let start = day.and_time(chrono::NaiveTime::parse_from_str(&e.time, "%H:%M").ok()?);
    let end = match chrono::NaiveTime::parse_from_str(&e.end, "%H:%M").ok() {
        Some(t) if day.and_time(t) > start => Some(day.and_time(t)),
        // moved so late that its end is another day's
        Some(_) => start.checked_add_signed(Duration::hours(1)),
        None => length.and_then(|m| start.checked_add_signed(Duration::minutes(m))),
    };
    let to_zone = |n: NaiveDateTime| match convert {
        Some((from, to)) => instant(n, from).map_or(n, |t| t.with_timezone(&to).naive_local()),
        None => n,
    };
    let line = |k: &str, n: NaiveDateTime| match name {
        // UTC has a form of its own, with no zone to describe
        Some("UTC") => format!("{k}:{}Z", dt_text(to_zone(n))),
        Some(z) => format!("{k};TZID={z}:{}", dt_text(to_zone(n))),
        None => format!("{k}:{}", dt_text(to_zone(n))),
    };
    Some((line("DTSTART", start), end.map(|t| line("DTEND", t))))
}

/// A change of a zone's clock: one part of a VTIMEZONE
struct Shift {
    /// The clock when it happens, as it was until then
    at: NaiveDateTime,
    /// Seconds ahead of UTC, before and after
    from: i32,
    to: i32,
    summer: bool,
    name: Option<String>,
}

fn offset(tz: Tz, at: DateTime<Utc>) -> i32 {
    tz.offset_from_utc_datetime(&at.naive_utc()).fix().local_minus_utc()
}

/// The change of `tz` between `a` and `b`, a week apart at most. None: the
/// offset is the same
fn shift(tz: Tz, mut a: DateTime<Utc>, mut b: DateTime<Utc>) -> Option<(DateTime<Utc>, Shift)> {
    let to = offset(tz, b);
    if offset(tz, a) == to {
        return None;
    }
    // `b` always has the new offset and `a` does not
    while b - a > Duration::seconds(1) {
        let mid = a + Duration::seconds((b - a).num_seconds() / 2);
        if offset(tz, mid) == to { b = mid } else { a = mid }
    }
    let from = offset(tz, a);
    Some((b, part(tz, b, b.naive_utc() + Duration::seconds(from.into()), from)))
}

/// What `tz` has from `t` on
fn part(tz: Tz, t: DateTime<Utc>, at: NaiveDateTime, from: i32) -> Shift {
    let o = tz.offset_from_utc_datetime(&t.naive_utc());
    Shift { at, from, to: offset(tz, t), summer: o.dst_offset() > Duration::zero(), name: o.abbreviation().map(|n| n.to_string()) }
}

/// The changes of `tz` that say what its clock is from `start` to `end`:
/// the last one before, those in between, and the next one if it comes
/// within about a year
fn shifts(tz: Tz, start: DateTime<Utc>, end: DateTime<Utc>) -> Vec<Shift> {
    let week = Duration::weeks(1);
    let old = DateTime::UNIX_EPOCH.min(start - week);
    let before = std::iter::successors(Some(start), |t| Some(*t - week)).take_while(|t| *t > old).find_map(|t| shift(tz, t - week, t));
    // none since 1970: the same as long as anyone asks
    let first = before.map_or_else(|| part(tz, start, old.date_naive().and_time(chrono::NaiveTime::MIN), offset(tz, start)), |x| x.1);
    let mut out = vec![first];
    let mut t = start;
    while t < end + Duration::days(400) {
        match shift(tz, t, t + week) {
            Some((at, s)) => {
                out.push(s);
                if at > end {
                    break;
                }
                t = at;
            }
            None => t += week,
        }
    }
    out
}

/// +HHMM, with seconds only where a zone had them
fn offset_text(s: i32) -> String {
    let (sign, a) = (if s < 0 { '-' } else { '+' }, s.abs());
    let secs = if a % 60 > 0 { format!("{:02}", a % 60) } else { String::new() };
    format!("{sign}{:02}{:02}{secs}", a / 3600, a / 60 % 60)
}

/// Its inverse
fn offset_secs(t: &str) -> Option<i32> {
    let t = t.trim();
    let (sign, d) = (if t.starts_with('-') { -1 } else { 1 }, t.strip_prefix(['+', '-'])?);
    let n = |r: std::ops::Range<usize>| d.get(r)?.parse::<i32>().ok();
    Some(sign * (n(0..2)? * 3600 + n(2..4)? * 60 + n(4..6).unwrap_or(0)))
}

fn shift_lines(s: &Shift) -> Vec<String> {
    let kind = if s.summer { "DAYLIGHT" } else { "STANDARD" };
    let mut v = vec![format!("BEGIN:{kind}"), format!("DTSTART:{}", dt_text(s.at)), format!("TZOFFSETFROM:{}", offset_text(s.from)), format!("TZOFFSETTO:{}", offset_text(s.to))];
    v.extend(s.name.as_ref().map(|n| format!("TZNAME:{}", escape(n))));
    v.push(format!("END:{kind}"));
    v
}

/// The changes a VTIMEZONE lists one by one: when (UTC) and the offset from
/// then on. None: it has rules, or parts we cannot read
fn listed(zone: &[Option<Prop>]) -> Option<Vec<(NaiveDateTime, i32)>> {
    let mut out = Vec::new();
    let (mut at, mut from, mut to) = (None, None, None);
    for p in zone.iter().flatten() {
        match p.name.as_str() {
            "RRULE" | "RDATE" => return None,
            "BEGIN" => (at, from, to) = (None, None, None),
            "DTSTART" => at = when(&p.value, p).map(|w| w.wall()),
            "TZOFFSETFROM" => from = offset_secs(&p.value),
            "TZOFFSETTO" => to = offset_secs(&p.value),
            "END" => out.push((at? - Duration::seconds(from?.into()), to?)),
            _ => {}
        }
    }
    Some(out)
}

/// `text` with a VTIMEZONE for the zone of these lines (`time_lines`). One
/// that is there stays, line for line. If it only lists changes one by one,
/// as ours do, and not those of the event's day, they are added to it
fn with_zone(text: String, start: &str, end: Option<&str>, eol: &str) -> String {
    let zoned = |l: &str| {
        let p = prop(l)?;
        let When::Zoned(n, tz) = when(&p.value, &p)? else { return None };
        Some((p.param("TZID")?.to_string(), tz, instant(n, tz)?))
    };
    let Some((id, tz, a)) = zoned(start) else { return text };
    let b = end.and_then(zoned).map_or(a, |x| x.2);
    let g = groups(&text);
    let props: Vec<Option<Prop>> = g.iter().map(|x| prop(&x.logical)).collect();
    let is = |i: usize, name: &str, what: &str| props[i].as_ref().is_some_and(|p| p.name == name && p.value.trim().eq_ignore_ascii_case(what));
    let there = (0..g.len()).filter(|i| is(*i, "BEGIN", "VTIMEZONE")).find_map(|i| {
        let to = (i..g.len()).find(|j| is(*j, "END", "VTIMEZONE"))?;
        props[i..to].iter().flatten().any(|p| p.name == "TZID" && unescape(&p.value) == id.trim()).then_some((i, to))
    });
    let (at, lines) = match there {
        Some((i, to)) => {
            let Some(has) = listed(&props[i + 1..to]) else { return text };
            let right = |t: DateTime<Utc>| has.iter().filter(|(at, _)| *at <= t.naive_utc()).max_by_key(|x| x.0).is_some_and(|x| x.1 == offset(tz, t));
            if right(a) && right(b) {
                return text;
            }
            let new = shifts(tz, a, b).into_iter().filter(|s| !has.contains(&(s.at - Duration::seconds(s.from.into()), s.to)));
            (to, new.flat_map(|s| shift_lines(&s)).collect::<Vec<_>>())
        }
        None => {
            let Some(at) = (0..g.len()).find(|i| is(*i, "BEGIN", "VEVENT")) else { return text };
            let mut v = vec!["BEGIN:VTIMEZONE".to_string(), format!("TZID:{}", escape(&id))];
            v.extend(shifts(tz, a, b).iter().flat_map(shift_lines));
            v.push("END:VTIMEZONE".into());
            (at, v)
        }
    };
    let new = lines.iter().map(|l| fold(l).replace("\r\n", eol)).collect::<String>();
    let raw = |g: &[Group]| g.iter().map(|x| x.raw.as_str()).collect::<String>();
    raw(&g[..at]) + &new + &raw(&g[at..])
}

fn alarm_lines(minutes: i32, title: &str) -> Vec<String> {
    vec!["BEGIN:VALARM".into(), "ACTION:DISPLAY".into(), format!("DESCRIPTION:{}", escape(title)), format!("TRIGGER:-PT{minutes}M"), "END:VALARM".into()]
}

/// A whole calendar file with the one event. `tz` is the zone the times
/// are in (an IANA name; anything else writes floating times); `stamp`
/// is DTSTAMP, UTC as YYYYMMDDTHHMMSSZ. The zone is described with it
/// (VTIMEZONE), only as far as this event needs
pub fn write_event(e: &IcsEvent, tz: &str, stamp: &str) -> String {
    let zone_name = tz.parse::<Tz>().ok().map(|_| tz);
    let mut lines: Vec<String> = vec!["BEGIN:VCALENDAR".into(), "PRODID:-//Cheip OS//Calendar//EN".into(), "VERSION:2.0".into(), "BEGIN:VEVENT".into(), format!("UID:{}", e.uid), format!("DTSTAMP:{stamp}")];
    let times = time_lines(e, zone_name, None, Some(60));
    if let Some((s, end)) = &times {
        lines.push(s.clone());
        lines.extend(end.clone());
    }
    lines.push(format!("SUMMARY:{}", escape(&e.title)));
    if !e.place.is_empty() {
        lines.push(format!("LOCATION:{}", escape(&e.place)));
    }
    if let Some(m) = e.alarm.filter(|m| *m > 0) {
        lines.extend(alarm_lines(m, &e.title));
    }
    lines.push("END:VEVENT".into());
    lines.push("END:VCALENDAR".into());
    let text = lines.iter().map(|l| fold(l)).collect();
    match times {
        Some((s, end)) => with_zone(text, &s, end.as_deref(), "\r\n"),
        None => text,
    }
}

/// A line of a file with the lines that continue it
struct Group {
    raw: String,
    logical: String,
}

fn groups(raw: &str) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    for seg in raw.split_inclusive('\n') {
        let body = seg.trim_end_matches(['\r', '\n']);
        if let (Some(rest), Some(last)) = (body.strip_prefix([' ', '\t']), out.last_mut()) {
            last.raw.push_str(seg);
            last.logical.push_str(rest);
        } else {
            out.push(Group { raw: seg.to_string(), logical: body.to_string() });
        }
    }
    out
}

/// The events of a file as ranges of groups (BEGIN line, END line)
fn vevents(props: &[Option<Prop>]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut start = None;
    for (i, p) in props.iter().enumerate() {
        let Some(p) = p else { continue };
        let v = p.value.trim().to_ascii_uppercase();
        match p.name.as_str() {
            "BEGIN" => {
                if v == "VEVENT" && stack.len() <= 1 && start.is_none() {
                    start = Some(i);
                }
                stack.push(v);
            }
            "END" => {
                if stack.pop().as_deref() == Some("VEVENT") && stack.len() <= 1 {
                    if let Some(s) = start.take() {
                        out.push((s, i));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// As `IcsEvent::alarm` for `patch_event`: leave the event's alarms as they
/// are. Not every alarm fits in minutes before the start
pub const KEEP_ALARM: i32 = -1;

/// `raw` (a calendar file as a server keeps it) with the event whose UID is
/// `e.uid` changed to `e`: start and end (only when they are others now),
/// title, place and first alarm are written again, SEQUENCE and DTSTAMP
/// bumped, every other line left byte for byte. The times of `e` are in
/// `tz`; an event that has its own TZID keeps it, and its VTIMEZONE
/// (`with_zone`). None when the event is not there or repeats (RRULE,
/// RDATE, RECURRENCE-ID)
pub fn patch_event(raw: &str, e: &IcsEvent, tz: &str) -> Option<String> {
    let g = groups(raw);
    let props: Vec<Option<Prop>> = g.iter().map(|x| prop(&x.logical)).collect();
    let mut target = None;
    for (s, t) in vevents(&props) {
        let (mut depth, mut uid, mut series) = (0, None, false);
        for p in props[s + 1..t].iter().flatten() {
            match p.name.as_str() {
                "BEGIN" => depth += 1,
                "END" => depth -= 1,
                "UID" if depth == 0 => uid = Some(p.value.trim()),
                "RRULE" | "RDATE" | "RECURRENCE-ID" if depth == 0 => series = true,
                _ => {}
            }
        }
        if uid == Some(e.uid.trim()) {
            if series {
                return None;
            }
            target.get_or_insert((s, t));
        }
    }
    let (s, t) = target?;
    let eol = if raw.contains("\r\n") { "\r\n" } else { "\n" };
    let nl = |l: &str| format!("{}{}", fold(l).trim_end_matches("\r\n"), eol);

    // the event's own zone, and what it had
    let own = props[s + 1..t].iter().flatten().find(|p| p.name == "DTSTART").and_then(|p| p.param("TZID").map(|z| z.to_string()));
    let phone: Option<Tz> = tz.parse().ok();
    let (name, convert) = match &own {
        // a zone we cannot read: the clock times cannot be moved into it
        Some(z) if zone(z).is_none() && z != tz => return None,
        Some(z) => (Some(z.clone()), phone.zip(zone(z)).filter(|(a, b)| a != b)),
        None => (phone.map(|_| tz.to_string()), None),
    };
    let had_end = props[s + 1..t].iter().flatten().any(|p| p.name == "DTEND" || p.name == "DURATION");
    // an end that is not after the start shows as none: no length
    let (start_line, end_line) = time_lines(e, name.as_deref(), convert, had_end.then_some(0))?;
    // the same start and end: their lines stay as they are, whatever they say
    let here = |u: DateTime<Utc>| phone.map_or_else(|| u.with_timezone(&chrono::Local).naive_local(), |z| u.with_timezone(&z).naive_local());
    let day = NaiveDate::parse_from_str(&e.date, "%Y-%m-%d").ok()?;
    let same_time = parse_with(raw, day, day, &here).events.iter().any(|w| w.uid == e.uid.trim() && (&w.date, &w.time, &w.end, w.all_day, w.multi_day) == (&e.date, &e.time, &e.end, e.all_day, false));
    let stamp = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();

    let mut out: String = g[..=s].iter().map(|x| x.raw.as_str()).collect();
    let (mut did_start, mut did_end, mut did_title, mut did_place, mut did_alarm, mut did_seq, mut did_stamp) = (same_time, same_time, false, false, false, false, false);
    let want_alarm = e.alarm.filter(|m| *m > 0);
    let keep_alarm = e.alarm == Some(KEEP_ALARM);
    let mut depth = 0;
    let mut i = s + 1;
    while i < t {
        let gr = &g[i];
        let Some(p) = &props[i] else {
            out.push_str(&gr.raw);
            i += 1;
            continue;
        };
        if depth > 0 || p.name == "BEGIN" || p.name == "END" {
            if p.name == "BEGIN" && depth == 0 && p.value.trim().eq_ignore_ascii_case("VALARM") && !did_alarm {
                // the first alarm: to its END
                let mut j = i + 1;
                let mut old = None;
                while j < t && !props[j].as_ref().is_some_and(|q| q.name == "END" && q.value.trim().eq_ignore_ascii_case("VALARM")) {
                    if let Some(q) = &props[j] {
                        if q.name == "TRIGGER" && old.is_none() {
                            old = minutes(&q.value).map(|m| (-m).max(0) as i32);
                        }
                    }
                    j += 1;
                }
                let end = (j + 1).min(t);
                did_alarm = true;
                if keep_alarm || (want_alarm.is_some() && old == want_alarm) {
                    out.extend(g[i..end].iter().map(|x| x.raw.as_str()));
                } else if let Some(m) = want_alarm {
                    out.extend(alarm_lines(m, &e.title).iter().map(|l| nl(l)));
                }
                i = end;
                continue;
            }
            if p.name == "BEGIN" {
                depth += 1;
            } else if p.name == "END" {
                depth -= 1;
            }
            out.push_str(&gr.raw);
            i += 1;
            continue;
        }
        match p.name.as_str() {
            "DTSTART" | "DTEND" | "DURATION" if same_time => out.push_str(&gr.raw),
            "DTSTART" => {
                if !did_start {
                    out.push_str(&nl(&start_line));
                    did_start = true;
                    if !had_end && !did_end {
                        if let Some(l) = &end_line {
                            out.push_str(&nl(l));
                        }
                        did_end = true;
                    }
                }
            }
            "DTEND" | "DURATION" => {
                if !did_end {
                    if let Some(l) = &end_line {
                        out.push_str(&nl(l));
                    }
                    did_end = true;
                }
            }
            "SUMMARY" => {
                if !did_title {
                    out.push_str(&if unescape(&p.value) == e.title.trim() { gr.raw.clone() } else { nl(&format!("SUMMARY:{}", escape(&e.title))) });
                    did_title = true;
                }
            }
            "LOCATION" => {
                if !did_place {
                    if unescape(&p.value) == e.place.trim() {
                        out.push_str(&gr.raw);
                    } else if !e.place.is_empty() {
                        out.push_str(&nl(&format!("LOCATION:{}", escape(&e.place))));
                    }
                    did_place = true;
                }
            }
            "SEQUENCE" => {
                if !did_seq {
                    let n: i64 = p.value.trim().parse().unwrap_or(0);
                    out.push_str(&nl(&format!("SEQUENCE:{}", n.saturating_add(1))));
                    did_seq = true;
                }
            }
            "DTSTAMP" => {
                if !did_stamp {
                    out.push_str(&nl(&format!("DTSTAMP:{stamp}")));
                    did_stamp = true;
                }
            }
            _ => out.push_str(&gr.raw),
        }
        i += 1;
    }
    // what the event did not have yet
    if !did_start {
        out.push_str(&nl(&start_line));
    }
    if !did_end && !did_start {
        if let Some(l) = &end_line {
            out.push_str(&nl(l));
        }
    }
    if !did_title {
        out.push_str(&nl(&format!("SUMMARY:{}", escape(&e.title))));
    }
    if !did_place && !e.place.is_empty() {
        out.push_str(&nl(&format!("LOCATION:{}", escape(&e.place))));
    }
    if !did_alarm {
        if let Some(m) = want_alarm {
            out.extend(alarm_lines(m, &e.title).iter().map(|l| nl(l)));
        }
    }
    if !did_seq {
        out.push_str(&nl("SEQUENCE:1"));
    }
    if !did_stamp {
        out.push_str(&nl(&format!("DTSTAMP:{stamp}")));
    }
    out.extend(g[t..].iter().map(|x| x.raw.as_str()));
    Some(if same_time { out } else { with_zone(out, &start_line, end_line.as_deref(), eol) })
}

/// What tells one version of the event `uid` from another, however the
/// server lays its text out: SEQUENCE and DTSTAMP. None: not in `raw`
pub fn version(raw: &str, uid: &str) -> Option<String> {
    let props: Vec<Option<Prop>> = groups(raw).iter().map(|x| prop(&x.logical)).collect();
    vevents(&props).into_iter().find_map(|(s, t)| {
        let (mut depth, mut mine, mut seq, mut stamp) = (0, false, 0i64, String::new());
        for p in props[s + 1..t].iter().flatten() {
            match p.name.as_str() {
                "BEGIN" => depth += 1,
                "END" => depth -= 1,
                "UID" if depth == 0 => mine = p.value.trim() == uid.trim(),
                "SEQUENCE" if depth == 0 => seq = p.value.trim().parse().unwrap_or(0),
                "DTSTAMP" if depth == 0 => stamp = p.value.trim().to_string(),
                _ => {}
            }
        }
        mine.then(|| format!("{} {seq} {stamp}", uid.trim()))
    })
}

/// The lines of the event `uid` that people write and the phone does not
/// show: notes, guests, links. In no order of the server's
pub fn unseen(raw: &str, uid: &str) -> String {
    const NAMES: [&str; 10] = ["DESCRIPTION", "X-ALT-DESC", "ATTENDEE", "ORGANIZER", "COMMENT", "CONTACT", "ATTACH", "URL", "CATEGORIES", "STATUS"];
    let groups = groups(raw);
    let props: Vec<Option<Prop>> = groups.iter().map(|x| prop(&x.logical)).collect();
    for (s, t) in vevents(&props) {
        let (mut depth, mut mine, mut lines) = (0, false, Vec::new());
        for i in s + 1..t {
            let Some(p) = &props[i] else { continue };
            match p.name.as_str() {
                "BEGIN" => depth += 1,
                "END" => depth -= 1,
                "UID" if depth == 0 => mine = p.value.trim() == uid.trim(),
                n if depth == 0 && NAMES.contains(&n) => lines.push(groups[i].logical.trim()),
                _ => {}
            }
        }
        if mine {
            lines.sort_unstable();
            return lines.join("\n");
        }
    }
    String::new()
}

/// `raw` with the UID `old` written as `new`, every other line as it is
pub fn set_uid(raw: &str, old: &str, new: &str) -> String {
    let eol = if raw.contains("\r\n") { "\r\n" } else { "\n" };
    groups(raw)
        .into_iter()
        .map(|g| match prop(&g.logical) {
            Some(p) if p.name == "UID" && p.value.trim() == old.trim() => format!("{}{eol}", fold(&format!("UID:{new}")).trim_end_matches("\r\n")),
            _ => g.raw,
        })
        .collect()
}

/// A new unique id for an event: 32 hex characters and `@cheip`
pub fn new_uid() -> String {
    let mut b = [0u8; 16];
    #[cfg(feature = "native")]
    let ok = getrandom::getrandom(&mut b).is_ok();
    #[cfg(not(feature = "native"))]
    let ok = false;
    if !ok {
        // no system randomness: the standard library's random hash keys
        use std::hash::{BuildHasher, Hasher};
        for c in b.chunks_mut(8) {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
            c.copy_from_slice(&h.finish().to_le_bytes());
        }
    }
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{hex}@cheip")
}

/// A calendar link as typed or pasted: webcal:// is https://, a bare
/// address gets https://. None when it is not a web address
pub fn link(s: &str) -> Option<String> {
    let s = s.trim();
    let lower = s.to_ascii_lowercase();
    let url = if let Some(rest) = lower.strip_prefix("webcals://").or_else(|| lower.strip_prefix("webcal://")) {
        format!("https://{}", &s[s.len() - rest.len()..])
    } else if lower.starts_with("https://") || lower.starts_with("http://") {
        s.to_string()
    } else if !s.is_empty() && !s.contains(' ') && s.contains('.') && !s.contains("://") {
        format!("https://{s}")
    } else {
        return None;
    };
    let u = url::Url::parse(&url).ok()?;
    u.host_str().filter(|h| !h.is_empty())?;
    Some(url)
}

/// The site of a link, to show instead of the link itself (it can carry a
/// private key)
pub fn host(url: &str) -> String {
    url::Url::parse(url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Local;

    const PLAIN: &str = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:a@x\r\nDTSTAMP:20261201T100000Z\r\nSEQUENCE:2\r\nDTSTART:20261215T090000Z\r\nDTEND:20261215T100000Z\r\nSUMMARY:A\r\nBEGIN:VALARM\r\nUID:alarm\r\nTRIGGER;VALUE=DATE-TIME:20261215T080000Z\r\nACTION:DISPLAY\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    #[test]
    fn versions_do_not_depend_on_the_layout() {
        assert_eq!(version(PLAIN, "a@x").unwrap(), "a@x 2 20261201T100000Z");
        let other = PLAIN.replace("\r\n", "\n").replace("UID:a@x\n", "").replace("SUMMARY:A\n", "SUMMARY:A\nUID:a\n @x\n");
        assert_eq!(version(&other, "a@x"), version(PLAIN, "a@x"));
        assert_eq!(version(PLAIN, "alarm"), None);
        assert_ne!(version(&PLAIN.replace("E:2", "E:3"), "a@x"), version(PLAIN, "a@x"));
    }

    #[test]
    fn set_uid_touches_nothing_else() {
        assert_eq!(set_uid(PLAIN, "a@x", "b@y"), PLAIN.replace("UID:a@x", "UID:b@y"));
        assert_eq!(set_uid(PLAIN, "zzz", "b@y"), PLAIN);
    }

    #[test]
    fn keep_alarm_keeps_one_we_cannot_say_in_minutes() {
        let e = IcsEvent { uid: "a@x".into(), date: "2026-12-15".into(), time: "09:00".into(), end: "10:00".into(), title: "B".into(), alarm: Some(KEEP_ALARM), ..Default::default() };
        assert!(patch_event(PLAIN, &e, "UTC").unwrap().contains("TRIGGER;VALUE=DATE-TIME:20261215T080000Z"));
        assert!(!patch_event(PLAIN, &IcsEvent { alarm: Some(0), ..e }, "UTC").unwrap().contains("VALARM"));
    }

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    /// The phone one hour ahead of UTC (Lagos)
    fn lagos(u: DateTime<Utc>) -> NaiveDateTime {
        u.naive_utc() + Duration::hours(1)
    }

    fn cal(body: &str) -> Calendar {
        let text = format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}\r\nEND:VCALENDAR\r\n");
        parse_with(&text, d("2026-01-01"), d("2027-12-31"), &lagos)
    }

    fn when_of(c: &Calendar) -> Vec<String> {
        c.events.iter().map(|e| format!("{} {}", e.date, e.time).trim().to_string()).collect()
    }

    #[test]
    fn utc_event_in_local_time() {
        let c = cal("BEGIN:VEVENT\r\nUID:a@x\r\nDTSTART:20261213T090000Z\r\nDTEND:20261213T103000Z\r\nSUMMARY:Stand-up\r\nLOCATION:Room 2\\, first floor\r\nEND:VEVENT");
        assert_eq!(c.events.len(), 1);
        let e = &c.events[0];
        assert_eq!((e.date.as_str(), e.time.as_str(), e.end.as_str()), ("2026-12-13", "10:00", "11:30"));
        assert_eq!(e.title, "Stand-up");
        assert_eq!(e.place, "Room 2, first floor");
        assert_eq!(e.uid, "a@x");
        assert!(!e.all_day);
    }

    #[test]
    fn folded_lines_escapes_and_name() {
        let c = cal("X-WR-CALNAME:Holidays\\, Nigeria\r\nBEGIN:VEVENT\r\nUID:b\r\nDTSTART;VALUE=DATE:20261225\r\nSUMMARY:Christmas\r\n  Day\\nand more\r\nEND:VEVENT");
        assert_eq!(c.name, "Holidays, Nigeria");
        assert_eq!(c.events[0].title, "Christmas Day\nand more");
        assert!(c.events[0].all_day);
        assert_eq!(c.events[0].time, "");
    }

    #[test]
    fn all_day_over_three_days() {
        let c = cal("BEGIN:VEVENT\r\nUID:c\r\nDTSTART;VALUE=DATE:20261228\r\nDTEND;VALUE=DATE:20261231\r\nSUMMARY:Trip\r\nEND:VEVENT");
        assert_eq!(when_of(&c), ["2026-12-28", "2026-12-29", "2026-12-30"]);
    }

    #[test]
    fn zoned_time_and_windows_names() {
        // 10:00 in Rome in December is 09:00 UTC, 10:00 in Lagos
        let c = cal("BEGIN:VEVENT\r\nUID:d\r\nDTSTART;TZID=Europe/Rome:20261214T100000\r\nSUMMARY:Call\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:e\r\nDTSTART;TZID=\"Eastern Standard Time\":20261214T080000\r\nDURATION:PT45M\r\nSUMMARY:NY\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:f\r\nDTSTART;TZID=/mozilla.org/20050126_1/Europe/London:20260714T100000\r\nSUMMARY:Summer\r\nEND:VEVENT");
        let by = |uid: &str| c.events.iter().find(|e| e.uid == uid).unwrap().clone();
        assert_eq!(by("d").time, "10:00");
        // 08:00 in New York (UTC-5) is 13:00 UTC, 14:00 in Lagos
        assert_eq!((by("e").time.as_str(), by("e").end.as_str()), ("14:00", "14:45"));
        // London in summer is UTC+1: 10:00 there is 10:00 in Lagos
        assert_eq!(by("f").time, "10:00");
    }

    #[test]
    fn floating_time_stays_as_written() {
        let c = cal("BEGIN:VEVENT\r\nUID:g\r\nDTSTART:20261213T180000\r\nSUMMARY:Dinner\r\nEND:VEVENT");
        assert_eq!(c.events[0].time, "18:00");
    }

    #[test]
    fn weekly_with_days_count_and_exdate() {
        let c = cal("BEGIN:VEVENT\r\nUID:w\r\nDTSTART:20261201T080000Z\r\nRRULE:FREQ=WEEKLY;BYDAY=TU,TH;COUNT=5\r\nEXDATE:20261208T080000Z\r\nSUMMARY:Gym\r\nEND:VEVENT");
        // Tue 1, Thu 3, (Tue 8 left out), Thu 10, Tue 15: five counted
        assert_eq!(when_of(&c), ["2026-12-01 09:00", "2026-12-03 09:00", "2026-12-10 09:00", "2026-12-15 09:00"]);
    }

    #[test]
    fn monthly_last_friday_until() {
        let c = cal("BEGIN:VEVENT\r\nUID:m\r\nDTSTART;TZID=Africa/Lagos:20261030T170000\r\nRRULE:FREQ=MONTHLY;BYDAY=-1FR;UNTIL=20270131T235959Z\r\nSUMMARY:Payday drinks\r\nEND:VEVENT");
        assert_eq!(when_of(&c), ["2026-10-30 17:00", "2026-11-27 17:00", "2026-12-25 17:00", "2027-01-29 17:00"]);
    }

    #[test]
    fn yearly_birthday_only_inside_the_window() {
        let c = cal("BEGIN:VEVENT\r\nUID:y\r\nDTSTART;VALUE=DATE:19900315\r\nDTEND;VALUE=DATE:19900316\r\nRRULE:FREQ=YEARLY\r\nSUMMARY:Ada's birthday\r\nEND:VEVENT");
        assert_eq!(when_of(&c), ["2026-03-15", "2027-03-15"]);
    }

    #[test]
    fn monthly_by_month_day_and_interval() {
        let c = cal("BEGIN:VEVENT\r\nUID:r\r\nDTSTART;VALUE=DATE:20260131\r\nRRULE:FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=-1;COUNT=3\r\nSUMMARY:Rent\r\nEND:VEVENT");
        assert_eq!(when_of(&c), ["2026-01-31", "2026-03-31", "2026-05-31"]);
    }

    #[test]
    fn moved_occurrence_and_cancelled_event() {
        let c = cal(concat!(
            "BEGIN:VEVENT\r\nUID:s\r\nDTSTART:20261207T090000Z\r\nRRULE:FREQ=DAILY;COUNT=3\r\nSUMMARY:Sprint\r\nEND:VEVENT\r\n",
            "BEGIN:VEVENT\r\nUID:s\r\nRECURRENCE-ID:20261208T090000Z\r\nDTSTART:20261208T130000Z\r\nSUMMARY:Sprint (moved)\r\nEND:VEVENT\r\n",
            "BEGIN:VEVENT\r\nUID:x\r\nDTSTART:20261209T090000Z\r\nSTATUS:CANCELLED\r\nSUMMARY:Gone\r\nEND:VEVENT"
        ));
        assert_eq!(when_of(&c), ["2026-12-07 10:00", "2026-12-08 14:00", "2026-12-09 10:00"]);
        assert_eq!(c.events[1].title, "Sprint (moved)");
    }

    #[test]
    fn alarm_and_skipped_parts() {
        let c = cal(concat!(
            "BEGIN:VTIMEZONE\r\nTZID:Custom\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n",
            "BEGIN:VEVENT\r\nUID:al\r\nDTSTART:20261213T090000Z\r\nSUMMARY:Dentist\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT1H\r\nDESCRIPTION:Reminder\r\nEND:VALARM\r\nEND:VEVENT"
        ));
        assert_eq!(c.events.len(), 1);
        assert_eq!(c.events[0].alarm, Some(60));
        assert_eq!(c.events[0].title, "Dentist");
    }

    #[test]
    fn bad_input_gives_nothing() {
        assert!(cal("BEGIN:VEVENT\r\nSUMMARY:no start\r\nEND:VEVENT").events.is_empty());
        assert!(parse_with("not a calendar", d("2026-01-01"), d("2026-12-31"), &lagos).events.is_empty());
        assert_eq!(minutes("P1DT2H"), Some(1560));
        assert_eq!(minutes("-PT30M"), Some(-30));
        assert_eq!(minutes("P1W"), Some(10080));
        assert_eq!(minutes("junk"), None);
    }

    #[test]
    fn repeats_and_multi_day_are_marked() {
        let c = cal(concat!(
            "BEGIN:VEVENT\r\nUID:w\r\nDTSTART:20261201T080000Z\r\nRRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:Weekly\r\nEND:VEVENT\r\n",
            "BEGIN:VEVENT\r\nUID:l\r\nDTSTART:20261203T200000Z\r\nDTEND:20261204T040000Z\r\nSUMMARY:Long\r\nEND:VEVENT\r\n",
            "BEGIN:VEVENT\r\nUID:o\r\nDTSTART:20261205T090000Z\r\nDTEND:20261205T100000Z\r\nSUMMARY:One\r\nEND:VEVENT\r\n",
            "BEGIN:VEVENT\r\nUID:t\r\nDTSTART;VALUE=DATE:20261228\r\nDTEND;VALUE=DATE:20261230\r\nSUMMARY:Trip\r\nEND:VEVENT"
        ));
        let of = |uid: &str| c.events.iter().filter(|e| e.uid == uid).cloned().collect::<Vec<_>>();
        assert_eq!(of("w").len(), 3);
        assert!(of("w").iter().all(|e| e.repeats && !e.multi_day));
        assert!(of("l").iter().all(|e| e.multi_day && !e.repeats));
        assert!(of("o").iter().all(|e| !e.multi_day && !e.repeats));
        assert!(of("t").len() == 2 && of("t").iter().all(|e| e.multi_day));
    }

    fn sample(all_day: bool) -> IcsEvent {
        IcsEvent {
            uid: "u1@cheip".into(),
            date: "2026-12-14".into(),
            time: if all_day { String::new() } else { "10:00".into() },
            end: if all_day { String::new() } else { "11:30".into() },
            all_day,
            title: "Lunch, with; back\\slash and a long long long long long long title that must fold".into(),
            place: "Café, Rome".into(),
            alarm: Some(15),
            ..Default::default()
        }
    }

    #[test]
    fn write_then_parse_round_trip() {
        for all_day in [false, true] {
            let e = sample(all_day);
            let text = write_event(&e, "Europe/Rome", "20261213T120000Z");
            assert!(text.starts_with("BEGIN:VCALENDAR\r\n"));
            assert!(text.contains("PRODID:-//Cheip OS//Calendar//EN\r\n") && text.contains("DTSTAMP:20261213T120000Z\r\n"));
            assert!(text.ends_with("\r\n"));
            for l in text.split_inclusive('\n') {
                assert!(l.ends_with("\r\n"), "{l:?}");
                assert!(l.len() - 2 <= 75, "{l:?}");
            }
            let c = parse_with(&text, d("2026-01-01"), d("2027-12-31"), &lagos);
            assert_eq!(c.events.len(), 1);
            let got = &c.events[0];
            assert_eq!((got.uid.as_str(), got.date.as_str(), got.time.as_str(), got.end.as_str()), ("u1@cheip", "2026-12-14", e.time.as_str(), e.end.as_str()));
            assert_eq!((got.title.as_str(), got.place.as_str(), got.alarm, got.all_day), (e.title.as_str(), e.place.as_str(), Some(15), all_day));
        }
        // no end: one hour; no place, no alarm: no lines for them
        let e = IcsEvent { place: String::new(), alarm: None, end: String::new(), ..sample(false) };
        let text = write_event(&e, "Europe/Rome", "20261213T120000Z");
        assert!(text.contains("DTSTART;TZID=Europe/Rome:20261214T100000\r\n") && text.contains("DTEND;TZID=Europe/Rome:20261214T110000\r\n"));
        assert!(!text.contains("LOCATION") && !text.contains("VALARM"));
        assert!(write_event(&sample(true), "Europe/Rome", "x").contains("DTSTART;VALUE=DATE:20261214\r\n"));
    }

    const SERVER: &str = concat!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Other//EN\r\n",
        "BEGIN:VTIMEZONE\r\nTZID:Europe/Rome\r\nBEGIN:STANDARD\r\nDTSTART:19701025T030000\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n",
        "BEGIN:VEVENT\r\nUID:u1@cheip\r\nDTSTAMP:20260101T000000Z\r\nSEQUENCE:2\r\nDTSTART;TZID=Europe/Rome:20261214T100000\r\nDURATION:PT1H\r\n",
        "SUMMARY:Old title\r\nLOCATION:Old place\r\nATTENDEE;CN=Ada:mailto:ada@example.com\r\nX-APPLE-TRAVEL-ADVISORY-BEHAVIOR:AUTOMATIC\r\n",
        "DESCRIPTION:A note that is long enough to have been folded by the server onto\r\n  a second line\r\n",
        "BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT1H\r\nDESCRIPTION:x\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    );

    #[test]
    fn patch_keeps_unknown_lines() {
        let e = IcsEvent { uid: "u1@cheip".into(), date: "2026-12-15".into(), time: "14:00".into(), end: "15:00".into(), title: "New, title".into(), place: String::new(), alarm: None, ..Default::default() };
        let out = patch_event(SERVER, &e, "Europe/Rome").unwrap();
        for keep in [
            "ATTENDEE;CN=Ada:mailto:ada@example.com\r\n",
            "X-APPLE-TRAVEL-ADVISORY-BEHAVIOR:AUTOMATIC\r\n",
            "DESCRIPTION:A note that is long enough to have been folded by the server onto\r\n  a second line\r\n",
            "BEGIN:VTIMEZONE\r\nTZID:Europe/Rome\r\nBEGIN:STANDARD\r\nDTSTART:19701025T030000\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n",
            "PRODID:-//Other//EN\r\n",
        ] {
            assert!(out.contains(keep), "lost {keep:?}");
        }
        assert!(out.contains("SEQUENCE:3\r\n") && !out.contains("SEQUENCE:2"));
        assert!(!out.contains("DTSTAMP:20260101") && !out.contains("DURATION") && !out.contains("VALARM") && !out.contains("LOCATION"));
        assert!(out.contains("DTSTART;TZID=Europe/Rome:20261215T140000\r\nDTEND;TZID=Europe/Rome:20261215T150000\r\n"));
        let c = parse_with(&out, d("2026-01-01"), d("2027-12-31"), &lagos);
        assert_eq!(c.events.len(), 1);
        assert_eq!((c.events[0].title.as_str(), c.events[0].date.as_str(), c.events[0].time.as_str(), c.events[0].end.as_str()), ("New, title", "2026-12-15", "14:00", "15:00"));
        assert_eq!(c.events[0].alarm, None);
        // an unchanged alarm stays as it was; an unknown uid is not found
        let same = IcsEvent { alarm: Some(60), ..e.clone() };
        assert!(patch_event(SERVER, &same, "Europe/Rome").unwrap().contains("DESCRIPTION:x\r\nEND:VALARM"));
        assert!(patch_event(SERVER, &IcsEvent { uid: "zz".into(), ..e }, "Europe/Rome").is_none());
    }

    #[test]
    fn patch_refuses_series() {
        let e = IcsEvent { uid: "s".into(), date: "2026-12-14".into(), time: "10:00".into(), title: "x".into(), ..Default::default() };
        for line in ["RRULE:FREQ=DAILY", "RDATE:20261220T090000Z", "RECURRENCE-ID:20261214T090000Z"] {
            let raw = format!("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:s\r\nDTSTART:20261214T090000Z\r\n{line}\r\nSUMMARY:x\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n");
            assert!(patch_event(&raw, &e, "Europe/Rome").is_none(), "{line}");
        }
    }

    #[test]
    fn new_uids_are_unique_hex() {
        let (a, b) = (new_uid(), new_uid());
        assert_ne!(a, b);
        assert!(a.ends_with("@cheip") && a.len() == 38 && a[..32].chars().all(|c| c.is_ascii_hexdigit()));
    }

    fn raw_with(dtstart: &str) -> String {
        format!("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:z\r\n{dtstart}\r\nSUMMARY:x\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n")
    }

    #[test]
    fn patch_refuses_unknown_tzid() {
        let e = IcsEvent { uid: "z".into(), date: "2026-12-14".into(), time: "10:00".into(), end: "11:00".into(), title: "x".into(), ..Default::default() };
        let raw = raw_with("DTSTART;TZID=Custom Zone:20261214T090000");
        assert!(patch_event(&raw, &e, "Europe/Rome").is_none());
        // the same name as the phone's zone is fine
        assert!(patch_event(&raw_with("DTSTART;TZID=Europe/Rome:20261214T090000"), &e, "Europe/Rome").is_some());
    }

    #[test]
    fn patch_converts_into_event_zone() {
        let e = IcsEvent { uid: "z".into(), date: "2026-12-14".into(), time: "14:00".into(), end: "15:00".into(), title: "x".into(), ..Default::default() };
        let out = patch_event(&raw_with("DTSTART;TZID=America/New_York:20261214T080000\r\nDTEND;TZID=America/New_York:20261214T090000"), &e, "Europe/Rome").unwrap();
        assert!(out.contains("DTSTART;TZID=America/New_York:20261214T080000\r\nDTEND;TZID=America/New_York:20261214T090000\r\n"), "{out}");
        let e2 = IcsEvent { time: "16:30".into(), ..e };
        let out = patch_event(&raw_with("DTSTART;TZID=America/New_York:20261214T080000"), &e2, "Europe/Rome").unwrap();
        assert!(out.contains("DTSTART;TZID=America/New_York:20261214T103000\r\n"), "{out}");
    }

    /// A timed event and its text as `write_event` gives it
    fn written(zone: &str, date: &str, time: &str, end: &str) -> (IcsEvent, String) {
        let e = IcsEvent { uid: "z".into(), date: date.into(), time: time.into(), end: end.into(), title: "x".into(), ..Default::default() };
        let text = write_event(&e, zone, "20261213T120000Z");
        (e, text)
    }

    /// The VTIMEZONEs of a text
    fn zones(text: &str) -> Vec<&str> {
        text.split("BEGIN:VTIMEZONE\r\n").skip(1).map(|z| z.split("END:VTIMEZONE").next().unwrap()).collect()
    }

    fn piece(kind: &str, start: &str, from: &str, to: &str, name: &str) -> String {
        // some zones have no letters, only their offset
        let name = if name.is_empty() { String::new() } else { format!("TZNAME:{name}\r\n") };
        format!("BEGIN:{kind}\r\nDTSTART:{start}\r\nTZOFFSETFROM:{from}\r\nTZOFFSETTO:{to}\r\n{name}END:{kind}\r\n")
    }

    /// The offset a reader that knows nothing but the text gives the wall
    /// clock time `n`, in minutes
    fn by_the_text(zone: &str, n: &str) -> i64 {
        let line = |o: &str, k: &str| o.split("\r\n").find_map(|l| l.strip_prefix(k)).unwrap().to_string();
        let mins = |t: String| (t[1..3].parse::<i64>().unwrap() * 60 + t[3..5].parse::<i64>().unwrap()) * if t.starts_with('-') { -1 } else { 1 };
        let mut v: Vec<(String, i64)> = zone.split("BEGIN:").skip(1).map(|o| (line(o, "DTSTART:"), mins(line(o, "TZOFFSETTO:")))).collect();
        v.sort();
        v.iter().rev().find(|(at, _)| at.as_str() <= n).unwrap_or_else(|| panic!("{n} is before all of {v:?}")).1
    }

    #[test]
    fn a_new_event_says_what_its_zone_is() {
        let cet = |y: &str| piece("STANDARD", y, "+0200", "+0100", "CET");
        let cest = |y: &str| piece("DAYLIGHT", y, "+0100", "+0200", "CEST");
        for (zone, date, time, end, want) in [
            // winter, summer, and over the hour that comes twice
            ("Europe/Rome", "2026-12-14", "10:00", "11:30", cet("20261025T030000") + &cest("20270328T020000")),
            ("Europe/Rome", "2026-07-10", "10:00", "11:30", cest("20260329T020000") + &cet("20261025T030000")),
            ("Europe/Rome", "2026-10-25", "01:30", "04:00", cest("20260329T020000") + &cet("20261025T030000") + &cest("20270328T020000")),
            // it starts, or ends, as the clock changes
            ("Europe/Rome", "2027-03-28", "03:00", "04:00", cest("20270328T020000") + &cet("20271031T030000")),
            ("Europe/Rome", "2027-03-28", "01:00", "03:00", cet("20261025T030000") + &cest("20270328T020000") + &cet("20271031T030000")),
            ("Asia/Tokyo", "2026-12-14", "10:00", "11:30", piece("STANDARD", "19700101T000000", "+0900", "+0900", "JST")),
            ("Asia/Kolkata", "2026-07-10", "10:00", "11:30", piece("STANDARD", "19700101T000000", "+0530", "+0530", "IST")),
            // none any more, but once
            ("Europe/Moscow", "2026-12-14", "10:00", "11:30", piece("STANDARD", "20141026T020000", "+0400", "+0300", "MSK")),
            // the summer is in December
            ("America/Santiago", "2026-12-14", "10:00", "11:30", piece("DAYLIGHT", "20260906T000000", "-0400", "-0300", "") + &piece("STANDARD", "20270404T000000", "-0300", "-0400", "")),
            ("Australia/Sydney", "2026-12-14", "10:00", "11:30", piece("DAYLIGHT", "20261004T020000", "+1000", "+1100", "AEDT") + &piece("STANDARD", "20270404T030000", "+1100", "+1000", "AEST")),
        ] {
            let (_, text) = written(zone, date, time, end);
            assert_eq!(zones(&text), [format!("TZID:{zone}\r\n{want}")], "{zone} {date} {time}");
            assert!(text.find("END:VTIMEZONE").unwrap() < text.find("BEGIN:VEVENT").unwrap());
            assert!(text.contains(&format!("DTSTART;TZID={zone}:")) && text.contains(&format!("DTEND;TZID={zone}:")));
            let tz: Tz = zone.parse().unwrap();
            let c = parse_with(&text, d("2026-01-01"), d("2027-12-31"), &|u| u.with_timezone(&tz).naive_local());
            assert_eq!(c.events.len(), 1);
            assert_eq!((c.events[0].date.as_str(), c.events[0].time.as_str(), c.events[0].end.as_str()), (date, time, end), "{zone}");
        }
        // a day has no zone
        assert!(!write_event(&sample(true), "Europe/Rome", "x").contains("VTIMEZONE"));
    }

    #[test]
    fn a_zone_says_the_right_time_all_year() {
        for zone in ["Europe/Rome", "Europe/Dublin", "Africa/Casablanca", "Australia/Lord_Howe", "America/New_York", "Asia/Kathmandu", "Pacific/Auckland", "America/Nuuk", "Etc/GMT+5"] {
            let tz: Tz = zone.parse().unwrap();
            for day in 0..730 {
                let date = d("2026-01-01") + Duration::days(day);
                let (_, text) = written(zone, &date.format("%Y-%m-%d").to_string(), "12:00", "13:00");
                let z = zones(&text);
                assert_eq!(z.len(), 1);
                for h in [12, 13] {
                    let n = date.and_hms_opt(h, 0, 0).unwrap();
                    let is = (n - tz.from_local_datetime(&n).unwrap().naive_utc()).num_minutes();
                    assert_eq!(by_the_text(z[0], &dt_text(n)), is, "{zone} {n}");
                }
            }
        }
    }

    #[test]
    fn a_phone_with_no_zone_writes_utc() {
        let (e, text) = written("UTC", "2026-12-14", "10:00", "11:30");
        assert!(text.contains("DTSTART:20261214T100000Z\r\nDTEND:20261214T113000Z\r\n") && !text.contains("TZID"), "{text}");
        let out = patch_event(&text, &IcsEvent { time: "10:15".into(), ..e }, "UTC").unwrap();
        assert!(out.contains("DTSTART:20261214T101500Z\r\nDTEND:20261214T113000Z\r\n") && !out.contains("TZID"), "{out}");
    }

    #[test]
    fn a_moved_event_keeps_one_zone_that_is_right() {
        let (e, mut text) = written("Europe/Rome", "2026-12-14", "10:00", "11:00");
        for (n, date) in ["2027-07-10", "2028-01-10", "2028-01-11", "2026-08-01", "2028-07-01"].into_iter().enumerate() {
            text = patch_event(&text, &IcsEvent { date: date.into(), ..e.clone() }, "Europe/Rome").unwrap();
            let z = zones(&text);
            assert_eq!(z.len(), 1, "{date}: {text}");
            assert_eq!(z[0].matches("TZID:Europe/Rome").count(), 1);
            let summer = ["07", "08"].contains(&&date[5..7]);
            assert_eq!(by_the_text(z[0], &format!("{}T100000", date.replace('-', ""))), if summer { 120 } else { 60 }, "{date}: {}", z[0]);
            assert!(version(&text, "z").unwrap().starts_with(&format!("z {} ", n + 1)));
            // not the same change twice
            let mut parts: Vec<&str> = z[0].split("BEGIN:").skip(1).collect();
            let all = parts.len();
            parts.sort();
            parts.dedup();
            assert_eq!(parts.len(), all, "{}", z[0]);
        }
        let other = set_uid(&text, "z", "y");
        assert_eq!(zones(&other), zones(&text));
    }

    #[test]
    fn a_patch_keeps_the_zones_of_others() {
        let rome = "BEGIN:VTIMEZONE\r\nTZID:Europe/Rome\r\nX-LIC-LOCATION:Europe/Rome\r\nBEGIN:DAYLIGHT\r\nDTSTART:19700329T020000\r\nRRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nEND:DAYLIGHT\r\nBEGIN:STANDARD\r\nDTSTART:19701025T030000\r\nRRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n";
        let odd = "BEGIN:VTIMEZONE\r\nTZID:Other\r\nBEGIN:STANDARD\r\nDTSTART:16010101T000000\r\nTZOFFSETFROM:+0300\r\nTZOFFSETTO:+0300\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n";
        let e = IcsEvent { uid: "z".into(), date: "2027-07-10".into(), time: "14:00".into(), end: "15:00".into(), title: "x".into(), ..Default::default() };
        // before the event or after it
        for swap in [false, true] {
            let ev = "BEGIN:VEVENT\r\nUID:z\r\nDTSTART;TZID=Europe/Rome:20261214T090000\r\nSUMMARY:x\r\nEND:VEVENT\r\n";
            let body = if swap { format!("{ev}{odd}{rome}") } else { format!("{odd}{rome}{ev}") };
            let out = patch_event(&format!("BEGIN:VCALENDAR\r\n{body}END:VCALENDAR\r\n"), &e, "Europe/Rome").unwrap();
            assert!(out.contains(rome) && out.contains(odd), "{out}");
            assert_eq!(zones(&out).len(), 2);
        }
        // there was none: an event of ours from before, one in UTC, one of
        // Outlook's with Windows' name for its zone
        for (line, id, minutes) in [("DTSTART;TZID=Europe/Rome:20261214T090000", "Europe/Rome", 120), ("DTSTART:20261214T080000Z", "Europe/Rome", 120), ("DTSTART;TZID=Eastern Standard Time:20261214T080000", "Eastern Standard Time", -240)] {
            let out = patch_event(&raw_with(line), &e, "Europe/Rome").unwrap();
            let z = zones(&out);
            assert_eq!(z.len(), 1, "{out}");
            assert!(z[0].starts_with(&format!("TZID:{id}\r\n")) && out.contains(&format!("DTSTART;TZID={id}:2027")), "{out}");
            assert_eq!(by_the_text(z[0], "20270710T120000"), minutes);
        }
        // only line feeds: they stay
        let out = patch_event(&raw_with("DTSTART:20261214T080000Z").replace("\r\n", "\n"), &e, "Europe/Rome").unwrap();
        assert!(out.contains("BEGIN:VTIMEZONE\n") && !out.contains('\r'));
        // no zone in an all-day event
        let day = IcsEvent { all_day: true, time: String::new(), end: String::new(), ..e };
        assert!(!patch_event(&raw_with("DTSTART;VALUE=DATE:20261214"), &day, "Europe/Rome").unwrap().contains("VTIMEZONE"));
    }

    /// The days an all-day event with these lines shows on
    fn days(lines: &str) -> Vec<String> {
        when_of(&cal(&format!("BEGIN:VEVENT\r\nUID:r\r\n{lines}\r\nSUMMARY:R\r\nEND:VEVENT")))
    }

    #[test]
    fn a_rule_made_to_take_long() {
        let steps = |rule: &str| {
            STEPS.with(|n| n.set(0));
            let v = days(&format!("DTSTART;VALUE=DATE:19700101\r\nRRULE:{rule}"));
            (STEPS.with(|n| n.get()), v)
        };
        let list = |r: std::ops::RangeInclusive<i32>| r.map(|n| n.to_string()).collect::<Vec<_>>().join(",");
        // 58 years of days, a few looks at each, at most all the good values
        let most = 58 * 366 * 3 * (1 + 7 + 62 + 12);
        let (n, v) = steps(&format!("FREQ=YEARLY;BYMONTH={};BYMONTHDAY={};BYSETPOS=1,-1", list(1..=12), list(1..=31)));
        assert!(n < most, "{n}");
        assert!(v.contains(&"2026-12-31".to_string()) && v.contains(&"2027-01-01".to_string()) && !v.contains(&"2027-01-02".to_string()), "{v:?}");
        // very long lists
        let long = vec!["1,15,99,-32,0"; 20_000].join(",");
        let (n, v) = steps(&format!("FREQ=MONTHLY;BYMONTHDAY={long};BYSETPOS={long}"));
        assert!(n < most, "{n}");
        assert!(v.contains(&"2026-12-01".to_string()) && !v.contains(&"2026-12-15".to_string()));
        let (n, _) = steps(&format!("FREQ=YEARLY;BYMONTH={};BYDAY={}", vec!["1,2,13,0"; 20_000].join(","), vec!["MO,TU,99MO,-77TU"; 20_000].join(",")));
        assert!(n < most, "{n}");
    }

    #[test]
    fn values_that_make_no_sense() {
        // the good ones of a list stay
        assert_eq!(days("DTSTART;VALUE=DATE:20261201\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=1,32,-40;COUNT=2"), ["2026-12-01", "2027-01-01"]);
        // with none left it is not known when it repeats: only the first day
        for r in ["FREQ=DAILY;BYMONTH=13", "FREQ=MONTHLY;BYMONTHDAY=0", "FREQ=MONTHLY;BYDAY=MO;BYSETPOS=400", "FREQ=WEEKLY;BYDAY=\u{e9}1", "FREQ=WEEKLY;BYDAY=\u{20ac}", "FREQ=WEEKLY;BYDAY=99MO"] {
            assert_eq!(days(&format!("DTSTART;VALUE=DATE:20261201\r\nRRULE:{r}")), ["2026-12-01"], "{r}");
        }
        // nothing given is not a limit
        assert_eq!(days("DTSTART;VALUE=DATE:20261201\r\nRRULE:FREQ=DAILY;BYDAY=;COUNT=2"), ["2026-12-01", "2026-12-02"]);
    }

    #[test]
    fn added_days_that_cannot_be_read() {
        for l in ["RDATE:", "RDATE:soon", "RDATE;VALUE=PERIOD:x/PT1H"] {
            let e = cal(&format!("BEGIN:VEVENT\r\nUID:r\r\nDTSTART;VALUE=DATE:20261201\r\n{l}\r\nSUMMARY:R\r\nEND:VEVENT")).events;
            assert!(e.len() == 1 && e[0].repeats, "{l}");
        }
    }

    #[test]
    fn values_out_of_this_world() {
        let one = |lines: &str| cal(&format!("BEGIN:VEVENT\r\nUID:r\r\n{lines}\r\nSUMMARY:R\r\nEND:VEVENT")).events;
        for start in ["DTSTART:20261201T090000Z", "DTSTART;VALUE=DATE:20261201", "DTSTART;TZID=Europe/Rome:20261201T090000", "DTSTART:99991231T235959Z", "DTSTART:00010101T000000Z", "DTSTART:+2621421231T235959Z", "DTSTART:-2621431231T000000", "DTSTART;VALUE=DATE:99991231", "DTSTART;VALUE=DATE:+2621421231"] {
            for d in ["P99999999D", "P99999999999D", "P99999999999999999999D", "-P99999999W", "PT9223372036854775807M", "P9223372036854775807W9223372036854775807D", "PT9223372036854775807S"] {
                for l in [format!("DURATION:{d}"), format!("BEGIN:VALARM\r\nTRIGGER:{d}\r\nEND:VALARM"), format!("BEGIN:VALARM\r\nTRIGGER:-{d}\r\nEND:VALARM"), "DTEND:99991231T235959Z".into(), "DTEND:+2621421231T235959".into()] {
                    let e = one(&format!("{start}\r\n{l}"));
                    assert!(e.iter().all(|e| e.alarm.is_none_or(|a| (0..=6_000_000).contains(&a))));
                    let _ = patch_event(&format!("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:r\r\n{start}\r\n{l}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"), &IcsEvent { uid: "r".into(), date: "2026-12-02".into(), time: "10:00".into(), ..Default::default() }, "Europe/Rome");
                }
            }
            for r in ["INTERVAL=9223372036854775807", "INTERVAL=99999999999999999999", "COUNT=18446744073709551615", "COUNT=99999999999999999999", "COUNT=0", "UNTIL=99991231T235959Z", "UNTIL=+2621421231T235959Z", "UNTIL=-2621431231"] {
                for f in ["DAILY", "WEEKLY", "MONTHLY", "YEARLY"] {
                    one(&format!("{start}\r\nDURATION:P99999999D\r\nRRULE:FREQ={f};{r}\r\nRDATE:99991231T000000Z,+2621421231T000000Z"));
                }
            }
        }
        // longer than a day, so only to look at
        assert!(one("DTSTART:20261201T090000Z\r\nDURATION:P99999999D")[0].multi_day);
        let raw = PLAIN.replace("SEQUENCE:2", "SEQUENCE:9223372036854775807");
        let e = IcsEvent { uid: "a@x".into(), date: "2026-12-15".into(), time: "09:00".into(), end: "10:00".into(), title: "B".into(), ..Default::default() };
        assert!(patch_event(&raw, &e, "UTC").is_some());
    }

    /// `raw` with "New" for a title and `time` for a start (None: the old one)
    fn retitled(raw: &str, tz: &str, time: Option<&str>) -> String {
        let zone: Tz = tz.parse().unwrap();
        let mut e = parse_with(raw, d("2026-01-01"), d("2027-12-31"), &|u| u.with_timezone(&zone).naive_local()).events.remove(0);
        e.title = "New".into();
        e.alarm = Some(KEEP_ALARM);
        if let Some(t) = time {
            e.time = t.into();
        }
        patch_event(raw, &e, tz).unwrap()
    }

    #[test]
    fn an_end_past_midnight_is_not_no_end() {
        let raw = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261228T200000Z\r\nDTEND:20261228T210000Z\r\nSUMMARY:A\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let e = IcsEvent { uid: "a".into(), date: "2026-12-28".into(), time: "23:59".into(), end: "23:59".into(), title: "A".into(), alarm: Some(KEEP_ALARM), ..Default::default() };
        let t = patch_event(raw, &e, "UTC").unwrap();
        assert!(t.contains("DTSTART:20261228T235900Z") && t.contains("DTEND:20261229T005900Z"), "{t}");
        // no length at all stays that
        let zero = raw.replace("T210000Z", "T200000Z");
        let t = patch_event(&zero, &IcsEvent { end: String::new(), ..e }, "UTC").unwrap();
        assert!(t.contains("DTSTART:20261228T235900Z") && t.contains("DTEND:20261228T235900Z"), "{t}");
    }

    #[test]
    fn a_new_title_changes_no_other_line() {
        let own = |r: &str| r.replace("\r\n ", "").lines().filter(|l| !["SEQUENCE", "DTSTAMP", "LAST-MODIFIED", "SUMMARY"].iter().any(|k| l.starts_with(k))).map(String::from).collect::<Vec<_>>();
        // a zone that lists the change of one other year only
        let zone = "BEGIN:VTIMEZONE\r\nTZID:Europe/Rome\r\nBEGIN:DAYLIGHT\r\nDTSTART:20200329T020000\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nEND:DAYLIGHT\r\nEND:VTIMEZONE\r\n";
        for times in [
            "DTSTART:20261215T090000Z\r\nDTEND:20261215T090000Z",
            "DTSTART;TZID=Europe/Rome:20261215T090000\r\nDTEND;TZID=Europe/Rome:20261215T090000",
            "DTSTART;TZID=Europe/Rome:20261215T090000\r\nDURATION:PT0S",
            "DTSTART;TZID=Europe/Rome:20261215T090000\r\nDURATION:PT1H30M20S",
            "DTSTART;X-A=b;TZID=Europe/Rome:20261215T090015\r\nDTEND;TZID=America/New_York:20261215T050000",
            "DTSTART:20261215T090000",
            "DTEND:20261215T080000Z\r\nDTSTART:20261215T090000Z",
            "DTSTART;VALUE=DATE:20261215\r\nDTEND;VALUE=DATE:20261215",
            "DTSTART;VALUE=DATE:20261215",
        ] {
            let raw = format!("BEGIN:VCALENDAR\r\n{zone}BEGIN:VEVENT\r\nUID:u\r\nDTSTAMP:20261201T100000Z\r\nSEQUENCE:1\r\nLAST-MODIFIED:20261201T100000Z\r\n{times}\r\nSUMMARY:Old\r\nX-B:c\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n");
            let new = retitled(&raw, "Europe/Rome", None);
            assert_eq!(own(&new), own(&raw), "{times}");
            assert!(new.contains("SUMMARY:New"));
        }
        // with a new time: no length stays no length
        for (times, want) in [
            ("DTSTART:20261215T090000Z\r\nDTEND:20261215T090000Z", vec!["DTSTART;TZID=Europe/Rome:20261215T113000", "DTEND;TZID=Europe/Rome:20261215T113000"]),
            ("DTSTART;TZID=Europe/Rome:20261215T090000\r\nDURATION:PT0S", vec!["DTSTART;TZID=Europe/Rome:20261215T113000", "DTEND;TZID=Europe/Rome:20261215T113000"]),
            ("DTSTART:20261215T090000", vec!["DTSTART;TZID=Europe/Rome:20261215T113000"]),
        ] {
            let raw = format!("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:u\r\n{times}\r\nSUMMARY:Old\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n");
            let new = retitled(&raw, "Europe/Rome", Some("11:30"));
            let body = new.split("BEGIN:VEVENT").nth(1).unwrap();
            assert_eq!(body.lines().filter(|l| l.starts_with("DT") && !l.starts_with("DTSTAMP")).collect::<Vec<_>>(), want, "{times}");
        }
    }

    #[test]
    fn a_file_with_very_many_series() {
        let one = |i: usize| format!("BEGIN:VEVENT\r\nUID:s{i}\r\nDTSTART:20260101T090000Z\r\nRRULE:FREQ=DAILY\r\nSUMMARY:S{i}\r\nEND:VEVENT");
        let now = Local::now().date_naive();
        let single = "BEGIN:VEVENT\r\nUID:one\r\nDTSTART:20010101T090000Z\r\nSUMMARY:One\r\nEND:VEVENT";
        let c = cal(&format!("{}\r\n{single}", (0..100).map(one).collect::<Vec<_>>().join("\r\n")));
        assert!(c.events.len() <= 10_001, "{}", c.events.len());
        assert!(c.events.iter().any(|e| e.uid == "one"), "single events all stay");
        // the days near today, of every series
        if (d("2026-02-01")..d("2027-12-01")).contains(&now) {
            assert_eq!(c.events.iter().filter(|e| e.date == now.to_string()).count(), 100);
        }
        assert!(c.events.is_sorted_by_key(|e| (&e.date, &e.time)));
    }

    #[test]
    fn the_nth_of_a_set() {
        // the last working day of the month, the first weekend day, and one in a year
        assert_eq!(days("DTSTART;VALUE=DATE:20261030\r\nRRULE:FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1;COUNT=4"), ["2026-10-30", "2026-11-30", "2026-12-31", "2027-01-29"]);
        assert_eq!(days("DTSTART;VALUE=DATE:20261003\r\nRRULE:FREQ=MONTHLY;BYDAY=SA,SU;BYSETPOS=1;COUNT=3"), ["2026-10-03", "2026-11-01", "2026-12-05"]);
        assert_eq!(days("DTSTART;VALUE=DATE:20261126\r\nRRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=TH;BYSETPOS=4;COUNT=1"), ["2026-11-26"]);
        // the first working day, from the middle of a month on
        assert_eq!(days("DTSTART;VALUE=DATE:20261015\r\nRRULE:FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=1;COUNT=3"), ["2026-10-15", "2026-11-02", "2026-12-01"]);
    }

    #[test]
    fn a_day_of_the_week_on_a_day_of_the_month() {
        assert_eq!(days("DTSTART;VALUE=DATE:20261113\r\nRRULE:FREQ=MONTHLY;BYDAY=FR;BYMONTHDAY=13;COUNT=2"), ["2026-11-13", "2027-08-13"]);
    }

    #[test]
    fn every_other_week_from_sunday() {
        // RFC 5545, 3.3.10: the same rule, two week starts
        let rule = |w: &str| days(&format!("DTSTART;VALUE=DATE:20261201\r\nRRULE:FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU;WKST={w}"));
        assert_eq!(rule("MO"), ["2026-12-01", "2026-12-06", "2026-12-15", "2026-12-20"]);
        assert_eq!(rule("SU"), ["2026-12-01", "2026-12-13", "2026-12-15", "2026-12-27"]);
    }

    #[test]
    fn days_added_to_a_series() {
        // alone, with one left out, and one more to a rule
        assert_eq!(days("DTSTART;VALUE=DATE:20261201\r\nRDATE;VALUE=DATE:20261203,20261210\r\nEXDATE;VALUE=DATE:20261203"), ["2026-12-01", "2026-12-10"]);
        assert_eq!(days("DTSTART;VALUE=DATE:20261201\r\nRRULE:FREQ=WEEKLY;COUNT=2\r\nRDATE;VALUE=DATE:20261203,20261208"), ["2026-12-01", "2026-12-03", "2026-12-08"]);
        assert_eq!(days("DTSTART:20261201T090000Z\r\nRDATE;VALUE=PERIOD:20261203T100000Z/PT1H"), ["2026-12-01 10:00", "2026-12-03 11:00"]);
    }

    #[test]
    fn unsupported_rrule_still_repeats() {
        let c = cal("BEGIN:VEVENT\r\nUID:h\r\nDTSTART:20261213T090000Z\r\nRRULE:FREQ=HOURLY;COUNT=3\r\nSUMMARY:Hourly\r\nEND:VEVENT");
        assert!(!c.events.is_empty() && c.events.iter().all(|e| e.repeats));
    }

    #[test]
    fn links() {
        assert_eq!(link("webcal://example.com/a.ics").as_deref(), Some("https://example.com/a.ics"));
        assert_eq!(link("WEBCAL://Example.com/A.ics").as_deref(), Some("https://Example.com/A.ics"));
        assert_eq!(link(" https://calendar.google.com/calendar/ical/x/basic.ics ").as_deref(), Some("https://calendar.google.com/calendar/ical/x/basic.ics"));
        assert_eq!(link("example.org/cal.ics").as_deref(), Some("https://example.org/cal.ics"));
        assert_eq!(link("ftp://x.org/a"), None);
        assert_eq!(link("hello world"), None);
        assert_eq!(link(""), None);
        assert_eq!(host("https://calendar.google.com/calendar/ical/secret/basic.ics"), "calendar.google.com");
    }

    #[test]
    fn unseen_lines_are_the_ones_people_write() {
        let ev = |inner: &str| format!("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:u\r\n{inner}END:VEVENT\r\nEND:VCALENDAR\r\n");
        let a = ev("DESCRIPTION:one t\r\n wo\r\nATTENDEE:mailto:bo@example.test\r\n");
        // another order, other folds, lines of the server's, an alarm's words
        let b = ev("X-SERVER:1\r\nATTENDEE:mailto:bo@example.test\r\nDESCRIPTION:one two\r\nBEGIN:VALARM\r\nDESCRIPTION:ring\r\nEND:VALARM\r\n");
        assert_eq!(unseen(&a, "u"), "ATTENDEE:mailto:bo@example.test\nDESCRIPTION:one two");
        assert_eq!(unseen(&a, "u"), unseen(&b, "u"));
        assert_eq!(unseen(&a, "other"), "");
    }
}
