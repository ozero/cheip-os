//! Cameras libcamera cannot drive yet: a SMIA sensor on the ccs driver
//! behind the Qualcomm camss (MSM8226, the Lumia 630/635). libcamera finds
//! no image format on it (ccs lists no frame sizes), so the pipeline is set
//! here with media-ctl and the frames come raw (10-bit Bayer, packed) from
//! the VFE's RDI output, to be developed here: black level, white balance by
//! the grey world, colour, gamma.
//!
//! The sensor's analogue gain stays at 1x: above it the column amplifiers
//! show as vertical stripes (a quarter of the signal at 4x, owner's phone
//! 12/12). The brightness comes from the exposure, with a longer frame when
//! needed, then from a gain in software.
//!
//! Preview: streams the full 2592x1944 frame (about 15 fps) and takes every
//! other 2x2 Bayer quad as one pixel (648x486). Photo: the full 2592x1944,
//! demosaiced.

use std::path::{Path, PathBuf};

/// Black level of the 10-bit data (the sensor's pedestal)
pub const BLACK: f32 = 64.0;
const WHITE: f32 = 1023.0;
/// Green mean the exposure aims at, of the range over black
const TARGET: f32 = 0.16;
/// Longest frame for the exposure, in lines (about 15 frames a second)
const MAX_FRAME_LINES: i32 = 2050;
const MAX_SOFT_GAIN: f32 = 8.0;
/// A photo: the sensor's 2600x1948 less a few columns for the scaler's
/// limit (2596 wide at most) and the even crop
pub const PHOTO_SIZE: (u32, u32) = (2592, 1944);

/// Exposure and colour, kept between the preview and the photo
#[derive(Clone, Debug, PartialEq)]
pub struct Ae {
    /// Exposure in lines
    pub exposure: i32,
    /// Gain in software over the sensor's data
    pub gain: f32,
    /// White balance: red and blue against green
    pub wb: [f32; 2],
}

impl Default for Ae {
    fn default() -> Self {
        Ae { exposure: 800, gain: 2.0, wb: [1.6, 1.6] }
    }
}

/// Means of a frame over black, 0..1 of the range, and the share of
/// clipped green
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub clipped: f32,
}

impl Ae {
    /// The next exposure and gain for a frame's `stats`: the exposure first
    /// (the frame grows with it, see vblank), up to MAX_FRAME_LINES, then
    /// the gain in software
    pub fn update(&mut self, st: &Stats) {
        let total = self.exposure as f32 * self.gain;
        let mut ratio = if st.g > 0.0005 { TARGET / st.g } else { 4.0 };
        if st.clipped > 0.02 {
            ratio = ratio.min(0.7);
        }
        // a step at most twice up or half down, a little damped
        let ratio = ratio.clamp(0.5, 2.0).powf(0.8);
        let want = (total * ratio).clamp(1.0, (MAX_FRAME_LINES - 8) as f32 * MAX_SOFT_GAIN);
        let exp = want.min((MAX_FRAME_LINES - 8) as f32).max(1.0);
        self.exposure = exp.round() as i32;
        self.gain = (want / exp).clamp(1.0, MAX_SOFT_GAIN);
        // grey world, slowly
        if st.r > 0.002 && st.b > 0.002 && st.g > 0.002 {
            let r = (st.g / st.r).clamp(0.6, 4.0);
            let b = (st.g / st.b).clamp(0.6, 4.0);
            self.wb[0] += (r - self.wb[0]) * 0.2;
            self.wb[1] += (b - self.wb[1]) * 0.2;
        }
    }

    /// Vertical blanking for the exposure in a mode `height` lines high
    /// whose shortest blanking is `vb_min`
    pub fn vblank(&self, height: i32, vb_min: i32) -> i32 {
        (self.exposure + 8 - height).max(vb_min)
    }
}

/// Lookup from linear (0..1023 over the range) to 8-bit sRGB-like
pub fn gamma_lut() -> Vec<u8> {
    (0..1024)
        .map(|i| {
            let x = i as f32 / 1023.0;
            let y = if x <= 0.0031308 { x * 12.92 } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 };
            (y * 255.0 + 0.5).clamp(0.0, 255.0) as u8
        })
        .collect()
}

/// Develop parameters: per channel multipliers from 10-bit over black to
/// 0..1023 linear, and a saturation boost (the sensor's colours are pale
/// without a colour matrix)
pub struct Dev {
    mul: [f32; 3],
    sat: f32,
    lut: Vec<u8>,
}

impl Dev {
    pub fn new(ae: &Ae) -> Self {
        let k = 1023.0 / (WHITE - BLACK) * ae.gain;
        Dev { mul: [k * ae.wb[0], k, k * ae.wb[1]], sat: 1.35, lut: gamma_lut() }
    }

    /// One pixel from 10-bit R, G, B over black
    #[inline]
    fn px(&self, r: f32, g: f32, b: f32) -> [u8; 3] {
        let (r, g, b) = (r * self.mul[0], g * self.mul[1], b * self.mul[2]);
        let y = 0.299 * r + 0.587 * g + 0.114 * b;
        let s = self.sat;
        let f = |c: f32| self.lut[((y + (c - y) * s).clamp(0.0, 1023.0)) as usize];
        [f(r), f(g), f(b)]
    }
}

/// The 10-bit sample at column `c` of a packed RAW10 row (four samples
/// in five bytes, the low bits together in the fifth)
#[inline]
fn raw10(row: &[u8], c: usize) -> u16 {
    let base = c / 4 * 5;
    let i = c % 4;
    ((row[base + i] as u16) << 2) | ((row[base + 4] as u16 >> (2 * i)) & 3)
}

/// Means of a GRBG frame, every 8th quad
pub fn stats(raw: &[u8], w: usize, h: usize, bpl: usize) -> Stats {
    let (mut r, mut g, mut b, mut n, mut clip) = (0f64, 0f64, 0f64, 0u32, 0u32);
    let range = WHITE - BLACK;
    for y in (0..h / 2).step_by(4) {
        let r0 = &raw[2 * y * bpl..];
        let r1 = &raw[(2 * y + 1) * bpl..];
        for x in (0..w / 2).step_by(4) {
            let gv = raw10(r0, 2 * x) as f32;
            r += (raw10(r0, 2 * x + 1) as f32 - BLACK).max(0.0) as f64;
            b += (raw10(r1, 2 * x) as f32 - BLACK).max(0.0) as f64;
            g += (gv - BLACK).max(0.0) as f64;
            if gv >= WHITE - 8.0 {
                clip += 1;
            }
            n += 1;
        }
    }
    let n = n.max(1) as f64;
    let k = 1.0 / (n * range as f64);
    Stats { r: (r * k) as f32, g: (g * k) as f32, b: (b * k) as f32, clipped: clip as f32 / n as f32 }
}

/// Where output pixel (x, y) of an `ow` x `oh` picture turned `rot`
/// degrees clockwise (then mirrored) reads from the source picture
fn turned_size(w: usize, h: usize, rot: u32) -> (usize, usize) {
    if rot % 180 == 90 { (h, w) } else { (w, h) }
}

#[inline]
fn src_of(x: usize, y: usize, w: usize, h: usize, rot: u32) -> (usize, usize) {
    match rot % 360 {
        90 => (y, h - 1 - x),
        180 => (w - 1 - x, h - 1 - y),
        270 => (w - 1 - y, x),
        _ => (x, y),
    }
}

/// The preview picture: one RGBA pixel for every `step`th 2x2 quad
/// across and down, turned `rot` clockwise and mirrored for the screen
pub fn preview_rgba(raw: &[u8], w: usize, h: usize, bpl: usize, step: usize, dev: &Dev, rot: u32, mirror: bool) -> (u32, u32, Vec<u8>) {
    let step = step.max(1);
    let (sw, sh) = (w / 2 / step, h / 2 / step);
    // develop upright first, then turn: a plain copy
    let mut up = vec![0u8; sw * sh * 3];
    for y in 0..sh {
        let r0 = &raw[2 * y * step * bpl..];
        let r1 = &raw[(2 * y * step + 1) * bpl..];
        let out = &mut up[y * sw * 3..(y + 1) * sw * 3];
        for x in 0..sw {
            let c = 2 * x * step;
            let g1 = raw10(r0, c) as f32 - BLACK;
            let r = raw10(r0, c + 1) as f32 - BLACK;
            let b = raw10(r1, c) as f32 - BLACK;
            let g2 = raw10(r1, c + 1) as f32 - BLACK;
            let p = dev.px(r.max(0.0), ((g1 + g2) * 0.5).max(0.0), b.max(0.0));
            out[x * 3..x * 3 + 3].copy_from_slice(&p);
        }
    }
    let (ow, oh) = turned_size(sw, sh, rot);
    let mut rgba = vec![255u8; ow * oh * 4];
    for y in 0..oh {
        for x in 0..ow {
            let xm = if mirror { ow - 1 - x } else { x };
            let (sx, sy) = src_of(xm, y, sw, sh, rot);
            let s = (sy * sw + sx) * 3;
            let d = (y * ow + x) * 4;
            rgba[d..d + 3].copy_from_slice(&up[s..s + 3]);
        }
    }
    (ow as u32, oh as u32, rgba)
}

/// A full-size RGBA picture, upright as the sensor sees it (bilinear
/// demosaic of GRBG)
pub fn full_rgba(raw: &[u8], w: usize, h: usize, bpl: usize, dev: &Dev) -> Vec<u8> {
    let mut v = vec![0f32; w * h];
    for y in 0..h {
        let row = &raw[y * bpl..];
        for x in 0..w {
            v[y * w + x] = (raw10(row, x) as f32 - BLACK).max(0.0);
        }
    }
    let at = |x: isize, y: isize| -> f32 {
        let x = x.clamp(0, w as isize - 1) as usize;
        let y = y.clamp(0, h as isize - 1) as usize;
        v[y * w + x]
    };
    let mut out = vec![255u8; w * h * 4];
    for y in 0..h as isize {
        for x in 0..w as isize {
            let c = at(x, y);
            let cross = (at(x - 1, y) + at(x + 1, y) + at(x, y - 1) + at(x, y + 1)) * 0.25;
            let diag = (at(x - 1, y - 1) + at(x + 1, y - 1) + at(x - 1, y + 1) + at(x + 1, y + 1)) * 0.25;
            let horiz = (at(x - 1, y) + at(x + 1, y)) * 0.5;
            let vert = (at(x, y - 1) + at(x, y + 1)) * 0.5;
            // GRBG: even rows G R, odd rows B G
            let (r, g, b) = match (y & 1, x & 1) {
                (0, 0) => (horiz, c, vert),
                (0, _) => (c, cross, diag),
                (_, 0) => (diag, cross, c),
                _ => (vert, c, horiz),
            };
            let p = dev.px(r, g, b);
            let d = (y as usize * w + x as usize) * 4;
            out[d..d + 3].copy_from_slice(&p);
        }
    }
    out
}

/// The sensor's media entities and device nodes
#[derive(Clone, Debug, PartialEq)]
pub struct Nodes {
    pub media: PathBuf,
    pub video: PathBuf,
    /// The pixel array subdevice: exposure and blanking
    pub sensor: PathBuf,
    pub scaler: String,
    pub binner: String,
    pub csiphy: String,
    pub native: (u32, u32),
}

/// A camera of this kind: the ccs driver's compatibles
pub fn is_raw(model: &str) -> bool {
    matches!(model, "smia" | "mipi-ccs" | "mipi-ccs-1.0" | "mipi-ccs-1.1")
}

/// The CSIPHY a sensor entity's source links to, in media-ctl -p output
pub fn csiphy_of(print: &str, entity: &str) -> Option<String> {
    let mut inside = false;
    for l in print.lines() {
        if l.starts_with("- entity") {
            inside = l.contains(&format!(": {entity} ("));
            continue;
        }
        if inside {
            if let Some(i) = l.find("-> \"msm_csiphy") {
                let rest = &l[i + 4..];
                return rest.split('"').next().map(str::to_string);
            }
        }
    }
    None
}

#[cfg(feature = "native")]
pub use real::{find, Preview, Still};

#[cfg(feature = "native")]
mod real {
    use super::*;
    use std::fs::File;
    use std::os::fd::AsRawFd;
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    // The sensor's 2x2 binning gives broken lines on this module, so
    // the preview streams full frames and the screen takes every other
    // quad: 15 frames a second, 648 x 486
    const PREVIEW: (u32, u32, u32) = (PHOTO_SIZE.0, PHOTO_SIZE.1, 1);
    const PREVIEW_STEP: usize = 2;
    const PHOTO: (u32, u32, u32) = (PHOTO_SIZE.0, PHOTO_SIZE.1, 1);

    static AE: Mutex<Option<Ae>> = Mutex::new(None);

    fn ae_get() -> Ae {
        AE.lock().ok().and_then(|a| a.clone()).unwrap_or_default()
    }

    fn ae_put(a: &Ae) {
        if let Ok(mut g) = AE.lock() {
            *g = Some(a.clone());
        }
    }

    fn sys_name(p: &Path) -> String {
        std::fs::read_to_string(p.join("name")).unwrap_or_default().trim().to_string()
    }

    /// The nodes of the sensor at device tree path `id` ("/base/soc/...")
    pub fn find(id: &str) -> Option<Nodes> {
        let node = std::fs::canonicalize(format!("/sys/firmware/devicetree{id}")).ok()?;
        let (mut scaler, mut binner, mut sensor) = (None, None, None);
        let mut video = None;
        for e in std::fs::read_dir("/sys/class/video4linux").ok()?.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            let name = sys_name(&e.path());
            if n.starts_with("video") && name == "msm_vfe0_video0" {
                video = Some(Path::new("/dev").join(&n));
            }
            if !n.starts_with("v4l-subdev") {
                continue;
            }
            if std::fs::canonicalize(e.path().join("device/of_node")).ok().as_ref() != Some(&node) {
                continue;
            }
            if name.contains(" scaler ") {
                scaler = Some(name);
            } else if name.contains(" binner ") {
                binner = Some(name);
            } else if name.contains(" pixel_array ") {
                sensor = Some(Path::new("/dev").join(&n));
            }
        }
        let (scaler, binner, sensor, video) = (scaler?, binner?, sensor?, video?);
        for i in 0..8 {
            let media = PathBuf::from(format!("/dev/media{i}"));
            if !media.exists() {
                continue;
            }
            let Ok(out) = Command::new("media-ctl").arg("-d").arg(&media).arg("-p").output() else { return None };
            let print = String::from_utf8_lossy(&out.stdout);
            if let Some(csiphy) = csiphy_of(&print, &scaler) {
                let native = native_size(&sensor).unwrap_or((2600, 1948));
                return Some(Nodes { media, video, sensor, scaler, binner, csiphy, native });
            }
        }
        None
    }

    #[repr(C)]
    #[derive(Default)]
    struct Selection {
        which: u32,
        pad: u32,
        target: u32,
        flags: u32,
        left: i32,
        top: i32,
        width: u32,
        height: u32,
        stream: u32,
        reserved: [u32; 7],
    }

    const fn iowr(nr: u32, size: usize) -> u32 {
        (3 << 30) | ((size as u32) << 16) | (0x56 << 8) | nr
    }
    const fn iow(nr: u32, size: usize) -> u32 {
        (1 << 30) | ((size as u32) << 16) | (0x56 << 8) | nr
    }

    fn ioctl<T>(f: &File, req: u32, arg: &mut T) -> Result<(), String> {
        // SAFETY: every caller passes the struct the kernel expects for `req`
        let r = unsafe { libc::ioctl(f.as_raw_fd(), req as _, arg as *mut T) };
        if r < 0 { Err(std::io::Error::last_os_error().to_string()) } else { Ok(()) }
    }

    fn native_size(sensor: &Path) -> Option<(u32, u32)> {
        let f = File::open(sensor).ok()?;
        // V4L2_SEL_TGT_NATIVE_SIZE, V4L2_SUBDEV_FORMAT_ACTIVE
        let mut s = Selection { which: 1, target: 3, ..Default::default() };
        ioctl(&f, iowr(61, std::mem::size_of::<Selection>()), &mut s).ok()?;
        Some((s.width, s.height))
    }

    #[repr(C)]
    struct Control {
        id: u32,
        value: i32,
    }

    #[repr(C)]
    struct QueryCtrl {
        id: u32,
        typ: u32,
        name: [u8; 32],
        minimum: i32,
        maximum: i32,
        step: i32,
        default: i32,
        flags: u32,
        reserved: [u32; 2],
    }

    const CID_EXPOSURE: u32 = 0x0098_0911;
    const CID_VBLANK: u32 = 0x009e_0901;
    const CID_ANALOGUE_GAIN: u32 = 0x009e_0903;
    const CID_DIGITAL_GAIN: u32 = 0x009f_0905;
    const CID_TEST_PATTERN: u32 = 0x009f_0903;

    fn set_ctrl(f: &File, id: u32, value: i32) -> Result<(), String> {
        let mut c = Control { id, value };
        ioctl(f, iowr(28, std::mem::size_of::<Control>()), &mut c)
    }

    fn query(f: &File, id: u32) -> Option<(i32, i32)> {
        let mut q = QueryCtrl { id, typ: 0, name: [0; 32], minimum: 0, maximum: 0, step: 0, default: 0, flags: 0, reserved: [0; 2] };
        ioctl(f, iowr(36, std::mem::size_of::<QueryCtrl>()), &mut q).ok()?;
        Some((q.minimum, q.maximum))
    }

    /// The sensor's controls for one mode
    struct Sensor {
        f: File,
        height: i32,
        vb_min: i32,
        applied: (i32, i32),
    }

    impl Sensor {
        fn open(nodes: &Nodes, height: u32) -> Result<Self, String> {
            let f = std::fs::OpenOptions::new().read(true).write(true).open(&nodes.sensor).map_err(|e| format!("{}: {e}", nodes.sensor.display()))?;
            let _ = set_ctrl(&f, CID_TEST_PATTERN, 0);
            let gmin = query(&f, CID_ANALOGUE_GAIN).map(|q| q.0).unwrap_or(66);
            let _ = set_ctrl(&f, CID_ANALOGUE_GAIN, gmin);
            let _ = set_ctrl(&f, CID_DIGITAL_GAIN, 256);
            let vb_min = query(&f, CID_VBLANK).map(|q| q.0).unwrap_or(28);
            Ok(Sensor { f, height: height as i32, vb_min, applied: (-1, -1) })
        }

        fn apply(&mut self, ae: &Ae) {
            let vb = ae.vblank(self.height, self.vb_min);
            if (ae.exposure, vb) == self.applied {
                return;
            }
            // the frame first: it bounds the exposure
            if vb > self.applied.1 {
                let _ = set_ctrl(&self.f, CID_VBLANK, vb);
                let _ = set_ctrl(&self.f, CID_EXPOSURE, ae.exposure);
            } else {
                let _ = set_ctrl(&self.f, CID_EXPOSURE, ae.exposure);
                let _ = set_ctrl(&self.f, CID_VBLANK, vb);
            }
            self.applied = (ae.exposure, vb);
        }
    }

    fn media_ctl(nodes: &Nodes, args: &[&str]) -> Result<(), String> {
        let out = Command::new("media-ctl").arg("-d").arg(&nodes.media).args(args).output().map_err(|e| format!("media-ctl: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!("media-ctl {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()))
        }
    }

    /// Links and formats for `w` x `h` with the sensor binning `bin` x `bin`
    fn set_mode(nodes: &Nodes, w: u32, h: u32, bin: u32) -> Result<(), String> {
        let (nw, nh) = nodes.native;
        media_ctl(nodes, &["-r"])?;
        let links = format!(
            "\"{}\":1->\"msm_csid0\":0[1],\"msm_csid0\":1->\"msm_ispif0\":0[1],\"msm_ispif0\":1->\"msm_vfe0_rdi0\":0[1]",
            nodes.csiphy
        );
        media_ctl(nodes, &["-l", &links])?;
        let (bw, bh) = (nw / bin, nh / bin);
        media_ctl(nodes, &["-V", &format!("\"{}\":0[compose:(0,0)/{bw}x{bh}]", nodes.binner)])?;
        // the binner's source format carries over to the scaler's sink
        media_ctl(nodes, &["-V", &format!("\"{}\":1[fmt:SGRBG10_1X10/{bw}x{bh}]", nodes.binner)])?;
        // the scaler cannot scale here: its crop is its output
        let (l, t) = ((bw - w) / 4 * 2, (bh - h) / 4 * 2);
        media_ctl(nodes, &["-V", &format!("\"{}\":0[crop:({l},{t})/{w}x{h}]", nodes.scaler)])?;
        let fmt = format!("fmt:SGRBG10_1X10/{w}x{h} field:none");
        for e in [nodes.csiphy.as_str(), "msm_csid0", "msm_ispif0", "msm_vfe0_rdi0"] {
            media_ctl(nodes, &["-V", &format!("\"{e}\":0[{fmt}]")])?;
        }
        Ok(())
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Plane {
        bytesused: u32,
        length: u32,
        mem_offset: u32,
        data_offset: u32,
        reserved: [u32; 11],
    }

    /// struct v4l2_buffer with the 64-bit timestamp of the kernel's own
    /// layout (musl's time64)
    #[repr(C)]
    struct Buffer {
        index: u32,
        typ: u32,
        bytesused: u32,
        flags: u32,
        field: u32,
        timestamp: [i64; 2],
        timecode: [u32; 4],
        sequence: u32,
        memory: u32,
        planes: *mut Plane,
        length: u32,
        reserved2: u32,
        request_fd: i32,
    }

    #[repr(C)]
    struct ReqBufs {
        count: u32,
        typ: u32,
        memory: u32,
        caps: u32,
        flags: u8,
        reserved: [u8; 3],
    }

    const MPLANE: u32 = 9;
    const MMAP: u32 = 1;

    /// Frames from the video node, memory mapped
    struct Stream {
        f: File,
        maps: Vec<(*mut libc::c_void, usize)>,
        bpl: usize,
        on: bool,
    }

    impl Stream {
        fn open(video: &Path, w: u32, h: u32) -> Result<Self, String> {
            let f = std::fs::OpenOptions::new().read(true).write(true).custom_flags_nonblock().open(video).map_err(|e| format!("{}: {e}", video.display()))?;
            // struct v4l2_format: type, then v4l2_pix_format_mplane (packed)
            let mut fmt = [0u8; 204];
            let put = |b: &mut [u8; 204], at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_ne_bytes());
            put(&mut fmt, 0, MPLANE);
            put(&mut fmt, 4, w);
            put(&mut fmt, 8, h);
            put(&mut fmt, 12, u32::from_le_bytes(*b"pgAA"));
            put(&mut fmt, 16, 1); // V4L2_FIELD_NONE
            fmt[184] = 1; // num_planes
            ioctl(&f, iowr(5, 204), &mut fmt).map_err(|e| format!("set format: {e}"))?;
            let got_w = u32::from_ne_bytes(fmt[4..8].try_into().unwrap());
            let got_h = u32::from_ne_bytes(fmt[8..12].try_into().unwrap());
            if (got_w, got_h) != (w, h) {
                return Err(format!("format {got_w}x{got_h}, wanted {w}x{h}"));
            }
            let bpl = u32::from_ne_bytes(fmt[28..32].try_into().unwrap()) as usize;
            let mut rb = ReqBufs { count: 4, typ: MPLANE, memory: MMAP, caps: 0, flags: 0, reserved: [0; 3] };
            ioctl(&f, iowr(8, std::mem::size_of::<ReqBufs>()), &mut rb).map_err(|e| format!("buffers: {e}"))?;
            let mut s = Stream { f, maps: Vec::new(), bpl, on: false };
            for i in 0..rb.count {
                let mut pl = [Plane { bytesused: 0, length: 0, mem_offset: 0, data_offset: 0, reserved: [0; 11] }];
                let mut b = s.buf(i, &mut pl);
                ioctl(&s.f, iowr(9, std::mem::size_of::<Buffer>()), &mut b).map_err(|e| format!("query buffer: {e}"))?;
                let len = pl[0].length as usize;
                // SAFETY: maps the driver's buffer at the offset it gave
                let p = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, s.f.as_raw_fd(), pl[0].mem_offset as libc::off_t) };
                if p == libc::MAP_FAILED {
                    return Err("mmap failed".into());
                }
                s.maps.push((p, len));
                s.queue(i)?;
            }
            let mut t = MPLANE as i32;
            ioctl(&s.f, iow(18, 4), &mut t).map_err(|e| format!("stream on: {e}"))?;
            s.on = true;
            Ok(s)
        }

        fn buf(&self, i: u32, pl: &mut [Plane; 1]) -> Buffer {
            Buffer {
                index: i,
                typ: MPLANE,
                bytesused: 0,
                flags: 0,
                field: 0,
                timestamp: [0; 2],
                timecode: [0; 4],
                sequence: 0,
                memory: MMAP,
                planes: pl.as_mut_ptr(),
                length: 1,
                reserved2: 0,
                request_fd: 0,
            }
        }

        fn queue(&self, i: u32) -> Result<(), String> {
            let mut pl = [Plane { bytesused: 0, length: 0, mem_offset: 0, data_offset: 0, reserved: [0; 11] }];
            let mut b = self.buf(i, &mut pl);
            ioctl(&self.f, iowr(15, std::mem::size_of::<Buffer>()), &mut b).map_err(|e| format!("queue: {e}"))
        }

        /// The next filled buffer, waiting up to `ms`
        fn next(&self, ms: i32) -> Result<Option<u32>, String> {
            let mut pfd = libc::pollfd { fd: self.f.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one valid pollfd
            let r = unsafe { libc::poll(&mut pfd, 1, ms) };
            if r <= 0 {
                return Ok(None);
            }
            let mut pl = [Plane { bytesused: 0, length: 0, mem_offset: 0, data_offset: 0, reserved: [0; 11] }];
            let mut b = self.buf(0, &mut pl);
            ioctl(&self.f, iowr(17, std::mem::size_of::<Buffer>()), &mut b).map_err(|e| format!("dequeue: {e}"))?;
            Ok(Some(b.index))
        }

        fn data(&self, i: u32) -> &[u8] {
            let (p, len) = self.maps[i as usize];
            // SAFETY: the mapping lives as long as the stream, read only
            unsafe { std::slice::from_raw_parts(p as *const u8, len) }
        }
    }

    // SAFETY: the mappings belong to the stream alone, which moves to its
    // thread whole
    unsafe impl Send for Stream {}

    impl Drop for Stream {
        fn drop(&mut self) {
            if self.on {
                let mut t = MPLANE as i32;
                let _ = ioctl(&self.f, iow(19, 4), &mut t);
            }
            for &(p, len) in &self.maps {
                // SAFETY: unmaps what open() mapped
                unsafe { libc::munmap(p, len) };
            }
            let mut rb = ReqBufs { count: 0, typ: MPLANE, memory: MMAP, caps: 0, flags: 0, reserved: [0; 3] };
            let _ = ioctl(&self.f, iowr(8, std::mem::size_of::<ReqBufs>()), &mut rb);
        }
    }

    trait NonBlock {
        fn custom_flags_nonblock(&mut self) -> &mut Self;
    }
    impl NonBlock for std::fs::OpenOptions {
        fn custom_flags_nonblock(&mut self) -> &mut Self {
            use std::os::unix::fs::OpenOptionsExt;
            self.custom_flags(libc::O_NONBLOCK)
        }
    }

    /// The running preview: a thread with the stream
    pub struct Preview {
        stop: Arc<AtomicBool>,
        th: Option<std::thread::JoinHandle<()>>,
        err: Arc<Mutex<Option<String>>>,
    }

    impl Preview {
        pub fn start<F>(nodes: &Nodes, rot: u32, mirror: bool, on_frame: F) -> Result<Self, String>
        where
            F: Fn(u32, u32, Vec<u8>) + Send + Sync + 'static,
        {
            let (w, h, bin) = PREVIEW;
            set_mode(nodes, w, h, bin)?;
            let mut sensor = Sensor::open(nodes, h)?;
            let mut ae = ae_get();
            sensor.apply(&ae);
            let stream = Stream::open(&nodes.video, w, h)?;
            let stop = Arc::new(AtomicBool::new(false));
            let err = Arc::new(Mutex::new(None));
            let (stop2, err2) = (stop.clone(), err.clone());
            let th = std::thread::spawn(move || {
                let mut n = 0u32;
                let mut quiet = Instant::now();
                while !stop2.load(Ordering::Acquire) {
                    let i = match stream.next(200) {
                        Ok(Some(i)) => i,
                        Ok(None) => {
                            if quiet.elapsed() > Duration::from_secs(3) {
                                *err2.lock().unwrap() = Some("no frames from the camera".into());
                                break;
                            }
                            continue;
                        }
                        Err(e) => {
                            *err2.lock().unwrap() = Some(e);
                            break;
                        }
                    };
                    quiet = Instant::now();
                    let raw = stream.data(i);
                    let bpl = stream.bpl;
                    if raw.len() >= bpl * h as usize {
                        let dev = Dev::new(&ae);
                        let (ow, oh, rgba) = preview_rgba(raw, w as usize, h as usize, bpl, PREVIEW_STEP, &dev, rot, mirror);
                        n += 1;
                        // the sensor takes a new exposure two frames later
                        if n % 3 == 0 {
                            ae.update(&stats(raw, w as usize, h as usize, bpl));
                            sensor.apply(&ae);
                            ae_put(&ae);
                        }
                        on_frame(ow, oh, rgba);
                    }
                    let _ = stream.queue(i);
                }
                ae_put(&ae);
                drop(stream);
            });
            Ok(Preview { stop, th: Some(th), err })
        }

        pub fn error(&self) -> Option<String> {
            self.err.lock().ok()?.clone()
        }

        pub fn finish(mut self) {
            self.halt();
        }

        fn halt(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(t) = self.th.take() {
                let _ = t.join();
            }
        }
    }

    impl Drop for Preview {
        fn drop(&mut self) {
            self.halt();
        }
    }

    /// One full-size frame, after `settle` frames for the exposure
    pub struct Still;

    impl Still {
        pub fn grab(nodes: &Nodes, settle: u32) -> Result<(u32, u32, Vec<u8>), String> {
            let (w, h, bin) = PHOTO;
            set_mode(nodes, w, h, bin)?;
            let mut sensor = Sensor::open(nodes, h)?;
            let mut ae = ae_get();
            sensor.apply(&ae);
            let stream = Stream::open(&nodes.video, w, h)?;
            let t0 = Instant::now();
            let mut n = 0;
            let mut last: Option<Vec<u8>> = None;
            while t0.elapsed() < Duration::from_secs(5) {
                let Some(i) = stream.next(300)? else { continue };
                let raw = stream.data(i);
                n += 1;
                if n > settle {
                    last = Some(raw[..stream.bpl * h as usize].to_vec());
                    break;
                }
                if n % 3 == 0 {
                    ae.update(&stats(raw, w as usize, h as usize, stream.bpl));
                    sensor.apply(&ae);
                }
                stream.queue(i)?;
            }
            let bpl = stream.bpl;
            drop(stream);
            ae_put(&ae);
            let raw = last.ok_or("no frame from the camera")?;
            let dev = Dev::new(&ae);
            Ok((w, h, full_rgba(&raw, w as usize, h as usize, bpl, &dev)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pack 10-bit samples as RAW10
    fn pack(px: &[u16]) -> Vec<u8> {
        let mut out = Vec::new();
        for q in px.chunks(4) {
            let mut low = 0u8;
            for (i, &v) in q.iter().enumerate() {
                out.push((v >> 2) as u8);
                low |= ((v & 3) as u8) << (2 * i);
            }
            out.push(low);
        }
        out
    }

    #[test]
    fn raw10_unpacks() {
        let px = [0u16, 1, 2, 3, 1023, 512, 64, 700];
        let row = pack(&px);
        for (i, &v) in px.iter().enumerate() {
            assert_eq!(raw10(&row, i), v);
        }
    }

    #[test]
    fn grbg_quad_colours() {
        // a red picture: R high, G and B at black
        let (w, h) = (8, 4);
        let mut rows = Vec::new();
        for y in 0..h {
            let row: Vec<u16> = (0..w).map(|x| if y % 2 == 0 && x % 2 == 1 { 900 } else { 64 }).collect();
            rows.extend(pack(&row));
        }
        let ae = Ae { exposure: 100, gain: 1.0, wb: [1.0, 1.0] };
        let dev = Dev::new(&ae);
        let (ow, oh, rgba) = preview_rgba(&rows, w, h, w * 5 / 4, 1, &dev, 0, false);
        assert_eq!((ow, oh), (4, 2));
        assert!(rgba[0] > 200 && rgba[1] < 60 && rgba[2] < 60, "{:?}", &rgba[..4]);
        // every other quad: half across and down, still red
        let (ow, oh, rgba) = preview_rgba(&rows, w, h, w * 5 / 4, 2, &dev, 0, false);
        assert_eq!((ow, oh), (2, 1));
        assert!(rgba[0] > 200 && rgba[1] < 60 && rgba[2] < 60, "{:?}", &rgba[..4]);
        let st = stats(&rows, w, h, w * 5 / 4);
        assert!(st.r > 0.8 && st.g < 0.01 && st.b < 0.01);
    }

    #[test]
    fn preview_turns() {
        assert_eq!(turned_size(4, 2, 90), (2, 4));
        // 180: the first output pixel is the last source pixel
        assert_eq!(src_of(0, 0, 4, 2, 180), (3, 1));
        assert_eq!(src_of(0, 0, 4, 2, 90), (0, 1));
        assert_eq!(src_of(0, 0, 4, 2, 270), (3, 0));
    }

    #[test]
    fn exposure_follows_brightness() {
        let mut ae = Ae { exposure: 500, gain: 1.0, wb: [1.0, 1.0] };
        // too dark: longer
        ae.update(&Stats { r: 0.04, g: 0.04, b: 0.04, clipped: 0.0 });
        assert!(ae.exposure > 500);
        // far too bright and clipped: shorter
        let before = ae.exposure;
        ae.update(&Stats { r: 0.9, g: 0.9, b: 0.9, clipped: 0.3 });
        assert!(ae.exposure < before);
        // in the dark the exposure stops at the longest frame, then the gain rises
        for _ in 0..40 {
            ae.update(&Stats { r: 0.001, g: 0.001, b: 0.001, clipped: 0.0 });
        }
        assert_eq!(ae.exposure, MAX_FRAME_LINES - 8);
        assert!(ae.gain > 1.0 && ae.gain <= MAX_SOFT_GAIN);
        assert_eq!(ae.vblank(972, 28), MAX_FRAME_LINES - 972);
        assert_eq!(Ae { exposure: 100, ..Ae::default() }.vblank(972, 28), 28);
    }

    #[test]
    fn csiphy_from_media_ctl() {
        let p = "- entity 80: smiapp scaler 2-0010 (2 pads, 2 links, 0 routes)\n\tpad1: SOURCE\n\t\t-> \"msm_csiphy0\":0 [ENABLED,IMMUTABLE]\n- entity 83: smiapp binner 2-0010 (2 pads)\n";
        assert_eq!(csiphy_of(p, "smiapp scaler 2-0010").as_deref(), Some("msm_csiphy0"));
        assert_eq!(csiphy_of(p, "smiapp binner 2-0010"), None);
        assert!(is_raw("smia") && !is_raw("imx519"));
    }
}
