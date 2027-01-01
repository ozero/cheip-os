//! Music from other apps on the player card (lock screen and shade) and in the status bar:
//! what mpris.rs hears on the bus goes where the shell's own Music and Radio go (`Audio`),
//! and the card's buttons go back to the app.
//!
//! Only apps the shell opened, and only while they run: one the shell paused in the
//! background stopped playing with it.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use slint::{ComponentHandle, Image};

use crate::mpris::{self, News, Order, Player};
use crate::{controller, ctl_audio, AppWindow, Audio};

#[derive(Default)]
struct Players {
    /// each with the turn it started playing at: a higher one started later
    all: Vec<(Player, u32)>,
    turn: u32,
    /// the turn of the shell's own player
    own: u32,
    /// the one on the card (its name on the bus); None: the shell's own, or nothing
    shown: Option<String>,
    /// apps the shell paused
    paused: Vec<String>,
    /// the cover on the card and the song it is of
    cover: (String, Option<Image>),
}

thread_local! {
    static PLAYERS: RefCell<Players> = RefCell::new(Players::default());
}

impl Players {
    /// Whether it means that an app started playing
    fn hear(&mut self, news: News) -> bool {
        let p = match news {
            News::Gone(name) => {
                self.all.retain(|(p, _)| p.name != name);
                return false;
            }
            News::Player(p) => p,
        };
        let old = self.all.iter().position(|(o, _)| o.name == p.name);
        let started = p.playing && !old.is_some_and(|i| self.all[i].0.playing);
        self.turn += started as u32;
        match old {
            Some(i) if started => self.all[i] = (p, self.turn),
            Some(i) => self.all[i].0 = p,
            None => self.all.push((p, if started { self.turn } else { 0 })),
        }
        started
    }

    /// What the card shows, if not the shell's own player (`own`: whether that one plays, None
    /// with nothing in it): what plays, the last to start when two do; with all of it paused,
    /// what played last
    fn best(&self, own: Option<bool>) -> Option<&Player> {
        self.all
            .iter()
            .filter(|(p, _)| !p.stopped && !p.title.is_empty() && !self.paused.contains(&p.app))
            .max_by_key(|(p, turn)| (p.playing, *turn))
            .filter(|(p, turn)| own.is_none_or(|on| (p.playing, *turn) > (on, self.own)))
            .map(|(p, _)| p)
    }
}

/// Listen for players, for as long as the shell runs
pub fn start() {
    let Some(bus) = mpris::session_bus() else { return };
    std::thread::spawn(move || {
        let mut wait = 5;
        loop {
            let since = Instant::now();
            let end = mpris::watch(&bus, app_of, |n| on_ui(move |ui| heard(ui, n)));
            if since.elapsed() > Duration::from_secs(60) {
                wait = 5;
            } else if wait > 300 {
                eprintln!("mpris: no session bus, music from apps stays off the lock screen: {end:?}");
                return;
            }
            std::thread::sleep(Duration::from_secs(wait));
            wait *= 2;
        }
    });
}

fn on_ui(f: impl FnOnce(&AppWindow) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = controller::ui_handle() {
            f(&ui);
        }
    });
}

/// The app a process belongs to: each runs in a process group of its own
pub(crate) fn app_of(pid: u32) -> Option<String> {
    let group = unsafe { libc::getpgid(pid as i32) };
    crate::ctl_wl::app_pids().into_iter().find(|(a, g)| *g as i32 == group && a.starts_with("linux.")).map(|(a, _)| a)
}

fn heard(ui: &AppWindow, news: News) {
    // one thing plays at a time, like the other way round in own_started
    if PLAYERS.with(|l| l.borrow_mut().hear(news)) {
        ctl_audio::pause(ui);
    }
    refresh(ui);
}

/// Put on the card what belongs there
pub fn refresh(ui: &AppWindow) {
    let own = ctl_audio::playing();
    let (best, before) = PLAYERS.with(|l| {
        let l = &mut *l.borrow_mut();
        let best = l.best(own).cloned();
        let before = std::mem::replace(&mut l.shown, best.as_ref().map(|p| p.name.clone()));
        (best, before)
    });
    let Some(p) = best else {
        if before.is_some() {
            ctl_audio::show(ui);
        }
        return;
    };
    let a = ui.global::<Audio>();
    a.set_own(false);
    a.set_app(p.app.as_str().into());
    a.set_source(crate::linux_apps::by_id(&p.app).map(|c| c.name).unwrap_or("").into());
    a.set_title(p.title.as_str().into());
    a.set_sub(p.artist.as_str().into());
    // a song always has another after it, or an end
    a.set_live(p.length == 0 && !p.can_next);
    a.set_can_seek(p.can_seek && p.length > 0);
    a.set_buffering(false);
    a.set_playing(p.playing);
    a.set_full(false);
    a.set_active(true);
    place(ui, &p);
    cover(ui, &p);
}

fn place(ui: &AppWindow, p: &Player) {
    let at = p.position_at(Instant::now());
    let time = |t: i64| slint::SharedString::from(ctl_audio::mmss(t as u64 / 1_000_000));
    let a = ui.global::<Audio>();
    a.set_progress(if p.length > 0 { (at as f64 / p.length as f64) as f32 } else { 0.0 });
    a.set_pos(time(at));
    a.set_dur(if p.length > 0 { time(p.length) } else { "".into() });
    a.set_secs((p.length / 1_000_000) as i32);
}

fn shown() -> Option<Player> {
    PLAYERS.with(|l| {
        let l = l.borrow();
        let name = l.shown.as_ref()?;
        l.all.iter().find(|(p, _)| p.name == *name).map(|(p, _)| p.clone())
    })
}

/// Twice a second: the song goes on without the app saying so. False: the card is not ours
pub fn tick(ui: &AppWindow) -> bool {
    let Some(p) = shown() else { return false };
    if p.playing && !crate::ctl_wl::standby() {
        place(ui, &p);
    }
    true
}

pub fn toggle(ui: &AppWindow) -> bool {
    order(ui, |p| if p.playing { Order::Pause } else { Order::Play })
}

pub fn next(ui: &AppWindow, step: i32) -> bool {
    order(ui, |_| if step > 0 { Order::Next } else { Order::Previous })
}

pub fn seek(ui: &AppWindow, f: f32) -> bool {
    order(ui, |p| Order::Seek((p.length as f64 * f.clamp(0.0, 1.0) as f64) as i64))
}

/// A button of the card. False: the card shows the shell's own player
fn order(ui: &AppWindow, what: impl Fn(&Player) -> Order) -> bool {
    let Some(p) = shown() else { return false };
    let order = what(&p);
    // the card answers at once; what the app made of it comes over the bus
    let mut soon = p.clone();
    soon.at = Instant::now();
    soon.position = p.position_at(soon.at);
    match order {
        Order::Play => soon.playing = true,
        Order::Pause => soon.playing = false,
        Order::Seek(to) => soon.position = to,
        Order::Next | Order::Previous => {}
    }
    heard(ui, News::Player(soon));
    tell(p, order);
    true
}

fn tell(p: Player, order: Order) {
    static LAST: AtomicU32 = AtomicU32::new(0);
    let n = LAST.fetch_add(1, Ordering::Relaxed) + 1;
    crate::bg(move || {
        let Some(bus) = mpris::session_bus() else { return };
        if let Err(e) = mpris::tell(&bus, &p, order) {
            eprintln!("mpris: {} did not take {order:?}: {e}", p.app);
        }
        // an app that did something else says nothing about it: look once it had the time
        std::thread::sleep(Duration::from_secs(3));
        if LAST.load(Ordering::Relaxed) == n {
            if let Ok(p) = mpris::ask(&bus, &p) {
                on_ui(move |ui| {
                    if PLAYERS.with(|l| l.borrow().all.iter().any(|(o, _)| o.name == p.name)) {
                        heard(ui, News::Player(p));
                    }
                });
            }
        }
    });
}

/// The shell's own player started: the card is its, and an app that played is paused
pub fn own_started() {
    let playing: Vec<Player> = PLAYERS.with(|l| {
        let l = &mut *l.borrow_mut();
        l.turn += 1;
        l.own = l.turn;
        l.shown = None;
        l.all.iter().filter(|(p, _)| p.playing && !l.paused.contains(&p.app)).map(|(p, _)| p.clone()).collect()
    });
    for p in playing {
        tell(p, Order::Pause);
    }
}

/// The shell paused an app, or let it run again. Called from anywhere
pub fn paused(app: &str, on: bool) {
    let app = app.to_string();
    on_ui(move |ui| {
        PLAYERS.with(|l| {
            let l = &mut *l.borrow_mut();
            l.paused.retain(|a| *a != app);
            if on {
                l.paused.push(app);
            }
        });
        refresh(ui);
    });
}

/// Whether an app plays right now: short of memory, it is not the one to close
pub fn plays(app: &str) -> bool {
    PLAYERS.with(|l| {
        let l = l.borrow();
        l.all.iter().any(|(p, _)| p.app == app && p.playing) && !l.paused.iter().any(|a| a == app)
    })
}

fn cover(ui: &AppWindow, p: &Player) {
    let song = format!("{}\n{}", p.art, p.title);
    let (new, picture) = PLAYERS.with(|l| {
        let c = &mut l.borrow_mut().cover;
        let new = c.0 != song;
        if new {
            *c = (song.clone(), None);
        }
        (new, c.1.clone())
    });
    let put = |ui: &AppWindow, picture: Option<Image>| {
        let a = ui.global::<Audio>();
        a.set_has_art(picture.is_some());
        a.set_art(picture.unwrap_or_default());
    };
    put(ui, picture);
    if !new || p.art.is_empty() {
        return;
    }
    let (app, art) = (p.app.clone(), p.art.clone());
    crate::bg(move || {
        let Some(file) = fetch(&app, &art) else { return };
        on_ui(move |ui| {
            let picture = Image::load_from_path(&file).ok();
            let still = PLAYERS.with(|l| {
                let l = &mut *l.borrow_mut();
                let still = l.cover.0 == song;
                if still {
                    l.cover.1 = picture.clone();
                }
                still && l.shown.is_some()
            });
            if still {
                put(ui, picture);
            }
        });
    });
}

/// A small copy of a cover, in our cache. The address comes from the app, so the network is
/// for apps that may use it themselves
fn fetch(app: &str, art: &str) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    use std::io::Read;
    /// a cover is never larger than this, neither the file nor the picture in it
    const BYTES: u64 = 8 << 20;
    const DOTS: u64 = 16_000_000;

    let mut h = std::collections::hash_map::DefaultHasher::new();
    art.hash(&mut h);
    let file = art.strip_prefix("file://").map(|f| percent_encoding::percent_decode_str(f).decode_utf8_lossy().into_owned());
    let file = file.map(|f| crate::ctl_wl::app_file(app, std::path::Path::new(&f)));
    if let Some(m) = file.as_ref().and_then(|f| std::fs::metadata(f).ok()) {
        // the same name for every song, with some apps
        (m.len(), m.modified().ok()).hash(&mut h);
    }
    let dir = ctl_audio::cache();
    let dst = dir.join(format!("app-{:x}.png", h.finish()));
    if dst.exists() {
        return Some(dst);
    }
    let from: Box<dyn Read> = match file {
        Some(f) => Box::new(std::fs::File::open(f).ok()?),
        None if art.starts_with("http") && crate::perms::allowed(app, "net") => {
            Box::new(ureq::get(art).timeout(Duration::from_secs(15)).call().ok()?.into_reader())
        }
        None => return None,
    };
    let mut bytes = Vec::new();
    from.take(BYTES).read_to_end(&mut bytes).ok()?;
    let (w, h) = image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format().ok()?.into_dimensions().ok()?;
    if u64::from(w) * u64::from(h) > DOTS || !crate::media::cover_thumb(&bytes, &dst, 160) {
        return None;
    }
    // those of the last songs are enough
    let mut old: Vec<_> = std::fs::read_dir(&dir).ok()?.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("app-")).filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    old.sort();
    for (_, f) in old.iter().rev().skip(12) {
        let _ = std::fs::remove_file(f);
    }
    Some(dst)
}

/// A song from an app, for the screenshots
pub fn preview(ui: &AppWindow, playing: bool) {
    heard(
        ui,
        News::Player(Player {
            name: "org.mpris.MediaPlayer2.preview".into(),
            app: "linux.amberol".into(),
            playing,
            stopped: false,
            title: "Lago Maggiore".into(),
            artist: "Ticino Sound, Lena Moro".into(),
            art: String::new(),
            track: "/".into(),
            length: 187_000_000,
            position: 72_000_000,
            rate: 1.0,
            at: Instant::now(),
            can_next: true,
            can_seek: true,
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(app: &str, playing: bool) -> Player {
        Player {
            name: format!("org.mpris.MediaPlayer2.{app}"),
            app: format!("linux.{app}"),
            playing,
            stopped: false,
            title: format!("a song of {app}"),
            artist: String::new(),
            art: String::new(),
            track: String::new(),
            length: 100_000_000,
            position: 40_000_000,
            rate: 1.0,
            at: Instant::now(),
            can_next: true,
            can_seek: true,
        }
    }

    #[test]
    fn a_song_goes_on_by_itself_up_to_its_end() {
        let mut p = song("a", true);
        let later = |s| p.at + Duration::from_secs(s);
        assert_eq!((p.position_at(later(20)), p.position_at(later(600))), (60_000_000, 100_000_000));
        p.playing = false;
        assert_eq!(p.position_at(later(20)), 40_000_000);
    }

    #[test]
    fn the_card_shows_what_plays_then_what_played_last() {
        let mut l = Players::default();
        let on = |l: &Players, own| l.best(own).map(|p| p.app.clone());
        assert_eq!(on(&l, None), None);
        assert!(l.hear(News::Player(song("a", true))), "it started");
        assert!(!l.hear(News::Player(song("a", true))), "it went on");
        assert!(l.hear(News::Player(song("b", true))));
        assert_eq!(on(&l, None).as_deref(), Some("linux.b"), "two play: the last to start");
        l.hear(News::Player(song("b", false)));
        assert_eq!(on(&l, None).as_deref(), Some("linux.a"), "one plays");
        l.hear(News::Player(song("a", false)));
        assert_eq!(on(&l, None).as_deref(), Some("linux.b"), "none plays: the last that did");

        // the shell's own Music plays: the card is its, also once all of it is paused
        l.turn += 1;
        l.own = l.turn;
        assert_eq!((on(&l, Some(true)), on(&l, Some(false))), (None, None));
        l.hear(News::Player(song("a", true)));
        assert_eq!(on(&l, Some(false)).as_deref(), Some("linux.a"));

        // paused by the shell, stopped, without a song, closed: nothing to show
        l.paused.push("linux.a".into());
        assert_eq!(on(&l, None).as_deref(), Some("linux.b"));
        l.hear(News::Player(Player { stopped: true, ..song("b", false) }));
        assert_eq!(on(&l, None), None);
        l.paused.clear();
        l.hear(News::Player(Player { title: String::new(), ..song("a", true) }));
        assert_eq!(on(&l, None), None);
        l.hear(News::Player(song("a", true)));
        l.hear(News::Gone("org.mpris.MediaPlayer2.a".into()));
        assert_eq!(on(&l, None), None);
    }
}
