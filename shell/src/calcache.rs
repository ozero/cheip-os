//! What the phone keeps of a server calendar, next to the store: every
//! resource's address and etag, and the server's own text for those that
//! touch the window of dates. One JSON file per calendar.
//!
//! Reading and writing are for the background only.

use crate::caldav::SyncOut;
use crate::store::Store;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// One resource of a calendar (an event, or a series with its exceptions)
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Item {
    /// absolute URL
    pub href: String,
    #[serde(default)]
    pub etag: String,
    /// The server's text. None: outside the window
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<String>,
}

fn dir() -> PathBuf {
    Store::data_dir().join("calcache")
}

fn file(dir: &Path, cal: &str) -> PathBuf {
    dir.join(format!("{}.json", cal.replace('/', "_")))
}

/// What is kept of the calendar `cal` ("aN/cM"). None: never saved, or
/// the file is lost or broken. Go on with an empty list then, but first
/// `AccountCal::forget_sync`: with the old token the server would only
/// tell the changes, and the events of before would never come back
pub fn load(cal: &str) -> Option<Vec<Item>> {
    load_in(&dir(), cal)
}

/// False when it could not be written: the old file is still there, so
/// the old sync token must be kept too
#[must_use]
pub fn save(cal: &str, items: &[Item]) -> bool {
    save_in(&dir(), cal, items)
}

/// Drops the files of these calendars: removed ones, and new ones whose id
/// was used before a data.json was lost (`Store::set_account_cals`)
pub fn forget(cals: &[String]) {
    forget_in(&dir(), cals);
}

/// Drops every calendar's file, also those no calendar knows of
pub fn remove_all() {
    remove_all_in(&dir());
}

fn forget_in(dir: &Path, cals: &[String]) {
    for c in cals {
        remove_in(dir, c);
    }
}

fn remove_all_in(dir: &Path) {
    let _ = fs::remove_dir_all(dir);
}

fn load_in(dir: &Path, cal: &str) -> Option<Vec<Item>> {
    serde_json::from_slice(&fs::read(file(dir, cal)).ok()?).ok()
}

/// As the store's own file: complete or not at all, and on the card
/// before it takes the old one's place. Readable by the user only
fn save_in(dir: &Path, cal: &str, items: &[Item]) -> bool {
    let path = file(dir, cal);
    let tmp = path.with_extension("json.tmp");
    let Ok(text) = serde_json::to_vec(items) else { return false };
    let _ = fs::create_dir_all(dir);
    let mut o = fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let written = o.open(&tmp).and_then(|mut f| {
        f.write_all(&text)?;
        f.sync_all()
    });
    if written.is_err() || fs::rename(&tmp, &path).is_err() {
        let _ = fs::remove_file(&tmp);
        return false;
    }
    if let Ok(d) = fs::File::open(dir) {
        let _ = d.sync_all();
    }
    true
}

fn remove_in(dir: &Path, cal: &str) {
    let path = file(dir, cal);
    let _ = fs::remove_file(path.with_extension("json.tmp"));
    let _ = fs::remove_file(path);
}

/// A sync's answer into the list: new text for `fetched`, no text for
/// `index`, `removed` ones out. A resource in none of them stays as it is
pub fn apply(items: &mut Vec<Item>, out: &SyncOut) {
    if !out.removed.is_empty() {
        let gone: HashSet<&str> = out.removed.iter().map(String::as_str).collect();
        items.retain(|i| !gone.contains(i.href.as_str()));
    }
    let mut at: HashMap<String, usize> = items.iter().enumerate().map(|(n, i)| (i.href.clone(), n)).collect();
    let index = out.index.iter().map(|(href, etag)| (href, etag, None));
    let fetched = out.fetched.iter().map(|(href, etag, raw)| (href, etag, Some(raw)));
    for (href, etag, raw) in index.chain(fetched) {
        let item = Item { href: href.clone(), etag: etag.clone(), raw: raw.cloned() };
        match at.get(href) {
            Some(&n) => items[n] = item,
            None => {
                at.insert(href.clone(), items.len());
                items.push(item);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(href: &str, etag: &str, raw: Option<&str>) -> Item {
        Item { href: href.into(), etag: etag.into(), raw: raw.map(String::from) }
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cheip-calcache-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn apply_adds_updates_and_removes() {
        let mut items = vec![
            item("https://x/c/same.ics", "1", Some("same")),
            item("https://x/c/edit.ics", "1", Some("old")),
            item("https://x/c/gone.ics", "1", Some("gone")),
            item("https://x/c/far.ics", "1", Some("moved out")),
            item("https://x/c/near.ics", "1", None),
        ];
        let out = SyncOut {
            fetched: vec![
                ("https://x/c/edit.ics".into(), "2".into(), "new".into()),
                ("https://x/c/near.ics".into(), "2".into(), "moved in".into()),
                ("https://x/c/add.ics".into(), "1".into(), "added".into()),
            ],
            index: vec![("https://x/c/far.ics".into(), "2".into()), ("https://x/c/old.ics".into(), "1".into())],
            removed: vec!["https://x/c/gone.ics".into(), "https://x/c/never-seen.ics".into()],
            ..Default::default()
        };
        apply(&mut items, &out);
        items.sort_by(|a, b| a.href.cmp(&b.href));
        assert_eq!(
            items,
            vec![
                item("https://x/c/add.ics", "1", Some("added")),
                item("https://x/c/edit.ics", "2", Some("new")),
                item("https://x/c/far.ics", "2", None),
                item("https://x/c/near.ics", "2", Some("moved in")),
                item("https://x/c/old.ics", "1", None),
                item("https://x/c/same.ics", "1", Some("same")),
            ]
        );
        // nothing said, nothing changed
        let before = items.clone();
        apply(&mut items, &SyncOut::default());
        assert_eq!(items, before);
    }

    #[test]
    fn saves_and_tells_a_lost_file_from_an_empty_calendar() {
        let d = temp("files");
        assert_eq!(load_in(&d, "a1/c1"), None, "never saved");
        assert!(save_in(&d, "a1/c1", &[]));
        assert_eq!(load_in(&d, "a1/c1"), Some(vec![]), "an empty calendar is not a lost one");
        let items = vec![item("https://x/1.ics", "e", Some("BEGIN:VCALENDAR\r\n")), item("https://x/2.ics", "f", None)];
        assert!(save_in(&d, "a1/c1", &items));
        assert_eq!(load_in(&d, "a1/c1"), Some(items));
        assert_eq!(load_in(&d, "a1/c2"), None);
        let files: Vec<String> = fs::read_dir(&d).unwrap().map(|f| f.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(files, ["a1_c1.json"], "no temporary file left");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(d.join("a1_c1.json")).unwrap().permissions().mode() & 0o777, 0o600);
        }
        fs::write(d.join("a1_c1.json"), r#"[{"href":"https://x/1.i"#).unwrap();
        assert_eq!(load_in(&d, "a1/c1"), None, "cut short");
        remove_in(&d, "a1/c1");
        assert!(!d.join("a1_c1.json").exists());
        remove_in(&d, "a1/c1");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn forgets_some_or_all() {
        let d = temp("forget");
        for c in ["a1/c1", "a1/c2", "a2/c3"] {
            assert!(save_in(&d, c, &[]));
        }
        forget_in(&d, &["a1/c1".to_string(), "a2/c3".to_string(), "a9/c9".to_string()]);
        assert_eq!((load_in(&d, "a1/c1"), load_in(&d, "a1/c2"), load_in(&d, "a2/c3")), (None, Some(vec![]), None));
        // also a file no calendar knows of any more
        remove_all_in(&d);
        assert!(!d.exists());
        remove_all_in(&d);
        // and the next save makes the folder again
        assert!(save_in(&d, "a1/c1", &[]));
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_failed_save_says_so_and_keeps_the_old_file() {
        let d = temp("fail");
        let old = vec![item("https://x/1.ics", "e", Some("x"))];
        assert!(save_in(&d, "a1/c1", &old));
        // the temporary file cannot be made
        fs::create_dir(d.join("a1_c1.json.tmp")).unwrap();
        assert!(!save_in(&d, "a1/c1", &[]));
        assert_eq!(load_in(&d, "a1/c1"), Some(old));
        let _ = fs::remove_dir_all(d);
    }
}
