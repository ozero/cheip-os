//! What the Calendar shows of the accounts' calendars, and how: which are
//! offered for an event, their names and their colours. Decisions only, no
//! interface and no network.

use std::collections::HashSet;

use crate::i18n::tr;
use crate::store::{AccountCal, Data};

/// A calendar an event can be put in. `id` "": on this phone
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Choice {
    pub id: String,
    pub name: String,
    /// The account it is in, to tell apart two calendars with one name
    pub account: String,
    /// The server's, or empty
    pub color: String,
}

/// The calendars turned off in "Other calendars": their events stay in the
/// store, but are not drawn and do not ring
pub fn hidden(cals: &[AccountCal]) -> HashSet<&str> {
    cals.iter().filter(|c| !c.shown).map(|c| c.id.as_str()).collect()
}

/// Can a new event go in it?
fn offered(c: &AccountCal) -> bool {
    c.shown && c.writable
}

/// Where an event can go: this phone, then each calendar that is shown and
/// can be written. `own`: the calendar the event is in, there in any case
pub fn choices(d: &Data, own: &str) -> Vec<Choice> {
    let phone = Choice { name: tr("On this phone"), ..Default::default() };
    let cals = d.account_cals.iter().filter(|c| offered(c) || c.id == own);
    std::iter::once(phone).chain(cals.map(|c| Choice { id: c.id.clone(), name: name(c), account: account_name(d, &c.account), color: c.color.clone() })).collect()
}

/// The calendar to show as picked for the event in the sheet. `own`: the
/// one the event was in when the sheet opened (None: a new event). A picked
/// one that is gone, hidden or read only by now is given up for its own, a
/// new event's for this phone. Its own stays whatever became of it: another
/// one here would move the event
pub fn picked(d: &Data, id: &str, own: Option<&str>) -> Choice {
    let all = choices(d, own.unwrap_or_default());
    let find = |id: &str| all.iter().find(|c| c.id == id).cloned();
    let own = own.unwrap_or_default();
    // its calendar is gone and so is the event, or it would be where the
    // event is now (`ctl_caldav::opened_cal`)
    find(id).or_else(|| find(own)).unwrap_or_else(|| Choice { id: own.into(), ..all[0].clone() })
}

/// The calendar a new event starts in: the last one used, or this phone
/// when that one is gone, hidden or read only by now
pub fn last_choice(d: &Data) -> String {
    d.prefs.get("cal_last").filter(|id| d.account_cals.iter().any(|c| c.id == **id && offered(c))).cloned().unwrap_or_default()
}

/// A calendar's name; the server may have none
pub fn name(c: &AccountCal) -> String {
    if c.name.trim().is_empty() { tr("Calendar") } else { c.name.clone() }
}

/// An account as the user knows it. Two with the same label: with their
/// username
pub fn account_name(d: &Data, id: &str) -> String {
    let Some(a) = d.accounts.iter().find(|a| a.id == id) else { return String::new() };
    if a.label.is_empty() {
        a.user.clone()
    } else if d.accounts.iter().any(|o| o.id != a.id && o.label == a.label) {
        format!("{} ({})", a.label, a.user)
    } else {
        a.label.clone()
    }
}

/// The name of the calendar (a link's or an account's) an event is in,
/// with its account when another account has a calendar of that name
pub fn source(d: &Data, cal: &str) -> String {
    if let Some(l) = d.cal_links.iter().find(|l| l.id == cal) {
        return l.name.clone();
    }
    let Some(c) = d.account_cals.iter().find(|c| c.id == cal) else { return String::new() };
    if d.account_cals.iter().any(|o| o.account != c.account && name(o) == name(c)) {
        format!("{} ({})", name(c), account_name(d, &c.account))
    } else {
        name(c)
    }
}

/// `#RRGGBB`. None: a Theme colour takes its place
pub fn rgb(hex: &str) -> Option<[u8; 3]> {
    let h = hex.strip_prefix('#').filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let v = u32::from_str_radix(h, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

/// A server's colour, darker or lighter as needed to be seen on `behind`
pub fn readable(c: [u8; 3], behind: [u8; 3]) -> [u8; 3] {
    let to = if contrast([255; 3], behind) > contrast([0; 3], behind) { 255.0 } else { 0.0 };
    // a mark, not text: 3 to 1 is enough (WCAG)
    (0..=10)
        .map(|step| c.map(|v| (v as f32 + (to - v as f32) * step as f32 / 10.0).round() as u8))
        .find(|m| contrast(*m, behind) >= 3.0)
        .unwrap_or([to as u8; 3])
}

/// The contrast of two colours as WCAG counts it, 1 to 21
pub fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
    let light = |c: [u8; 3]| {
        let [r, g, b] = c.map(|v| {
            let v = v as f32 / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
    };
    let (a, b) = (light(a), light(b));
    a.max(b) / a.min(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::{due_reminders, next_reminder_at};
    use crate::store::{Account, CalLink, Event, Store};
    use chrono::NaiveDate;

    fn cal(id: &str, name: &str, writable: bool, shown: bool) -> AccountCal {
        AccountCal { id: id.into(), account: id.split('/').next().unwrap().into(), name: name.into(), color: "#3a86ff".into(), writable, shown, ..Default::default() }
    }

    fn account(id: &str, label: &str, user: &str) -> Account {
        Account { id: id.into(), label: label.into(), user: user.into(), cal: true, ..Default::default() }
    }

    fn data() -> Data {
        Data {
            accounts: vec![account("a1", "Fastmail", "ada@example.org"), account("a2", "cloud.example.org", "ada")],
            account_cals: vec![cal("a1/c1", "Personal", true, true), cal("a1/c2", "Team", false, true), cal("a1/c3", "Old", true, false), cal("a2/c4", "Personal", true, true)],
            cal_links: vec![CalLink { id: "l1".into(), name: "Holidays".into(), ..Default::default() }],
            ..Default::default()
        }
    }

    fn ids(v: &[Choice]) -> Vec<&str> {
        v.iter().map(|c| c.id.as_str()).collect()
    }

    fn at(cal: &str, date: &str, time: &str) -> Event {
        Event { cal: cal.into(), ..Event::new(date, time, &format!("{cal} {time}")) }
    }

    #[test]
    fn offered_are_the_shown_ones_that_can_be_written() {
        let d = data();
        let v = choices(&d, "");
        assert_eq!(ids(&v), ["", "a1/c1", "a2/c4"]);
        assert_eq!(v[0], Choice { name: "On this phone".into(), ..Default::default() });
        assert_eq!((v[1].name.as_str(), v[1].account.as_str(), v[1].color.as_str()), ("Personal", "Fastmail", "#3a86ff"));
        assert_eq!((v[2].name.as_str(), v[2].account.as_str()), ("Personal", "cloud.example.org"), "the same name in another account");
        assert_eq!(ids(&choices(&Data::default(), "")), [""]);
    }

    #[test]
    fn the_events_own_calendar_is_always_offered() {
        let d = data();
        assert_eq!(ids(&choices(&d, "a1/c3")), ["", "a1/c1", "a1/c3", "a2/c4"], "hidden meanwhile");
        assert_eq!(ids(&choices(&d, "a1/c2")), ["", "a1/c1", "a1/c2", "a2/c4"], "read only meanwhile");
        assert_eq!(ids(&choices(&d, "a1/c1")), ["", "a1/c1", "a2/c4"], "not twice");
        assert_eq!(ids(&choices(&d, "a9/c9")), ["", "a1/c1", "a2/c4"]);
    }

    #[test]
    fn a_picked_calendar_that_goes_away() {
        let mut d = data();
        let pick = |d: &Data, id: &str, own: Option<&str>| picked(d, id, own).id;
        assert_eq!(picked(&d, "a2/c4", Some("a1/c1")), choices(&d, "")[2]);
        assert_eq!(pick(&d, "", Some("a1/c1")), "", "the phone was picked");
        // an event that is there goes back to its own, never to the phone
        for gone in ["a1/c2", "a1/c3", "a9/c9"] {
            assert_eq!(pick(&d, gone, Some("a1/c1")), "a1/c1", "{gone}");
            assert_eq!(pick(&d, gone, None), "", "a new one: {gone}");
        }
        // its own stays, hidden, read only or gone: that is no move
        for own in ["a1/c2", "a1/c3", "a9/c9"] {
            assert_eq!(pick(&d, own, Some(own)), own);
        }
        assert_eq!(picked(&d, "a9/c9", Some("a9/c9")).name, "On this phone", "nothing better to say, but no move");
        d.account_cals.clear();
        assert_eq!(pick(&d, "a1/c1", Some("a1/c1")), "a1/c1");
    }

    #[test]
    fn a_new_event_starts_in_the_last_calendar_that_still_works() {
        let mut d = data();
        assert_eq!(last_choice(&d), "", "none used yet");
        for (last, want) in [("a2/c4", "a2/c4"), ("", ""), ("a1/c2", ""), ("a1/c3", ""), ("a9/c9", ""), ("l1", "")] {
            d.prefs.insert("cal_last".into(), last.into());
            assert_eq!(last_choice(&d), want, "{last}");
        }
    }

    #[test]
    fn names_that_tell_apart() {
        let mut d = data();
        assert_eq!(source(&d, "a1/c2"), "Team");
        assert_eq!(source(&d, "a1/c1"), "Personal (Fastmail)");
        assert_eq!(source(&d, "a2/c4"), "Personal (cloud.example.org)");
        assert_eq!(source(&d, "l1"), "Holidays");
        assert_eq!((source(&d, ""), source(&d, "a9/c9")), (String::new(), String::new()));
        d.account_cals[1].name.clear();
        assert_eq!(source(&d, "a1/c2"), "Calendar", "the server gave it no name");
        // two accounts at one provider
        assert_eq!(account_name(&d, "a1"), "Fastmail");
        d.accounts.push(account("a3", "Fastmail", "bob@example.org"));
        assert_eq!(account_name(&d, "a1"), "Fastmail (ada@example.org)");
        assert_eq!(account_name(&d, "a3"), "Fastmail (bob@example.org)");
        d.accounts[1].label.clear();
        assert_eq!(account_name(&d, "a2"), "ada");
        assert_eq!(account_name(&d, "a9"), "");
    }

    #[test]
    fn hidden_calendars_are_not_drawn() {
        let mut s = Store::memory(data());
        s.data.events = vec![at("a1/c3", "2026-12-26", "08:00"), at("a1/c1", "2026-12-26", "10:00"), at("", "2026-12-26", "09:00"), at("a1/c3", "2026-12-27", "09:00"), at("l1", "2026-12-28", "09:00"), at("", "2027-12-28", "09:00")];
        let titles = |v: Vec<Event>| v.into_iter().map(|e| e.title).collect::<Vec<_>>();
        let days = |s: &Store| s.days_with_events("2026-12-").iter().enumerate().filter(|(_, on)| **on).map(|(d, _)| d).collect::<Vec<_>>();
        assert_eq!(titles(s.events_on("2026-12-26")), [" 09:00", "a1/c1 10:00"]);
        assert_eq!(titles(s.upcoming("2026-12-26", 3)), [" 09:00", "a1/c1 10:00", "l1 09:00"]);
        assert_eq!(days(&s), [26, 28]);
        assert_eq!(s.data.events.len(), 6, "all still there");
        s.data.account_cals[2].shown = true;
        assert_eq!(titles(s.upcoming("2026-12-26", 2)), ["a1/c3 08:00", " 09:00"]);
        assert_eq!(days(&s), [26, 27, 28]);
    }

    #[test]
    fn upcoming_keeps_the_order_of_a_full_sort() {
        let mut s = Store::memory(data());
        s.data.events = (0..3000).map(|i| Event { id: i, ..at("a1/c1", &format!("2026-12-{:02}", 1 + i * 7 % 28), &format!("{:02}:00", i % 5)) }).collect();
        let mut all: Vec<Event> = s.data.events.iter().filter(|e| e.date.as_str() >= "2026-12-05").cloned().collect();
        all.sort_by(|a, b| (&a.date, &a.time).cmp(&(&b.date, &b.time)));
        all.truncate(4);
        assert_eq!(s.upcoming("2026-12-05", 4), all);
        assert!(s.upcoming("2026-12-05", 0).is_empty());
    }

    #[test]
    fn hidden_calendars_do_not_ring() {
        let mut d = data();
        let now = NaiveDate::from_ymd_opt(2026, 12, 26).unwrap().and_hms_opt(9, 45, 0).unwrap();
        d.events = vec![at("a1/c3", "2026-12-26", "10:00")];
        assert_eq!(next_reminder_at(&d, now), None, "nor wake the phone");
        assert!(due_reminders(&mut d, now).is_empty());
        assert!(!d.events[0].reminded);
        // shown again before it starts: it still rings
        d.account_cals[2].shown = true;
        assert!(next_reminder_at(&d, now).is_some());
        assert_eq!(due_reminders(&mut d, now), [("a1/c3 10:00".to_string(), "In 15 min, at 10:00".to_string())]);
        assert!(due_reminders(&mut d, now).is_empty(), "once");
        assert_eq!(next_reminder_at(&d, now), None);
    }

    #[test]
    fn server_colours() {
        assert_eq!(rgb("#3a86ff"), Some([0x3a, 0x86, 0xff]));
        assert_eq!(rgb("#3A86FF"), Some([0x3a, 0x86, 0xff]));
        for bad in ["", "red", "3a86ff", "#3a86f", "#3a86fg", "#+a86ff", "#3a86ffé", "#ééé"] {
            assert_eq!(rgb(bad), None, "{bad}");
        }
    }

    #[test]
    fn marks_can_be_seen_in_light_and_dark() {
        assert!((contrast([0, 0, 0], [255, 255, 255]) - 21.0).abs() < 0.01);
        let (light, dark) = ([0xfa, 0xf9, 0xfd], [0x11, 0x13, 0x18]);
        for c in [[0, 0, 0], [255, 255, 255], [255, 214, 10], [0, 0, 0x40], [0x3a, 0x86, 0xff], [0xe7, 0x6f, 0x51]] {
            for behind in [light, dark, [0xe2, 0xe2, 0xe9], [0x33, 0x35, 0x3a]] {
                let m = readable(c, behind);
                assert!(contrast(m, behind) >= 3.0, "{c:?} on {behind:?}: {m:?}");
            }
        }
        // one that can be seen is left alone
        assert_eq!(readable([0x3a, 0x86, 0xff], dark), [0x3a, 0x86, 0xff]);
        assert_eq!(readable([255, 214, 10], dark), [255, 214, 10]);
    }
}
