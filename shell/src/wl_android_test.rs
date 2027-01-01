//! Android's windows in the compositor, with a stand-in for Waydroid: a client
//! that speaks just enough Wayland and makes, draws and closes its windows in
//! the order Waydroid does (hwcomposer, multi-window mode)
use super::*;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{channel, Receiver};

type Colour = [u8; 4];
const RED: Colour = [255, 0, 0, 255];
const GREEN: Colour = [0, 255, 0, 255];
const BLUE: Colour = [0, 0, 255, 255];
const CLEAR: Colour = [0; 4];
/// Side of every picture, in pixels (the clear one is a single pixel)
const SIDE: u32 = 8;

/// A Wayland string: its length with the final zero, padded to whole words
fn text(s: &str) -> Vec<u32> {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    let len = b.len() as u32;
    b.resize(b.len().div_ceil(4) * 4, 0);
    std::iter::once(len).chain(b.chunks(4).map(|c| u32::from_ne_bytes(c.try_into().unwrap()))).collect()
}

/// One window of Android: a clear surface as big as the screen, and what the
/// app draws in layers over it
struct AndroidWindow {
    surface: u32,
    xdg: u32,
    top: u32,
    layers: [u32; 2],
}

struct Waydroid {
    socket: UnixStream,
    last_id: u32,
    out: Vec<u32>,
    input: Vec<u8>,
    /// everything received: object, event, arguments
    events: Vec<(u32, u32, Vec<u32>)>,
    compositor: u32,
    subcompositor: u32,
    wm: u32,
    keyboard: u32,
    touch: u32,
    pictures: Vec<(Colour, u32)>,
}

impl Waydroid {
    fn connect(name: &str) -> Self {
        let dir = std::env::var_os("XDG_RUNTIME_DIR").unwrap();
        let socket = UnixStream::connect(std::path::Path::new(&dir).join(name)).unwrap();
        socket.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        let mut w = Waydroid {
            socket,
            last_id: 1,
            out: Vec::new(),
            input: Vec::new(),
            events: Vec::new(),
            compositor: 0,
            subcompositor: 0,
            wm: 0,
            keyboard: 0,
            touch: 0,
            pictures: Vec::new(),
        };
        let registry = w.id();
        w.ask(1, 1, &[registry]);
        w.round_trip();
        w.compositor = w.bind(registry, "wl_compositor", 4);
        w.subcompositor = w.bind(registry, "wl_subcompositor", 1);
        w.wm = w.bind(registry, "xdg_wm_base", 1);
        let seat = w.bind(registry, "wl_seat", 5);
        w.keyboard = w.id();
        w.ask(seat, 1, &[w.keyboard]);
        w.touch = w.id();
        w.ask(seat, 2, &[w.touch]);
        let shm = w.bind(registry, "wl_shm", 1);
        w.send(None);
        // the pictures, one after the other in one file (ARGB8888: B G R A)
        let colours = [CLEAR, RED, GREEN, BLUE];
        let one = SIDE * SIDE * 4;
        let file = unsafe { OwnedFd::from_raw_fd(libc::memfd_create(c"pictures".as_ptr(), 0)) };
        let bytes: Vec<u8> = colours.iter().flat_map(|c| [c[2], c[1], c[0], c[3]].repeat((SIDE * SIDE) as usize)).collect();
        std::io::Write::write_all(&mut std::fs::File::from(file.try_clone().unwrap()), &bytes).unwrap();
        let pool = w.id();
        w.ask(shm, 0, &[pool, bytes.len() as u32]);
        w.send(Some(&file));
        for (n, c) in colours.iter().enumerate() {
            let b = w.id();
            let side = if *c == CLEAR { 1 } else { SIDE };
            w.ask(pool, 0, &[b, n as u32 * one, side, side, side * 4, 0]);
            w.pictures.push((*c, b));
        }
        w.round_trip();
        w
    }

    fn id(&mut self) -> u32 {
        self.last_id += 1;
        self.last_id
    }

    fn ask(&mut self, object: u32, request: u32, args: &[u32]) {
        self.out.extend([object, ((args.len() as u32 + 2) * 4) << 16 | request]);
        self.out.extend(args);
    }

    fn bind(&mut self, registry: u32, interface: &str, version: u32) -> u32 {
        let words = text(interface);
        let name = self.events.iter().find(|(o, e, a)| *o == registry && *e == 0 && a[1..].starts_with(&words)).map(|(_, _, a)| a[0]);
        let id = self.id();
        let mut args = vec![name.unwrap_or_else(|| panic!("no {interface}"))];
        args.extend(words);
        args.extend([version, id]);
        self.ask(registry, 0, &args);
        id
    }

    /// All that was asked, in one go; a file goes along with it
    fn send(&mut self, file: Option<&OwnedFd>) {
        let bytes: Vec<u8> = self.out.drain(..).flat_map(|w| w.to_ne_bytes()).collect();
        let mut iov = libc::iovec { iov_base: bytes.as_ptr() as *mut _, iov_len: bytes.len() };
        let mut control = [0u64; 8];
        let sent = unsafe {
            let mut m: libc::msghdr = std::mem::zeroed();
            m.msg_iov = &mut iov;
            m.msg_iovlen = 1;
            if let Some(f) = file {
                m.msg_control = control.as_mut_ptr() as *mut _;
                m.msg_controllen = libc::CMSG_SPACE(4) as _;
                let c = libc::CMSG_FIRSTHDR(&m);
                (*c).cmsg_level = libc::SOL_SOCKET;
                (*c).cmsg_type = libc::SCM_RIGHTS;
                (*c).cmsg_len = libc::CMSG_LEN(4) as _;
                (libc::CMSG_DATA(c) as *mut i32).write_unaligned(f.as_raw_fd());
            }
            libc::sendmsg(self.socket.as_raw_fd(), &m, 0)
        };
        assert_eq!(sent, bytes.len() as isize);
    }

    /// Wait until the compositor has done all that was asked
    fn round_trip(&mut self) {
        let done = self.id();
        self.ask(1, 0, &[done]);
        self.send(None);
        let start = Instant::now();
        while !self.events.iter().any(|(o, _, _)| *o == done) {
            assert!(start.elapsed() < Duration::from_secs(10), "no answer from the compositor");
            let mut b = [0u8; 4096];
            if let Ok(n) = self.socket.read(&mut b) {
                assert!(n > 0, "the compositor closed the connection");
                self.input.extend(&b[..n]);
            }
            while self.input.len() >= 8 {
                let word = |i: usize| u32::from_ne_bytes(self.input[i * 4..i * 4 + 4].try_into().unwrap());
                let (object, size) = (word(0), (word(1) >> 16) as usize);
                if self.input.len() < size {
                    break;
                }
                let event = (object, word(1) & 0xffff, (2..size / 4).map(word).collect::<Vec<u32>>());
                assert!(!(object == 1 && event.1 == 0), "protocol error: {:?}", event.2);
                self.events.push(event);
                self.input.drain(..size);
            }
        }
    }

    /// A new window, as Waydroid makes it: its name comes after the window
    fn window(&mut self, app: &str) -> AndroidWindow {
        let [surface, xdg, top] = [self.id(), self.id(), self.id()];
        self.ask(self.compositor, 0, &[surface]);
        self.ask(self.wm, 2, &[xdg, surface]);
        self.ask(xdg, 1, &[top]);
        self.ask(top, 3, &text(&format!("waydroid.{app}")));
        self.ask(surface, 6, &[]);
        self.round_trip();
        let serial = self.events.iter().rfind(|(o, e, _)| *o == xdg && *e == 0).expect("no configure").2[0];
        self.ask(xdg, 4, &[serial]);
        self.draw(surface, CLEAR);
        let mut layers = [0; 2];
        for l in &mut layers {
            let [surface_l, sub] = [self.id(), self.id()];
            self.ask(self.compositor, 0, &[surface_l]);
            self.ask(self.subcompositor, 1, &[sub, surface_l, surface]);
            *l = surface_l;
        }
        AndroidWindow { surface, xdg, top, layers }
    }

    fn draw(&mut self, surface: u32, colour: Colour) {
        let picture = self.pictures.iter().find(|(c, _)| *c == colour).unwrap().1;
        self.ask(surface, 1, &[picture, 0, 0]);
        self.ask(surface, 2, &[0, 0, SIDE, SIDE]);
        self.ask(surface, 6, &[]);
    }

    /// One frame of Android: the layers of all windows from the bottom one
    /// up, then the layers that are not there any more, then the windows
    /// themselves, sorted by a name that says nothing about their place (here
    /// always the wrong way round)
    fn frame(&mut self, windows: &[(&AndroidWindow, Colour)]) {
        for (w, colour) in windows {
            self.draw(w.layers[0], *colour);
        }
        for (w, _) in windows.iter().rev() {
            self.ask(w.layers[1], 1, &[0, 0, 0]);
            self.ask(w.layers[1], 6, &[]);
        }
        for (w, _) in windows.iter().rev() {
            self.ask(w.surface, 6, &[]);
        }
        self.round_trip();
    }

    fn close(&mut self, w: AndroidWindow) {
        self.ask(w.top, 0, &[]);
        self.ask(w.xdg, 0, &[]);
        for s in w.layers.into_iter().chain([w.surface]) {
            self.ask(s, 0, &[]);
        }
        self.round_trip();
    }

    /// The window the keys go to: Waydroid brings its app to the front
    fn focus(&mut self) -> Option<u32> {
        self.round_trip();
        let last = self.events.iter().rfind(|(o, e, _)| *o == self.keyboard && (*e == 1 || *e == 2))?;
        (last.1 == 1).then(|| last.2[1])
    }

    fn touched(&mut self) -> Option<u32> {
        self.round_trip();
        self.events.iter().rfind(|(o, e, _)| *o == self.touch && *e == 0).map(|(_, _, a)| a[2])
    }
}

/// The shell's side: it draws every frame at once
struct Screen {
    wl: Handle,
    from: Receiver<ToUi>,
    opened: Vec<(u32, String)>,
    closed: Vec<u32>,
    /// the last frame: its window and the colour on top in the corner
    seen: Option<(u32, Colour)>,
}

impl Screen {
    fn new(gpu: bool) -> Self {
        if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
            std::env::set_var("XDG_RUNTIME_DIR", std::env::temp_dir());
        }
        let (tx, from) = channel();
        let wl = start(move |ev| {
            let _ = tx.send(ev);
        })
        .expect("no compositor");
        wl.tx.send(ToWl::Gpu(gpu)).unwrap();
        Screen { wl, from, opened: Vec::new(), closed: Vec::new(), seen: None }
    }

    /// Follow the compositor until it has been quiet for `quiet`
    fn settle(&mut self, quiet: Duration) {
        while let Ok(ev) = self.from.recv_timeout(quiet) {
            self.seen = Some(match ev {
                ToUi::Opened { id, app_id, .. } => {
                    self.opened.push((id, app_id));
                    continue;
                }
                ToUi::Closed { id } => {
                    self.closed.push(id);
                    continue;
                }
                ToUi::Frame { id, buf } => {
                    let p = buf.as_slice()[(4 * buf.width() + 4) as usize];
                    (id, [p.r, p.g, p.b, p.a])
                }
                ToUi::Scene { id, layers } => {
                    let mut top = CLEAR;
                    for l in &layers {
                        let LayerContent::Shm { pixels, bgra, .. } = &l.content else { panic!("not in memory") };
                        let p = pixels.lock().unwrap();
                        top = if *bgra { [p[2], p[1], p[0], p[3]] } else { [p[0], p[1], p[2], p[3]] };
                        assert_ne!(top, CLEAR, "a layer with nothing to see");
                    }
                    (id, top)
                }
                _ => continue,
            });
            let _ = self.wl.tx.send(ToWl::Presented);
        }
    }

    fn sees(&mut self) -> Option<(u32, Colour)> {
        self.settle(Duration::from_millis(250));
        self.seen
    }

    /// The number of the last window opened under this name
    fn window(&mut self, app: &str) -> u32 {
        self.settle(Duration::from_millis(250));
        let name = format!("waydroid.{app}");
        self.opened.iter().rfind(|(_, a)| *a == name).unwrap_or_else(|| panic!("{app} never opened")).0
    }

    fn show(&mut self, id: Option<u32>) {
        self.wl.tx.send(ToWl::Show(id)).unwrap();
    }

    fn tap(&mut self, id: u32) {
        for kind in [0, 2] {
            self.wl.tx.send(ToWl::Touch { id, kind, slot: 0, x: 2.0, y: 2.0, time: now_ms() }).unwrap();
            self.wl.tx.send(ToWl::TouchFrame).unwrap();
        }
        self.settle(Duration::from_millis(100));
    }
}

/// An app asks to install another one, as Aurora Store does
fn install_from_a_store(gpu: bool) {
    let mut screen = Screen::new(gpu);
    let mut android = Waydroid::connect(&screen.wl.socket);
    let store = android.window("com.aurora.store");
    let first = screen.window("com.aurora.store");
    screen.show(Some(first));
    android.frame(&[(&store, RED)]);
    assert_eq!(screen.sees(), Some((first, RED)));
    assert_eq!(android.focus(), Some(store.surface));

    // Android's question, in a window of its own: seen and touched
    let question = android.window("com.android.packageinstaller");
    android.frame(&[(&store, RED), (&question, BLUE)]);
    assert_eq!(screen.sees(), Some((first, BLUE)));
    screen.tap(first);
    assert_eq!(android.touched(), Some(question.surface));
    assert_eq!(android.focus(), Some(question.surface));

    // it opens a page that covers the store: the store's window goes, the
    // app on screen is still the store
    android.close(store);
    android.frame(&[(&question, GREEN)]);
    assert_eq!(screen.sees(), Some((first, GREEN)));
    assert_eq!(screen.closed, Vec::<u32>::new());

    // back to the question: the store has a new window, under it. It must
    // not get the focus, or it jumps over the question
    let store = android.window("com.aurora.store");
    android.frame(&[(&store, RED), (&question, BLUE)]);
    let second = screen.window("com.aurora.store");
    assert_ne!(first, second);
    screen.show(Some(second));
    assert_eq!(screen.sees(), Some((second, BLUE)));
    assert_eq!(screen.closed, vec![first]);
    assert_eq!(android.focus(), Some(question.surface));
    screen.tap(second);
    assert_eq!(android.touched(), Some(question.surface));

    // answered: the store again
    android.close(question);
    android.frame(&[(&store, RED)]);
    assert_eq!(screen.sees(), Some((second, RED)));
    assert_eq!(android.focus(), Some(store.surface));

    // a text field: Android's keyboard comes in one more window
    let keyboard = android.window("InputMethod");
    android.frame(&[(&store, RED), (&keyboard, GREEN)]);
    assert_eq!(screen.sees(), Some((second, GREEN)));
    screen.tap(second);
    assert_eq!(android.touched(), Some(keyboard.surface));
    android.close(keyboard);
    android.frame(&[(&store, RED)]);
    assert_eq!(screen.sees(), Some((second, RED)));

    // home and back
    screen.show(None);
    screen.settle(Duration::from_millis(100));
    screen.seen = None;
    screen.show(Some(second));
    assert_eq!(screen.sees(), Some((second, RED)));

    // the store closes, and Android has nothing else to show
    screen.closed.clear();
    let start = Instant::now();
    android.close(store);
    screen.settle(ANDROID_CHANGE * 2);
    assert_eq!(screen.closed, vec![second]);
    assert!(start.elapsed() > ANDROID_CHANGE);
}

/// Both ways of drawing, one after the other: which one is on is a global
#[test]
fn android_is_one_screen() {
    install_from_a_store(false);
    install_from_a_store(true);
}
