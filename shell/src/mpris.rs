//! What other apps play. A music app on Linux says on the session bus what is on, and takes
//! play, pause, next and seek from there (MPRIS, org.mpris.MediaPlayer2). `watch` tells of
//! every player and every change, `tell` is the way back. The player card on the lock screen
//! and in the shade is made of it (ctl_mpris.rs).
//!
//! A small D-Bus client, like the one for the sensors (sensorproxy.rs) but the other way
//! round: it sleeps in a read until an app has something to say. Nothing is asked on a timer,
//! and an app that is paused or hangs only leaves its own answer missing.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

const NAMES: &str = "org.mpris.MediaPlayer2.";
const PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const PROPS: &str = "org.freedesktop.DBus.Properties";
const BUS: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";

/// What a player said about itself, at `at`
#[derive(Clone, Debug, PartialEq)]
pub struct Player {
    /// its name on the bus
    pub name: String,
    /// the app it is, as the shell calls it ("linux.amberol")
    pub app: String,
    pub playing: bool,
    /// nothing is on, not even paused
    pub stopped: bool,
    pub title: String,
    pub artist: String,
    /// where its cover is (file:// or https://)
    pub art: String,
    /// the song's name on the bus, which going to a place in it asks for
    pub track: String,
    /// how long it is, in microseconds; 0: it has no end (radio), or nobody knows yet
    pub length: i64,
    pub position: i64,
    pub rate: f64,
    pub at: Instant,
    pub can_next: bool,
    pub can_seek: bool,
}

impl Player {
    /// Where the song is by `now`: players say it once, and it goes on from there
    pub fn position_at(&self, now: Instant) -> i64 {
        let since = if self.playing { now.saturating_duration_since(self.at).as_micros() as f64 * self.rate } else { 0.0 };
        let pos = self.position.saturating_add(since as i64).max(0);
        if self.length > 0 { pos.min(self.length) } else { pos }
    }
}

pub enum News {
    /// a new player, or what changed about one
    Player(Player),
    /// it closed (its name on the bus)
    Gone(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Order {
    Play,
    Pause,
    Next,
    Previous,
    /// to this place in the song, in microseconds
    Seek(i64),
}

/// The session bus this process was started with
pub fn session_bus() -> Option<String> {
    let given = std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap_or_default();
    let path = given.split(';').find_map(|a| a.strip_prefix("unix:path=")).map(|p| p.split(',').next().unwrap_or(p).to_string());
    path.or_else(|| std::env::var("XDG_RUNTIME_DIR").ok().map(|d| format!("{d}/bus")))
}

/// Follows the players on the bus until the bus goes away. `app_of` says which app a process
/// belongs to; players of processes it does not know are left alone
pub fn watch(bus: &str, app_of: impl Fn(u32) -> Option<String>, news: impl Fn(News)) -> io::Result<()> {
    let mut c = Conn::open(bus, None)?;
    let mut seen: Vec<Seen> = Vec::new();
    let end = follow(&mut c, &mut seen, app_of, &news);
    // with the bus gone nobody says goodbye
    for s in seen {
        news(News::Gone(s.name));
    }
    end
}

/// A player on the bus
struct Seen {
    name: String,
    /// the connection behind the name: signals come from it
    owner: String,
    app: String,
    /// asked how it is, no answer yet; and something changed meanwhile
    asked: bool,
    again: bool,
}

/// What an answer is about
enum Ask {
    Names,
    Owner(String),
    Pid(String, String),
    State(String),
}

fn follow(c: &mut Conn, seen: &mut Vec<Seen>, app_of: impl Fn(u32) -> Option<String>, news: &impl Fn(News)) -> io::Result<()> {
    for rule in [
        "type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',arg0namespace='org.mpris.MediaPlayer2'",
        "type='signal',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged',path='/org/mpris/MediaPlayer2'",
        "type='signal',interface='org.mpris.MediaPlayer2.Player',member='Seeked',path='/org/mpris/MediaPlayer2'",
    ] {
        c.send(BUS, BUS_PATH, BUS, "AddMatch", &[Arg::Str(rule)], false)?;
    }
    let mut asks: HashMap<u32, Ask> = HashMap::new();
    asks.insert(c.send(BUS, BUS_PATH, BUS, "ListNames", &[], true)?, Ask::Names);
    loop {
        let m = c.read()?;
        let mut look = None;
        if m.kind == SIGNAL {
            match m.member.as_str() {
                "NameOwnerChanged" if m.sender == BUS => {
                    let [Val::Str(name), _, Val::Str(owner)] = m.body.as_slice() else { continue };
                    if seen.iter().any(|s| s.name == *name) {
                        seen.retain(|s| s.name != *name);
                        news(News::Gone(name.clone()));
                    }
                    if name.starts_with(NAMES) && !owner.is_empty() {
                        asks.insert(c.pid_of(owner)?, Ask::Pid(name.clone(), owner.clone()));
                    }
                }
                // "Volume" and the like come here too; asking for all of it is one short
                // message, and right also with players that only say what changed, not how
                "PropertiesChanged" | "Seeked" => look = seen.iter().find(|s| s.owner == m.sender).map(|s| s.name.clone()),
                _ => {}
            }
        } else if let Some(ask) = asks.remove(&m.reply) {
            let ok = m.kind == RETURN;
            match ask {
                Ask::Names => {
                    let Some(Val::List(names)) = m.body.into_iter().next() else { continue };
                    for name in names {
                        if let Val::Str(name) = name {
                            if name.starts_with(NAMES) {
                                asks.insert(c.send(BUS, BUS_PATH, BUS, "GetNameOwner", &[Arg::Str(&name)], true)?, Ask::Owner(name));
                            }
                        }
                    }
                }
                Ask::Owner(name) => {
                    if let (true, Some(Val::Str(owner))) = (ok, m.body.into_iter().next()) {
                        asks.insert(c.pid_of(&owner)?, Ask::Pid(name, owner));
                    }
                }
                Ask::Pid(name, owner) => {
                    let (true, Some(Val::Int(pid))) = (ok, m.body.first()) else { continue };
                    // one app under two names is one player
                    if seen.iter().any(|s| s.name == name || s.owner == owner) {
                        continue;
                    }
                    if let Some(app) = app_of(*pid as u32) {
                        look = Some(name.clone());
                        seen.push(Seen { name, owner, app, asked: false, again: false });
                    }
                }
                Ask::State(name) => {
                    let Some(s) = seen.iter_mut().find(|s| s.name == name) else { continue };
                    s.asked = false;
                    if std::mem::take(&mut s.again) {
                        look = Some(name);
                    }
                    if let (true, Some(state)) = (ok, m.body.first()) {
                        news(News::Player(player(&s.name, &s.app, state, Instant::now())));
                    }
                }
            }
        }
        // never two questions at once to the same player: one that is paused by the shell
        // answers when it runs again, and once is enough
        if let Some(s) = look.and_then(|n| seen.iter_mut().find(|s| s.name == n)) {
            if s.asked {
                s.again = true;
            } else {
                s.asked = true;
                let id = c.send(&s.owner, PATH, PROPS, "GetAll", &[Arg::Str(PLAYER)], true)?;
                asks.insert(id, Ask::State(s.name.clone()));
            }
        }
    }
}

/// Passes an order on to a player
pub fn tell(bus: &str, p: &Player, order: Order) -> io::Result<()> {
    let mut c = Conn::open(bus, Some(Duration::from_secs(3)))?;
    let (member, args) = match order {
        Order::Play => ("Play", vec![]),
        Order::Pause => ("Pause", vec![]),
        Order::Next => ("Next", vec![]),
        Order::Previous => ("Previous", vec![]),
        // without a song's name the player takes it for one about another song: go there by
        // the distance instead
        Order::Seek(to) if p.track.is_empty() => ("Seek", vec![Arg::Int(to - p.position_at(Instant::now()))]),
        Order::Seek(to) => ("SetPosition", vec![Arg::Path(&p.track), Arg::Int(to)]),
    };
    let id = c.send(&p.name, PATH, PLAYER, member, &args, true)?;
    c.answer(id).map(|_| ())
}

/// How a player is right now, asked by itself
pub fn ask(bus: &str, p: &Player) -> io::Result<Player> {
    let mut c = Conn::open(bus, Some(Duration::from_secs(3)))?;
    let id = c.send(&p.name, PATH, PROPS, "GetAll", &[Arg::Str(PLAYER)], true)?;
    let body = c.answer(id)?;
    body.first().map(|state| player(&p.name, &p.app, state, Instant::now())).ok_or_else(|| odd("an empty answer"))
}

/// A player from all it has to say (the properties of org.mpris.MediaPlayer2.Player)
fn player(name: &str, app: &str, state: &Val, at: Instant) -> Player {
    let text = |v: Option<&Val>| match v {
        Some(Val::Str(s)) => s.trim().to_string(),
        // the artists come as a list
        Some(Val::List(l)) => l.iter().filter_map(|v| if let Val::Str(s) = v { Some(s.trim()) } else { None }).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", "),
        _ => String::new(),
    };
    let time = |v: Option<&Val>| match v {
        Some(Val::Int(n)) => (*n).max(0),
        // not what MPRIS asks for, and what some players send
        Some(Val::Num(n)) => n.max(0.0) as i64,
        _ => 0,
    };
    let on = |key: &str| matches!(state.get(key), Some(Val::Bool(true)));
    let none = Val::List(Vec::new());
    let song = state.get("Metadata").unwrap_or(&none);
    let status = text(state.get("PlaybackStatus"));
    Player {
        name: name.to_string(),
        app: app.to_string(),
        playing: status == "Playing",
        stopped: status == "Stopped",
        title: text(song.get("xesam:title")),
        artist: text(song.get("xesam:artist")),
        art: text(song.get("mpris:artUrl")),
        track: text(song.get("mpris:trackid")),
        length: time(song.get("mpris:length")),
        position: time(state.get("Position")),
        rate: match state.get("Rate") {
            Some(Val::Num(r)) if *r > 0.0 && *r < 100.0 => *r,
            _ => 1.0,
        },
        at,
        can_next: on("CanGoNext"),
        can_seek: on("CanSeek"),
    }
}

// ---------------------------------------------------------------- D-Bus

const RETURN: u8 = 2;
const ERROR: u8 = 3;
const SIGNAL: u8 = 4;
/// What a message carries past this is left unread (a cover as text, from some players)
const MOST: u64 = 1 << 20;

#[derive(Clone, Debug, PartialEq)]
enum Val {
    Bool(bool),
    Int(i64),
    Num(f64),
    Str(String),
    List(Vec<Val>),
    /// an entry of a dictionary, which is a list of them
    Entry(Box<(Val, Val)>),
}

impl Val {
    /// What a dictionary has under `key`
    fn get(&self, key: &str) -> Option<&Val> {
        let Val::List(l) = self else { return None };
        l.iter().find_map(|e| match e {
            Val::Entry(e) if matches!(&e.0, Val::Str(k) if k == key) => Some(&e.1),
            _ => None,
        })
    }
}

enum Arg<'a> {
    Str(&'a str),
    Path(&'a str),
    Int(i64),
}

struct Message {
    kind: u8,
    /// the message it answers
    reply: u32,
    member: String,
    sender: String,
    body: Vec<Val>,
}

struct Conn {
    s: UnixStream,
    serial: u32,
}

fn odd(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

impl Conn {
    /// A connection to the bus, as this process's user. `patience`: how long to wait for an
    /// answer (None: for ever)
    fn open(bus: &str, patience: Option<Duration>) -> io::Result<Conn> {
        let mut s = UnixStream::connect(bus)?;
        s.set_read_timeout(Some(Duration::from_secs(5)))?;
        s.set_write_timeout(Some(Duration::from_secs(5)))?;
        let uid = std::fs::metadata("/proc/self")?.uid().to_string();
        let hex: String = uid.bytes().map(|c| format!("{c:02x}")).collect();
        s.write_all(format!("\0AUTH EXTERNAL {hex}\r\n").as_bytes())?;
        let (mut line, mut c) = (Vec::new(), [0u8; 1]);
        while !line.ends_with(b"\r\n") && line.len() < 256 {
            s.read_exact(&mut c)?;
            line.push(c[0]);
        }
        if !line.starts_with(b"OK ") {
            return Err(odd("the bus does not let us in"));
        }
        s.write_all(b"BEGIN\r\n")?;
        let mut c = Conn { s, serial: 0 };
        let id = c.send(BUS, BUS_PATH, BUS, "Hello", &[], true)?;
        c.answer(id)?;
        c.s.set_read_timeout(patience)?;
        Ok(c)
    }

    /// Calls a method: the number its answer will have
    fn send(&mut self, dest: &str, path: &str, iface: &str, member: &str, args: &[Arg], answer: bool) -> io::Result<u32> {
        self.serial += 1;
        let (mut body, mut sig) = (Out::default(), String::new());
        for a in args {
            match a {
                Arg::Str(v) => {
                    sig.push('s');
                    body.text(v);
                }
                Arg::Path(v) => {
                    sig.push('o');
                    body.text(v);
                }
                Arg::Int(v) => {
                    sig.push('x');
                    body.pad(8);
                    body.0.extend_from_slice(&v.to_le_bytes());
                }
            }
        }
        // little endian, a call, start no program for it (and expect no answer), version 1
        let mut m = Out(vec![b'l', 1, if answer { 2 } else { 3 }, 1]);
        m.u32(body.0.len() as u32);
        m.u32(self.serial);
        m.u32(0); // how long the fields are, filled in below
        let fields = [(1u8, "o", path), (2, "s", iface), (3, "s", member), (6, "s", dest), (8, "g", sig.as_str())];
        for (code, kind, v) in fields {
            if v.is_empty() {
                continue;
            }
            m.pad(8);
            m.0.push(code);
            m.sig(kind);
            if kind == "g" { m.sig(v) } else { m.text(v) }
        }
        let n = (m.0.len() - 16) as u32;
        m.0[12..16].copy_from_slice(&n.to_le_bytes());
        m.pad(8);
        m.0.extend_from_slice(&body.0);
        self.s.write_all(&m.0)?;
        Ok(self.serial)
    }

    fn pid_of(&mut self, owner: &str) -> io::Result<u32> {
        self.send(BUS, BUS_PATH, BUS, "GetConnectionUnixProcessID", &[Arg::Str(owner)], true)
    }

    /// The answer to call `id`; what else comes meanwhile is let go
    fn answer(&mut self, id: u32) -> io::Result<Vec<Val>> {
        loop {
            let m = self.read()?;
            match m.kind {
                RETURN if m.reply == id => return Ok(m.body),
                ERROR if m.reply == id => return Err(odd("the player said no")),
                _ => {}
            }
        }
    }

    /// The next message, waited for
    fn read(&mut self) -> io::Result<Message> {
        let mut head = vec![0u8; 16];
        self.s.read_exact(&mut head)?;
        let num = |at: usize| u64::from(u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]));
        let (kind, size, fields) = (head[1], num(4), num(12));
        // every machine this runs on is little endian, and what goes before the body is short
        if head[0] != b'l' || fields > 1 << 16 {
            return Err(odd("lost the thread"));
        }
        let end = 16 + fields as usize;
        head.resize(end.next_multiple_of(8), 0);
        self.s.read_exact(&mut head[16..])?;
        let mut m = Message { kind, reply: 0, member: String::new(), sender: String::new(), body: Vec::new() };
        let mut sig = String::new();
        let mut r = In { b: &head[..end], o: 16 };
        while r.o < end {
            let Some(Val::List(f)) = r.value(b"(yv)", 0) else { break };
            match f.as_slice() {
                [Val::Int(3), Val::Str(v)] => m.member = v.clone(),
                [Val::Int(5), Val::Int(v)] => m.reply = *v as u32,
                [Val::Int(7), Val::Str(v)] => m.sender = v.clone(),
                [Val::Int(8), Val::Str(v)] => sig = v.clone(),
                _ => {}
            }
        }
        if size > MOST {
            io::copy(&mut (&self.s).take(size), &mut io::sink())?;
            return Ok(m);
        }
        let mut body = vec![0u8; size as usize];
        self.s.read_exact(&mut body)?;
        let mut r = In { b: &body, o: 0 };
        let mut left = sig.as_bytes();
        while let Some(n) = first(left) {
            let Some(v) = r.value(&left[..n], 0) else { break };
            m.body.push(v);
            left = &left[n..];
        }
        Ok(m)
    }
}

/// Values as they go into a message
#[derive(Default)]
struct Out(Vec<u8>);

impl Out {
    fn pad(&mut self, to: usize) {
        self.0.resize(self.0.len().next_multiple_of(to), 0);
    }
    fn u32(&mut self, v: u32) {
        self.pad(4);
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn text(&mut self, v: &str) {
        self.u32(v.len() as u32);
        self.0.extend_from_slice(v.as_bytes());
        self.0.push(0);
    }
    fn sig(&mut self, v: &str) {
        self.0.push(v.len() as u8);
        self.0.extend_from_slice(v.as_bytes());
        self.0.push(0);
    }
}

/// How much of a signature its first whole type is
fn first(sig: &[u8]) -> Option<usize> {
    match sig.first()? {
        b'a' => Some(1 + first(&sig[1..])?),
        b'(' | b'{' => {
            let mut open = 0;
            for (i, c) in sig.iter().enumerate() {
                match c {
                    b'(' | b'{' => open += 1,
                    b')' | b'}' => open -= 1,
                    _ => {}
                }
                if open == 0 {
                    return Some(i + 1);
                }
            }
            None
        }
        _ => Some(1),
    }
}

/// Reads values out of a part of a message that starts on an 8-byte boundary
struct In<'a> {
    b: &'a [u8],
    o: usize,
}

impl In<'_> {
    /// A number of N bytes, which sits at a multiple of N
    fn num<const N: usize>(&mut self) -> Option<[u8; N]> {
        let at = self.o.next_multiple_of(N);
        let v = self.b.get(at..at + N)?.try_into().ok()?;
        self.o = at + N;
        Some(v)
    }

    fn text(&mut self, n: usize) -> Option<String> {
        let end = self.o.checked_add(n)?;
        let v = String::from_utf8_lossy(self.b.get(self.o..end)?).into_owned();
        self.o = end + 1;
        Some(v)
    }

    /// One value of the type `sig`, `deep` levels inside another
    fn value(&mut self, sig: &[u8], deep: u32) -> Option<Val> {
        if deep > 32 {
            return None;
        }
        Some(match sig.first()? {
            b'y' => Val::Int(self.num::<1>()?[0].into()),
            b'b' => Val::Bool(u32::from_le_bytes(self.num()?) != 0),
            b'n' => Val::Int(i16::from_le_bytes(self.num()?).into()),
            b'q' => Val::Int(u16::from_le_bytes(self.num()?).into()),
            b'i' => Val::Int(i32::from_le_bytes(self.num()?).into()),
            b'u' | b'h' => Val::Int(u32::from_le_bytes(self.num()?).into()),
            b'x' => Val::Int(i64::from_le_bytes(self.num()?)),
            b't' => Val::Int(u64::from_le_bytes(self.num()?).try_into().unwrap_or(i64::MAX)),
            b'd' => Val::Num(f64::from_le_bytes(self.num()?)),
            b's' | b'o' => {
                let n = u32::from_le_bytes(self.num()?);
                Val::Str(self.text(n as usize)?)
            }
            b'g' => {
                let n = self.num::<1>()?[0];
                Val::Str(self.text(n.into())?)
            }
            b'v' => {
                let n = self.num::<1>()?[0];
                let sig = self.text(n.into())?;
                self.value(sig.as_bytes(), deep + 1)?
            }
            b'a' => {
                let n = u32::from_le_bytes(self.num()?) as usize;
                let item = &sig[1..];
                self.o = self.o.next_multiple_of(match item.first()? {
                    b'(' | b'{' | b'x' | b't' | b'd' => 8,
                    b'y' | b'g' | b'v' => 1,
                    b'n' | b'q' => 2,
                    _ => 4,
                });
                let end = self.o.checked_add(n).filter(|e| *e <= self.b.len())?;
                let mut l = Vec::new();
                if item[0] == b'y' {
                    // a picture or the like, nothing here asks for it
                    self.o = end;
                }
                while self.o < end {
                    let was = self.o;
                    l.push(self.value(item, deep + 1)?);
                    if self.o == was {
                        return None;
                    }
                }
                Val::List(l)
            }
            b'(' => {
                self.o = self.o.next_multiple_of(8);
                let (mut l, mut left) = (Vec::new(), &sig[1..]);
                while left.first()? != &b')' {
                    let n = first(left)?;
                    l.push(self.value(&left[..n], deep + 1)?);
                    left = &left[n..];
                }
                Val::List(l)
            }
            b'{' => {
                self.o = self.o.next_multiple_of(8);
                let n = first(&sig[1..])?;
                let key = self.value(&sig[1..1 + n], deep + 1)?;
                Val::Entry(Box::new((key, self.value(&sig[1 + n..], deep + 1)?)))
            }
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The answer of a player as another library writes it (GLib's Gio.DBusMessage)
    const ANSWER: &[u8] =
        b"l\x02\0\x01\x82\x01\0\0\x16\0\0\08\0\0\0\x07\x01s\0\x05\0\0\0:1.15\0\0\0\x06\x01s\0\x05\0\0\0:1.20\0\0\0\x08\x01g\0\x05\
          a{sv}\0\0\0\0\0\0\x05\x01u\0\x05\0\0\0z\x01\0\0\0\0\0\0\x0e\0\0\0PlaybackStatus\0\x01s\0\0\0\x07\0\0\0Playing\0\0\0\0\
          \0\x04\0\0\0Rate\0\x01d\0\0\0\0\0\0\0\0\0\0\0\xf0?\x09\0\0\0CanGoNext\0\x01b\0\0\0\0\x01\0\0\0\x07\0\0\0CanSeek\0\x01\
          b\0\0\0\0\0\0\0\0\0\0\x08\0\0\0Position\0\x01x\0:\xec\xee\x01\0\0\0\0\x08\0\0\0Metadata\0\x05a{sv}\0\xda\0\0\0\x0d\0\
          \0\0mpris:trackid\0\x01o\0\0\0\0\x02\0\0\0/7\0\0\x0c\0\0\0mpris:length\0\x01x\0\0\0\0\0\x80\xbfv\x08\0\0\0\0\x0b\0\0\
          \0xesam:title\0\x01s\0\0\x04\0\0\0STAY\0\0\0\0\x0c\0\0\0xesam:artist\0\x02as\0\0\0\0&\0\0\0\x0d\0\0\0The Kid LAROI\0\
          \0\0\x0d\0\0\0Justin Bieber\0\0\0\0\0\0\0\x0c\0\0\0mpris:artUrl\0\x01s\0\x19\0\0\0https://example.org/a.jpg\0";

    #[test]
    fn a_player_is_read_as_it_said_it_is() {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let mut c = Conn { s: ours, serial: 0 };
        theirs.write_all(ANSWER).unwrap();
        let m = c.read().unwrap();
        assert_eq!((m.kind, m.reply, m.sender.as_str()), (RETURN, 5, ":1.15"));
        let at = Instant::now();
        let want = Player {
            name: "org.mpris.MediaPlayer2.x".into(),
            app: "linux.x".into(),
            playing: true,
            stopped: false,
            title: "STAY".into(),
            artist: "The Kid LAROI, Justin Bieber".into(),
            art: "https://example.org/a.jpg".into(),
            track: "/7".into(),
            length: 142_000_000,
            position: 32_435_258,
            rate: 1.0,
            at,
            can_next: true,
            can_seek: false,
        };
        assert_eq!(player("org.mpris.MediaPlayer2.x", "linux.x", &m.body[0], at), want);
    }

    #[test]
    fn half_a_message_is_no_message() {
        // cut anywhere, or with any one byte wrong, it is an error or something harmless:
        // never a panic, never more memory than it is long
        for n in 0..ANSWER.len() {
            let (ours, mut theirs) = UnixStream::pair().unwrap();
            theirs.write_all(&ANSWER[..n]).unwrap();
            drop(theirs);
            assert!(Conn { s: ours, serial: 0 }.read().is_err());
            for wrong in [0x00, 0x7f, 0xff] {
                let (ours, mut theirs) = UnixStream::pair().unwrap();
                let mut m = ANSWER.to_vec();
                m[n] = wrong;
                theirs.write_all(&m).unwrap();
                drop(theirs);
                if let Some(state) = (Conn { s: ours, serial: 0 }).read().ok().and_then(|m| m.body.into_iter().next()) {
                    player("x", "x", &state, Instant::now());
                }
            }
        }
    }

    #[test]
    fn a_call_arrives_as_it_was_meant() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let id = Conn { s: ours, serial: 6 }.send("org.x", PATH, PLAYER, "SetPosition", &[Arg::Path("/7"), Arg::Int(-5)], true).unwrap();
        let m = Conn { s: theirs, serial: 0 }.read().unwrap();
        assert_eq!((id, m.member.as_str()), (7, "SetPosition"));
        assert_eq!(m.body, [Val::Str("/7".into()), Val::Int(-5)]);
    }
}
