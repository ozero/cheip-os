//! Music, Radio & Podcasts on one GStreamer player. Music: the audio files
//! on the phone with their tags and covers. Radio: radio-browser.info (free,
//! community list of stations, top voted in your country first (from the time zone), search). Podcasts:
//! the iTunes directory to find them, their RSS feed for the episodes
use std::cell::RefCell;
use std::path::{Path, PathBuf};

use serde_json::Value;
use slint::{ComponentHandle, Image, ModelRc, VecModel};

use crate::controller::{self, Shared};
use crate::player::{Event, Player};
use crate::{Audio, AppWindow, MediaRow, Music, Radio};

#[derive(Clone)]
struct Track {
    path: PathBuf,
    title: String,
    artist: String,
    secs: u64,
    cover: Option<PathBuf>,
}

#[derive(Clone, Default)]
struct Station {
    name: String,
    sub: String,
    url: String,
    /// the logo on the network
    logo: String,
    /// the logo on the card, once fetched
    icon: String,
}

/// The same station, whatever has been fetched of it since
impl PartialEq for Station {
    fn eq(&self, o: &Self) -> bool {
        self.url == o.url && self.name == o.name
    }
}

#[derive(Clone)]
struct Episode {
    title: String,
    sub: String,
    url: String,
}

#[derive(Clone, PartialEq)]
enum Now {
    Track(usize),
    Station(Station),
    Episode(usize),
}

thread_local! {
    static PLAYER: RefCell<Option<Player>> = const { RefCell::new(None) };
    static TRACKS: RefCell<Vec<Track>> = const { RefCell::new(Vec::new()) };
    static STATIONS: RefCell<Vec<Station>> = const { RefCell::new(Vec::new()) };
    /// the starred stations, as saved
    static FAVORITES: RefCell<Vec<Station>> = const { RefCell::new(Vec::new()) };
    /// what a search found, shown in place of the list while there is one
    static FOUND: RefCell<Option<Vec<Station>>> = const { RefCell::new(None) };
    /// counts searches: an answer that comes after a newer one is dropped
    static ASKED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static PODS: RefCell<Vec<Station>> = const { RefCell::new(Vec::new()) };
    static EPISODES: RefCell<Vec<Episode>> = const { RefCell::new(Vec::new()) };
    static NOW: RefCell<Option<Now>> = const { RefCell::new(None) };
    /// seconds to go back to after the output changed; 0 none
    static RESUME: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static ORDER: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    static ROUTE_SEEN: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// When a lost Bluetooth relay last sent for a new output
    static RELAY_ASKED: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

pub(crate) fn cache() -> PathBuf {
    let d = crate::media::cache_dir().with_file_name("audio");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn letter(s: &str) -> slint::SharedString {
    s.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "♪".into()).into()
}

pub(crate) fn mmss(s: u64) -> String {
    format!("{}:{:02}", s / 60, s % 60)
}

#[cfg(feature = "native")]
fn get_json(url: &str) -> Option<Value> {
    if !crate::perms::allowed("radio", "net") {
        return None;
    }
    ureq::get(url).set("User-Agent", "CheipOS/0.5 (radio)").timeout(std::time::Duration::from_secs(20)).call().ok()?.into_json().ok()
}
#[cfg(not(feature = "native"))]
fn get_json(_url: &str) -> Option<Value> {
    None
}

#[cfg(feature = "native")]
fn get_text(url: &str) -> Option<String> {
    ureq::get(url).set("User-Agent", "CheipOS/0.5 (podcasts)").timeout(std::time::Duration::from_secs(30)).call().ok()?.into_string().ok()
}
#[cfg(not(feature = "native"))]
fn get_text(_url: &str) -> Option<String> {
    None
}

/// Where the picture of `url` is kept
fn image_path(url: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    cache().join(format!("{:x}.png", h.finish()))
}

/// The rows of the Radio list: the favourites first, then the other
/// stations; a search shows only what it found
fn station_rows() -> Vec<Station> {
    if let Some(found) = FOUND.with(|f| f.borrow().clone()) {
        return found;
    }
    let found = STATIONS.with(|s| s.borrow().clone());
    let mut rows = FAVORITES.with(|f| f.borrow().clone());
    let others: Vec<Station> = found.into_iter().filter(|x| !rows.contains(x)).collect();
    rows.extend(others);
    rows
}

fn set_favorites(saved: &[crate::store::RadioStation]) {
    let list = saved
        .iter()
        .map(|x| Station { name: x.name.clone(), sub: x.sub.clone(), url: x.url.clone(), logo: x.logo.clone(), icon: if x.logo.is_empty() { String::new() } else { image_path(&x.logo).to_string_lossy().to_string() } })
        .collect();
    FAVORITES.with(|f| *f.borrow_mut() = list);
}

/// a picture from the network, kept on the card
#[cfg(feature = "native")]
fn fetch_image(url: &str) -> Option<PathBuf> {
    if url.is_empty() {
        return None;
    }
    let dst = image_path(url);
    if dst.exists() {
        return Some(dst);
    }
    use std::io::Read;
    let r = ureq::get(url).timeout(std::time::Duration::from_secs(15)).call().ok()?;
    let mut bytes = Vec::new();
    r.into_reader().take(2_000_000).read_to_end(&mut bytes).ok()?;
    crate::media::cover_thumb(&bytes, &dst, 160).then_some(dst)
}
#[cfg(not(feature = "native"))]
fn fetch_image(_url: &str) -> Option<PathBuf> {
    None
}

fn img(p: &Option<PathBuf>) -> (Image, bool) {
    match p.as_ref().and_then(|p| Image::load_from_path(p).ok()) {
        Some(i) => (i, true),
        None => (Image::default(), false),
    }
}

// ---------------------------------------------------------------- now playing

fn play_uri(ui: &AppWindow, what: Now, uri: &str, local: Option<&Path>) {
    let ok = PLAYER.with(|p| {
        let mut p = p.borrow_mut();
        if p.is_none() {
            *p = Player::new(64, |_| {}).ok();
        }
        let Some(pl) = p.as_mut() else { return false };
        match local {
            Some(path) => pl.load(path).is_ok(),
            None => pl.load_uri(uri).is_ok(),
        }
    });
    if !ok {
        controller::toast(ui, "Can't play this. The sound system is not ready");
        return;
    }
    NOW.with(|n| *n.borrow_mut() = Some(what));
    RESUME.set(0);
    crate::ctl_mpris::own_started();
    let a = ui.global::<Audio>();
    a.set_active(true);
    a.set_playing(true);
    a.set_buffering(local.is_none());
    push_now(ui);
    push_lists(ui);
}

/// A song opened from Files: played by the same player as Music, so it shows
/// on the lock screen and in the shade, stops with Music, and Music can
/// play it again. Songs Music has not found yet join its list
pub fn play_file(ui: &AppWindow, path: &Path) {
    let i = TRACKS.with(|t| t.borrow().iter().position(|x| x.path == path));
    let i = match i {
        Some(i) => i,
        None => {
            let m = crate::media::audio_meta(path);
            let n = TRACKS.with(|t| {
                let mut t = t.borrow_mut();
                t.push(Track { path: path.to_path_buf(), title: m.title, artist: m.artist, secs: m.secs, cover: None });
                t.len() - 1
            });
            ORDER.with(|o| o.borrow_mut().push(n));
            n
        }
    };
    play_uri(ui, Now::Track(i), "", Some(path));
}

/// Whether this player plays; None with nothing in it
pub(crate) fn playing() -> Option<bool> {
    NOW.with(|n| n.borrow().is_some()).then(|| PLAYER.with(|p| p.borrow().as_ref().is_some_and(|p| p.is_playing())))
}

/// An app plays now (ctl_mpris): this player waits
pub(crate) fn pause(ui: &AppWindow) {
    if playing() == Some(true) {
        PLAYER.with(|p| {
            if let Some(p) = p.borrow_mut().as_mut() {
                p.set_playing(false);
            }
        });
        ui.global::<Audio>().set_playing(false);
    }
}

/// The card back from an app: what this player has, or nothing
pub(crate) fn show(ui: &AppWindow) {
    let on = playing();
    let a = ui.global::<Audio>();
    a.set_active(on.is_some());
    a.set_playing(on == Some(true));
    push_now(ui);
}

fn push_now(ui: &AppWindow) {
    let a = ui.global::<Audio>();
    a.set_own(true);
    let Some(now) = NOW.with(|n| n.borrow().clone()) else {
        a.set_active(false);
        return;
    };
    let (title, sub, art, live, source) = match now {
        Now::Track(i) => TRACKS.with(|t| {
            let t = t.borrow();
            match t.get(i) {
                Some(x) => (x.title.clone(), x.artist.clone(), x.cover.clone(), false, "Music".to_string()),
                None => (String::new(), String::new(), None, false, "Music".to_string()),
            }
        }),
        Now::Station(x) => {
            // the logo may have arrived after the station started
            let x = station_rows().into_iter().find(|y| *y == x && !y.icon.is_empty()).unwrap_or(x);
            let icon = if x.icon.is_empty() { None } else { Some(PathBuf::from(&x.icon)) };
            (x.name, x.sub, icon, true, "Radio".to_string())
        }
        Now::Episode(i) => EPISODES.with(|e| {
            let e = e.borrow();
            let x = e.get(i).cloned().unwrap_or(Episode { title: String::new(), sub: String::new(), url: String::new() });
            (x.title, x.sub, None, false, "Podcast".to_string())
        }),
    };
    a.set_title(title.into());
    a.set_sub(sub.into());
    let (im, has) = img(&art);
    a.set_art(im);
    a.set_has_art(has);
    a.set_live(live);
    a.set_can_seek(!live);
    a.set_app(if source == "Music" { "music" } else { "radio" }.into());
    a.set_source(source.into());
}

/// Bluetooth headphones just connected: what this player has moves to them.
/// A pipeline keeps the output it opened, so it is closed and opened again,
/// and a song or an episode goes back where it was (see `tick`)
pub(crate) fn follow_headphones() {
    let Some(on) = playing() else { return };
    PLAYER.with(|p| {
        if let Some(p) = p.borrow_mut().as_mut() {
            let at = if p.duration() > 0 { p.position() } else { 0 };
            p.stop();
            p.set_playing(true);
            p.set_playing(on);
            RESUME.set(at);
        }
    });
}

fn tick(ui: &AppWindow) {
    if crate::ctl_mpris::tick(ui) {
        return;
    }
    // a new sound output (Bluetooth headphones on or off): the song goes on
    // there from the same place
    let route = crate::system::audio_route_gen();
    let a = ui.global::<Audio>();
    if ROUTE_SEEN.with(|r| r.replace(route)) != route {
        // the headphones went: pause where it was, like on Android, not on
        // out loud from the speaker
        let lost = crate::system::audio_route_lost(route);
        PLAYER.with(|p| {
            if let Some(p) = p.borrow_mut().as_mut() {
                if lost {
                    p.halt();
                } else {
                    p.reopen();
                }
            }
        });
        if lost && a.get_playing() {
            a.set_playing(false);
            a.set_buffering(false);
        }
    }
    if !a.get_active() {
        return;
    }
    // the Bluetooth relay quit (headphones off or out of reach): the music
    // plays into the loopback with nobody there. Find the output now, not
    // at the 15 s check
    #[cfg(feature = "native")]
    if a.get_playing() && crate::system::bt_relay_lost() {
        let due = RELAY_ASKED.with(|t| {
            let due = t.get().is_none_or(|at| at.elapsed().as_secs() >= 3);
            if due {
                t.set(Some(std::time::Instant::now()));
            }
            due
        });
        if due {
            std::thread::spawn(crate::system::audio_route);
        }
    }
    let (pos, dur, ev) = PLAYER.with(|p| {
        let p = p.borrow();
        p.as_ref().map(|p| (p.position(), p.duration(), p.poll())).unwrap_or((0, 0, Event::None))
    });
    if pos > 0 {
        a.set_buffering(false);
    }
    a.set_progress(if dur > 0 { pos as f32 / dur as f32 } else { 0.0 });
    a.set_pos(mmss(pos).into());
    a.set_dur(if dur > 0 { mmss(dur).into() } else { "".into() });
    a.set_secs(dur as i32);
    // the length is known again once the stream is open: now it can seek
    if dur > 0 {
        let at = RESUME.take();
        if at > 0 {
            PLAYER.with(|p| {
                if let Some(p) = p.borrow().as_ref() {
                    p.seek_fraction(at as f32 / dur as f32);
                }
            });
        }
    }
    match ev {
        Event::Eos => next(ui, 1),
        Event::Error(e) => {
            // close the pipeline: left running after an output error it
            // raced through the song in silence (Bluetooth headphones off,
            // 10/12). Play goes on from the same place
            PLAYER.with(|p| {
                if let Some(p) = p.borrow_mut().as_mut() {
                    p.halt();
                }
            });
            a.set_playing(false);
            a.set_buffering(false);
            controller::toast(ui, &crate::i18n::trf("Playback stopped: %1", &[&e.chars().take(60).collect::<String>()]));
            // the output may be gone (headphones off): pick the new one now,
            // not at the next check in up to 15 s, so play works at once
            #[cfg(feature = "native")]
            std::thread::spawn(crate::system::audio_route);
        }
        Event::None => {}
    }
}

fn next(ui: &AppWindow, step: i32) {
    let Some(now) = NOW.with(|n| n.borrow().clone()) else { return };
    match now {
        Now::Track(i) => {
            let order = ORDER.with(|o| o.borrow().clone());
            let n = TRACKS.with(|t| t.borrow().len());
            if n == 0 {
                return;
            }
            let pos = order.iter().position(|&x| x == i).unwrap_or(0) as i32;
            let nxt = (pos + step).rem_euclid(order.len().max(1) as i32) as usize;
            let k = order.get(nxt).copied().unwrap_or(0);
            let path = TRACKS.with(|t| t.borrow()[k].path.clone());
            play_uri(ui, Now::Track(k), "", Some(&path));
        }
        Now::Episode(i) => {
            let n = EPISODES.with(|e| e.borrow().len());
            let k = (i as i32 + step).clamp(0, n as i32 - 1) as usize;
            if k != i {
                let url = EPISODES.with(|e| e.borrow()[k].url.clone());
                play_uri(ui, Now::Episode(k), &url, None);
            }
        }
        Now::Station(_) => {}
    }
}

// ---------------------------------------------------------------- lists

fn push_lists(ui: &AppWindow) {
    let now = NOW.with(|n| n.borrow().clone());
    TRACKS.with(|t| {
        let t = t.borrow();
        let rows: Vec<MediaRow> = t
            .iter()
            .enumerate()
            .map(|(i, x)| {
                let (art, has) = img(&x.cover);
                MediaRow {
                    id: i.to_string().into(),
                    title: x.title.clone().into(),
                    sub: if x.secs > 0 { format!("{}  ·  {}", if x.artist.is_empty() { "Unknown artist" } else { &x.artist }, mmss(x.secs)).into() } else { x.artist.clone().into() },
                    art,
                    has_art: has,
                    letter: letter(&x.title),
                    playing: now == Some(Now::Track(i)),
                }
            })
            .collect();
        let m = ui.global::<Music>();
        m.set_summary(if rows.is_empty() { "".into() } else if rows.len() == 1 { "1 song".into() } else { format!("{} songs", rows.len()).into() });
        m.set_tracks(ModelRc::new(VecModel::from(rows)));
    });
    let r = ui.global::<Radio>();
    let st = |list: &[Station], playing: &dyn Fn(&Station) -> bool| -> Vec<MediaRow> {
        list.iter()
            .enumerate()
            .map(|(i, x)| {
                let p = if x.icon.is_empty() { None } else { Some(PathBuf::from(&x.icon)) };
                let (art, has) = img(&p);
                MediaRow { id: i.to_string().into(), title: x.name.clone().into(), sub: x.sub.clone().into(), art, has_art: has, letter: letter(&x.name), playing: playing(x) }
            })
            .collect()
    };
    let rows = station_rows();
    let stars: Vec<bool> = FAVORITES.with(|f| rows.iter().map(|x| f.borrow().contains(x)).collect());
    r.set_favorites(ModelRc::new(VecModel::from(stars)));
    r.set_searching(FOUND.with(|f| f.borrow().is_some()));
    r.set_stations(ModelRc::new(VecModel::from(st(&rows, &|x| matches!(&now, Some(Now::Station(s)) if s == x)))));
    PODS.with(|s| r.set_pods(ModelRc::new(VecModel::from(st(&s.borrow(), &|_| false)))));
    EPISODES.with(|e| {
        let rows: Vec<MediaRow> = e
            .borrow()
            .iter()
            .enumerate()
            .map(|(i, x)| MediaRow { id: i.to_string().into(), title: x.title.clone().into(), sub: x.sub.clone().into(), art: Image::default(), has_art: false, letter: letter(&x.title), playing: now == Some(Now::Episode(i)) })
            .collect();
        r.set_episodes(ModelRc::new(VecModel::from(rows)));
    });
}

pub fn scan_music(ui: &AppWindow) {
    ui.global::<Music>().set_scanning(true);
    crate::bg(|| {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
        let mut found = Vec::new();
        for d in ["Music", "Downloads", "Documents", ""] {
            let root = home.join(d);
            let depth = if d.is_empty() { 1 } else { 6 };
            walk(&root, depth, &mut found);
        }
        found.sort();
        found.dedup();
        let tracks: Vec<Track> = found
            .into_iter()
            .take(2000)
            .map(|p| {
                let m = crate::media::audio_meta(&p);
                let cover = m.cover.as_ref().and_then(|b| {
                    use std::hash::{Hash, Hasher};
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    p.hash(&mut h);
                    let dst = cache().join(format!("c{:x}.png", h.finish()));
                    (dst.exists() || crate::media::cover_thumb(b, &dst, 160)).then_some(dst)
                });
                Track { path: p, title: m.title, artist: m.artist, secs: m.secs, cover }
            })
            .collect();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = controller::ui_handle() else { return };
            let n = tracks.len();
            TRACKS.with(|t| *t.borrow_mut() = tracks);
            ORDER.with(|o| *o.borrow_mut() = (0..n).collect());
            ui.global::<Music>().set_scanning(false);
            push_lists(&ui);
        });
    });
}

fn walk(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if p.is_dir() {
            if depth > 1 {
                walk(&p, depth - 1, out);
            }
        } else if let Some(ext) = p.extension().map(|x| x.to_string_lossy().to_lowercase()) {
            if matches!(ext.as_str(), "mp3" | "m4a" | "aac" | "ogg" | "oga" | "opus" | "flac" | "wav") {
                out.push(p);
            }
        }
    }
}

fn load_stations(query: Option<String>) {
    let r = |ui: &AppWindow| {
        let g = ui.global::<Radio>();
        g.set_loading(true);
        g.set_error("".into());
    };
    if let Some(ui) = controller::ui_handle() {
        r(&ui);
    }
    let asked = ASKED.get() + 1;
    ASKED.set(asked);
    let starred: Vec<String> = FAVORITES.with(|f| f.borrow().iter().map(|x| x.logo.clone()).collect());
    crate::bg(move || {
        let url = match &query {
            Some(q) => format!("https://de1.api.radio-browser.info/json/stations/search?name={}&limit=40&hidebroken=true&order=votes&reverse=true", enc(q)),
            None => format!("https://de1.api.radio-browser.info/json/stations/bycountrycodeexact/{}?limit=40&hidebroken=true&order=votes&reverse=true", crate::system::country_code()),
        };
        let list: Vec<Station> = get_json(&url)
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|x| {
                let u = x["url_resolved"].as_str().or_else(|| x["url"].as_str())?.to_string();
                let tags = x["tags"].as_str().unwrap_or("").split(',').take(3).collect::<Vec<_>>().join(", ");
                let logo = x["favicon"].as_str().unwrap_or("").to_string();
                Some(Station { name: x["name"].as_str().unwrap_or("").trim().to_string(), sub: if tags.is_empty() { x["country"].as_str().unwrap_or("").to_string() } else { tags }, url: u, icon: logo.clone(), logo })
            })
            .collect();
        let ok = !list.is_empty();
        let shown = list.clone();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = controller::ui_handle() else { return };
            if asked != ASKED.get() {
                return;
            }
            let g = ui.global::<Radio>();
            g.set_loading(false);
            if !ok {
                g.set_error(crate::i18n::tr("No stations found. Check the connection").into());
            }
            let list = shown.iter().map(|x| Station { icon: String::new(), ..x.clone() }).collect();
            if query.is_some() {
                FOUND.with(|f| *f.borrow_mut() = Some(list));
            } else {
                STATIONS.with(|s| *s.borrow_mut() = list);
                FOUND.with(|f| *f.borrow_mut() = None);
            }
            push_lists(&ui);
        });
        // the favourites' logos again, if the cache lost them
        if ok {
            for u in &starred {
                let _ = fetch_image(u);
            }
        }
        // their logos, one by one
        for (i, s) in list.iter().enumerate() {
            if let Some(p) = fetch_image(&s.icon) {
                let p = p.to_string_lossy().to_string();
                let url = s.url.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    // in the list or in what a search found
                    let set = |list: &mut Vec<Station>| list.iter_mut().filter(|x| x.url == url).for_each(|x| x.icon = p.clone());
                    STATIONS.with(|st| set(&mut st.borrow_mut()));
                    FOUND.with(|f| f.borrow_mut().iter_mut().for_each(set));
                    if i % 6 == 5 {
                        if let Some(ui) = controller::ui_handle() {
                            push_lists(&ui);
                        }
                    }
                });
            }
        }
        let _ = slint::invoke_from_event_loop(|| {
            if let Some(ui) = controller::ui_handle() {
                push_lists(&ui);
            }
        });
    });
}

fn enc(q: &str) -> String {
    q.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn load_pods(query: Option<String>) {
    if let Some(ui) = controller::ui_handle() {
        let g = ui.global::<Radio>();
        g.set_loading(true);
        g.set_error("".into());
    }
    crate::bg(move || {
        let url = match &query {
            Some(q) => format!("https://itunes.apple.com/search?media=podcast&limit=30&term={}", enc(q)),
            None => format!("https://itunes.apple.com/search?media=podcast&limit=30&country={}&term=podcast", crate::system::country_code()),
        };
        let list: Vec<Station> = get_json(&url)
            .and_then(|v| v["results"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|x| {
                Some(Station {
                    name: x["collectionName"].as_str()?.to_string(),
                    sub: x["artistName"].as_str().unwrap_or("").to_string(),
                    url: x["feedUrl"].as_str()?.to_string(),
                    logo: String::new(),
                    icon: fetch_image(x["artworkUrl100"].as_str().unwrap_or("")).map(|p| p.to_string_lossy().to_string()).unwrap_or_default(),
                })
            })
            .collect();
        let ok = !list.is_empty();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = controller::ui_handle() else { return };
            let g = ui.global::<Radio>();
            g.set_loading(false);
            if !ok {
                g.set_error(crate::i18n::tr("No podcasts found. Check the connection").into());
            }
            PODS.with(|s| *s.borrow_mut() = list);
            push_lists(&ui);
        });
    });
}

/// the text between <tag> and </tag>, CDATA unwrapped
fn tag(s: &str, t: &str) -> Option<String> {
    let a = s.find(&format!("<{t}"))?;
    let a = a + s[a..].find('>')? + 1;
    let b = a + s[a..].find(&format!("</{t}>"))?;
    let v = s[a..b].trim();
    let v = v.strip_prefix("<![CDATA[").and_then(|x| x.strip_suffix("]]>")).unwrap_or(v);
    Some(v.replace("&amp;", "&").replace("&#39;", "'").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">"))
}

fn open_pod(i: usize) {
    let Some(p) = PODS.with(|s| s.borrow().get(i).cloned()) else { return };
    if let Some(ui) = controller::ui_handle() {
        let g = ui.global::<Radio>();
        g.set_pod_title(p.name.clone().into());
        g.set_pod_art(img(&(!p.icon.is_empty()).then(|| PathBuf::from(&p.icon))).0);
        g.set_pod_open(true);
        g.set_loading(true);
        EPISODES.with(|e| e.borrow_mut().clear());
        push_lists(&ui);
    }
    crate::bg(move || {
        let xml = get_text(&p.url).unwrap_or_default();
        let mut eps = Vec::new();
        for item in xml.split("<item").skip(1).take(60) {
            let Some(enc_at) = item.find("<enclosure") else { continue };
            let e = &item[enc_at..];
            let Some(u) = e.split("url=\"").nth(1).and_then(|x| x.split('"').next()) else { continue };
            let date = tag(item, "pubDate").map(|d| d.split(' ').skip(1).take(3).collect::<Vec<_>>().join(" ")).unwrap_or_default();
            let dur = tag(item, "itunes:duration").unwrap_or_default();
            eps.push(Episode { title: tag(item, "title").unwrap_or_default(), sub: [date, dur].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join("  ·  "), url: u.replace("&amp;", "&") });
        }
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = controller::ui_handle() else { return };
            let g = ui.global::<Radio>();
            g.set_loading(false);
            if eps.is_empty() {
                g.set_error(crate::i18n::tr("This podcast has no episodes to play").into());
            }
            EPISODES.with(|e| *e.borrow_mut() = eps);
            push_lists(&ui);
        });
    });
}

pub fn wire(ui: &AppWindow, st: &Shared) {
    if st.borrow().live {
        crate::ctl_mpris::start();
    }
    let a = ui.global::<Audio>();
    a.on_toggle(|| {
        let Some(ui) = controller::ui_handle() else { return };
        if crate::ctl_mpris::toggle(&ui) {
            return;
        }
        let on = PLAYER.with(|p| {
            let mut p = p.borrow_mut();
            let Some(p) = p.as_mut() else { return false };
            let on = !p.is_playing();
            p.set_playing(on);
            on
        });
        if on {
            crate::ctl_mpris::own_started();
        }
        ui.global::<Audio>().set_playing(on);
    });
    a.on_next(|| {
        if let Some(ui) = controller::ui_handle().filter(|ui| !crate::ctl_mpris::next(ui, 1)) {
            next(&ui, 1);
        }
    });
    a.on_prev(|| {
        if let Some(ui) = controller::ui_handle().filter(|ui| !crate::ctl_mpris::next(ui, -1)) {
            // more than 4 s in: back to the start of the same one
            let pos = PLAYER.with(|p| p.borrow().as_ref().map(|p| p.position()).unwrap_or(0));
            if pos > 4 {
                PLAYER.with(|p| {
                    if let Some(p) = p.borrow().as_ref() {
                        p.seek_fraction(0.0);
                    }
                });
            } else {
                next(&ui, -1);
            }
        }
    });
    a.on_seek(|f| {
        if controller::ui_handle().is_some_and(|ui| crate::ctl_mpris::seek(&ui, f)) {
            return;
        }
        PLAYER.with(|p| {
            if let Some(p) = p.borrow().as_ref() {
                p.seek_fraction(f);
            }
        });
        // the line stays where the finger left it, not back until the next tick
        if let Some(ui) = controller::ui_handle() {
            ui.global::<Audio>().set_progress(f);
        }
    });
    a.on_stop(|| {
        let Some(ui) = controller::ui_handle() else { return };
        PLAYER.with(|p| {
            if let Some(p) = p.borrow_mut().as_mut() {
                p.stop();
            }
        });
        NOW.with(|n| *n.borrow_mut() = None);
        let a = ui.global::<Audio>();
        a.set_active(false);
        a.set_playing(false);
        a.set_full(false);
        push_lists(&ui);
        crate::ctl_mpris::refresh(&ui);
    });
    let m = ui.global::<Music>();
    m.on_play(|i| {
        let Some(ui) = controller::ui_handle() else { return };
        let Some(path) = TRACKS.with(|t| t.borrow().get(i as usize).map(|t| t.path.clone())) else { return };
        play_uri(&ui, Now::Track(i as usize), "", Some(&path));
    });
    m.on_shuffle(|| {
        let Some(ui) = controller::ui_handle() else { return };
        let n = TRACKS.with(|t| t.borrow().len());
        if n == 0 {
            return;
        }
        let mut order: Vec<usize> = (0..n).collect();
        crate::games::Rng::new().shuffle(&mut order);
        let first = order[0];
        ORDER.with(|o| *o.borrow_mut() = order);
        let path = TRACKS.with(|t| t.borrow()[first].path.clone());
        play_uri(&ui, Now::Track(first), "", Some(&path));
    });
    m.on_rescan(|| {
        if let Some(ui) = controller::ui_handle() {
            scan_music(&ui);
        }
    });
    let r = ui.global::<Radio>();
    set_favorites(&st.borrow().store.data.radio_favorites);
    let shared = st.clone();
    r.on_toggle_favorite(move |i| {
        let Some(ui) = controller::ui_handle() else { return };
        let Some(x) = station_rows().get(i as usize).cloned() else { return };
        {
            let mut s = shared.borrow_mut();
            s.store.toggle_radio_favorite(crate::store::RadioStation { name: x.name, sub: x.sub, url: x.url, logo: x.logo });
            s.store.save();
            set_favorites(&s.store.data.radio_favorites);
        }
        push_lists(&ui);
    });
    r.on_load(|| {
        let Some(ui) = controller::ui_handle() else { return };
        let tab = ui.global::<Radio>().get_tab();
        // an error belongs to the tab it came from
        ui.global::<Radio>().set_error("".into());
        if tab == 0 && STATIONS.with(|s| s.borrow().is_empty()) {
            // the favourites are there before the list comes, or without it
            push_lists(&ui);
            load_stations(None);
        }
        if tab == 1 && PODS.with(|s| s.borrow().is_empty()) {
            load_pods(None);
        }
    });
    r.on_search(|q| {
        let Some(ui) = controller::ui_handle() else { return };
        let q = q.trim().to_string();
        let q = (!q.is_empty()).then_some(q);
        if ui.global::<Radio>().get_tab() == 0 {
            // an empty search: back to the list already there
            if q.is_none() && STATIONS.with(|s| !s.borrow().is_empty()) {
                ASKED.set(ASKED.get() + 1);
                FOUND.with(|f| *f.borrow_mut() = None);
                let g = ui.global::<Radio>();
                g.set_loading(false);
                g.set_error("".into());
                push_lists(&ui);
                return;
            }
            load_stations(q);
        } else {
            load_pods(q);
        }
    });
    r.on_play_station(|i| {
        let Some(ui) = controller::ui_handle() else { return };
        let Some(s) = station_rows().get(i as usize).cloned() else { return };
        play_uri(&ui, Now::Station(s.clone()), &s.url, None);
    });
    r.on_open_pod(|i| open_pod(i as usize));
    r.on_play_episode(|i| {
        let Some(ui) = controller::ui_handle() else { return };
        let Some(e) = EPISODES.with(|e| e.borrow().get(i as usize).cloned()) else { return };
        play_uri(&ui, Now::Episode(i as usize), &e.url, None);
    });
    // the music list once at start (in the background), progress twice a second
    scan_music(ui);
    let t = slint::Timer::default();
    t.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(500), || {
        if let Some(ui) = controller::ui_handle() {
            tick(&ui);
        }
    });
    std::mem::forget(t);
}

/// Sample rows for the screenshots
pub fn preview(ui: &AppWindow) {
    let t = |a: &str, b: &str, s: u64| Track { path: PathBuf::from(a), title: a.into(), artist: b.into(), secs: s, cover: None };
    TRACKS.with(|x| *x.borrow_mut() = vec![t("Blue Hour", "Lena Moro", 214), t("Lago Maggiore", "Ticino Sound", 187), t("Nightstand", "Cheip Trio", 241), t("Seven Thirty-Five", "Lumia Beats", 198), t("Old Phones, New Tricks", "Second Dream", 222)]);
    ORDER.with(|o| *o.borrow_mut() = (0..5).collect());
    let s = |n: &str, d: &str| Station { name: n.into(), sub: d.into(), ..Default::default() };
    STATIONS.with(|x| *x.borrow_mut() = vec![s("BBC World Service", "news, talk"), s("Radio Paradise", "eclectic, rock"), s("FIP", "jazz, groove"), s("KEXP", "indie, alternative"), s("SomaFM Groove Salad", "ambient, chill")]);
    NOW.with(|n| *n.borrow_mut() = Some(Now::Track(2)));
    crate::ctl_mpris::own_started();
    let a = ui.global::<Audio>();
    a.set_active(true);
    a.set_playing(true);
    a.set_progress(0.37);
    a.set_pos("1:29".into());
    a.set_dur("4:01".into());
    ui.global::<Music>().set_scanning(false);
    push_now(ui);
    push_lists(ui);
}
