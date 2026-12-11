//! Cameras libcamera cannot drive yet: a SMIA sensor on the ccs driver
//! behind the Qualcomm camss (MSM8226, the Lumia 630/635/636). libcamera finds
//! no image format on it (ccs lists no frame sizes), so the pipeline is set
//! here with media-ctl and the frames come raw (10-bit Bayer, packed) from
//! the VFE's RDI output, to be developed here: local-median defect-column
//! concealment, hot-pixel despike, grey-world white balance, colour
//! saturation and a filmic sRGB tone curve.
//!
//! The sensor's analogue gain stays at 1x: above it the column amplifiers
//! show as vertical stripes (a quarter of the signal at 4x, owner's phone
//! 12/12). The brightness comes from the exposure, with a longer frame when
//! needed, then from a gain in software.
//!
//! Preview & video: the sensor bins 2x2 to 1280x960 at 31 fps (width 1296
//! corrupts CSI-2 line framing on this Toshiba 0x0c-563a module, while
//! 1280..1292 are clean and 1280 aligns to 1600 B/line with zero padding);
//! each 2x2 Bayer quad becomes one pixel (640x480). Video recording feeds the
//! turned RGBA frames into GStreamer (appsrc -> openh264enc + AAC -> mp4mux).
//! Photo: full 2592x1944, defect-column concealed, despiked and
//! bilinear-demosaiced. Autofocus: contrast hill-climb through
//! V4L2_CID_FOCUS_ABSOLUTE when the sensor exposes its SMIA built-in actuator.

use std::path::PathBuf;
use std::sync::OnceLock;

/// Black level of the 10-bit data (measured dark pedestal on this sensor ~63.3)
pub const BLACK: f32 = 63.5;
const BLACK_I32: i32 = 64;
const WHITE: f32 = 1023.0;
/// Green mean the exposure aims at, of the range over black
const TARGET: f32 = 0.16;
/// Longest frame for full-size mode, in pixel-array lines (~15.6 fps)
pub const MAX_FRAME_LINES: i32 = 2050;
/// Longest frame for 2x2 binned preview/video (at 2x pixel rate: 1976 = 31 fps, 3950 = 15.6 fps)
pub const MAX_FRAME_LINES_BIN: i32 = 3950;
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
        Ae { exposure: 1200, gain: 2.0, wb: [1.5, 1.6] }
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
    /// Update exposure and gain for `stats` using the default full-size frame limit
    pub fn update(&mut self, st: &Stats) {
        self.update_max(st, MAX_FRAME_LINES);
    }

    /// The next exposure and gain for a frame's `stats`: the exposure first
    /// (the frame grows with it, see vblank), up to `max_lines`, then the gain
    /// in software
    pub fn update_max(&mut self, st: &Stats, max_lines: i32) {
        let max_exp = (max_lines - 8).max(1) as f32;
        let total = self.exposure as f32 * self.gain;
        let mut ratio = if st.g > 0.0005 { TARGET / st.g } else { 4.0 };
        if st.clipped > 0.02 {
            ratio = ratio.min(0.7);
        }
        // a step at most twice up or half down, a little damped
        let ratio = ratio.clamp(0.5, 2.0).powf(0.8);
        let want = (total * ratio).clamp(1.0, max_exp * MAX_SOFT_GAIN);
        let exp = want.min(max_exp).max(1.0);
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

    /// Convert exposure between modes with different line times (e.g. 2x2
    /// binned runs pixel array at 2x rate, so full-res needs half the lines)
    pub fn scaled(&self, factor: f32, max_lines: i32) -> Self {
        let max_exp = (max_lines - 8).max(1) as f32;
        let want = (self.exposure as f32 * self.gain * factor).clamp(1.0, max_exp * MAX_SOFT_GAIN);
        let exp = want.min(max_exp).max(1.0);
        Ae {
            exposure: exp.round() as i32,
            gain: (want / exp).clamp(1.0, MAX_SOFT_GAIN),
            wb: self.wb,
        }
    }

    /// Vertical blanking for the exposure in a mode whose pixel-array height
    /// is `pa_height` lines and whose shortest blanking is `vb_min`
    pub fn vblank(&self, pa_height: i32, vb_min: i32) -> i32 {
        (self.exposure + 8 - pa_height).max(vb_min)
    }
}

/// Lookup from linear (0..1023 over black) to 8-bit sRGB with a small black
/// toe and gentle S-curve contrast to keep shadows clean and cut haze
pub fn gamma_lut() -> &'static [u8; 1024] {
    static LUT: OnceLock<[u8; 1024]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = [0u8; 1024];
        for (i, slot) in t.iter_mut().enumerate() {
            let x = ((i as f32 / 1023.0 - 0.006) / 0.994).clamp(0.0, 1.0);
            let y = if x <= 0.0031308 { x * 12.92 } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 };
            let s = y * y * (3.0 - 2.0 * y);
            let y = y * 0.78 + s * 0.22;
            *slot = (y * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
        t
    })
}

/// Develop parameters: fixed-point Q8 channel multipliers from 10-bit over
/// black to 0..1023 linear, and a saturation boost (the sensor's colours are
/// pale without a colour matrix)
pub struct Dev {
    mul_q8: [i32; 3],
    sat_q8: i32,
    lut: &'static [u8; 1024],
}

impl Dev {
    pub fn new(ae: &Ae) -> Self {
        let k = 1023.0 / (WHITE - BLACK) * ae.gain * 256.0;
        Dev {
            mul_q8: [(k * ae.wb[0]).round() as i32, k.round() as i32, (k * ae.wb[1]).round() as i32],
            sat_q8: 346, // 1.35 * 256
            lut: gamma_lut(),
        }
    }

    /// One pixel from 10-bit integer R, G, B over black
    #[inline(always)]
    fn px_i32(&self, r: i32, g: i32, b: i32) -> [u8; 3] {
        let r = (r * self.mul_q8[0]) >> 8;
        let g = (g * self.mul_q8[1]) >> 8;
        let b = (b * self.mul_q8[2]) >> 8;
        // BT.601 luma in Q8: 77/256 ≈ 0.301, 150/256 ≈ 0.586, 29/256 ≈ 0.113
        let y = (77 * r + 150 * g + 29 * b) >> 8;
        let s = self.sat_q8;
        let rf = (y + (((r - y) * s) >> 8)).clamp(0, 1023) as usize;
        let gf = (y + (((g - y) * s) >> 8)).clamp(0, 1023) as usize;
        let bf = (y + (((b - y) * s) >> 8)).clamp(0, 1023) as usize;
        [self.lut[rf], self.lut[gf], self.lut[bf]]
    }
}

/// The 10-bit sample at column `c` of a packed RAW10 row (four samples
/// in five bytes, the low bits together in the fifth)
#[inline(always)]
fn raw10(row: &[u8], c: usize) -> u16 {
    let base = (c >> 2) * 5;
    let i = c & 3;
    ((row[base + i] as u16) << 2) | ((row[base + 4] as u16 >> (2 * i)) & 3)
}

/// Detect isolated leaky/defect columns from a single frame's per-column
/// means by requiring a column to exceed BOTH its left same-parity median
/// (-6,-4,-2) and its right same-parity median (+2,+4,+6) by `thresh`.
/// Monotonic gradients and edges never trigger, and if >15% of columns
/// trigger (e.g. fine vertical stripes), none are touched.
pub fn detect_defect_cols(col_means: &[f32], thresh: f32) -> Vec<bool> {
    let w = col_means.len();
    let mut bad = vec![false; w];
    if w < 6 {
        return bad;
    }
    let mut count = 0usize;
    for x in 2..w - 2 {
        let mut lnb = [0f32; 3];
        let mut ln = 0usize;
        for d in [-6isize, -4, -2] {
            let nx = x as isize + d;
            if nx >= 0 {
                lnb[ln] = col_means[nx as usize];
                ln += 1;
            }
        }
        let mut rnb = [0f32; 3];
        let mut rn = 0usize;
        for d in [2usize, 4, 6] {
            if x + d < w {
                rnb[rn] = col_means[x + d];
                rn += 1;
            }
        }
        let ls = &mut lnb[..ln];
        ls.sort_by(|a, b| a.total_cmp(b));
        let rs = &mut rnb[..rn];
        rs.sort_by(|a, b| a.total_cmp(b));
        let lmed = ls[ln / 2];
        let rmed = rs[rn / 2];
        if col_means[x] > lmed + thresh && col_means[x] > rmed + thresh {
            bad[x] = true;
            count += 1;
        }
    }
    // Safety guard: never mask a scene full of high-contrast vertical edges
    if count * 100 > w * 15 {
        bad.fill(false);
    }
    bad
}

/// Means of a GRBG frame, every 8th quad (skipping column 0, which has a
/// stuck pixel in 2x2 binning on this module)
pub fn stats(raw: &[u8], w: usize, h: usize, bpl: usize) -> Stats {
    let (mut r, mut g, mut b, mut n, mut clip) = (0i64, 0i64, 0i64, 0u32, 0u32);
    let range = WHITE - BLACK;
    let x0 = if w / 2 > 4 { 1 } else { 0 };
    for y in (0..h / 2).step_by(4) {
        let r0 = &raw[2 * y * bpl..];
        let r1 = &raw[(2 * y + 1) * bpl..];
        for x in (x0..w / 2).step_by(4) {
            let gv = raw10(r0, 2 * x) as i32;
            r += (raw10(r0, 2 * x + 1) as i32 - BLACK_I32).max(0) as i64;
            b += (raw10(r1, 2 * x) as i32 - BLACK_I32).max(0) as i64;
            g += (gv - BLACK_I32).max(0) as i64;
            if gv >= 1015 {
                clip += 1;
            }
            n += 1;
        }
    }
    let n = n.max(1) as f64;
    let k = 1.0 / (n * range as f64);
    Stats { r: (r as f64 * k) as f32, g: (g as f64 * k) as f32, b: (b as f64 * k) as f32, clipped: clip as f32 / n as f32 }
}

/// Contrast focus score in the centre 40% of a GRBG RAW10 frame: sum of
/// horizontal and vertical green gradients, normalised by mean brightness so
/// small exposure shifts do not fool the peak finder.
pub fn focus_score(raw: &[u8], w: usize, h: usize, bpl: usize) -> f32 {
    if w < 16 || h < 16 {
        return 0.0;
    }
    let x0 = ((w * 3 / 10) & !1).max(2);
    let x1 = ((w * 7 / 10) & !1).min(w - 4);
    let y0 = ((h * 3 / 10) & !1).max(2);
    let y1 = ((h * 7 / 10) & !1).min(h - 4);
    let (mut grad, mut sum, mut n) = (0i64, 0i64, 0u32);
    for y in (y0..y1).step_by(4) {
        let r0 = &raw[y * bpl..];
        let r2 = &raw[(y + 2) * bpl..];
        for x in (x0..x1).step_by(4) {
            let g0 = (raw10(r0, x) as i32 - BLACK_I32).max(0);
            let gx = (raw10(r0, x + 2) as i32 - BLACK_I32).max(0);
            let gy = (raw10(r2, x) as i32 - BLACK_I32).max(0);
            grad += ((g0 - gx).abs() + (g0 - gy).abs()) as i64;
            sum += g0 as i64;
            n += 1;
        }
    }
    if n == 0 {
        return 0.0;
    }
    let mean = sum as f64 / n as f64;
    (grad as f64 / (n as f64 * (mean + 4.0))) as f32
}

/// Two-stage contrast autofocus controller (coarse sweep -> fine sweep ->
/// locked with scene-change refocus)
#[derive(Clone, Debug)]
pub struct Af {
    phase: AfPhase,
    /// Focus range on this actuator (0 = far end, ~600 = macro)
    max_pos: i32,
    pub pos: i32,
    best_pos: i32,
    best_score: f32,
    /// Frames left to wait after moving the lens before measuring
    wait: u8,
    /// Frame counter while locked
    hold: u32,
}

#[derive(Clone, Debug, PartialEq)]
enum AfPhase {
    Coarse(usize),
    Fine(Vec<i32>, usize),
    Locked,
}

const AF_COARSE: [i32; 6] = [40, 140, 240, 340, 440, 540];
const AF_SETTLE: u8 = 2;

impl Af {
    pub fn new(initial_pos: Option<i32>, max_pos: i32) -> Self {
        let max_pos = max_pos.clamp(60, 1023);
        let pos = initial_pos.unwrap_or(AF_COARSE[0]).clamp(0, max_pos);
        Af {
            phase: AfPhase::Coarse(0),
            max_pos,
            pos,
            best_pos: pos,
            best_score: -1.0,
            wait: AF_SETTLE,
            hold: 0,
        }
    }

    /// Feed one frame's focus score; returns `Some(new_pos)` whenever the lens
    /// should move to a new position
    pub fn step(&mut self, score: f32) -> Option<i32> {
        if self.wait > 0 {
            self.wait -= 1;
            return None;
        }
        match &self.phase {
            AfPhase::Coarse(idx) => {
                let idx = *idx;
                let cur = AF_COARSE[idx].min(self.max_pos);
                if score > self.best_score {
                    self.best_score = score;
                    self.best_pos = cur;
                }
                if idx + 1 < AF_COARSE.len() {
                    let next = AF_COARSE[idx + 1].min(self.max_pos);
                    self.phase = AfPhase::Coarse(idx + 1);
                    self.pos = next;
                    self.wait = AF_SETTLE;
                    return Some(next);
                }
                // Fine sweep around coarse peak: -60, -30, +30, +60
                let base = self.best_pos;
                let pts: Vec<i32> = [-60, -30, 30, 60]
                    .into_iter()
                    .map(|d| (base + d).clamp(0, self.max_pos))
                    .filter(|&p| p != base)
                    .collect();
                if let Some(&first) = pts.first() {
                    self.phase = AfPhase::Fine(pts, 0);
                    self.pos = first;
                    self.wait = AF_SETTLE;
                    Some(first)
                } else {
                    self.phase = AfPhase::Locked;
                    self.hold = 0;
                    self.pos = self.best_pos;
                    Some(self.best_pos)
                }
            }
            AfPhase::Fine(pts, idx) => {
                let idx = *idx;
                let cur = pts[idx];
                if score > self.best_score {
                    self.best_score = score;
                    self.best_pos = cur;
                }
                if idx + 1 < pts.len() {
                    let next = pts[idx + 1];
                    self.phase = AfPhase::Fine(pts.clone(), idx + 1);
                    self.pos = next;
                    self.wait = AF_SETTLE;
                    Some(next)
                } else {
                    self.phase = AfPhase::Locked;
                    self.hold = 0;
                    self.pos = self.best_pos;
                    self.wait = AF_SETTLE;
                    Some(self.best_pos)
                }
            }
            AfPhase::Locked => {
                self.hold += 1;
                if self.hold == 1 {
                    self.best_score = score;
                    return None;
                }
                if self.hold >= 60 && self.best_score > 0.05 {
                    let diff = (score - self.best_score).abs() / self.best_score;
                    if diff > 0.30 {
                        self.phase = AfPhase::Coarse(0);
                        self.best_score = -1.0;
                        let next = AF_COARSE[0].min(self.max_pos);
                        self.pos = next;
                        self.wait = AF_SETTLE;
                        self.hold = 0;
                        return Some(next);
                    }
                    self.hold = 20;
                }
                None
            }
        }
    }

    pub fn is_locked(&self) -> bool {
        self.phase == AfPhase::Locked
    }
}

/// Output dimensions after turning `w` x `h` by `rot` degrees clockwise
fn turned_size(w: usize, h: usize, rot: u32) -> (usize, usize) {
    if rot % 180 == 90 { (h, w) } else { (w, h) }
}

/// Source pixel for output (x, y) after `rot` clockwise
#[inline]
#[cfg(test)]
fn src_of(x: usize, y: usize, w: usize, h: usize, rot: u32) -> (usize, usize) {
    match rot % 360 {
        90 => (y, h - 1 - x),
        180 => (w - 1 - x, h - 1 - y),
        270 => (w - 1 - y, x),
        _ => (x, y),
    }
}

/// Destination (ox, oy) in an `ow` x `oh` output for source (sx, sy) after
/// `rot` clockwise and optional horizontal mirror
#[inline(always)]
fn dst_of(sx: usize, sy: usize, sw: usize, sh: usize, rot: u32, mirror: bool) -> (usize, usize) {
    let (ox, oy, ow) = match rot % 360 {
        90 => (sh - 1 - sy, sx, sh),
        180 => (sw - 1 - sx, sh - 1 - sy, sw),
        270 => (sy, sw - 1 - sx, sh),
        _ => (sx, sy, sw),
    };
    (if mirror { ow - 1 - ox } else { ox }, oy)
}

/// The preview picture: one RGBA pixel for every `step`th 2x2 quad
/// across and down, turned `rot` clockwise and mirrored for the screen
pub fn preview_rgba(raw: &[u8], w: usize, h: usize, bpl: usize, step: usize, dev: &Dev, rot: u32, mirror: bool) -> (u32, u32, Vec<u8>) {
    preview_rgba_ex(raw, w, h, bpl, step, dev, rot, mirror, false)
}

/// Single-pass fixed-point preview development, writing directly into the
/// rotated/mirrored RGBA buffer. `skip_left` masks the stuck leftmost quad
/// that appears in 2x2 binning mode on the Toshiba 0x0c-563a sensor.
pub fn preview_rgba_ex(raw: &[u8], w: usize, h: usize, bpl: usize, step: usize, dev: &Dev, rot: u32, mirror: bool, skip_left: bool) -> (u32, u32, Vec<u8>) {
    let step = step.max(1);
    let (sw, sh) = (w / 2 / step, h / 2 / step);
    let (ow, oh) = turned_size(sw, sh, rot);
    let mut rgba = vec![255u8; ow * oh * 4];
    for sy in 0..sh {
        let r0 = &raw[2 * sy * step * bpl..];
        let r1 = &raw[(2 * sy * step + 1) * bpl..];
        for sx in 0..sw {
            let src_x = if skip_left && sx == 0 && sw > 1 { 1 } else { sx };
            let c = 2 * src_x * step;
            let g1 = (raw10(r0, c) as i32 - BLACK_I32).max(0);
            let r = (raw10(r0, c + 1) as i32 - BLACK_I32).max(0);
            let b = (raw10(r1, c) as i32 - BLACK_I32).max(0);
            let g2 = (raw10(r1, c + 1) as i32 - BLACK_I32).max(0);
            let p = dev.px_i32(r, (g1 + g2) >> 1, b);
            let (ox, oy) = dst_of(sx, sy, sw, sh, rot, mirror);
            let d = (oy * ow + ox) * 4;
            rgba[d] = p[0];
            rgba[d + 1] = p[1];
            rgba[d + 2] = p[2];
        }
    }
    (ow as u32, oh as u32, rgba)
}

/// Full-size GRBG demosaic with automatic single-frame defect-column
/// concealment (local-median R/B FPN detector) and isolated hot-pixel despike
pub fn full_rgba(raw: &[u8], w: usize, h: usize, bpl: usize, dev: &Dev) -> Vec<u8> {
    let mut v = vec![0i16; w * h];
    let mut even_sum = vec![0u64; w];
    let mut odd_sum = vec![0u64; w];
    for y in 0..h {
        let row = &raw[y * bpl..];
        let ro = y * w;
        let sums = if y & 1 == 0 { &mut even_sum } else { &mut odd_sum };
        for bx in 0..w / 4 {
            let p = bx * 5;
            let lo = row[p + 4] as u16;
            let x = bx * 4;
            let s0 = ((row[p] as u16) << 2) | (lo & 3);
            let s1 = ((row[p + 1] as u16) << 2) | ((lo >> 2) & 3);
            let s2 = ((row[p + 2] as u16) << 2) | ((lo >> 4) & 3);
            let s3 = ((row[p + 3] as u16) << 2) | ((lo >> 6) & 3);
            sums[x] += s0 as u64;
            sums[x + 1] += s1 as u64;
            sums[x + 2] += s2 as u64;
            sums[x + 3] += s3 as u64;
            v[ro + x] = (s0 as i32 - BLACK_I32).max(0) as i16;
            v[ro + x + 1] = (s1 as i32 - BLACK_I32).max(0) as i16;
            v[ro + x + 2] = (s2 as i32 - BLACK_I32).max(0) as i16;
            v[ro + x + 3] = (s3 as i32 - BLACK_I32).max(0) as i16;
        }
        for x in (w / 4 * 4)..w {
            let s = raw10(row, x);
            sums[x] += s as u64;
            v[ro + x] = (s as i32 - BLACK_I32).max(0) as i16;
        }
    }
    // Conceal leaky R/B defect columns detected by local same-colour median
    let pairs = (h / 2).max(1) as f32;
    let even_m: Vec<f32> = even_sum.into_iter().map(|s| s as f32 / pairs).collect();
    let odd_m: Vec<f32> = odd_sum.into_iter().map(|s| s as f32 / pairs).collect();
    let bad_even = detect_defect_cols(&even_m, 0.8);
    let bad_odd = detect_defect_cols(&odd_m, 0.8);
    for y in 0..h {
        let bad = if y & 1 == 0 { &bad_even } else { &bad_odd };
        let ro = y * w;
        for x in 0..w {
            if !bad[x] {
                continue;
            }
            let mut xl = x as isize - 2;
            while xl >= 0 && bad[xl as usize] {
                xl -= 2;
            }
            let mut xr = x + 2;
            while xr < w && bad[xr] {
                xr += 2;
            }
            v[ro + x] = match (xl >= 0, xr < w) {
                (true, true) => ((v[ro + xl as usize] as i32 + v[ro + xr] as i32) >> 1) as i16,
                (true, false) => v[ro + xl as usize],
                (false, true) => v[ro + xr],
                (false, false) => v[ro + x],
            };
        }
    }
    // Despike isolated hot pixels against their 4 same-colour neighbours
    if w >= 5 && h >= 5 {
        let mut clean = v.clone();
        for y in 2..h - 2 {
            let ro = y * w;
            let r_up = (y - 2) * w;
            let r_dn = (y + 2) * w;
            for x in 2..w - 2 {
                let c = v[ro + x] as i32;
                let a = v[ro + x - 2] as i32;
                let b = v[ro + x + 2] as i32;
                let d = v[r_up + x] as i32;
                let e = v[r_dn + x] as i32;
                let mx = a.max(b).max(d.max(e));
                if c > mx + 6 && c > (mx * 3) / 2 + 4 {
                    clean[ro + x] = ((a + b + d + e) >> 2) as i16;
                }
            }
        }
        v = clean;
    }
    let at = |x: isize, y: isize| -> i32 {
        let x = x.clamp(0, w as isize - 1) as usize;
        let y = y.clamp(0, h as isize - 1) as usize;
        v[y * w + x] as i32
    };
    let mut out = vec![255u8; w * h * 4];
    for y in 0..h {
        let ro = y * w;
        let out_row = &mut out[ro * 4..(ro + w) * 4];
        if y > 0 && y + 1 < h {
            let r_up = (y - 1) * w;
            let r_dn = (y + 1) * w;
            let odd_y = y & 1 != 0;
            // Fast interior loop without clamping
            for x in 1..w - 1 {
                let c = v[ro + x] as i32;
                let l = v[ro + x - 1] as i32;
                let r_nb = v[ro + x + 1] as i32;
                let u = v[r_up + x] as i32;
                let dn = v[r_dn + x] as i32;
                let odd_x = x & 1 != 0;
                let (rv, gv, bv) = if !odd_y {
                    if !odd_x {
                        ((l + r_nb) >> 1, c, (u + dn) >> 1)
                    } else {
                        let diag = (v[r_up + x - 1] as i32 + v[r_up + x + 1] as i32 + v[r_dn + x - 1] as i32 + v[r_dn + x + 1] as i32) >> 2;
                        (c, (l + r_nb + u + dn) >> 2, diag)
                    }
                } else if !odd_x {
                    let diag = (v[r_up + x - 1] as i32 + v[r_up + x + 1] as i32 + v[r_dn + x - 1] as i32 + v[r_dn + x + 1] as i32) >> 2;
                    (diag, (l + r_nb + u + dn) >> 2, c)
                } else {
                    ((u + dn) >> 1, c, (l + r_nb) >> 1)
                };
                let p = dev.px_i32(rv, gv, bv);
                let d = x * 4;
                out_row[d] = p[0];
                out_row[d + 1] = p[1];
                out_row[d + 2] = p[2];
            }
            for x in [0, w - 1] {
                let (xi, yi) = (x as isize, y as isize);
                let c = at(xi, yi);
                let cross = (at(xi - 1, yi) + at(xi + 1, yi) + at(xi, yi - 1) + at(xi, yi + 1)) >> 2;
                let diag = (at(xi - 1, yi - 1) + at(xi + 1, yi - 1) + at(xi - 1, yi + 1) + at(xi + 1, yi + 1)) >> 2;
                let horiz = (at(xi - 1, yi) + at(xi + 1, yi)) >> 1;
                let vert = (at(xi, yi - 1) + at(xi, yi + 1)) >> 1;
                let (rv, gv, bv) = match (y & 1, x & 1) {
                    (0, 0) => (horiz, c, vert),
                    (0, _) => (c, cross, diag),
                    (_, 0) => (diag, cross, c),
                    _ => (vert, c, horiz),
                };
                let p = dev.px_i32(rv, gv, bv);
                let d = x * 4;
                out_row[d] = p[0];
                out_row[d + 1] = p[1];
                out_row[d + 2] = p[2];
            }
        } else {
            let yi = y as isize;
            for x in 0..w {
                let xi = x as isize;
                let c = at(xi, yi);
                let cross = (at(xi - 1, yi) + at(xi + 1, yi) + at(xi, yi - 1) + at(xi, yi + 1)) >> 2;
                let diag = (at(xi - 1, yi - 1) + at(xi + 1, yi - 1) + at(xi - 1, yi + 1) + at(xi + 1, yi + 1)) >> 2;
                let horiz = (at(xi - 1, yi) + at(xi + 1, yi)) >> 1;
                let vert = (at(xi, yi - 1) + at(xi, yi + 1)) >> 1;
                let (rv, gv, bv) = match (y & 1, x & 1) {
                    (0, 0) => (horiz, c, vert),
                    (0, _) => (c, cross, diag),
                    (_, 0) => (diag, cross, c),
                    _ => (vert, c, horiz),
                };
                let p = dev.px_i32(rv, gv, bv);
                let d = x * 4;
                out_row[d] = p[0];
                out_row[d + 1] = p[1];
                out_row[d + 2] = p[2];
            }
        }
    }
    out
}

/// The sensor's media entities and device nodes
#[derive(Clone, Debug, PartialEq)]
pub struct Nodes {
    pub media: PathBuf,
    pub video: PathBuf,
    /// The pixel array subdevice: exposure, blanking and built-in AF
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
    use std::path::Path;
    use crate::camera::Rec;
    use crate::media;
    use gstreamer as gst;
    use gstreamer::prelude::*;
    use gstreamer_app as gst_app;
    use std::fs::File;
    use std::os::fd::AsRawFd;
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    // 2x2 binning to 1280x960 runs cleanly at 31.25 fps (1600 B/line, 16-byte
    // aligned; width 1296 corrupts CSI-2 line framing on this sensor). Each
    // 2x2 Bayer quad gives one RGB pixel -> 640x480 preview and video.
    const PREVIEW: (u32, u32, u32) = (1280, 960, 2);
    const PREVIEW_STEP: usize = 1;
    const PHOTO: (u32, u32, u32) = (PHOTO_SIZE.0, PHOTO_SIZE.1, 1);

    static AE: Mutex<Option<Ae>> = Mutex::new(None);
    static AF_POS: Mutex<Option<i32>> = Mutex::new(None);

    fn ae_get() -> Ae {
        AE.lock().ok().and_then(|a| a.clone()).unwrap_or_default()
    }

    fn ae_put(a: &Ae) {
        if let Ok(mut g) = AE.lock() {
            *g = Some(a.clone());
        }
    }

    fn af_get() -> Option<i32> {
        AF_POS.lock().ok().and_then(|g| *g)
    }

    fn af_put(pos: i32) {
        if let Ok(mut g) = AF_POS.lock() {
            *g = Some(pos);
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
    const CID_FOCUS_ABSOLUTE: u32 = 0x009a_090a;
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
        pa_height: i32,
        vb_min: i32,
        applied: (i32, i32),
        focus_max: Option<i32>,
    }

    impl Sensor {
        fn open(nodes: &Nodes) -> Result<Self, String> {
            let f = std::fs::OpenOptions::new().read(true).write(true).open(&nodes.sensor).map_err(|e| format!("{}: {e}", nodes.sensor.display()))?;
            let _ = set_ctrl(&f, CID_TEST_PATTERN, 0);
            let gmin = query(&f, CID_ANALOGUE_GAIN).map(|q| q.0).unwrap_or(66);
            let _ = set_ctrl(&f, CID_ANALOGUE_GAIN, gmin);
            let _ = set_ctrl(&f, CID_DIGITAL_GAIN, 256);
            let vb_min = query(&f, CID_VBLANK).map(|q| q.0).unwrap_or(28);
            let focus_max = query(&f, CID_FOCUS_ABSOLUTE).map(|q| q.1);
            Ok(Sensor { f, pa_height: nodes.native.1 as i32, vb_min, applied: (-1, -1), focus_max })
        }

        fn apply(&mut self, ae: &Ae) {
            let vb = ae.vblank(self.pa_height, self.vb_min);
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

        fn set_focus(&self, pos: i32) {
            if let Some(max) = self.focus_max {
                let _ = set_ctrl(&self.f, CID_FOCUS_ABSOLUTE, pos.clamp(0, max));
            }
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
        let links = format!(
            "\"{}\":1->\"msm_csid0\":0[1],\"msm_csid0\":1->\"msm_ispif0\":0[1],\"msm_ispif0\":1->\"msm_vfe0_rdi0\":0[1]",
            nodes.csiphy
        );
        let (bw, bh) = (nw / bin, nh / bin);
        let (l, t) = ((bw - w) / 4 * 2, (bh - h) / 4 * 2);
        let fmt = format!("fmt:SGRBG10_1X10/{w}x{h} field:none");
        let pads = format!(
            "\"{}\":0[compose:(0,0)/{bw}x{bh}],\"{}\":1[fmt:SGRBG10_1X10/{bw}x{bh}],\"{}\":0[crop:({l},{t})/{w}x{h}],\"{}\":0[{fmt}],\"msm_csid0\":0[{fmt}],\"msm_ispif0\":0[{fmt}],\"msm_vfe0_rdi0\":0[{fmt}]",
            nodes.binner, nodes.binner, nodes.scaler, nodes.csiphy
        );
        media_ctl(nodes, &["-r", "-l", &links, "-V", &pads])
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

    /// GStreamer MP4 encoder fed with developed RGBA frames from the V4L2 loop
    struct Recorder {
        pipe: gst::Pipeline,
        src: gst_app::AppSrc,
        rot: u32,
        finished: bool,
    }

    fn gst_make(name: &str) -> Result<gst::Element, String> {
        gst::ElementFactory::make(name).build().map_err(|_| format!("GStreamer element {name} missing"))
    }

    impl Recorder {
        fn start(rec: &Rec, sw: usize, sh: usize) -> Result<Self, String> {
            if !media::gst_ready() {
                return Err("GStreamer not available".into());
            }
            let (rw, rh) = turned_size(sw, sh, rec.rot);
            let pipe = gst::Pipeline::new();
            let caps = gst::Caps::builder("video/x-raw")
                .field("format", "RGBA")
                .field("width", rw as i32)
                .field("height", rh as i32)
                .build();
            let src = gst_app::AppSrc::builder()
                .caps(&caps)
                .is_live(true)
                .do_timestamp(true)
                .format(gst::Format::Time)
                .build();
            let q = gst_make("queue")?;
            q.set_property_from_str("leaky", "downstream");
            q.set_property("max-size-buffers", 8u32);
            let conv = gst_make("videoconvert")?;
            let i420 = gst_make("capsfilter")?;
            i420.set_property("caps", gst::Caps::builder("video/x-raw").field("format", "I420").build());
            let enc = gst_make("openh264enc")?;
            enc.set_property("bitrate", 3_000_000u32);
            enc.set_property_from_str("complexity", "low");
            let parse = gst_make("h264parse")?;
            let mux = gst_make("mp4mux")?;
            let file = gst_make("filesink")?;
            file.set_property("location", rec.path.to_string_lossy().to_string());
            pipe.add_many([src.upcast_ref(), &q, &conv, &i420, &enc, &parse, &mux, &file]).map_err(|e| e.to_string())?;
            gst::Element::link_many([src.upcast_ref(), &q, &conv, &i420, &enc, &parse, &mux]).map_err(|e| e.to_string())?;
            mux.link(&file).map_err(|e| e.to_string())?;
            if rec.audio {
                let asrc = gst_make("alsasrc")?;
                let aconv = gst_make("audioconvert")?;
                let ares = gst_make("audioresample")?;
                let acaps = gst_make("capsfilter")?;
                acaps.set_property("caps", gst::Caps::builder("audio/x-raw").field("rate", 48000i32).field("channels", 1i32).build());
                let aq = gst_make("queue")?;
                let aenc = gst_make("fdkaacenc").or_else(|_| gst_make("avenc_aac"))?;
                pipe.add_many([&asrc, &aconv, &ares, &acaps, &aq, &aenc]).map_err(|e| e.to_string())?;
                gst::Element::link_many([&asrc, &aconv, &ares, &acaps, &aq, &aenc, &mux]).map_err(|e| e.to_string())?;
            }
            pipe.set_state(gst::State::Playing).map_err(|e| format!("recorder did not start: {e}"))?;
            Ok(Recorder { pipe, src, rot: rec.rot, finished: false })
        }

        fn push(&self, rgba: Vec<u8>) {
            let buf = gst::Buffer::from_slice(rgba);
            let _ = self.src.push_buffer(buf);
        }

        fn error(&self) -> Option<String> {
            let bus = self.pipe.bus()?;
            while let Some(msg) = bus.pop() {
                if let gst::MessageView::Error(e) = msg.view() {
                    return Some(format!("{} ({})", e.error(), e.debug().map(|d| d.to_string()).unwrap_or_default()));
                }
            }
            None
        }

        fn finish(&mut self) {
            if self.finished {
                return;
            }
            self.finished = true;
            let _ = self.src.end_of_stream();
            self.pipe.send_event(gst::event::Eos::new());
            if let Some(bus) = self.pipe.bus() {
                let _ = bus.timed_pop_filtered(gst::ClockTime::from_seconds(5), &[gst::MessageType::Eos, gst::MessageType::Error]);
            }
            let _ = self.pipe.set_state(gst::State::Null);
        }
    }

    impl Drop for Recorder {
        fn drop(&mut self) {
            if !self.finished {
                let _ = self.pipe.set_state(gst::State::Null);
            }
        }
    }

    /// The running preview (and optional recording): a thread with the stream
    pub struct Preview {
        stop: Arc<AtomicBool>,
        th: Option<std::thread::JoinHandle<()>>,
        err: Arc<Mutex<Option<String>>>,
        rec: Option<Arc<Mutex<Recorder>>>,
    }

    impl Preview {
        pub fn start<F>(nodes: &Nodes, rot: u32, mirror: bool, rec: Option<Rec>, on_frame: F) -> Result<Self, String>
        where
            F: Fn(u32, u32, Vec<u8>) + Send + Sync + 'static,
        {
            let (w, h, bin) = PREVIEW;
            let sw = w as usize / 2 / PREVIEW_STEP;
            let sh = h as usize / 2 / PREVIEW_STEP;
            let recorder = match &rec {
                Some(r) => Some(Arc::new(Mutex::new(Recorder::start(r, sw, sh)?))),
                None => None,
            };
            set_mode(nodes, w, h, bin)?;
            let mut sensor = Sensor::open(nodes)?;
            let mut ae = ae_get();
            sensor.apply(&ae);
            let mut af = sensor.focus_max.map(|mx| {
                let a = Af::new(af_get(), mx.min(640));
                sensor.set_focus(a.pos);
                a
            });
            let stream = Stream::open(&nodes.video, w, h)?;
            let stop = Arc::new(AtomicBool::new(false));
            let err = Arc::new(Mutex::new(None));
            let (stop2, err2) = (stop.clone(), err.clone());
            let rec2 = recorder.clone();
            let skip_left = bin > 1;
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
                        let (ow, oh, rgba) = preview_rgba_ex(raw, w as usize, h as usize, bpl, PREVIEW_STEP, &dev, rot, mirror, skip_left);
                        if let Some(ref r_arc) = rec2 {
                            if let Ok(r) = r_arc.lock() {
                                if !mirror && r.rot == rot {
                                    r.push(rgba.clone());
                                } else {
                                    let (_, _, rec_rgba) = preview_rgba_ex(raw, w as usize, h as usize, bpl, PREVIEW_STEP, &dev, r.rot, false, skip_left);
                                    r.push(rec_rgba);
                                }
                            }
                        }
                        n += 1;
                        // the sensor takes a new exposure two frames later
                        if n % 3 == 0 {
                            ae.update_max(&stats(raw, w as usize, h as usize, bpl), MAX_FRAME_LINES_BIN);
                            sensor.apply(&ae);
                            ae_put(&ae);
                        }
                        // Contrast autofocus (wait a few frames for initial AE)
                        if n >= 6 {
                            if let Some(ref mut a) = af {
                                let sc = focus_score(raw, w as usize, h as usize, bpl);
                                if let Some(next_pos) = a.step(sc) {
                                    sensor.set_focus(next_pos);
                                    af_put(next_pos);
                                }
                            }
                        }
                        on_frame(ow, oh, rgba);
                    }
                    let _ = stream.queue(i);
                }
                ae_put(&ae);
                if let Some(ref a) = af {
                    af_put(a.pos);
                }
                drop(stream);
            });
            Ok(Preview { stop, th: Some(th), err, rec: recorder })
        }

        pub fn error(&self) -> Option<String> {
            if let Some(e) = self.err.lock().ok()?.clone() {
                return Some(e);
            }
            self.rec.as_ref()?.lock().ok()?.error()
        }

        pub fn finish(mut self) {
            self.halt();
            if let Some(r) = self.rec.take() {
                if let Ok(mut g) = r.lock() {
                    g.finish();
                }
            }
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
            let mut sensor = Sensor::open(nodes)?;
            if let Some(pos) = af_get() {
                sensor.set_focus(pos);
            }
            // Convert binned preview exposure (2x pixel rate) to full-res lines
            let mut ae = ae_get().scaled(0.5, MAX_FRAME_LINES);
            sensor.apply(&ae);
            let stream = Stream::open(&nodes.video, w, h)?;
            let bpl = stream.bpl;
            let t0 = Instant::now();
            let mut n = 0;
            let mut last: Option<Vec<u8>> = None;
            while t0.elapsed() < Duration::from_secs(5) {
                let Some(i) = stream.next(300)? else { continue };
                let raw = stream.data(i);
                n += 1;
                if n > settle {
                    last = Some(raw[..bpl * h as usize].to_vec());
                    break;
                }
                if n % 3 == 0 {
                    ae.update_max(&stats(raw, w as usize, h as usize, bpl), MAX_FRAME_LINES);
                    sensor.apply(&ae);
                }
                stream.queue(i)?;
            }
            drop(stream);
            // Convert exposure back to 2x2 binned line units for the next preview
            ae_put(&ae.scaled(2.0, MAX_FRAME_LINES_BIN));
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
    fn preview_skip_left_hides_stuck_quad() {
        // column 0..1 stuck bright, rest dark
        let (w, h) = (8, 4);
        let mut rows = Vec::new();
        for _y in 0..h {
            let row: Vec<u16> = (0..w).map(|x| if x < 2 { 1000 } else { 64 }).collect();
            rows.extend(pack(&row));
        }
        let ae = Ae { exposure: 100, gain: 1.0, wb: [1.0, 1.0] };
        let dev = Dev::new(&ae);
        let (_, _, rgba) = preview_rgba_ex(&rows, w, h, w * 5 / 4, 1, &dev, 0, false, true);
        assert_eq!(&rgba[..3], &[0, 0, 0]);
    }

    #[test]
    fn preview_turns() {
        assert_eq!(turned_size(4, 2, 90), (2, 4));
        // Verify dst_of is the exact inverse of src_of for every rotation
        for rot in [0, 90, 180, 270] {
            let (ow, oh) = turned_size(4, 2, rot);
            for oy in 0..oh {
                for ox in 0..ow {
                    let (sx, sy) = src_of(ox, oy, 4, 2, rot);
                    assert_eq!(dst_of(sx, sy, 4, 2, rot, false), (ox, oy), "rot {rot}");
                }
            }
        }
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
        assert_eq!(ae.vblank(1948, 28), MAX_FRAME_LINES - 1948);
        assert_eq!(Ae { exposure: 100, ..Ae::default() }.vblank(1948, 28), 28);
        // scaling between 2x2 binned and full-res halves exposure lines
        let full = Ae { exposure: 1000, gain: 1.0, wb: [1.5, 1.6] }.scaled(0.5, MAX_FRAME_LINES);
        assert_eq!(full.exposure, 500);
        assert!((full.gain - 1.0).abs() < 1e-3);
    }

    #[test]
    fn full_rgba_hides_defect_column_and_hot_pixel() {
        let (w, h) = (16, 8);
        let bpl = w * 5 / 4;
        // Smooth horizontal brightness gradient + leaky blue column at x=6 + isolated hot green pixel at (10, 4)
        let mut lit = Vec::new();
        for y in 0..h {
            let row: Vec<u16> = (0..w)
                .map(|x| {
                    let base = 160 + (x as u16) * 2;
                    if y % 2 == 1 && x == 6 {
                        base + 120
                    } else if y == 4 && x == 10 {
                        base + 300
                    } else {
                        base
                    }
                })
                .collect();
            lit.extend(pack(&row));
        }
        let ae = Ae { exposure: 100, gain: 1.0, wb: [1.0, 1.0] };
        let dev = Dev::new(&ae);
        let rgba = full_rgba(&lit, w, h, bpl, &dev);
        // Defect blue column at (6, 3) should match clean grey neighbours (no blue spike)
        let d = (3 * w + 6) * 4;
        assert!((rgba[d + 2] as i32 - rgba[d + 1] as i32).abs() <= 6, "defect col leaked: {:?}", &rgba[d..d + 4]);
        // Isolated hot green pixel at (10, 4) should be despiked back to grey
        let hpx = (4 * w + 10) * 4;
        assert!((rgba[hpx + 1] as i32 - rgba[hpx] as i32).abs() <= 6, "hot px leaked: {:?}", &rgba[hpx..hpx + 4]);
    }

    #[test]
    fn af_finds_sharpness_peak() {
        let mut af = Af::new(None, 640);
        // Synthetic lens whose true focus peak is at position 310
        let synth = |p: i32| 1.0 / (1.0 + ((p - 310) as f32 / 80.0).powi(2));
        let mut cur = af.pos;
        for _ in 0..40 {
            if let Some(next) = af.step(synth(cur)) {
                cur = next;
            }
            if af.is_locked() {
                break;
            }
        }
        assert!(af.is_locked());
        assert!((af.pos - 310).abs() <= 30, "af settled at {}", af.pos);
    }

    #[test]
    fn csiphy_from_media_ctl() {
        let p = "- entity 80: smiapp scaler 2-0010 (2 pads, 2 links, 0 routes)\n\tpad1: SOURCE\n\t\t-> \"msm_csiphy0\":0 [ENABLED,IMMUTABLE]\n- entity 83: smiapp binner 2-0010 (2 pads)\n";
        assert_eq!(csiphy_of(p, "smiapp scaler 2-0010").as_deref(), Some("msm_csiphy0"));
        assert_eq!(csiphy_of(p, "smiapp binner 2-0010"), None);
        assert!(is_raw("smia") && !is_raw("imx519"));
    }
}
