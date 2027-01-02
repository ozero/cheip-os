use crate::amr::{
    build_dtmf_payload, build_rtp, dtmf_event_code, pack_amr, parse_rtp, unpack_amr, JitterBuf,
    MicMeter, ModeTracker, NO_DATA_FRAME,
};
use crate::crypto::random_u32;
use crate::log_info;
use crate::sip::{Codec, MediaTarget};
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::net::{SocketAddrV6, UdpSocket};
use std::os::raw::{c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const SND_PCM_STREAM_PLAYBACK: c_int = 0;
const SND_PCM_STREAM_CAPTURE: c_int = 1;
const SND_PCM_FORMAT_S16_LE: c_int = 2;
const SND_PCM_ACCESS_RW_INTERLEAVED: c_int = 3;

const PLAYBACK_DEV: &str = "cheipsystem";
const CAPTURE_DEV: &str = "plughw:L735,1";

// --- Dynamic library loading (dlopen) ---------------------------------------

struct DynLib {
    handle: *mut c_void,
}

unsafe impl Send for DynLib {}

impl DynLib {
    fn open(name: &str) -> Result<Self, String> {
        let cname = CString::new(name).map_err(|_| "bad lib name")?;
        let h = unsafe { libc::dlopen(cname.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if h.is_null() {
            let err = unsafe {
                let p = libc::dlerror();
                if p.is_null() { "unknown dlopen error".to_string() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
            };
            return Err(format!("dlopen {name}: {err}"));
        }
        Ok(Self { handle: h })
    }

    unsafe fn sym<T: Copy>(&self, name: &str) -> Result<T, String> {
        let cname = CString::new(name).map_err(|_| "bad sym name")?;
        let ptr = libc::dlsym(self.handle, cname.as_ptr());
        if ptr.is_null() {
            return Err(format!("dlsym {name} not found"));
        }
        Ok(std::mem::transmute_copy(&ptr))
    }
}

impl Drop for DynLib {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                libc::dlclose(self.handle);
            }
        }
    }
}

/// What a call opens, loaded once as the daemon starts and never let go:
/// with mlockall in force their pages stay in RAM, so answering never waits
/// for the SD card. Opened only at the call, the codecs were read from the
/// card while it was writing and the voice started 7 s late (636, 19 Dec
/// 2026: a 54 KB library took 1.4-8.3 s to read during a sync, 0.003 s idle)
pub const CALL_LIBS: &[&str] = &["libasound.so.2", "libopencore-amrnb.so.0", "libopencore-amrwb.so.0", "libvo-amrwbenc.so.0"];

/// Loads the libraries for the life of the program; the names it could not load
pub fn keep_loaded(names: &[&str]) -> Vec<String> {
    names
        .iter()
        .filter(|n| match DynLib::open(n) {
            Ok(lib) => {
                std::mem::forget(lib);
                false
            }
            Err(_) => true,
        })
        .map(|n| n.to_string())
        .collect()
}

// --- ALSA PCM via libasound.so.2 --------------------------------------------

type FnPcmOpen = unsafe extern "C" fn(*mut *mut c_void, *const c_char, c_int, c_int) -> c_int;
type FnPcmSetParams = unsafe extern "C" fn(*mut c_void, c_int, c_int, c_uint, c_uint, c_int, c_uint) -> c_int;
type FnPcmStart = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnPcmWritei = unsafe extern "C" fn(*mut c_void, *const c_void, c_ulong) -> c_long;
type FnPcmReadi = unsafe extern "C" fn(*mut c_void, *mut c_void, c_ulong) -> c_long;
type FnPcmRecover = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int;
type FnPcmDrop = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnPcmClose = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnStrerror = unsafe extern "C" fn(c_int) -> *const c_char;

struct AlsaPcm {
    _lib: DynLib,
    handle: *mut c_void,
    fn_start: FnPcmStart,
    fn_writei: FnPcmWritei,
    fn_readi: FnPcmReadi,
    fn_recover: FnPcmRecover,
    fn_drop: FnPcmDrop,
    fn_close: FnPcmClose,
    fn_strerror: FnStrerror,
    pub gaps: u64,
}

unsafe impl Send for AlsaPcm {}

impl AlsaPcm {
    fn open(dev: &str, rate: u32, latency_us: u32, capture: bool) -> Result<Self, String> {
        let lib = DynLib::open("libasound.so.2")?;
        let fn_open: FnPcmOpen = unsafe { lib.sym("snd_pcm_open")? };
        let fn_set_params: FnPcmSetParams = unsafe { lib.sym("snd_pcm_set_params")? };
        let fn_start: FnPcmStart = unsafe { lib.sym("snd_pcm_start")? };
        let fn_writei: FnPcmWritei = unsafe { lib.sym("snd_pcm_writei")? };
        let fn_readi: FnPcmReadi = unsafe { lib.sym("snd_pcm_readi")? };
        let fn_recover: FnPcmRecover = unsafe { lib.sym("snd_pcm_recover")? };
        let fn_drop: FnPcmDrop = unsafe { lib.sym("snd_pcm_drop")? };
        let fn_close: FnPcmClose = unsafe { lib.sym("snd_pcm_close")? };
        let fn_strerror: FnStrerror = unsafe { lib.sym("snd_strerror")? };

        let cdev = CString::new(dev).map_err(|_| "bad alsa dev")?;
        let stream = if capture { SND_PCM_STREAM_CAPTURE } else { SND_PCM_STREAM_PLAYBACK };

        // Retry briefly in case the shell's ringtone is just finishing closing ALSA
        let mut handle: *mut c_void = std::ptr::null_mut();
        let mut last_err = 0;
        for attempt in 0..8 {
            last_err = unsafe { fn_open(&mut handle, cdev.as_ptr(), stream, 0) };
            if last_err == 0 {
                break;
            }
            if attempt < 7 {
                thread::sleep(Duration::from_millis(60));
            }
        }
        if last_err != 0 {
            return Err(format!("ALSA open {dev}: {}", alsa_err(fn_strerror, last_err)));
        }
        let e = unsafe {
            fn_set_params(
                handle,
                SND_PCM_FORMAT_S16_LE,
                SND_PCM_ACCESS_RW_INTERLEAVED,
                1,
                rate,
                1,
                latency_us,
            )
        };
        if e != 0 {
            unsafe {
                fn_close(handle);
            }
            return Err(format!("ALSA set_params {dev}: {}", alsa_err(fn_strerror, e)));
        }
        if capture {
            unsafe {
                fn_start(handle);
            }
        }
        Ok(Self {
            _lib: lib,
            handle,
            fn_start,
            fn_writei,
            fn_readi,
            fn_recover,
            fn_drop,
            fn_close,
            fn_strerror,
            gaps: 0,
        })
    }

    fn write_all(&mut self, pcm: &[i16]) -> Result<(), String> {
        let mut done = 0;
        while done < pcm.len() {
            let ptr = unsafe { pcm.as_ptr().add(done).cast::<c_void>() };
            let k = unsafe { (self.fn_writei)(self.handle, ptr, (pcm.len() - done) as c_ulong) };
            if k < 0 {
                self.gaps += 1;
                let rec = unsafe { (self.fn_recover)(self.handle, k as c_int, 1) };
                if rec < 0 {
                    return Err(format!("ALSA write stopped: {}", alsa_err(self.fn_strerror, k as c_int)));
                }
                continue;
            }
            done += k as usize;
        }
        Ok(())
    }

    fn read_exact(&mut self, buf: &mut [i16]) -> Result<(), String> {
        let mut done = 0;
        while done < buf.len() {
            let ptr = unsafe { buf.as_mut_ptr().add(done).cast::<c_void>() };
            let k = unsafe { (self.fn_readi)(self.handle, ptr, (buf.len() - done) as c_ulong) };
            if k < 0 {
                self.gaps += 1;
                let rec = unsafe { (self.fn_recover)(self.handle, k as c_int, 1) };
                if rec < 0 || self.gaps > 100 {
                    return Err(format!("ALSA read stopped: {}", alsa_err(self.fn_strerror, k as c_int)));
                }
                unsafe {
                    (self.fn_start)(self.handle);
                }
                continue;
            }
            done += k as usize;
        }
        Ok(())
    }
}

impl Drop for AlsaPcm {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                (self.fn_drop)(self.handle);
                (self.fn_close)(self.handle);
            }
            self.handle = std::ptr::null_mut();
        }
    }
}

fn alsa_err(fn_strerror: FnStrerror, code: c_int) -> String {
    unsafe {
        let p = fn_strerror(code);
        if p.is_null() {
            format!("err {code}")
        } else {
            CStr::from_ptr(p).to_string_lossy().into_owned()
        }
    }
}

// --- AMR-NB / AMR-WB codecs via dlopen --------------------------------------

type FnDecInit = unsafe extern "C" fn() -> *mut c_void;
type FnDecRun = unsafe extern "C" fn(*mut c_void, *const u8, *mut i16, c_int);
type FnDecExit = unsafe extern "C" fn(*mut c_void);

struct AmrDecoder {
    _lib: DynLib,
    state: *mut c_void,
    fn_run: FnDecRun,
    fn_exit: FnDecExit,
    samples: usize,
}

unsafe impl Send for AmrDecoder {}

impl AmrDecoder {
    fn new(codec: Codec) -> Result<Self, String> {
        let (lib_name, s_init, s_run, s_exit) = match codec {
            Codec::AmrNb => (
                "libopencore-amrnb.so.0",
                "Decoder_Interface_init",
                "Decoder_Interface_Decode",
                "Decoder_Interface_exit",
            ),
            Codec::AmrWb => ("libopencore-amrwb.so.0", "D_IF_init", "D_IF_decode", "D_IF_exit"),
        };
        let lib = DynLib::open(lib_name)?;
        let fn_init: FnDecInit = unsafe { lib.sym(s_init)? };
        let fn_run: FnDecRun = unsafe { lib.sym(s_run)? };
        let fn_exit: FnDecExit = unsafe { lib.sym(s_exit)? };
        let state = unsafe { fn_init() };
        if state.is_null() {
            return Err(format!("{lib_name}: decoder init returned null"));
        }
        Ok(Self { _lib: lib, state, fn_run, fn_exit, samples: codec.frame_samples() })
    }

    fn decode(&mut self, frame: &[u8]) -> Vec<i16> {
        let mut padded = Vec::with_capacity(frame.len() + 64);
        padded.extend_from_slice(frame);
        padded.resize(frame.len() + 64, 0);
        let mut pcm = vec![0i16; self.samples];
        unsafe {
            (self.fn_run)(self.state, padded.as_ptr(), pcm.as_mut_ptr(), 0);
        }
        pcm
    }
}

impl Drop for AmrDecoder {
    fn drop(&mut self) {
        if !self.state.is_null() {
            unsafe {
                (self.fn_exit)(self.state);
            }
            self.state = std::ptr::null_mut();
        }
    }
}

type FnEncInitNb = unsafe extern "C" fn(c_int) -> *mut c_void;
type FnEncInitWb = unsafe extern "C" fn() -> *mut c_void;
type FnEncRun = unsafe extern "C" fn(*mut c_void, c_int, *const i16, *mut u8, c_int) -> c_int;
type FnEncExit = unsafe extern "C" fn(*mut c_void);

struct AmrEncoder {
    _lib: DynLib,
    state: *mut c_void,
    fn_run: FnEncRun,
    fn_exit: FnEncExit,
}

unsafe impl Send for AmrEncoder {}

impl AmrEncoder {
    fn new(codec: Codec) -> Result<Self, String> {
        match codec {
            Codec::AmrNb => {
                let lib = DynLib::open("libopencore-amrnb.so.0")?;
                let fn_init: FnEncInitNb = unsafe { lib.sym("Encoder_Interface_init")? };
                let fn_run: FnEncRun = unsafe { lib.sym("Encoder_Interface_Encode")? };
                let fn_exit: FnEncExit = unsafe { lib.sym("Encoder_Interface_exit")? };
                let state = unsafe { fn_init(0) };
                if state.is_null() {
                    return Err("AMR-NB encoder init failed".into());
                }
                Ok(Self { _lib: lib, state, fn_run, fn_exit })
            }
            Codec::AmrWb => {
                let lib = DynLib::open("libvo-amrwbenc.so.0")?;
                let fn_init: FnEncInitWb = unsafe { lib.sym("E_IF_init")? };
                let fn_run: FnEncRun = unsafe { lib.sym("E_IF_encode")? };
                let fn_exit: FnEncExit = unsafe { lib.sym("E_IF_exit")? };
                let state = unsafe { fn_init() };
                if state.is_null() {
                    return Err("AMR-WB encoder init failed".into());
                }
                Ok(Self { _lib: lib, state, fn_run, fn_exit })
            }
        }
    }

    fn encode(&mut self, mode: u8, pcm: &[i16]) -> Vec<u8> {
        let mut out = [0u8; 80];
        let n = unsafe { (self.fn_run)(self.state, mode as c_int, pcm.as_ptr(), out.as_mut_ptr(), 0) };
        if n > 0 { out[..n as usize].to_vec() } else { Vec::new() }
    }
}

impl Drop for AmrEncoder {
    fn drop(&mut self) {
        if !self.state.is_null() {
            unsafe {
                (self.fn_exit)(self.state);
            }
            self.state = std::ptr::null_mut();
        }
    }
}

// --- Earpiece / Loudspeaker mixer route (Lumia 636 / WCD9306) ----------------

const EARPIECE_ROUTE: &[(&str, &str)] = &[
    ("SPK DAC Switch", "0"),
    ("RX1 Digital Volume", "78"),
    ("RX1 MIX1 INP1", "RX1"),
    ("RX1 MIX1 INP2", "RX2"),
    ("CLASS_H_DSM MUX", "RX_HPHL"),
    ("DAC1 Switch", "1"),
];

pub struct AudioRoute {
    saved: Vec<(&'static str, String)>,
}

impl AudioRoute {
    /// Saves the current ALSA mixer values and switches to earpiece (or speaker).
    pub fn enter(speaker: bool) -> Self {
        let mut saved = Vec::new();
        for &(name, _) in EARPIECE_ROUTE {
            if let Some(val) = amixer_get(name) {
                saved.push((name, val));
            }
        }
        let route = Self { saved };
        route.apply(speaker);
        route
    }

    pub fn apply(&self, speaker: bool) {
        if speaker {
            // Restore normal speaker path first, then ensure earpiece is off and speaker is on
            self.restore_saved();
            let _ = amixer_set("DAC1 Switch", "0");
            let _ = amixer_set("SPK DAC Switch", "1");
        } else {
            for &(name, val) in EARPIECE_ROUTE {
                let _ = amixer_set(name, val);
            }
        }
    }

    fn restore_saved(&self) {
        for (name, val) in self.saved.iter().rev() {
            let _ = amixer_set(name, val);
        }
    }
}

impl Drop for AudioRoute {
    fn drop(&mut self) {
        self.restore_saved();
    }
}

fn amixer_get(name: &str) -> Option<String> {
    let out = Command::new("amixer")
        .args(["-c0", "cget", &format!("name={name}")])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (_, after) = text.split_once(": values=")?;
    Some(after.split_whitespace().next()?.to_string())
}

fn amixer_set(name: &str, val: &str) -> bool {
    Command::new("amixer")
        .args(["-q", "-c0", "cset", &format!("name={name}"), val])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

// --- Full-duplex VoLTE CallAudio session ------------------------------------

struct RxQueue {
    jb: JitterBuf,
    codec: Option<Codec>,
    over: bool,
}

pub struct CallAudio {
    codecs: HashMap<u8, (Codec, bool)>,
    rx_state: Arc<(Mutex<RxQueue>, Condvar)>,
    rx_thread: Option<JoinHandle<()>>,
    tx_over: Arc<AtomicBool>,
    tx_thread: Option<JoinHandle<()>>,
    muted: Arc<AtomicBool>,
    speaker: Arc<AtomicBool>,
    far_speaking: Arc<AtomicBool>,
    cmr_wish: Arc<AtomicU8>,
    dtmf_tx: Option<mpsc::Sender<char>>,
    route: AudioRoute,
    tx_pt: Option<u8>,
}

impl CallAudio {
    pub fn start(
        codecs: HashMap<u8, (Codec, bool)>,
        target: Option<MediaTarget>,
        rtp_sock: Option<UdpSocket>,
        speaker_on: bool,
        muted_on: bool,
        rx_gain_db: f64,
    ) -> Self {
        let route = AudioRoute::enter(speaker_on);
        let muted = Arc::new(AtomicBool::new(muted_on));
        let speaker = Arc::new(AtomicBool::new(speaker_on));
        let far_speaking = Arc::new(AtomicBool::new(false));
        let cmr_wish = Arc::new(AtomicU8::new(15));
        let rx_state = Arc::new((
            Mutex::new(RxQueue { jb: JitterBuf::new(12), codec: None, over: false }),
            Condvar::new(),
        ));
        let tx_over = Arc::new(AtomicBool::new(false));

        let mut this = Self {
            codecs,
            rx_state,
            rx_thread: None,
            tx_over,
            tx_thread: None,
            muted,
            speaker,
            far_speaking,
            cmr_wish,
            dtmf_tx: None,
            route,
            tx_pt: None,
        };

        if let (Some(tgt), Some(sock)) = (target, rtp_sock) {
            this.start_tx(tgt, sock);
        }
        this.spawn_rx_when_ready(rx_gain_db);
        this
    }

    pub fn attach_tx(&mut self, target: MediaTarget, rtp_sock: UdpSocket) {
        if self.tx_thread.is_some() {
            return;
        }
        self.start_tx(target, rtp_sock);
    }

    fn spawn_rx_when_ready(&mut self, rx_gain_db: f64) {
        let st = self.rx_state.clone();
        let far = self.far_speaking.clone();
        let gain = 10f64.powf(rx_gain_db / 20.0);
        self.rx_thread = Some(thread::spawn(move || {
            // Wait until the first RTP packet reveals the codec (or stop)
            let codec = {
                let (lock, cv) = &*st;
                let mut g = lock.lock().unwrap();
                while g.codec.is_none() && !g.over {
                    g = cv.wait(g).unwrap();
                }
                if g.over {
                    return;
                }
                g.codec.unwrap()
            };
            let mut dec = match AmrDecoder::new(codec) {
                Ok(d) => d,
                Err(e) => {
                    log_info!("rx decoder error: {e}");
                    return;
                }
            };
            let mut pcm_out = match AlsaPcm::open(PLAYBACK_DEV, codec.rate(), 120_000, false) {
                Ok(a) => a,
                Err(e) => {
                    log_info!("rx ALSA error: {e}");
                    return;
                }
            };
            // Pre-buffer 4 frames (80 ms) before starting playback
            {
                let (lock, cv) = &*st;
                let g = lock.lock().unwrap();
                let _ = cv.wait_timeout_while(g, Duration::from_secs(1), |q| !q.over && q.jb.len() < 4);
            }

            let mut played = 0u64;
            let mut filled = 0u64;
            let mut far_until = Instant::now();
            loop {
                let frame = {
                    let (lock, _) = &*st;
                    let mut g = lock.lock().unwrap();
                    if g.over {
                        break;
                    }
                    g.jb.pop()
                };
                let pcm = match &frame {
                    Some(f) => {
                        played += 1;
                        dec.decode(f)
                    }
                    None => {
                        filled += 1;
                        dec.decode(&NO_DATA_FRAME)
                    }
                };
                let energy: f64 = pcm.iter().map(|&x| (x as f64) * (x as f64)).sum();
                if energy / pcm.len() as f64 > (32768.0f64 * 0.01).powi(2) {
                    far_until = Instant::now() + Duration::from_millis(400);
                }
                far.store(Instant::now() < far_until, Ordering::Relaxed);

                let fade = ((played + filled) as f64 / 25.0).min(1.0);
                let g = gain * fade;
                let scaled: Vec<i16> = pcm.into_iter().map(|x| (x as f64 * g).clamp(-32768.0, 32767.0) as i16).collect();
                if let Err(e) = pcm_out.write_all(&scaled) {
                    log_info!("rx playback stopped: {e}");
                    break;
                }
            }
            let (lost, dropped) = {
                let g = st.0.lock().unwrap();
                (g.jb.lost, g.jb.dropped)
            };
            log_info!(
                "rx summary ({}): played {played}, filled {filled}, lost {lost}, dropped {dropped}, underruns {}",
                codec.name(),
                pcm_out.gaps
            );
        }));
    }

    fn start_tx(&mut self, target: MediaTarget, sock: UdpSocket) {
        self.tx_pt = Some(target.pt);
        let (dtmf_tx, dtmf_rx) = mpsc::channel::<char>();
        self.dtmf_tx = Some(dtmf_tx);
        let over = self.tx_over.clone();
        let muted = self.muted.clone();
        let speaker = self.speaker.clone();
        let far = self.far_speaking.clone();
        let cmr_wish = self.cmr_wish.clone();

        self.tx_thread = Some(thread::spawn(move || {
            let rate = target.codec.rate();
            let n = target.codec.frame_samples();
            let mut enc = match AmrEncoder::new(target.codec) {
                Ok(e) => e,
                Err(e) => {
                    log_info!("tx encoder error: {e}");
                    return;
                }
            };
            let mut mic = match AlsaPcm::open(CAPTURE_DEV, rate, 80_000, true) {
                Ok(m) => m,
                Err(e) => {
                    log_info!("tx microphone error: {e}");
                    return;
                }
            };
            let mut meter = MicMeter::new(rate, None);
            let mut modes = ModeTracker::new(target.codec, &target.modes);
            let dst = SocketAddrV6::new(target.addr, target.port, 0, 0);
            let mut seq = (random_u32() & 0x7FFF) as u16;
            let mut ts = random_u32() & 0x7FFF_FFFF;
            let ssrc = random_u32();
            let mut sent = 0u64;
            let mut pcm = vec![0i16; n];
            let silent = vec![0i16; n];

            // Pending DTMF tone state: (event_code, frames_left, start_ts, duration_ticks)
            let mut dtmf_cur: Option<(u8, u8, u32, u16)> = None;

            log_info!(
                "tx started: {} pt={} aligned={} modes={:?}",
                target.codec.name(),
                target.pt,
                target.octet_aligned,
                target.modes
            );

            while !over.load(Ordering::Relaxed) {
                if let Err(e) = mic.read_exact(&mut pcm) {
                    log_info!("tx mic read failed: {e}");
                    break;
                }
                meter.set_speaker_mode(speaker.load(Ordering::Relaxed));
                modes.wish(cmr_wish.load(Ordering::Relaxed));

                // Check for a newly queued DTMF tone
                if dtmf_cur.is_none() {
                    if let Some(dpt) = target.dtmf_pt {
                        if let Ok(ch) = dtmf_rx.try_recv() {
                            if let Some(code) = dtmf_event_code(ch) {
                                let _ = dpt;
                                dtmf_cur = Some((code, 8, ts, n as u16));
                            }
                        }
                    }
                }

                if let (Some(dpt), Some((code, rem, start_ts, dur))) = (target.dtmf_pt, dtmf_cur) {
                    let is_end = rem <= 1;
                    let is_start = rem == 8;
                    let payload = build_dtmf_payload(code, is_end, 10, dur);
                    let repeats = if is_end { 3 } else { 1 };
                    for _ in 0..repeats {
                        let pkt = build_rtp(dpt, is_start, seq, start_ts, ssrc, &payload);
                        let _ = sock.send_to(&pkt, dst);
                        seq = seq.wrapping_add(1);
                    }
                    if is_end {
                        dtmf_cur = None;
                    } else {
                        dtmf_cur = Some((code, rem - 1, start_ts, dur.saturating_add(n as u16)));
                    }
                    ts = ts.wrapping_add(n as u32);
                    continue;
                }

                let frame_pcm = if muted.load(Ordering::Relaxed) {
                    silent.as_slice()
                } else {
                    // Process through HPF + AGC + echo ducking
                    let processed = meter.process(&pcm, far.load(Ordering::Relaxed));
                    let mode = modes.next_mode();
                    let encoded = enc.encode(mode, &processed);
                    if let Some(payload) = pack_amr(&encoded, target.codec, target.octet_aligned) {
                        let pkt = build_rtp(target.pt, sent == 0, seq, ts, ssrc, &payload);
                        let _ = sock.send_to(&pkt, dst);
                        sent += 1;
                        seq = seq.wrapping_add(1);
                        ts = ts.wrapping_add(n as u32);
                    }
                    continue;
                };

                let mode = modes.next_mode();
                let encoded = enc.encode(mode, frame_pcm);
                if let Some(payload) = pack_amr(&encoded, target.codec, target.octet_aligned) {
                    let pkt = build_rtp(target.pt, sent == 0, seq, ts, ssrc, &payload);
                    let _ = sock.send_to(&pkt, dst);
                    sent += 1;
                    seq = seq.wrapping_add(1);
                    ts = ts.wrapping_add(n as u32);
                }
            }
            log_info!(
                "tx summary ({}): sent {sent} frames, clipped {}, ducked {}, overruns {}",
                target.codec.name(),
                meter.clipped,
                meter.ducked,
                mic.gaps
            );
        }));
    }

    pub fn feed_rtp(&self, packet: &[u8]) {
        let Some(p) = parse_rtp(packet) else { return };
        if let Some(tpt) = self.tx_pt {
            if p.pt == tpt && !p.payload.is_empty() {
                self.cmr_wish.store(p.payload[0] >> 4, Ordering::Relaxed);
            }
        }
        let Some(&(codec, aligned)) = self.codecs.get(&p.pt) else { return };
        let Some(frames) = unpack_amr(p.payload, codec, aligned) else { return };
        let (lock, cv) = &*self.rx_state;
        let mut g = lock.lock().unwrap();
        if g.over {
            return;
        }
        if g.codec.is_none() {
            g.codec = Some(codec);
        } else if g.codec != Some(codec) {
            return;
        }
        g.jb.push(p.seq, frames);
        cv.notify_one();
    }

    pub fn set_mute(&self, on: bool) {
        self.muted.store(on, Ordering::Relaxed);
    }

    pub fn set_speaker(&self, on: bool) {
        self.speaker.store(on, Ordering::Relaxed);
        self.route.apply(on);
    }

    pub fn send_dtmf(&self, tone: &str) {
        if let Some(tx) = &self.dtmf_tx {
            for ch in tone.chars() {
                let _ = tx.send(ch);
            }
        }
    }
}

impl Drop for CallAudio {
    fn drop(&mut self) {
        // Stop capture and playback one after the other. Closing both ALSA
        // streams at once made their SLIMbus stream-disable messages race
        // (TX timed out: MC: 0x24 on the Lumia 636) and could leave ADM
        // routing stuck for the next call.
        self.tx_over.store(true, Ordering::Relaxed);
        if let Some(h) = self.tx_thread.take() {
            let _ = h.join();
        }
        {
            let (lock, cv) = &*self.rx_state;
            let mut g = lock.lock().unwrap();
            g.over = true;
            cv.notify_all();
        }
        if let Some(h) = self.rx_thread.take() {
            let _ = h.join();
        }
        // `self.route` drops right after and restores ALSA mixer state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn still_loaded(name: &str) -> bool {
        let c = CString::new(name).unwrap();
        let h = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_NOLOAD) };
        if h.is_null() {
            return false;
        }
        unsafe { libc::dlclose(h) };
        true
    }

    #[test]
    fn a_kept_library_stays_loaded() {
        // glibc's libanl: present on the test machines, linked by nothing here
        let lib = "libanl.so.1";
        assert!(!still_loaded(lib), "{lib} must not be loaded before the test");
        assert!(keep_loaded(&[lib]).is_empty());
        assert!(still_loaded(lib), "{lib} was let go again");
    }

    #[test]
    fn a_missing_library_is_named_not_fatal() {
        assert_eq!(keep_loaded(&["libcheip-not-there.so.9"]), vec!["libcheip-not-there.so.9".to_string()]);
    }

    #[test]
    fn every_library_a_call_opens_is_kept() {
        for name in ["libasound.so.2", "libopencore-amrnb.so.0", "libopencore-amrwb.so.0", "libvo-amrwbenc.so.0"] {
            assert!(CALL_LIBS.contains(&name), "{name} is opened during a call but not kept");
        }
    }
}
