//! Cameras libcamera cannot drive yet: a SMIA sensor on the ccs driver
//! behind the Qualcomm camss (MSM8226, the Lumia 630/635/636). libcamera finds
//! no image format on it (ccs lists no frame sizes), so the pipeline is set
//! here with media-ctl and the frames come raw (10-bit Bayer, packed) from
//! the VFE's RDI output, to be developed here:
//!
//! - Sensor OTP NVM calibration (factory 9x7x4 lens shading tables for
//!   Daylight and Tungsten illuminants + Planckian white-balance locus)
//! - Online multi-frame burst merge with per-pixel motion rejection in low
//!   light (zero ghosting when moving, +6 dB photon SNR when steady)
//! - Hot & cold pixel despiking + outlier R/B column concealment
//! - Malvar-He-Cutler 5x5 gradient-corrected linear demosaicing
//! - Neutral-weighted AWB constrained to the sensor's factory Planckian locus
//! - Optical veiling-glare subtraction, calibrated white-preserving 3x3 CCM,
//!   smooth highlight roll-off, and filmic sRGB tone curve
//! - Fast O(N) edge-preserving guided-filter chroma & luma denoising +
//!   thresholded luminance unsharp masking
//! - Tenengrad squared-gradient contrast autofocus with parabolic peak fitting
//!
//! The sensor's analogue gain stays at 1x: above it the column amplifiers on
//! this Toshiba 0x0c-563a module develop severe R/B column FPN. Brightness
//! comes from real exposure time (up to 4800 lines ~150 ms + 4-frame burst
//! for stills), then software gain only when strictly necessary.
//!
//! Preview & video: the sensor bins 2x2 to 1280x960 at 31 fps (width 1296
//! corrupts CSI-2 line framing on this module, while 1280 aligns to 1600
//! B/line with zero padding); each 2x2 Bayer quad becomes one pixel (640x480)
//! with precomputed Q8 LSC and fixed-point 3x3 CCM.

use std::path::PathBuf;
use std::sync::OnceLock;

/// Black level of the 10-bit data (measured dark pedestal on this sensor ~63.3)
pub const BLACK: f32 = 63.3;
const BLACK_I32: i32 = 63;
const WHITE: f32 = 1023.0;
/// Green mean the preview exposure aims at, of the range over black
const TARGET: f32 = 0.16;
/// Default full-size frame line limit (~15.6 fps; kept for compatibility)
pub const MAX_FRAME_LINES: i32 = 2050;
/// Longest frame for full-res still photos (~207 ms at 84.48 MHz pixel rate)
pub const MAX_FRAME_LINES_STILL: i32 = 6400;
/// Longest frame for full-res night-mode still photos (~2.01 s at 84.48 MHz pixel rate;
/// `vblank = 60052` stays safely inside the sensor's `63587` hardware limit)
pub const MAX_FRAME_LINES_STILL_NIGHT: i32 = 62000;
/// Longest frame for 2x2 binned preview/video (at 2x pixel rate: 1976 = 31 fps, 3950 = 15.6 fps)
pub const MAX_FRAME_LINES_BIN: i32 = 3950;
const MAX_SOFT_GAIN: f32 = 6.0;
/// Maximum total gain for VFE 4.0 HW-ISP preview (realized via sensor 10-bit digital_gain + VFE WB gain)
const MAX_HW_GAIN_PREVIEW: f32 = 8.0;
/// Maximum total gain for VFE 4.0 HW-ISP 5 MP stills (sensor digital_gain + VFE WB + post-burst GPU lift)
const MAX_HW_GAIN_STILL: f32 = 12.0;
/// A photo: the sensor's 2600x1948 less a few columns for the scaler's
/// limit (2596 wide at most) and the even crop
pub const PHOTO_SIZE: (u32, u32) = (2592, 1944);

/// White-preserving 3x3 colour correction matrix calibrated for the Toshiba
/// 0x0c-563a Bayer CFA (each row sums to 1.00 so neutral greys stay neutral)
const CCM: [[f32; 3]; 3] = [
    [1.92, -0.56, -0.36],
    [-0.35, 1.48, -0.13],
    [-0.12, -0.75, 1.87],
];

/// Fast LUT for `x^0.85` on `x in [0.5, 5.5]` (512 entries, linear interpolation).
/// Eliminates millions of soft-libm `powf` calls on ARMv7 during LSC.
#[inline(always)]
fn pow085_lut() -> &'static [f32; 513] {
    static LUT: OnceLock<[f32; 513]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut a = [0.0f32; 513];
        for (i, slot) in a.iter_mut().enumerate() {
            let v = 0.5 + (i as f32) * (5.0 / 512.0);
            *slot = v.powf(0.85);
        }
        a
    })
}

#[inline(always)]
fn pow085_with_lut(t: &[f32; 513], x: f32) -> f32 {
    if x <= 0.5 {
        return x.max(0.0).powf(0.85);
    }
    if x >= 5.5 {
        return x.powf(0.85);
    }
    let f = (x - 0.5) * (512.0 / 5.0);
    let i = (f as usize).min(511);
    let frac = f - i as f32;
    t[i] + (t[i + 1] - t[i]) * frac
}

fn pow085_fast(x: f32) -> f32 {
    pow085_with_lut(pow085_lut(), x)
}

/// Fast 2049-entry `u16` LUT (4 KB — fits easily inside Cortex-A7 32 KB L1 D-cache!)
/// for `filmic_srgb(x)` covering `x in [0.0, 1.6]`.
/// Bakes highlight roll-off, sRGB gamma, and 24% filmic S-curve into a single
/// table lookup (eliminates 15M `powf`/`exp` calls per 5 MP still on ARMv7!).
#[inline(always)]
fn filmic_srgb_lut() -> &'static [u16; 2049] {
    static LUT: OnceLock<[u16; 2049]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut a = [0u16; 2049];
        for (i, slot) in a.iter_mut().enumerate() {
            let mut v = (i as f32) * (1.6 / 2048.0);
            if v > 0.85 {
                v = 0.85 + 0.15 * (1.0 - (-(v - 0.85) / 0.15).exp());
            }
            v = v.min(1.0);
            let y = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
            let s = y * y * (3.0 - 2.0 * y);
            let out = (y * 0.76 + s * 0.24).clamp(0.0, 1.0);
            *slot = (out * 65535.0 + 0.5) as u16;
        }
        a
    })
}

#[inline(always)]
fn filmic_srgb_with_lut(t: &[u16; 2049], x: f32) -> f32 {
    let c = x.max(0.0).min(1.6);
    let idx = (c * (2048.0 / 1.6) + 0.5) as usize;
    t[idx.min(2048)] as f32 * (1.0 / 65535.0)
}

/// Fixed-point Q8 version of `CCM` for single-pass preview development
/// (each row sums to 256)
const CCM_Q8: [[i32; 3]; 3] = [
    [492, -143, -93],
    [-90, 379, -33],
    [-31, -192, 479],
];

/// Factory OTP NVM calibration decoded from a Nokia/Toshiba SMIA sensor
/// (`/sys/class/video4linux/<subdev>/device/nvm`, 1088 bytes).
/// Contains two 9x7x4 lens-shading illumination grids (Daylight & Tungsten)
/// in channel order `[R, Gr, B, Gb]` and their pedestal-corrected white-balance
/// reference gains `[R/G_inv, B/G_inv]` defining the sensor's Planckian locus.
#[derive(Clone, Debug)]
pub struct NvmCal {
    /// Daylight (Grid 1) 7x9x4 relative illumination table (`[row][col][ch]`)
    pub lsc_d: [[[f32; 4]; 9]; 7],
    /// Tungsten (Grid 2) 7x9x4 relative illumination table (`[row][col][ch]`)
    pub lsc_a: [[[f32; 4]; 9]; 7],
    /// Factory Daylight WB gains `(r_gain, b_gain)` after black-pedestal removal
    pub wb_d: [f32; 2],
    /// Factory Tungsten WB gains `(r_gain, b_gain)` after black-pedestal removal
    pub wb_a: [f32; 2],
    /// Optional VCM focus calibration range `(infinity, macro)` from NVM
    pub af_range: Option<(i32, i32)>,
}

impl NvmCal {
    /// Parse a Nokia/Toshiba SMIA 1088-byte OTP NVM blob.
    /// Returns `None` if the data is too short or fails structural sanity checks
    /// (so other SMIA sensors fall back cleanly to identity shading / AWB).
    pub fn parse(data: &[u8]) -> Option<Self> {
        if data.len() < 0x236 {
            return None;
        }
        let (lsc_d, wb_d) = Self::parse_grid(data, 0x000e)?;
        let (lsc_a, wb_a) = Self::parse_grid(data, 0x010e)?;
        // Sanity-check factory locus: Daylight should need higher R gain and
        // lower B gain than Tungsten.
        if !(wb_d[0] > 0.7 && wb_d[0] < 3.0 && wb_d[1] > 0.7 && wb_d[1] < 3.0) {
            return None;
        }
        if !(wb_a[0] > 0.5 && wb_a[0] < 2.5 && wb_a[1] > 0.9 && wb_a[1] < 3.5) {
            return None;
        }
        // Optional AF stop calibration at 0x022e (macro) and 0x0232 (infinity)
        let macro_p = u16::from_le_bytes([data[0x022e], data[0x022f]]) as i32;
        let inf_p = u16::from_le_bytes([data[0x0232], data[0x0233]]) as i32;
        let af_range = if inf_p >= 20 && inf_p < macro_p && macro_p <= 900 {
            Some((inf_p, macro_p))
        } else {
            None
        };
        Some(NvmCal { lsc_d, lsc_a, wb_d, wb_a, af_range })
    }

    fn parse_grid(data: &[u8], base: usize) -> Option<([[[f32; 4]; 9]; 7], [f32; 2])> {
        // 31 cells * 4B + 1 centre cell * 5B (4x 10-bit raw10) + 31 cells * 4B = 253 bytes
        if base + 253 > data.len() {
            return None;
        }
        let mut flat = [[0.0f32; 4]; 63];
        for i in 0..31 {
            let o = base + i * 4;
            for c in 0..4 {
                flat[i][c] = data[o + c] as f32;
            }
        }
        let co = base + 31 * 4;
        let lo = data[co + 4] as u16;
        let mut c10 = [0.0f32; 4];
        for i in 0..4 {
            let v = (((data[co + i] as u16) << 2) | ((lo >> (2 * i)) & 3)) as f32;
            c10[i] = (v - 64.0).max(1.0);
        }
        let g_c = 0.5 * (c10[1] + c10[3]);
        let wb = [g_c / c10[0], g_c / c10[2]];
        for i in 0..31 {
            let o = base + 31 * 4 + 5 + i * 4;
            for c in 0..4 {
                flat[32 + i][c] = data[o + c] as f32;
            }
        }
        let mut g = [[[0.0f32; 4]; 9]; 7];
        for r in 0..7 {
            for c in 0..9 {
                g[r][c] = flat[r * 9 + c];
            }
        }
        // Smooth parabolic extrapolation for centre cell (3, 4) from its neighbours
        for ch in 0..4 {
            let n1 = 0.25 * (g[2][4][ch] + g[4][4][ch] + g[3][3][ch] + g[3][5][ch]);
            let n2 = 0.25 * (g[1][4][ch] + g[5][4][ch] + g[3][2][ch] + g[3][6][ch]);
            g[3][4][ch] = n1 + 0.33 * (n1 - n2);
            // Sanity check: centre must be bright (>120) and brighter than corners (>15)
            let corner_min = g[0][0][ch].min(g[0][8][ch]).min(g[6][0][ch]).min(g[6][8][ch]);
            if g[3][4][ch] < 120.0 || corner_min < 15.0 || corner_min > g[3][4][ch] {
                return None;
            }
        }
        Some((g, wb))
    }

    /// Blend Daylight and Tungsten LSC grids for a given tungsten factor `t_tung` (0..1)
    fn blended_grid(&self, t_tung: f32) -> [[[f32; 4]; 9]; 7] {
        let t = t_tung.clamp(0.0, 1.0);
        let mut out = [[[0.0f32; 4]; 9]; 7];
        for r in 0..7 {
            for c in 0..9 {
                for ch in 0..4 {
                    out[r][c][ch] = self.lsc_d[r][c][ch] * (1.0 - t) + self.lsc_a[r][c][ch] * t;
                }
            }
        }
        out
    }

    /// Estimate how warm/tungsten the current illuminant is along the factory
    /// Daylight (`0.0`) -> Tungsten (`1.0`) Planckian locus in log-chromaticity space.
    pub fn tungsten_factor(&self, wb: [f32; 2]) -> f32 {
        let pd = [self.wb_d[0].ln(), self.wb_d[1].ln()];
        let pa = [self.wb_a[0].ln(), self.wb_a[1].ln()];
        let pe = [wb[0].clamp(0.5, 4.0).ln(), wb[1].clamp(0.5, 4.0).ln()];
        let d = [pa[0] - pd[0], pa[1] - pd[1]];
        let dd = (d[0] * d[0] + d[1] * d[1]).max(1e-6);
        (((pe[0] - pd[0]) * d[0] + (pe[1] - pd[1]) * d[1]) / dd).clamp(0.0, 1.0)
    }

    /// Constrain an estimated `(r_gain, b_gain)` gently toward the sensor's
    /// factory-calibrated Planckian locus in log-chromaticity space.
    /// Allows a ±0.12 log-unit deadzone so real-world LED/fluorescent Duv
    /// variations keep accurate neutral whites without green/magenta bias,
    /// while still pulling extreme single-colour scenes back toward the locus.
    pub fn constrain_wb(&self, est: [f32; 2]) -> [f32; 2] {
        let pd = [self.wb_d[0].ln(), self.wb_d[1].ln()];
        let pa = [self.wb_a[0].ln(), self.wb_a[1].ln()];
        let pe = [est[0].clamp(0.5, 4.0).ln(), est[1].clamp(0.5, 4.0).ln()];
        let d = [pa[0] - pd[0], pa[1] - pd[1]];
        let dd = (d[0] * d[0] + d[1] * d[1]).max(1e-6);
        let t = (((pe[0] - pd[0]) * d[0] + (pe[1] - pd[1]) * d[1]) / dd).clamp(-0.20, 1.05);
        let pl = [pd[0] + t * d[0], pd[1] + t * d[1]];
        let off = [pe[0] - pl[0], pe[1] - pl[1]];
        let dist = (off[0] * off[0] + off[1] * off[1]).sqrt();
        let deadzone = 0.12;
        let pf = if dist <= deadzone {
            [pl[0] + off[0], pl[1] + off[1]]
        } else {
            let keep = (deadzone + 0.30 * (dist - deadzone)).min(0.24);
            let s = keep / dist;
            [pl[0] + off[0] * s, pl[1] + off[1] * s]
        };
        [pf[0].exp().clamp(0.6, 4.0), pf[1].exp().clamp(0.6, 4.0)]
    }

    /// Precompute per-quad Q8 LSC multipliers `[R, G, B]` for fast preview development
    pub fn preview_lsc_q8(&self, sw: usize, sh: usize, luma_pow: f32) -> Vec<[u16; 3]> {
        let grid = self.blended_grid(0.25);
        let c_r = grid[3][4][0];
        let c_g = 0.5 * (grid[3][4][1] + grid[3][4][3]);
        let c_b = grid[3][4][2];
        let mut lut = vec![[256u16; 3]; sw * sh];
        let sy_den = (sh.saturating_sub(1)).max(1) as f32;
        let sx_den = (sw.saturating_sub(1)).max(1) as f32;
        for y in 0..sh {
            let fy_g = (y as f32) * 6.0 / sy_den;
            let iy = (fy_g.floor() as usize).min(5);
            let fy = fy_g - iy as f32;
            for x in 0..sw {
                let fx_g = (x as f32) * 8.0 / sx_den;
                let ix = (fx_g.floor() as usize).min(7);
                let fx = fx_g - ix as f32;
                let mut v = [0.0f32; 4];
                for ch in 0..4 {
                    let v00 = grid[iy][ix][ch];
                    let v01 = grid[iy][ix + 1][ch];
                    let v10 = grid[iy + 1][ix][ch];
                    let v11 = grid[iy + 1][ix + 1][ch];
                    v[ch] = (1.0 - fy) * ((1.0 - fx) * v00 + fx * v01) + fy * ((1.0 - fx) * v10 + fx * v11);
                }
                let g_r = c_r / v[0].max(1.0);
                let g_g = c_g / (0.5 * (v[1] + v[3])).max(1.0);
                let g_b = c_b / v[2].max(1.0);
                let luma_eff = if (luma_pow - 0.85).abs() < 0.06 { pow085_fast(g_g) } else { g_g.powf(luma_pow) };
                let s = luma_eff / g_g;
                lut[y * sw + x] = [
                    ((g_r * s * 256.0).round() as u32).clamp(128, 1280) as u16,
                    ((luma_eff * 256.0).round() as u32).clamp(128, 1280) as u16,
                    ((g_b * s * 256.0).round() as u32).clamp(128, 1280) as u16,
                ];
            }
        }
        lut
    }
}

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
        Ae { exposure: 1200, gain: 2.0, wb: [1.18, 1.45] }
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

    /// Update exposure, gain, and white balance (optionally constrained to `nvm` locus)
    pub fn update_max(&mut self, st: &Stats, max_lines: i32) {
        self.update_max_cal(st, max_lines, None);
    }

    /// The next exposure and gain for a frame's `stats`: exposure first up to
    /// `max_lines`, then software gain; WB gently follows grey-world / factory locus.
    pub fn update_max_cal(&mut self, st: &Stats, max_lines: i32, nvm: Option<&NvmCal>) {
        self.update_max_cal_ev(st, max_lines, nvm, 0.0);
    }

    /// Like `update_max_cal`, with exposure compensation `ev` in stops (`-2.0..=+2.0`).
    pub fn update_max_cal_ev(&mut self, st: &Stats, max_lines: i32, nvm: Option<&NvmCal>, ev: f32) {
        let ev = ev.clamp(-2.0, 2.0);
        let target = (TARGET * 2.0f32.powf(ev)).clamp(0.03, 0.48);
        let max_exp = (max_lines - 8).max(1) as f32;
        let total = self.exposure as f32 * self.gain;
        let mut ratio = if st.g > 0.0005 { target / st.g } else { 4.0 };
        // Smooth hysteretic highlight ceiling: stop brightening above clip_lo,
        // only gently back off above clip_hi (eliminates bang-bang oscillation).
        let clip_lo = if ev > 0.0 { 0.015 + 0.06 * ev } else { 0.015 };
        let clip_hi = clip_lo * 2.0;
        if st.clipped > clip_hi {
            let back = (1.0 - (st.clipped - clip_hi) * 2.0).clamp(0.75, 1.0);
            ratio = ratio.min(back);
        } else if st.clipped > clip_lo {
            ratio = ratio.min(1.0);
        }
        if (ratio - 1.0).abs() < 0.055 {
            ratio = 1.0;
        }
        // Critically damped step for 2-frame sensor exposure latency
        let ratio = ratio.clamp(0.65, 1.65).powf(0.5);
        let max_gain = (MAX_SOFT_GAIN * 2.0f32.powf(ev.max(0.0))).min(12.0);
        let want = (total * ratio).clamp(1.0, max_exp * max_gain);
        let exp = want.min(max_exp).max(1.0);
        self.exposure = exp.round() as i32;
        self.gain = (want / exp).clamp(1.0, max_gain);
        if st.r > 0.002 && st.b > 0.002 && st.g > 0.002 {
            let raw_wb = [(st.g / st.r).clamp(0.6, 4.0), (st.g / st.b).clamp(0.6, 4.0)];
            let tgt = match nvm {
                Some(c) => c.constrain_wb(raw_wb),
                None => raw_wb,
            };
            self.wb[0] += (tgt[0] - self.wb[0]) * 0.25;
            self.wb[1] += (tgt[1] - self.wb[1]) * 0.25;
        }
    }

    /// Update exposure, gain, and WB from VFE 4.0 hardware-ISP NV12 statistics
    pub fn update_nv12_ev(&mut self, st: &Nv12Stats, max_lines: i32, nvm: Option<&NvmCal>, ev: f32) {
        self.update_nv12_ev_inner(st, max_lines, nvm, ev, false);
    }

    /// Fast one-shot AE convergence for 5 MP still capture after preview handoff:
    /// skips the 0.45 preview-loop damping because still capture explicitly waits
    /// for sensor latency frames before grabbing the burst.
    pub fn update_nv12_still_ev(&mut self, st: &Nv12Stats, max_lines: i32, nvm: Option<&NvmCal>, ev: f32) {
        self.update_nv12_ev_inner(st, max_lines, nvm, ev, true);
    }

    fn update_nv12_ev_inner(&mut self, st: &Nv12Stats, max_lines: i32, nvm: Option<&NvmCal>, ev: f32, fast_jump: bool) {
        const NV12_TARGET: f32 = 0.30;
        let ev = ev.clamp(-2.0, 2.0);
        let target = (NV12_TARGET * 2.0f32.powf(ev)).clamp(0.03, 0.56);
        let max_exp = (max_lines - 8).max(1) as f32;
        let total = self.exposure as f32 * self.gain;
        let mut ratio = if st.lin_luma > 0.0005 { target / st.lin_luma } else { 4.0 };
        // Continuous highlight ceiling based on 96th-percentile linear luma:
        // smoothly caps exposure as large bright areas approach Y~228 (lin~0.78),
        // keeping highlight texture on white plates/rice/skies and giving a unique
        // flicker-free fixed point even when large dark areas pull mean lin_luma
        // well below NV12_TARGET.
        let p96_cap = (0.78 + 0.09 * ev.max(0.0)).min(0.96);
        if st.p96_luma > 0.02 {
            let hi_ratio = p96_cap / st.p96_luma;
            ratio = ratio.min(hi_ratio);
        }
        // Smooth proportional backoff only if significant area is already clipped
        let clip_lo = if ev > 0.0 { 0.02 + 0.08 * ev } else { 0.02 };
        let clip_hi = clip_lo * 2.0;
        if st.clipped > clip_hi {
            let back = (1.0 - (st.clipped - clip_hi) * 1.8).clamp(0.76, 1.0);
            ratio = ratio.min(back);
        } else if st.clipped > clip_lo {
            ratio = ratio.min(1.0);
        }
        // ±5.5% deadband prevents sensor quantization or 1-LSB noise ripple
        if (ratio - 1.0).abs() < 0.055 {
            ratio = 1.0;
        }
        // Smoothly damped loop gain for preview; direct jump for still settle
        let ratio = if fast_jump {
            ratio.clamp(0.30, 4.0)
        } else {
            ratio.clamp(0.65, 1.65).powf(0.45)
        };
        let base_max_gain = if max_lines > MAX_FRAME_LINES_BIN {
            MAX_HW_GAIN_STILL
        } else {
            MAX_HW_GAIN_PREVIEW
        };
        let max_gain = (base_max_gain * 2.0f32.powf(ev.max(0.0))).min(16.0);
        let want = (total * ratio).clamp(1.0, max_exp * max_gain);
        let exp = want.min(max_exp).max(1.0);
        self.exposure = exp.round() as i32;
        self.gain = (want / exp).clamp(1.0, max_gain);
        if st.neutral_n >= 32 {
            // Closed-loop hardware AWB with low-CCT atmosphere preservation:
            // Under daylight (t_tung ~= 0) target clean neutral white (Cb=-1.5, Cr=+0.8).
            // Under warm tungsten/restaurant lighting (t_tung -> 1), relax WB correction
            // proportionally (sliding target toward Cb=-8.3, Cr=+3.0) so food, wood, and
            // indoor lighting keep appetizing warmth instead of overshooting cyan/magenta.
            let warm_on = std::env::var("CHEIP_CAM_AWB_WARM").ok().as_deref() != Some("0");
            let t_tung = match nvm {
                Some(c) => c.tungsten_factor(self.wb),
                None => ((self.wb[1] / self.wb[0].max(0.5) - 1.15) / 0.85).clamp(0.0, 1.0),
            };
            let warm = if warm_on { ((t_tung - 0.15) / 0.85).clamp(0.0, 1.0) } else { 0.0 };
            let tgt_cb = -1.5 - 6.8 * warm;
            let tgt_cr = 0.8 + 2.2 * warm;
            let r_mul = (1.0 - (st.cr_err - tgt_cr) / 180.0).clamp(0.88, 1.12);
            let b_mul = (1.0 - (st.cb_err - tgt_cb) / 180.0).clamp(0.88, 1.12);
            let raw_wb = [(self.wb[0] * r_mul).clamp(0.70, 2.8), (self.wb[1] * b_mul).clamp(0.70, 2.9)];
            let tgt = match nvm {
                Some(c) => c.constrain_wb(raw_wb),
                None => raw_wb,
            };
            self.wb[0] += (tgt[0] - self.wb[0]) * 0.25;
            self.wb[1] += (tgt[1] - self.wb[1]) * 0.25;
        }
    }

    /// Immediately apply a change in EV (`delta_ev` stops) to exposure/gain so
    /// dragging the EV slider updates preview brightness on the very next frame.
    pub fn apply_ev_delta(&mut self, delta_ev: f32, max_lines: i32) {
        if delta_ev.abs() < 1e-4 {
            return;
        }
        let max_exp = (max_lines - 8).max(1) as f32;
        let max_gain = (MAX_HW_GAIN_PREVIEW * 2.0f32.powf(delta_ev.max(0.0))).min(16.0);
        let want = (self.exposure as f32 * self.gain * 2.0f32.powf(delta_ev)).clamp(1.0, max_exp * max_gain);
        let exp = want.min(max_exp).max(1.0);
        self.exposure = exp.round() as i32;
        self.gain = (want / exp).clamp(1.0, max_gain);
    }

    /// Convert exposure between modes with different line times (e.g. 2x2
    /// binned runs pixel array at 2x rate, so full-res needs half the lines)
    pub fn scaled(&self, factor: f32, max_lines: i32) -> Self {
        self.scaled_max(factor, max_lines, MAX_SOFT_GAIN)
    }

    /// Like `scaled`, with an explicit upper bound on software/digital gain.
    pub fn scaled_max(&self, factor: f32, max_lines: i32, max_gain: f32) -> Self {
        let max_exp = (max_lines - 8).max(1) as f32;
        let mg = max_gain.max(1.0);
        let want = (self.exposure as f32 * self.gain * factor).clamp(1.0, max_exp * mg);
        let exp = want.min(max_exp).max(1.0);
        Ae {
            exposure: exp.round() as i32,
            gain: (want / exp).clamp(1.0, mg),
            wb: self.wb,
        }
    }

    /// Vertical blanking for the exposure in a mode whose pixel-array height
    /// is `pa_height` lines and whose shortest blanking is `vb_min`
    pub fn vblank(&self, pa_height: i32, vb_min: i32) -> i32 {
        (self.exposure + 8 - pa_height).max(vb_min)
    }
}

/// Split requested gain `g_want` across:
/// 1. VFE 4.0 12-bit internal WB/gain block (up to `3.95 / max(wb_r, wb_b)`)
/// 2. Sensor 10-bit digital gain `V4L2_CID_DIGITAL_GAIN` (unity = 256, up to `dg_max` ~ 1023 = 4.0x)
/// 3. Residual post-burst GPU linear gain (when dark scenes exceed combined HW ceiling)
///
/// Keeps sensor digital gain at 1.0x (256) in normal/moderately dim light so full 10-bit
/// highlight headroom is preserved, and spills smoothly into sensor digital gain when VFE
/// WB gain approaches its 9-bit Q7 ceiling (especially under warm tungsten lighting).
/// Returns `(sensor_dg_raw, vfe_dig_gain, post_gain)`.
pub fn split_hw_digital_gain(g_want: f32, wb: [f32; 2], dg_max: i32) -> (i32, f32, f32) {
    let g_want = g_want.max(1.0);
    let wb_r = wb[0].clamp(0.70, 2.8);
    let wb_b = wb[1].clamp(0.70, 2.9);
    let max_ch = wb_r.max(wb_b).max(1.0);
    let vfe_cap = (3.95 / max_ch).max(1.0);
    // Keep a small ~6% headroom margin inside VFE so tiny AWB drift never jiggles sensor DG
    let vfe_pref = (3.70 / max_ch).clamp(1.0, vfe_cap);
    let dg_hi = dg_max.max(256);
    if g_want <= vfe_pref || dg_hi <= 256 {
        let vfe_g = g_want.min(vfe_cap);
        let post = (g_want / vfe_g).clamp(1.0, 2.2);
        return (256, vfe_g, post);
    }
    let max_dg_mult = dg_hi as f32 / 256.0;
    let want_dg = (g_want / vfe_pref).clamp(1.0, max_dg_mult);
    let dg_raw = (want_dg * 256.0).round().clamp(256.0, dg_hi as f32) as i32;
    let actual_dg = dg_raw as f32 / 256.0;
    let vfe_g = (g_want / actual_dg).clamp(1.0, vfe_cap);
    let post = (g_want / (actual_dg * vfe_g)).clamp(1.0, 2.2);
    (dg_raw, vfe_g, post)
}

/// Lookup from linear (0..1023 over black) to 8-bit sRGB with a small black
/// toe, smooth highlight roll-off, and gentle S-curve contrast
pub fn gamma_lut() -> &'static [u8; 1024] {
    static LUT: OnceLock<[u8; 1024]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = [0u8; 1024];
        for (i, slot) in t.iter_mut().enumerate() {
            let mut x = ((i as f32 / 1023.0 - 0.012) / 0.988).clamp(0.0, 1.0);
            if x > 0.85 {
                x = 0.85 + 0.15 * (1.0 - (-(x - 0.85) / 0.15).exp());
            }
            let y = if x <= 0.0031308 { x * 12.92 } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 };
            let s = y * y * (3.0 - 2.0 * y);
            let y = y * 0.76 + s * 0.24;
            *slot = (y * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
        t
    })
}

/// Fast preview develop parameters: fixed-point Q8 channel multipliers from
/// 10-bit over black to 0..1023 linear, followed by Q8 3x3 CCM and sRGB LUT.
pub struct Dev {
    mul_q8: [i32; 3],
    lut: &'static [u8; 1024],
}

impl Dev {
    pub fn new(ae: &Ae) -> Self {
        let k = 1023.0 / (WHITE - BLACK) * ae.gain * 256.0;
        Dev {
            mul_q8: [(k * ae.wb[0]).round() as i32, k.round() as i32, (k * ae.wb[1]).round() as i32],
            lut: gamma_lut(),
        }
    }

    /// One pixel from 10-bit integer R, G, B over black through WB + 3x3 CCM + filmic sRGB LUT
    #[inline(always)]
    fn px_i32(&self, r: i32, g: i32, b: i32) -> [u8; 3] {
        // Clamp WB-scaled linear channels to 1023 before CCM so sensor-saturated
        // highlights stay clean white instead of turning magenta/cyan after CCM.
        let r = ((r * self.mul_q8[0]) >> 8).min(1023);
        let g = ((g * self.mul_q8[1]) >> 8).min(1023);
        let b = ((b * self.mul_q8[2]) >> 8).min(1023);
        let rf = ((CCM_Q8[0][0] * r + CCM_Q8[0][1] * g + CCM_Q8[0][2] * b) >> 8).clamp(0, 1023) as usize;
        let gf = ((CCM_Q8[1][0] * r + CCM_Q8[1][1] * g + CCM_Q8[1][2] * b) >> 8).clamp(0, 1023) as usize;
        let bf = ((CCM_Q8[2][0] * r + CCM_Q8[2][1] * g + CCM_Q8[2][2] * b) >> 8).clamp(0, 1023) as usize;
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

/// Exact median of 5 integers (9-compare Bose-Nelson network, branchless min/max)
#[inline(always)]
#[cfg(test)]
fn median5(a: i32, b: i32, c: i32, d: i32, e: i32) -> i32 {
    #[inline(always)]
    fn mm(x: i32, y: i32) -> (i32, i32) {
        if x < y { (x, y) } else { (y, x) }
    }
    let (a, b) = mm(a, b);
    let (d, e) = mm(d, e);
    let (a, c) = mm(a, c);
    let (b, c) = mm(b, c);
    let (_, d) = mm(a, d);
    let (c, d) = mm(c, d);
    let (b, _) = mm(b, e);
    let (b, d) = mm(b, d);
    let (_, c) = mm(b, c);
    let (c, _) = mm(c, d);
    c
}

/// Means of a GRBG frame, every 8th quad (skipping column 0, which has a
/// stuck pixel in 2x2 binning on this module)
pub fn stats(raw: &[u8], w: usize, h: usize, bpl: usize) -> Stats {
    stats_cal(raw, w, h, bpl, None)
}

/// Stats with optional preview Q8 LSC lookup (so AE and preview AWB measure
/// shading-corrected brightness and neutral mid-tones)
pub fn stats_cal(raw: &[u8], w: usize, h: usize, bpl: usize, lsc_q8: Option<&[[u16; 3]]>) -> Stats {
    let (mut r, mut g, mut b, mut n, mut clip) = (0i64, 0i64, 0i64, 0u32, 0u32);
    let range = WHITE - BLACK;
    let sw = w / 2;
    let sh = h / 2;
    let x0 = if sw > 4 { 1 } else { 0 };
    let has_lsc = lsc_q8.is_some_and(|l| l.len() >= sw * sh);
    for y in (0..sh).step_by(4) {
        let r0 = &raw[2 * y * bpl..];
        let r1 = &raw[(2 * y + 1) * bpl..];
        for x in (x0..sw).step_by(4) {
            let gv = raw10(r0, 2 * x) as i32;
            let mut rv = (raw10(r0, 2 * x + 1) as i32 - BLACK_I32).max(0);
            let mut bv = (raw10(r1, 2 * x) as i32 - BLACK_I32).max(0);
            let mut gg = (gv - BLACK_I32).max(0);
            if has_lsc {
                let l = lsc_q8.unwrap()[y * sw + x];
                rv = (rv * l[0] as i32) >> 8;
                gg = (gg * l[1] as i32) >> 8;
                bv = (bv * l[2] as i32) >> 8;
            }
            r += rv as i64;
            g += gg as i64;
            b += bv as i64;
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

/// Noise-robust locally-normalized Tenengrad contrast focus score in the centre
/// 36% of a GRBG RAW10 frame.
pub fn focus_score(raw: &[u8], w: usize, h: usize, bpl: usize) -> f32 {
    focus_score_roi(raw, w, h, bpl, (0.5, 0.5))
}

/// Locally-normalized Tenengrad contrast focus score around normalized sensor
/// coordinates `roi = (cx, cy)` in `0.0..=1.0` (32% x 32% window, edge-clamped).
/// Scales differentiation stride with resolution (2 px binned, 4 px full-res)
/// so both modes measure identical spatial scale.
pub fn focus_score_roi(raw: &[u8], w: usize, h: usize, bpl: usize, roi: (f32, f32)) -> f32 {
    if w < 16 || h < 16 {
        return 0.0;
    }
    let d = if w > 1600 { 4 } else { 2 };
    let cx = roi.0.clamp(0.16, 0.84);
    let cy = roi.1.clamp(0.16, 0.84);
    let x0 = (((w as f32 * (cx - 0.16)) as usize) & !1).max(2);
    let x1 = (((w as f32 * (cx + 0.16)) as usize) & !1).min(w.saturating_sub(d + 2));
    let y0 = (((h as f32 * (cy - 0.16)) as usize) & !1).max(2);
    let y1 = (((h as f32 * (cy + 0.16)) as usize) & !1).min(h.saturating_sub(d + 2));
    if x1 <= x0 || y1 <= y0 {
        return 0.0;
    }
    let (mut grad2, mut sum, mut n) = (0.0f64, 0.0f64, 0u32);
    for y in (y0..y1).step_by(d) {
        let r0 = &raw[y * bpl..];
        let r1 = &raw[(y + 1) * bpl..];
        let rd0 = &raw[(y + d) * bpl..];
        let rd1 = &raw[(y + d + 1) * bpl..];
        for x in (x0..x1).step_by(d) {
            // Average the two green sites in each quad (Gr + Gb) to suppress shot noise
            let g0 = ((raw10(r0, x) as i32 + raw10(r1, x + 1) as i32 - 2 * BLACK_I32).max(0)) as f64 * 0.5;
            let gx = ((raw10(r0, x + d) as i32 + raw10(r1, x + d + 1) as i32 - 2 * BLACK_I32).max(0)) as f64 * 0.5;
            let gy = ((raw10(rd0, x) as i32 + raw10(rd1, x + 1) as i32 - 2 * BLACK_I32).max(0)) as f64 * 0.5;
            let dx = g0 - gx;
            let dy = g0 - gy;
            grad2 += (dx * dx + dy * dy) / (g0 + 16.0);
            sum += g0;
            n += 1;
        }
    }
    if n == 0 {
        return 0.0;
    }
    let mean = sum / n as f64 + 4.0;
    (grad2 / (n as f64 * mean)) as f32
}

/// Two-stage contrast autofocus controller with 3-point parabolic peak fitting
/// (coarse sweep across infinity..macro -> fine 15-step sweep -> parabolic lock
/// with scene-change refocus)
#[derive(Clone, Debug)]
pub struct Af {
    phase: AfPhase,
    min_pos: i32,
    max_pos: i32,
    pub pos: i32,
    best_pos: i32,
    best_score: f32,
    /// `(pos, score)` samples collected during the fine sweep for parabolic interpolation
    fine_samples: Vec<(i32, f32)>,
    /// Frames left to wait after moving the lens before measuring
    wait: u8,
    /// Frame counter while locked
    hold: u32,
}

#[derive(Clone, Debug, PartialEq)]
enum AfPhase {
    Coarse(Vec<i32>, usize),
    Fine(Vec<i32>, usize),
    /// Fast 5 MP micro-AF around a preview-locked focus hint
    Micro { pts: Vec<i32>, idx: usize, center: i32, ext_left: u8 },
    /// Moving to the final parabolic peak and waiting for the VCM to settle
    Settling(u8),
    Locked,
}

// Wait 2 frames after moving the VCM so the exposure in progress at the old
// focus position drains before measuring the new position.
const AF_SETTLE: u8 = 2;

impl Af {
    fn coarse_points(min_pos: i32, max_pos: i32) -> Vec<i32> {
        // 8 coarse points spanning min_pos..max_pos (~73 steps apart on Lumia 636)
        // so both infinity and near targets bracket tightly without skipping peaks.
        let steps = 8usize;
        (0..steps)
            .map(|i| min_pos + (max_pos - min_pos) * i as i32 / (steps as i32 - 1))
            .collect()
    }

    pub fn new(initial_pos: Option<i32>, max_pos: i32) -> Self {
        Self::with_range(initial_pos, 150, max_pos)
    }

    pub fn with_range(initial_pos: Option<i32>, min_pos: i32, max_pos: i32) -> Self {
        let max_pos = max_pos.clamp(60, 1023);
        let min_pos = min_pos.clamp(0, max_pos - 40);
        let coarse = Self::coarse_points(min_pos, max_pos);
        let pos = initial_pos.unwrap_or(coarse[0]).clamp(0, max_pos);
        Af {
            phase: AfPhase::Coarse(coarse, 0),
            min_pos,
            max_pos,
            pos,
            best_pos: pos,
            best_score: -1.0,
            fine_samples: Vec::new(),
            wait: AF_SETTLE,
            hold: 0,
        }
    }

    /// Fast full-resolution micro-AF around a preview-locked focus position.
    /// Assumes the VCM has already been commanded to `center` before stream start
    /// (`wait = 0` on the first sample), sweeps `[center, center - 18, center + 18]`,
    /// extends up to 2 steps outward if an endpoint clearly improves sharpness, and
    /// refines to the 3-point parabolic peak.
    pub fn micro_around(center: i32, min_pos: i32, max_pos: i32) -> Self {
        let max_pos = max_pos.clamp(60, 1023);
        let min_pos = min_pos.clamp(0, max_pos - 40);
        let c = center.clamp(min_pos, max_pos);
        let mut pts = vec![c];
        for d in [-18i32, 18] {
            let p = (c + d).clamp(min_pos, max_pos);
            if !pts.contains(&p) {
                pts.push(p);
            }
        }
        Af {
            phase: AfPhase::Micro { pts, idx: 0, center: c, ext_left: 2 },
            min_pos,
            max_pos,
            pos: c,
            best_pos: c,
            best_score: -1.0,
            fine_samples: Vec::new(),
            wait: 0,
            hold: 0,
        }
    }

    /// Parabolic sub-step refinement from the fine sweep's peak and its two neighbours
    fn parabolic_best(&self) -> i32 {
        if self.fine_samples.len() < 3 {
            return self.best_pos;
        }
        let mut sorted = self.fine_samples.clone();
        sorted.sort_by_key(|&(p, _)| p);
        let mut bi = 0;
        for i in 1..sorted.len() {
            if sorted[i].1 > sorted[bi].1 {
                bi = i;
            }
        }
        if bi == 0 || bi + 1 >= sorted.len() {
            return sorted[bi].0;
        }
        let (x0, y0) = (sorted[bi - 1].0 as f32, sorted[bi - 1].1);
        let (x1, y1) = (sorted[bi].0 as f32, sorted[bi].1);
        let (x2, y2) = (sorted[bi + 1].0 as f32, sorted[bi + 1].1);
        let denom = (x0 - x1) * (x0 - x2) * (x1 - x2);
        if denom.abs() < 1e-3 {
            return sorted[bi].0;
        }
        let a = (x2 * (y1 - y0) + x1 * (y0 - y2) + x0 * (y2 - y1)) / denom;
        let b = (x2 * x2 * (y0 - y1) + x1 * x1 * (y2 - y0) + x0 * x0 * (y1 - y2)) / denom;
        if a >= -1e-9 {
            return sorted[bi].0;
        }
        let xv = (-b / (2.0 * a)).clamp(x0, x2);
        (xv.round() as i32).clamp(0, self.max_pos)
    }

    /// Feed one frame's focus score; returns `Some(new_pos)` whenever the lens
    /// should move to a new position
    pub fn step(&mut self, score: f32) -> Option<i32> {
        if self.wait > 0 {
            self.wait -= 1;
            return None;
        }
        match self.phase.clone() {
            AfPhase::Coarse(pts, idx) => {
                let cur = pts[idx];
                if score > self.best_score {
                    self.best_score = score;
                    self.best_pos = cur;
                }
                if idx + 1 < pts.len() {
                    let next = pts[idx + 1];
                    self.phase = AfPhase::Coarse(pts, idx + 1);
                    self.pos = next;
                    self.wait = AF_SETTLE;
                    return Some(next);
                }
                // Fine sweep around coarse peak: -36, -18, +18, +36 (parabolic peak interpolates within ±4)
                let base = self.best_pos;
                self.fine_samples.clear();
                self.fine_samples.push((base, self.best_score));
                let mut fpts: Vec<i32> = Vec::with_capacity(4);
                for d in [-36i32, -18, 18, 36] {
                    let p = (base + d).clamp(self.min_pos, self.max_pos);
                    if p != base && !fpts.contains(&p) {
                        fpts.push(p);
                    }
                }
                if let Some(&first) = fpts.first() {
                    self.phase = AfPhase::Fine(fpts, 0);
                    self.pos = first;
                    self.wait = AF_SETTLE;
                    Some(first)
                } else {
                    self.phase = AfPhase::Settling(2);
                    self.hold = 0;
                    self.pos = self.best_pos;
                    Some(self.best_pos)
                }
            }
            AfPhase::Fine(pts, idx) => {
                let cur = pts[idx];
                self.fine_samples.push((cur, score));
                if score > self.best_score {
                    self.best_score = score;
                    self.best_pos = cur;
                }
                if idx + 1 < pts.len() {
                    let next = pts[idx + 1];
                    self.phase = AfPhase::Fine(pts, idx + 1);
                    self.pos = next;
                    self.wait = AF_SETTLE;
                    Some(next)
                } else {
                    let peak = self.parabolic_best();
                    self.phase = AfPhase::Settling(2);
                    self.hold = 0;
                    self.best_pos = peak;
                    self.pos = peak;
                    Some(peak)
                }
            }
            AfPhase::Micro { mut pts, idx, center, ext_left } => {
                let cur = pts[idx];
                self.fine_samples.push((cur, score));
                if score > self.best_score {
                    self.best_score = score;
                    self.best_pos = cur;
                }
                if idx + 1 < pts.len() {
                    let next = pts[idx + 1];
                    self.phase = AfPhase::Micro { pts, idx: idx + 1, center, ext_left };
                    self.pos = next;
                    self.wait = AF_SETTLE;
                    return Some(next);
                }
                // If the best sample sits on an outer edge and beats center noticeably,
                // step one notch further (up to 2 extensions) to bracket the true peak.
                if ext_left > 0 {
                    let min_s = self.fine_samples.iter().map(|&(p, _)| p).min().unwrap_or(center);
                    let max_s = self.fine_samples.iter().map(|&(p, _)| p).max().unwrap_or(center);
                    let center_sc = self.fine_samples.iter().find(|&&(p, _)| p == center).map(|&(_, s)| s).unwrap_or(0.0);
                    let ext_pos = if self.best_pos == min_s && self.best_pos > self.min_pos && self.best_score > center_sc * 1.05 {
                        Some((self.best_pos - 18).max(self.min_pos))
                    } else if self.best_pos == max_s && self.best_pos < self.max_pos && self.best_score > center_sc * 1.05 {
                        Some((self.best_pos + 18).min(self.max_pos))
                    } else {
                        None
                    };
                    if let Some(next) = ext_pos.filter(|p| !pts.contains(p)) {
                        pts.push(next);
                        self.phase = AfPhase::Micro { pts, idx: idx + 1, center, ext_left: ext_left - 1 };
                        self.pos = next;
                        self.wait = AF_SETTLE;
                        return Some(next);
                    }
                }
                let peak = self.parabolic_best();
                self.best_pos = peak;
                if (peak - self.pos).abs() <= 4 {
                    self.pos = peak;
                    self.phase = AfPhase::Locked;
                    self.hold = 0;
                    None
                } else {
                    self.pos = peak;
                    self.phase = AfPhase::Settling(2);
                    self.hold = 0;
                    Some(peak)
                }
            }
            AfPhase::Settling(left) => {
                if left > 1 {
                    self.phase = AfPhase::Settling(left - 1);
                } else {
                    self.phase = AfPhase::Locked;
                    self.hold = 0;
                }
                None
            }
            AfPhase::Locked => {
                self.hold += 1;
                if self.hold == 1 {
                    self.best_score = score;
                    return None;
                }
                if self.hold >= 60 && self.best_score > 0.005 {
                    let diff = (score - self.best_score).abs() / self.best_score;
                    if diff > 0.35 {
                        let coarse = Self::coarse_points(self.min_pos, self.max_pos);
                        let next = coarse[0];
                        self.phase = AfPhase::Coarse(coarse, 0);
                        self.best_score = -1.0;
                        self.fine_samples.clear();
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

    /// Immediately start a fresh coarse->fine->parabolic sweep (e.g. on touch-focus).
    /// Returns the first lens position to move to.
    pub fn retrigger(&mut self) -> i32 {
        let coarse = Self::coarse_points(self.min_pos, self.max_pos);
        let next = coarse[0];
        self.phase = AfPhase::Coarse(coarse, 0);
        self.best_score = -1.0;
        self.fine_samples.clear();
        self.pos = next;
        self.wait = AF_SETTLE;
        self.hold = 0;
        next
    }

    pub fn is_locked(&self) -> bool {
        self.phase == AfPhase::Locked
    }

    /// Whether the lens is actively sweeping across positions (Coarse/Fine/Micro)
    pub fn is_sweeping(&self) -> bool {
        matches!(self.phase, AfPhase::Coarse(_, _) | AfPhase::Fine(_, _) | AfPhase::Micro { .. })
    }

    /// Best focus position observed so far (even if a sweep was interrupted by shutter)
    pub fn best_hint(&self) -> Option<i32> {
        if self.best_score > 0.0 {
            Some(self.best_pos)
        } else {
            None
        }
    }
}

/// Map normalized viewfinder tap coordinates `(vx, vy)` in `0.0..=1.0` back to
/// normalized sensor coordinates `(sx, sy)` in `0.0..=1.0`, accounting for
/// `rot` clockwise, horizontal `mirror`, and `wide` (16:9 / 9:16 cover crop).
pub fn view_to_sensor(vx: f32, vy: f32, rot: u32, mirror: bool, wide: bool) -> (f32, f32) {
    let vx = vx.clamp(0.0, 1.0);
    let vy = vy.clamp(0.0, 1.0);
    let (mut ox, oy) = if wide {
        if rot % 180 == 90 {
            // Portrait 3:4 frame cropped to 9:16 horizontally (3/4 of width visible)
            (0.125 + 0.75 * vx, vy)
        } else {
            // Landscape 4:3 frame cropped to 16:9 vertically (3/4 of height visible)
            (vx, 0.125 + 0.75 * vy)
        }
    } else {
        (vx, vy)
    };
    if mirror {
        ox = 1.0 - ox;
    }
    let (sx, sy) = match rot % 360 {
        90 => (oy, 1.0 - ox),
        180 => (1.0 - ox, 1.0 - oy),
        270 => (1.0 - oy, ox),
        _ => (ox, oy),
    };
    (sx.clamp(0.0, 1.0), sy.clamp(0.0, 1.0))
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
    preview_rgba_lsc(raw, w, h, bpl, step, dev, rot, mirror, skip_left, None)
}

/// Single-pass fixed-point preview development with optional precomputed Q8 LSC table
pub fn preview_rgba_lsc(
    raw: &[u8],
    w: usize,
    h: usize,
    bpl: usize,
    step: usize,
    dev: &Dev,
    rot: u32,
    mirror: bool,
    skip_left: bool,
    lsc_q8: Option<&[[u16; 3]]>,
) -> (u32, u32, Vec<u8>) {
    let step = step.max(1);
    let (sw, sh) = (w / 2 / step, h / 2 / step);
    let (ow, oh) = turned_size(sw, sh, rot);
    let mut rgba = vec![255u8; ow * oh * 4];
    let has_lsc = lsc_q8.is_some_and(|l| l.len() >= sw * sh);
    for sy in 0..sh {
        let r0 = &raw[2 * sy * step * bpl..];
        let r1 = &raw[(2 * sy * step + 1) * bpl..];
        for sx in 0..sw {
            let src_x = if skip_left && sx == 0 && sw > 1 { 1 } else { sx };
            let c = 2 * src_x * step;
            let g1 = (raw10(r0, c) as i32 - BLACK_I32).max(0);
            let mut r = (raw10(r0, c + 1) as i32 - BLACK_I32).max(0);
            let mut b = (raw10(r1, c) as i32 - BLACK_I32).max(0);
            let g2 = (raw10(r1, c + 1) as i32 - BLACK_I32).max(0);
            let mut g = (g1 + g2) >> 1;
            if has_lsc {
                let l = lsc_q8.unwrap()[sy * sw + sx];
                r = (r * l[0] as i32) >> 8;
                g = (g * l[1] as i32) >> 8;
                b = (b * l[2] as i32) >> 8;
            }
            let p = dev.px_i32(r, g, b);
            let (ox, oy) = dst_of(sx, sy, sw, sh, rot, mirror);
            let d = (oy * ow + ox) * 4;
            rgba[d] = p[0];
            rgba[d + 1] = p[1];
            rgba[d + 2] = p[2];
        }
    }
    (ow as u32, oh as u32, rgba)
}

/// Unpack a packed RAW10 frame into `u16` (0..1023)
fn unpack_raw10(raw: &[u8], w: usize, h: usize, bpl: usize) -> Vec<u16> {
    let mut out = vec![0u16; w * h];
    for y in 0..h {
        let row = &raw[y * bpl..];
        let ro = y * w;
        for bx in 0..w / 4 {
            let p = bx * 5;
            let lo = row[p + 4] as u16;
            let x = bx * 4;
            out[ro + x] = ((row[p] as u16) << 2) | (lo & 3);
            out[ro + x + 1] = ((row[p + 1] as u16) << 2) | ((lo >> 2) & 3);
            out[ro + x + 2] = ((row[p + 2] as u16) << 2) | ((lo >> 4) & 3);
            out[ro + x + 3] = ((row[p + 3] as u16) << 2) | ((lo >> 6) & 3);
        }
        for x in (w / 4 * 4)..w {
            out[ro + x] = raw10(row, x);
        }
    }
    out
}

/// Convert a single packed RAW10 frame directly into black-subtracted linear `f32`
/// Bayer data (4-way parallel, skips BurstAcc's 40 MB allocation in bright light).
#[cfg(feature = "native")]
fn raw10_to_bayer_f32(raw: &[u8], w: usize, h: usize, bpl: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; w * h];
    let n_threads = if h >= 64 { 4 } else { 1 };
    let rows_per = (h + n_threads - 1) / n_threads;
    std::thread::scope(|sc| {
        for (t, chunk) in out.chunks_mut(rows_per * w).enumerate() {
            let y0 = t * rows_per;
            let n_rows = chunk.len() / w;
            sc.spawn(move || {
                for dy in 0..n_rows {
                    let row = &raw[(y0 + dy) * bpl..];
                    let dst = &mut chunk[dy * w..(dy + 1) * w];
                    for bx in 0..w / 4 {
                        let p = bx * 5;
                        let lo = row[p + 4] as u16;
                        let x = bx * 4;
                        let v0 = (((row[p] as u16) << 2) | (lo & 3)) as f32 - BLACK;
                        let v1 = (((row[p + 1] as u16) << 2) | ((lo >> 2) & 3)) as f32 - BLACK;
                        let v2 = (((row[p + 2] as u16) << 2) | ((lo >> 4) & 3)) as f32 - BLACK;
                        let v3 = (((row[p + 3] as u16) << 2) | ((lo >> 6) & 3)) as f32 - BLACK;
                        dst[x] = v0.max(0.0);
                        dst[x + 1] = v1.max(0.0);
                        dst[x + 2] = v2.max(0.0);
                        dst[x + 3] = v3.max(0.0);
                    }
                    for x in (w / 4 * 4)..w {
                        dst[x] = (raw10(row, x) as f32 - BLACK).max(0.0);
                    }
                }
            });
        }
    });
    out
}

/// Online burst accumulator: holds frame 0 as reference (`u16`) and merges
/// subsequent frames with per-pixel soft motion rejection so steady areas gain
/// full multi-frame photon SNR (+6 dB for 4 frames) without ghosting on motion.
pub struct BurstAcc {
    w: usize,
    h: usize,
    ref_px: Vec<u16>,
    acc: Vec<u32>,
    wsum: Vec<u16>,
    pub count: u32,
}

impl BurstAcc {
    pub fn new(raw0: &[u8], w: usize, h: usize, bpl: usize) -> Self {
        let total = w * h;
        let mut ref_px = vec![0u16; total];
        let mut acc = vec![0u32; total];
        let mut wsum = vec![0u16; total];
        let n_threads = if h >= 64 { 4 } else { 1 };
        let rows_per = (h + n_threads - 1) / n_threads;
        std::thread::scope(|sc| {
            let mut r_rem = &mut ref_px[..];
            let mut a_rem = &mut acc[..];
            let mut w_rem = &mut wsum[..];
            for t in 0..n_threads {
                let y0 = t * rows_per;
                if y0 >= h {
                    break;
                }
                let y1 = (y0 + rows_per).min(h);
                let len = (y1 - y0) * w;
                let (r_ch, r_next) = r_rem.split_at_mut(len);
                r_rem = r_next;
                let (a_ch, a_next) = a_rem.split_at_mut(len);
                a_rem = a_next;
                let (w_ch, w_next) = w_rem.split_at_mut(len);
                w_rem = w_next;
                sc.spawn(move || {
                    w_ch.fill(256u16);
                    for dy in 0..(y1 - y0) {
                        let row = &raw0[(y0 + dy) * bpl..];
                        let ro = dy * w;
                        for bx in 0..w / 4 {
                            let p = bx * 5;
                            let lo = row[p + 4] as u16;
                            let x = bx * 4;
                            let v0 = ((row[p] as u16) << 2) | (lo & 3);
                            let v1 = ((row[p + 1] as u16) << 2) | ((lo >> 2) & 3);
                            let v2 = ((row[p + 2] as u16) << 2) | ((lo >> 4) & 3);
                            let v3 = ((row[p + 3] as u16) << 2) | ((lo >> 6) & 3);
                            r_ch[ro + x] = v0;
                            r_ch[ro + x + 1] = v1;
                            r_ch[ro + x + 2] = v2;
                            r_ch[ro + x + 3] = v3;
                            a_ch[ro + x] = (v0 as u32) << 8;
                            a_ch[ro + x + 1] = (v1 as u32) << 8;
                            a_ch[ro + x + 2] = (v2 as u32) << 8;
                            a_ch[ro + x + 3] = (v3 as u32) << 8;
                        }
                        for x in (w / 4 * 4)..w {
                            let v = raw10(row, x);
                            r_ch[ro + x] = v;
                            a_ch[ro + x] = (v as u32) << 8;
                        }
                    }
                });
            }
        });
        BurstAcc { w, h, ref_px, acc, wsum, count: 1 }
    }

    /// Merge another packed RAW10 frame into the accumulator with pure-integer
    /// noise-adaptive motion rejection (Q8 weights `0..256`, 4-way parallel).
    pub fn add_frame(&mut self, raw: &[u8], bpl: usize) {
        static THRESH: OnceLock<[(i32, i32, i32); 1024]> = OnceLock::new();
        let lut = THRESH.get_or_init(|| {
            let mut a = [(0i32, 0i32, 0i32); 1024];
            for (r, slot) in a.iter_mut().enumerate() {
                let sig = ((r as i32 - BLACK_I32).max(4)) as f32;
                let th = 3.5 * (sig * 0.35 + 6.0).sqrt();
                let lo = (th * 0.5).round() as i32;
                let hi = (th * 1.5).round() as i32;
                let span = (hi - lo).max(1);
                let inv_q16 = (65536 + span / 2) / span;
                *slot = (lo, hi, inv_q16);
            }
            a
        });
        let w = self.w;
        let h = self.h;
        let n_threads = if h >= 64 { 4 } else { 1 };
        let rows_per = (h + n_threads - 1) / n_threads;
        let ref_px = &self.ref_px[..];
        std::thread::scope(|sc| {
            let mut a_rem = &mut self.acc[..];
            let mut w_rem = &mut self.wsum[..];
            for t in 0..n_threads {
                let y0 = t * rows_per;
                if y0 >= h {
                    break;
                }
                let y1 = (y0 + rows_per).min(h);
                let len = (y1 - y0) * w;
                let r_ch = &ref_px[y0 * w..y1 * w];
                let (a_ch, a_next) = a_rem.split_at_mut(len);
                a_rem = a_next;
                let (w_ch, w_next) = w_rem.split_at_mut(len);
                w_rem = w_next;
                sc.spawn(move || {
                    for dy in 0..(y1 - y0) {
                        let row = &raw[(y0 + dy) * bpl..];
                        let ro = dy * w;
                        for bx in 0..w / 4 {
                            let p = bx * 5;
                            let lo_b = row[p + 4] as u16;
                            let samples = [
                                ((row[p] as u16) << 2) | (lo_b & 3),
                                ((row[p + 1] as u16) << 2) | ((lo_b >> 2) & 3),
                                ((row[p + 2] as u16) << 2) | ((lo_b >> 4) & 3),
                                ((row[p + 3] as u16) << 2) | ((lo_b >> 6) & 3),
                            ];
                            let x = bx * 4;
                            for i in 0..4 {
                                let idx = ro + x + i;
                                let r = r_ch[idx] as usize;
                                let v = samples[i] as i32;
                                let diff = (v - r as i32).abs();
                                let (t_lo, t_hi, inv_q16) = lut[r & 1023];
                                let wi = if diff <= t_lo {
                                    256u32
                                } else if diff >= t_hi {
                                    0u32
                                } else {
                                    ((t_hi - diff) * inv_q16 >> 8).clamp(0, 256) as u32
                                };
                                a_ch[idx] += (v as u32) * wi;
                                w_ch[idx] += wi as u16;
                            }
                        }
                        for x in (w / 4 * 4)..w {
                            let idx = ro + x;
                            let r = r_ch[idx] as usize;
                            let v = raw10(row, x) as i32;
                            let diff = (v - r as i32).abs();
                            let (t_lo, t_hi, inv_q16) = lut[r & 1023];
                            let wi = if diff <= t_lo {
                                256u32
                            } else if diff >= t_hi {
                                0u32
                            } else {
                                ((t_hi - diff) * inv_q16 >> 8).clamp(0, 256) as u32
                            };
                            a_ch[idx] += (v as u32) * wi;
                            w_ch[idx] += wi as u16;
                        }
                    }
                });
            }
        });
        self.count += 1;
    }

    /// Finalize into a black-subtracted linear `f32` Bayer buffer (4-way parallel,
    /// LUT-based reciprocal replaces 5M slow ARMv7 float divisions with multiplies).
    pub fn into_bayer(self) -> Vec<f32> {
        static INV_WSUM: OnceLock<[f32; 2049]> = OnceLock::new();
        let inv = INV_WSUM.get_or_init(|| {
            let mut a = [1.0f32; 2049];
            for i in 1..2049 {
                a[i] = 1.0 / (i as f32);
            }
            a
        });
        let total = self.w * self.h;
        let mut out = vec![0.0f32; total];
        let n_threads = if self.h >= 64 { 4 } else { 1 };
        let chunk_len = (total + n_threads - 1) / n_threads;
        let acc = &self.acc[..];
        let wsum = &self.wsum[..];
        std::thread::scope(|sc| {
            for (t, ch) in out.chunks_mut(chunk_len).enumerate() {
                let start = t * chunk_len;
                let a_ch = &acc[start..start + ch.len()];
                let w_ch = &wsum[start..start + ch.len()];
                sc.spawn(move || {
                    for i in 0..ch.len() {
                        let wv = w_ch[i] as usize;
                        let val = if wv < 2049 {
                            (a_ch[i] as f32) * inv[wv]
                        } else {
                            (a_ch[i] as f32) / (wv as f32)
                        };
                        ch[i] = (val - BLACK).max(0.0);
                    }
                });
            }
        });
        out
    }
}

/// Despike isolated hot and cold pixels on each Bayer sub-plane independently,
/// plus conceal any genuine outlier R/B leaky column (4-way parallel).
fn despike_bayer(bayer: &mut [f32], w: usize, h: usize) {
    if w < 5 || h < 5 {
        return;
    }
    // 1+2 FUSED: isolated hot/cold pixel & 2-pixel hot pair despike + R/B column mean
    // accumulation in a single parallel pass (eliminates a full 20 MB second read pass!).
    let n_threads = if h >= 64 { 4 } else { 1 };
    let mut col_sum = vec![0.0f64; w];
    let mut col_cnt = vec![0u32; w];
    let collect_cols = w >= 8 && h >= 8;

    if n_threads == 1 {
        for y in 2..h - 2 {
            let ro = y * w;
            let r_up = (y - 2) * w;
            let r_dn = (y + 2) * w;
            for x in 2..w - 2 {
                let c = bayer[ro + x];
                let n0 = bayer[r_up + x];
                let n1 = bayer[r_dn + x];
                let n2 = bayer[ro + x - 2];
                let n3 = bayer[ro + x + 2];
                let (a0, b0) = if n0 < n1 { (n0, n1) } else { (n1, n0) };
                let (c0, d0) = if n2 < n3 { (n2, n3) } else { (n3, n2) };
                let mn = a0.min(c0);
                let mx = b0.max(d0);
                let mx2 = a0.max(c0).max(b0.min(d0));
                let hot1 = c > mx + 3.5 && c > mx * 1.45 + 3.0;
                let cold = c < mn - 10.0 && c < mn * 0.6 - 5.0;
                if hot1 || cold {
                    bayer[ro + x] = 0.25 * (n0 + n1 + n2 + n3);
                } else if c > mx2 + 6.0 && c > mx2 * 2.5 + 5.0 && mx > mx2 * 2.5 + 5.0 {
                    bayer[ro + x] = (n0 + n1 + n2 + n3 - mx) * (1.0 / 3.0);
                }
            }
        }
        if collect_cols {
            let pairs = (h + 1) / 2;
            for py in 0..pairs {
                let y = py * 2;
                let r0 = y * w;
                let r1 = (y + 1).min(h - 1) * w;
                for x in (1..w).step_by(2) {
                    col_sum[x] += bayer[r0 + x] as f64;
                    col_cnt[x] += 1;
                }
                for x in (0..w).step_by(2) {
                    col_sum[x] += bayer[r1 + x] as f64;
                    col_cnt[x] += 1;
                }
            }
        }
    } else {
        let active_h = h - 4;
        // Align rows_per to even so each thread processes clean (even, odd) row pairs
        let rows_per = ((active_h + n_threads - 1) / n_threads + 1) & !1;
        let mut halos: Vec<(usize, usize, Vec<f32>, Vec<f32>)> = Vec::with_capacity(n_threads);
        for t in 0..n_threads {
            let y0 = 2 + t * rows_per;
            if y0 >= h - 2 {
                break;
            }
            let y1 = (y0 + rows_per).min(h - 2);
            let top = bayer[(y0 - 2) * w..y0 * w].to_vec();
            let bot = bayer[y1 * w..(y1 + 2) * w].to_vec();
            halos.push((y0, y1, top, bot));
        }
        let partials: Vec<(Vec<f32>, u32, u32)> = std::thread::scope(|sc| {
            let mut rem = &mut bayer[2 * w..(h - 2) * w];
            let mut handles = Vec::with_capacity(halos.len());
            for (y0, y1, top, bot) in halos {
                let n_rows = y1 - y0;
                let (chunk, next) = rem.split_at_mut(n_rows * w);
                rem = next;
                handles.push(sc.spawn(move || {
                    let mut s = if collect_cols { vec![0.0f32; w] } else { Vec::new() };
                    let (mut r_cnt, mut b_cnt) = (0u32, 0u32);
                    for dy in 0..n_rows {
                        let ro = dy * w;
                        for x in 2..w - 2 {
                            let c = chunk[ro + x];
                            let n0 = if dy < 2 { top[dy * w + x] } else { chunk[(dy - 2) * w + x] };
                            let n1 = if dy + 2 >= n_rows { bot[(dy + 2 - n_rows) * w + x] } else { chunk[(dy + 2) * w + x] };
                            let n2 = chunk[ro + x - 2];
                            let n3 = chunk[ro + x + 2];
                            let (a0, b0) = if n0 < n1 { (n0, n1) } else { (n1, n0) };
                            let (c0, d0) = if n2 < n3 { (n2, n3) } else { (n3, n2) };
                            let mn = a0.min(c0);
                            let mx = b0.max(d0);
                            let mx2 = a0.max(c0).max(b0.min(d0));
                            let hot1 = c > mx + 3.5 && c > mx * 1.45 + 3.0;
                            let cold = c < mn - 10.0 && c < mn * 0.6 - 5.0;
                            if hot1 || cold {
                                chunk[ro + x] = 0.25 * (n0 + n1 + n2 + n3);
                            } else if c > mx2 + 6.0 && c > mx2 * 2.5 + 5.0 && mx > mx2 * 2.5 + 5.0 {
                                chunk[ro + x] = (n0 + n1 + n2 + n3 - mx) * (1.0 / 3.0);
                            }
                        }
                        if collect_cols {
                            let gy = y0 + dy;
                            let row = &chunk[ro..ro + w];
                            if (gy & 1) == 0 {
                                for x in (1..w).step_by(2) {
                                    s[x] += row[x];
                                }
                                r_cnt += 1;
                            } else {
                                for x in (0..w).step_by(2) {
                                    s[x] += row[x];
                                }
                                b_cnt += 1;
                            }
                        }
                    }
                    (s, r_cnt, b_cnt)
                }));
            }
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        if collect_cols {
            for (ps, r_cnt, b_cnt) in partials {
                for x in (1..w).step_by(2) {
                    col_sum[x] += ps[x] as f64;
                    col_cnt[x] += r_cnt;
                }
                for x in (0..w).step_by(2) {
                    col_sum[x] += ps[x] as f64;
                    col_cnt[x] += b_cnt;
                }
            }
        }
    }
    if collect_cols {
        let col_mean: Vec<f32> = (0..w).map(|x| (col_sum[x] / col_cnt[x].max(1) as f64) as f32).collect();
        for x in 2..w - 2 {
            let m = col_mean[x];
            let ml = col_mean[x - 2];
            let mr = col_mean[x + 2];
            let nb = 0.5 * (ml + mr);
            if (m - nb).abs() > 6.0 && (m - ml).abs() > 5.0 && (m - mr).abs() > 5.0 && (m - ml).signum() == (m - mr).signum() {
                let is_r_col = (x & 1) == 1;
                let y0 = if is_r_col { 0 } else { 1 };
                for y in (y0..h).step_by(2) {
                    let ro = y * w;
                    if (m - nb).abs() > 25.0 {
                        bayer[ro + x] = 0.5 * (bayer[ro + x - 2] + bayer[ro + x + 2]);
                    } else {
                        bayer[ro + x] = (bayer[ro + x] - (m - nb)).max(0.0);
                    }
                }
            }
        }
    }
}

/// Apply factory NVM lens-shading correction in place on a GRBG Bayer plane (4-way parallel).
/// Precomputes effective gains `[Gr, R, B, Gb, luma_eff]` at the 9x7 calibration knots
/// so the 1.25M-quad inner loop uses pure bilinear FMA with zero divisions or `powf`.
fn apply_nvm_lsc(bayer: &mut [f32], w: usize, h: usize, nvm: &NvmCal) -> Vec<f32> {
    let (cy0, cy1) = ((h / 3) & !1, (2 * h / 3) & !1);
    let (cx0, cx1) = ((w / 3) & !1, (2 * w / 3) & !1);
    let (mut rc, mut bc) = (0.0f64, 0.0f64);
    for y in (cy0..cy1).step_by(4) {
        let r0 = y * w;
        let r1 = (y + 1).min(h - 1) * w;
        for x in (cx0..cx1).step_by(4) {
            rc += bayer[r0 + x + 1] as f64;
            bc += bayer[r1 + x] as f64;
        }
    }
    let rb = (rc / bc.max(1.0)) as f32;
    let t_tung = ((rb - 1.35) / (2.10 - 1.35)).clamp(0.0, 0.85);
    let grid = nvm.blended_grid(t_tung);

    let c0 = grid[3][4][0];
    let c1 = grid[3][4][1];
    let c2 = grid[3][4][2];
    let c3 = grid[3][4][3];
    let pow_lut = pow085_lut();
    // Precompute final channel gains + luma ceiling at all 7x9 knots: [Gr, R, B, Gb, luma_eff]
    let mut gain_grid = [[[1.0f32; 5]; 9]; 7];
    for iy in 0..7 {
        for ix in 0..9 {
            let v0 = grid[iy][ix][0].max(1.0);
            let v1 = grid[iy][ix][1].max(1.0);
            let v2 = grid[iy][ix][2].max(1.0);
            let v3 = grid[iy][ix][3].max(1.0);
            let gr_g = c1 / v1;
            let gb_g = c3 / v3;
            let luma_g = 0.5 * (gr_g + gb_g);
            let luma_eff = pow085_with_lut(pow_lut, luma_g);
            let s = luma_eff / luma_g;
            gain_grid[iy][ix] = [gr_g * s, (c0 / v0) * s, (c2 / v2) * s, gb_g * s, luma_eff];
        }
    }

    let hh = h / 2;
    let hw = w / 2;
    let mut lsc_luma = vec![1.0f32; hw * hh];
    let sy_den = (hh.saturating_sub(1)).max(1) as f32;
    let sx_den = (hw.saturating_sub(1)).max(1) as f32;
    let mut ix_tab = vec![0usize; hw];
    let mut fx_tab = vec![0.0f32; hw];
    for x in 0..hw {
        let f = (x as f32) * 8.0 / sx_den;
        let i = (f.floor() as usize).min(7);
        ix_tab[x] = i;
        fx_tab[x] = f - i as f32;
    }

    let n_threads = if hh >= 32 { 4 } else { 1 };
    let qrows_per = (hh + n_threads - 1) / n_threads;
    let ix_ref = &ix_tab[..];
    let fx_ref = &fx_tab[..];
    std::thread::scope(|sc| {
        let mut b_rem = &mut bayer[..2 * hh * w];
        let mut l_rem = &mut lsc_luma[..];
        for t in 0..n_threads {
            let qy0 = t * qrows_per;
            if qy0 >= hh {
                break;
            }
            let qy1 = (qy0 + qrows_per).min(hh);
            let nq = qy1 - qy0;
            let (b_ch, b_next) = b_rem.split_at_mut(nq * 2 * w);
            b_rem = b_next;
            let (l_ch, l_next) = l_rem.split_at_mut(nq * hw);
            l_rem = l_next;
            sc.spawn(move || {
                for dq in 0..nq {
                    let qy = qy0 + dq;
                    let fy_g = (qy as f32) * 6.0 / sy_den;
                    let iy = (fy_g.floor() as usize).min(5);
                    let fy = fy_g - iy as f32;
                    let om_fy = 1.0 - fy;
                    let mut row_g = [[0.0f32; 5]; 9];
                    for col in 0..9 {
                        for ch in 0..5 {
                            row_g[col][ch] = om_fy * gain_grid[iy][col][ch] + fy * gain_grid[iy + 1][col][ch];
                        }
                    }
                    let (r0_slice, r1_slice) = b_ch[(2 * dq) * w..(2 * dq + 2) * w].split_at_mut(w);
                    let l_row = &mut l_ch[dq * hw..(dq + 1) * hw];
                    for qx in 0..hw {
                        let ix = ix_ref[qx];
                        let fx = fx_ref[qx];
                        let om_fx = 1.0 - fx;
                        let g0 = &row_g[ix];
                        let g1 = &row_g[ix + 1];
                        let x = 2 * qx;
                        r0_slice[x] *= om_fx * g0[0] + fx * g1[0];
                        r0_slice[x + 1] *= om_fx * g0[1] + fx * g1[1];
                        r1_slice[x] *= om_fx * g0[2] + fx * g1[2];
                        r1_slice[x + 1] *= om_fx * g0[3] + fx * g1[3];
                        l_row[qx] = om_fx * g0[4] + fx * g1[4];
                    }
                }
            });
        }
    });
    lsc_luma
}

/// Compute percentile `pct` (0..100) on a small scratch slice in O(N) via quickselect
fn percentile_inplace(vals: &mut [f32], pct: f32) -> f32 {
    if vals.is_empty() {
        return 0.0;
    }
    let idx = (((pct / 100.0) * (vals.len() - 1) as f32).round() as usize).min(vals.len() - 1);
    *vals.select_nth_unstable_by(idx, |a, b| a.total_cmp(b)).1
}

/// Measured 10-bit sensor saturation over black (Toshiba 0x0c-563a clips at
/// ~1014 DN = ~950.7 over black; using 942 catches clipped speculars cleanly).
const SAT_RAW: f32 = 942.0;

/// Estimate neutral-weighted + locus-constrained AWB gains `[R, G=1, B]`,
/// highlight-safe linear exposure scale, and optical veiling glare directly
/// from the LSC-corrected Bayer plane (every 4th quad -> < 2 ms!).
fn estimate_still_params(
    bayer: &[f32],
    w: usize,
    h: usize,
    nvm: Option<&NvmCal>,
    lsc_luma: Option<&[f32]>,
    fallback: Option<&Ae>,
    ev: f32,
) -> ([f32; 3], f32, f32) {
    let sw = w / 2;
    let sh = h / 2;
    let cap = (sh / 4 + 1) * (sw / 4 + 1);
    let mut rs = Vec::with_capacity(cap);
    let mut gs = Vec::with_capacity(cap);
    let mut bs = Vec::with_capacity(cap);
    let mut lums = Vec::with_capacity(cap);
    let mut unclipped = Vec::with_capacity(cap);
    for qy in (0..sh).step_by(4) {
        let r0 = (2 * qy) * w;
        let r1 = (2 * qy + 1) * w;
        let lro = qy * sw;
        for qx in (0..sw).step_by(4) {
            let x = 2 * qx;
            let rv = bayer[r0 + x + 1];
            let gv = 0.5 * (bayer[r0 + x] + bayer[r1 + x + 1]);
            let bv = bayer[r1 + x];
            let lg = lsc_luma.map(|t| t[lro + qx]).unwrap_or(1.0);
            let sat_lim = 0.90 * SAT_RAW * lg;
            rs.push(rv);
            gs.push(gv);
            bs.push(bv);
            lums.push(0.299 * rv + 0.587 * gv + 0.114 * bv);
            unclipped.push(rv < sat_lim && gv < sat_lim && bv < sat_lim);
        }
    }
    if lums.len() < 16 {
        let wb = fallback.map(|a| [a.wb[0], 1.0, a.wb[1]]).unwrap_or([1.15, 1.0, 1.48]);
        let sc = fallback.map(|a| a.gain / (WHITE - BLACK)).unwrap_or(1.0 / (WHITE - BLACK));
        return (wb, sc, 0.0);
    }

    let mut lum_s = lums.clone();
    let p15 = percentile_inplace(&mut lum_s, 15.0);
    let p97 = percentile_inplace(&mut lum_s, 97.0);
    let lo = p15.max(6.0);

    // 1. Initial grey-world on mid-to-bright unclipped pixels
    let (mut sr, mut sg, mut sb, mut n) = (0.0f64, 0.0f64, 0.0f64, 0u32);
    for i in 0..lums.len() {
        if unclipped[i] && lums[i] > lo && lums[i] < p97 && gs[i] > 3.0 {
            sr += rs[i] as f64;
            sg += gs[i] as f64;
            sb += bs[i] as f64;
            n += 1;
        }
    }
    let (gw_r, gw_b) = if n >= 32 && sr > 1.0 && sb > 1.0 {
        ((sg / sr) as f32, (sg / sb) as f32)
    } else if let Some(a) = fallback {
        (a.wb[0], a.wb[1])
    } else {
        (1.15, 1.48)
    };

    // 2. Refine using bright-weighted neutral unclipped pixels (rejecting strongly coloured objects)
    let (mut wr, mut wgr, mut wb_sum, mut wgb, mut n_neu) = (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0u32);
    let p97_inv = 1.0 / p97.max(1.0);
    for i in 0..lums.len() {
        if unclipped[i] && lums[i] > lo && lums[i] < p97 && gs[i] > 3.0 {
            let rn = rs[i] * gw_r;
            let bn = bs[i] * gw_b;
            let chroma = ((rn - gs[i]).abs() + (bn - gs[i]).abs()) / (gs[i] + 4.0);
            if chroma < 0.35 {
                let wt = ((lums[i] * p97_inv).clamp(0.2, 1.0)).powf(1.2) as f64;
                wr += rs[i] as f64 * wt;
                wgr += gs[i] as f64 * wt;
                wb_sum += bs[i] as f64 * wt;
                wgb += gs[i] as f64 * wt;
                n_neu += 1;
            }
        }
    }
    let est = if n_neu >= 100 && wr > 1.0 && wb_sum > 1.0 {
        [0.70 * (wgr / wr) as f32 + 0.30 * gw_r, 0.70 * (wgb / wb_sum) as f32 + 0.30 * gw_b]
    } else {
        [gw_r, gw_b]
    };
    let wb2 = match nvm {
        Some(c) => c.constrain_wb(est),
        None => [est[0].clamp(0.6, 4.0), est[1].clamp(0.6, 4.0)],
    };
    let wb = [wb2[0], 1.0, wb2[1]];

    // 3. Auto exposure scaling (highlight-safe for normal scenes, plus midtone
    // protection when a small bright spotlight saturates the top 4% of pixels)
    let mut g_s = gs.clone();
    let g_p50 = percentile_inplace(&mut g_s, 50.0);
    let g_p90 = percentile_inplace(&mut g_s, 90.0);
    let g_p96 = percentile_inplace(&mut g_s, 96.0);
    let g_p995 = percentile_inplace(&mut g_s, 99.5);
    let g_mean = (gs.iter().map(|&v| v as f64).sum::<f64>() / gs.len() as f64) as f32;
    let base_scale = (0.58 / g_p96.max(1.0))
        .min(0.94 / g_p995.max(1.0))
        .min(0.35 / g_mean.max(1.0))
        .max((0.55 / g_p96.max(1.0)).min(0.92 / g_p995.max(1.0)));
    // High-contrast / spotlight floor: keep well-lit midtones readable while
    // letting highlight white-recovery + filmic shoulder compress the speculars.
    let hdr_w = ((g_p50 - 12.0) / 18.0).clamp(0.0, 1.0);
    let hdr_scale = (0.14 / g_p50.max(1.0))
        .min(0.88 / g_p90.max(1.0))
        .min(0.32 / g_mean.max(1.0));
    let mut scale = base_scale.max(base_scale + hdr_w * (hdr_scale - base_scale));
    // Cap digital amplification so pitch-black scenes stay dark instead of amplifying pure noise
    let max_scale = MAX_SOFT_GAIN / (WHITE - BLACK);
    scale = scale.clamp(0.5 / (WHITE - BLACK), max_scale);
    // Apply user exposure compensation (stops) on top of auto-normalized scale
    let ev = ev.clamp(-2.0, 2.0);
    if ev.abs() > 1e-3 {
        let ev_mul = 2.0f32.powf(ev);
        let max_ev_scale = (MAX_SOFT_GAIN * ev_mul.max(1.0)).min(14.0) / (WHITE - BLACK);
        scale = (scale * ev_mul).clamp(0.15 / (WHITE - BLACK), max_ev_scale);
    }

    // 4. Optical veiling-glare floor (2nd percentile of min(R,G,B) scaled)
    let mut mins: Vec<f32> = (0..rs.len())
        .step_by(2)
        .map(|i| (rs[i] * wb[0]).min(gs[i]).min(bs[i] * wb[2]) * scale)
        .collect();
    let p2_min = percentile_inplace(&mut mins, 2.0);
    let glare = (p2_min * 0.52).clamp(0.0, 0.020);
    (wb, scale, glare)
}

/// Separable O(N) sliding-window box filter (`radius` on each side, edge-clamped).
/// Split into left/interior/right spans so the hot interior loop is branchless.
fn box_blur(src: &[f32], dst: &mut [f32], tmp: &mut [f32], w: usize, h: usize, radius: usize) {
    if radius == 0 || w == 0 || h == 0 {
        dst.copy_from_slice(src);
        return;
    }
    let inv_k = 1.0 / (2 * radius + 1) as f32;
    let r = radius;
    let wm1 = w - 1;
    let hm1 = h - 1;
    // Horizontal pass: src -> tmp
    if w > 2 * r + 2 {
        for y in 0..h {
            let srow = &src[y * w..(y + 1) * w];
            let trow = &mut tmp[y * w..(y + 1) * w];
            let mut acc = srow[0] * (r as f32 + 1.0);
            for dx in 1..=r {
                acc += srow[dx];
            }
            trow[0] = acc * inv_k;
            for x in 1..=r {
                acc += srow[x + r] - srow[0];
                trow[x] = acc * inv_k;
            }
            for x in (r + 1)..(w - r) {
                acc += srow[x + r] - srow[x - r - 1];
                trow[x] = acc * inv_k;
            }
            for x in (w - r)..w {
                acc += srow[wm1] - srow[x - r - 1];
                trow[x] = acc * inv_k;
            }
        }
    } else {
        let ri = r as isize;
        let wm1i = wm1 as isize;
        for y in 0..h {
            let ro = y * w;
            let mut acc = 0.0f32;
            for dx in -ri..=ri {
                acc += src[ro + dx.clamp(0, wm1i) as usize];
            }
            tmp[ro] = acc * inv_k;
            for x in 1..w {
                let add_x = (x as isize + ri).min(wm1i) as usize;
                let sub_x = (x as isize - ri - 1).max(0) as usize;
                acc += src[ro + add_x] - src[ro + sub_x];
                tmp[ro + x] = acc * inv_k;
            }
        }
    }
    // Vertical pass: tmp -> dst (row-major for cache locality & NEON auto-vectorization)
    let mut col_acc = vec![0.0f32; w];
    if h > 2 * r + 2 {
        let r0 = &tmp[0..w];
        let f_init = r as f32 + 1.0;
        for x in 0..w {
            col_acc[x] = r0[x] * f_init;
        }
        for dy in 1..=r {
            let sr = &tmp[dy * w..(dy + 1) * w];
            for x in 0..w {
                col_acc[x] += sr[x];
            }
        }
        for x in 0..w {
            dst[x] = col_acc[x] * inv_k;
        }
        for y in 1..=r {
            let add_r = &tmp[(y + r) * w..(y + r + 1) * w];
            let sub_r = &tmp[0..w];
            let drow = &mut dst[y * w..(y + 1) * w];
            for x in 0..w {
                col_acc[x] += add_r[x] - sub_r[x];
                drow[x] = col_acc[x] * inv_k;
            }
        }
        for y in (r + 1)..(h - r) {
            let add_r = &tmp[(y + r) * w..(y + r + 1) * w];
            let sub_r = &tmp[(y - r - 1) * w..(y - r) * w];
            let drow = &mut dst[y * w..(y + 1) * w];
            for x in 0..w {
                col_acc[x] += add_r[x] - sub_r[x];
                drow[x] = col_acc[x] * inv_k;
            }
        }
        let last_r = &tmp[hm1 * w..(hm1 + 1) * w];
        for y in (h - r)..h {
            let sub_r = &tmp[(y - r - 1) * w..(y - r) * w];
            let drow = &mut dst[y * w..(y + 1) * w];
            for x in 0..w {
                col_acc[x] += last_r[x] - sub_r[x];
                drow[x] = col_acc[x] * inv_k;
            }
        }
    } else {
        let ri = r as isize;
        let hm1i = hm1 as isize;
        for dy in -ri..=ri {
            let sy = dy.clamp(0, hm1i) as usize * w;
            for x in 0..w {
                col_acc[x] += tmp[sy + x];
            }
        }
        for x in 0..w {
            dst[x] = col_acc[x] * inv_k;
        }
        for y in 1..h {
            let add_y = (y as isize + ri).min(hm1i) as usize * w;
            let sub_y = (y as isize - ri - 1).max(0) as usize * w;
            let doff = y * w;
            for x in 0..w {
                col_acc[x] += tmp[add_y + x] - tmp[sub_y + x];
                dst[doff + x] = col_acc[x] * inv_k;
            }
        }
    }
}

/// Specialized branchless 3x3 (`radius == 1`) box blur (parallelized across rows)
fn box_blur_r1(src: &[f32], dst: &mut [f32], tmp: &mut [f32], w: usize, h: usize) {
    if w < 3 || h < 3 {
        box_blur(src, dst, tmp, w, h, 1);
        return;
    }
    const INV3: f32 = 1.0 / 3.0;
    let n_threads = if h >= 64 { 2 } else { 1 };
    if n_threads == 1 {
        for y in 0..h {
            let s = &src[y * w..(y + 1) * w];
            let t = &mut tmp[y * w..(y + 1) * w];
            t[0] = (s[0] + s[0] + s[1]) * INV3;
            for x in 1..w - 1 {
                t[x] = (s[x - 1] + s[x] + s[x + 1]) * INV3;
            }
            t[w - 1] = (s[w - 2] + s[w - 1] + s[w - 1]) * INV3;
        }
        {
            let t0 = &tmp[0..w];
            let t1 = &tmp[w..2 * w];
            let d0 = &mut dst[0..w];
            for x in 0..w {
                d0[x] = (t0[x] + t0[x] + t1[x]) * INV3;
            }
        }
        for y in 1..h - 1 {
            let tu = &tmp[(y - 1) * w..y * w];
            let tc = &tmp[y * w..(y + 1) * w];
            let td = &tmp[(y + 1) * w..(y + 2) * w];
            let d = &mut dst[y * w..(y + 1) * w];
            for x in 0..w {
                d[x] = (tu[x] + tc[x] + td[x]) * INV3;
            }
        }
        {
            let tu = &tmp[(h - 2) * w..(h - 1) * w];
            let tc = &tmp[(h - 1) * w..h * w];
            let d = &mut dst[(h - 1) * w..h * w];
            for x in 0..w {
                d[x] = (tu[x] + tc[x] + tc[x]) * INV3;
            }
        }
    } else {
        let rows_per = (h + n_threads - 1) / n_threads;
        std::thread::scope(|sc| {
            for (ti, t_ch) in tmp.chunks_mut(rows_per * w).enumerate() {
                let y0 = ti * rows_per;
                let nr = t_ch.len() / w;
                sc.spawn(move || {
                    for dy in 0..nr {
                        let s = &src[(y0 + dy) * w..(y0 + dy + 1) * w];
                        let t = &mut t_ch[dy * w..(dy + 1) * w];
                        t[0] = (s[0] + s[0] + s[1]) * INV3;
                        for x in 1..w - 1 {
                            t[x] = (s[x - 1] + s[x] + s[x + 1]) * INV3;
                        }
                        t[w - 1] = (s[w - 2] + s[w - 1] + s[w - 1]) * INV3;
                    }
                });
            }
        });
        let tmp_ref: &[f32] = tmp;
        std::thread::scope(|sc| {
            for (ti, d_ch) in dst.chunks_mut(rows_per * w).enumerate() {
                let y0 = ti * rows_per;
                let nr = d_ch.len() / w;
                sc.spawn(move || {
                    for dy in 0..nr {
                        let y = y0 + dy;
                        let yu = y.saturating_sub(1);
                        let yd = (y + 1).min(h - 1);
                        let tu = &tmp_ref[yu * w..(yu + 1) * w];
                        let tc = &tmp_ref[y * w..(y + 1) * w];
                        let td = &tmp_ref[yd * w..(yd + 1) * w];
                        let d = &mut d_ch[dy * w..(dy + 1) * w];
                        for x in 0..w {
                            d[x] = (tu[x] + tc[x] + td[x]) * INV3;
                        }
                    }
                });
            }
        });
    }
}

/// Compute self-guided filter coefficients `(mean_a, mean_b)` for luma `guide` (2-way parallel).
fn guided_coeffs_self(guide: &[f32], w: usize, h: usize, radius: usize, eps: f32) -> (Vec<f32>, Vec<f32>) {
    let n = w * h;
    let blur = |s: &[f32], d: &mut [f32], t: &mut [f32]| {
        if radius == 1 {
            box_blur_r1(s, d, t, w, h);
        } else {
            box_blur(s, d, t, w, h, radius);
        }
    };
    let (mut mean_i, mut corr_i) = std::thread::scope(|sc| {
        let h_m = sc.spawn(|| {
            let mut tmp = vec![0.0f32; n];
            let mut dst = vec![0.0f32; n];
            blur(guide, &mut dst, &mut tmp);
            dst
        });
        let ii: Vec<f32> = guide.iter().map(|&v| v * v).collect();
        let mut tmp = vec![0.0f32; n];
        let mut ci = vec![0.0f32; n];
        blur(&ii, &mut ci, &mut tmp);
        (h_m.join().unwrap(), ci)
    });

    for i in 0..n {
        let m = mean_i[i];
        let var = (corr_i[i] - m * m).max(0.0);
        let ai = var / (var + eps);
        corr_i[i] = ai;
        mean_i[i] = m * (1.0 - ai);
    }
    std::thread::scope(|sc| {
        let h_a = sc.spawn(|| {
            let mut tmp = vec![0.0f32; n];
            let mut dst = vec![0.0f32; n];
            blur(&corr_i, &mut dst, &mut tmp);
            dst
        });
        let mut tmp = vec![0.0f32; n];
        let mut mb = vec![0.0f32; n];
        blur(&mean_i, &mut mb, &mut tmp);
        (h_a.join().unwrap(), mb)
    })
}

/// Fast Guided Filter (He et al. 2015): downsamples chroma guide+input 2x2 to
/// quarter-res when large (effective 20x20 window, full-res guide preserves 100%
/// of edges at recombination) while running half-res luma guided filter in parallel.
/// Returns `((a_cb, b_cb), (a_cr, b_cr), (cw, ch, c_shift), y_ab)`.
#[allow(clippy::type_complexity)]
fn guided_coeffs_all(
    y_sub: &[f32],
    cb_sub: &[f32],
    cr_sub: &[f32],
    w: usize,
    h: usize,
    c_rad: usize,
    c_eps: f32,
    y_rad: usize,
    y_eps: f32,
) -> ((Vec<f32>, Vec<f32>), (Vec<f32>, Vec<f32>), (usize, usize, usize), Option<(Vec<f32>, Vec<f32>)>) {
    let use_quarter = w >= 64 && h >= 64 && c_rad >= 4;
    let (cw, ch, c_shift, cr_eff) = if use_quarter {
        (w / 2, h / 2, 2usize, (c_rad / 2).max(2))
    } else {
        (w, h, 1usize, c_rad)
    };
    let cn = cw * ch;

    // Run half-res luma guided filter on 2 cores in parallel with quarter-res chroma on 2 cores!
    let (y_ab, chroma_res) = std::thread::scope(|sc| {
        let h_y = sc.spawn(|| {
            if y_rad > 0 {
                Some(guided_coeffs_self(y_sub, w, h, y_rad, y_eps))
            } else {
                None
            }
        });

        let (yq_owned, cbq_owned, crq_owned);
        let (yg, cbg, crg): (&[f32], &[f32], &[f32]) = if use_quarter {
            let mut yq = vec![0.0f32; cn];
            let mut cbq = vec![0.0f32; cn];
            let mut crq = vec![0.0f32; cn];
            for qy in 0..ch {
                let r0 = (2 * qy) * w;
                let r1 = (2 * qy + 1) * w;
                let qo = qy * cw;
                for qx in 0..cw {
                    let x = 2 * qx;
                    yq[qo + qx] = 0.25 * (y_sub[r0 + x] + y_sub[r0 + x + 1] + y_sub[r1 + x] + y_sub[r1 + x + 1]);
                    cbq[qo + qx] = 0.25 * (cb_sub[r0 + x] + cb_sub[r0 + x + 1] + cb_sub[r1 + x] + cb_sub[r1 + x + 1]);
                    crq[qo + qx] = 0.25 * (cr_sub[r0 + x] + cr_sub[r0 + x + 1] + cr_sub[r1 + x] + cr_sub[r1 + x + 1]);
                }
            }
            yq_owned = yq;
            cbq_owned = cbq;
            crq_owned = crq;
            (&yq_owned, &cbq_owned, &crq_owned)
        } else {
            (y_sub, cb_sub, cr_sub)
        };

        let (mean_i, mut inv_var_eps, mean_cb, mean_cr) = std::thread::scope(|sc2| {
            let h_mi = sc2.spawn(|| {
                let mut tmp = vec![0.0f32; cn];
                let mut mi = vec![0.0f32; cn];
                box_blur(yg, &mut mi, &mut tmp, cw, ch, cr_eff);
                let mut mcb = vec![0.0f32; cn];
                box_blur(cbg, &mut mcb, &mut tmp, cw, ch, cr_eff);
                (mi, mcb)
            });
            let ii: Vec<f32> = yg.iter().map(|&v| v * v).collect();
            let mut tmp = vec![0.0f32; cn];
            let mut ci = vec![0.0f32; cn];
            box_blur(&ii, &mut ci, &mut tmp, cw, ch, cr_eff);
            drop(ii);
            let mut mcr = vec![0.0f32; cn];
            box_blur(crg, &mut mcr, &mut tmp, cw, ch, cr_eff);
            let (mi, mcb) = h_mi.join().unwrap();
            (mi, ci, mcb, mcr)
        });
        for i in 0..cn {
            let m = mean_i[i];
            let var = (inv_var_eps[i] - m * m).max(0.0);
            inv_var_eps[i] = 1.0 / (var + c_eps);
        }

        let ((a_cb, b_cb), (a_cr, b_cr)) = std::thread::scope(|sc2| {
            let mi_ref = &mean_i[..];
            let iv_ref = &inv_var_eps[..];
            let h_cb = sc2.spawn(move || {
                let ip: Vec<f32> = (0..cn).map(|i| yg[i] * cbg[i]).collect();
                let mut tmp = vec![0.0f32; cn];
                let mut corr_ip = vec![0.0f32; cn];
                box_blur(&ip, &mut corr_ip, &mut tmp, cw, ch, cr_eff);
                drop(ip);
                let mut b = mean_cb;
                for i in 0..cn {
                    let m = mi_ref[i];
                    let mp = b[i];
                    let ai = (corr_ip[i] - m * mp) * iv_ref[i];
                    corr_ip[i] = ai;
                    b[i] = mp - ai * m;
                }
                let mut ma = vec![0.0f32; cn];
                let mut mb = vec![0.0f32; cn];
                box_blur(&corr_ip, &mut ma, &mut tmp, cw, ch, cr_eff);
                box_blur(&b, &mut mb, &mut tmp, cw, ch, cr_eff);
                (ma, mb)
            });
            let ip: Vec<f32> = (0..cn).map(|i| yg[i] * crg[i]).collect();
            let mut tmp = vec![0.0f32; cn];
            let mut corr_ip = vec![0.0f32; cn];
            box_blur(&ip, &mut corr_ip, &mut tmp, cw, ch, cr_eff);
            drop(ip);
            let mut b = mean_cr;
            for i in 0..cn {
                let m = mi_ref[i];
                let mp = b[i];
                let ai = (corr_ip[i] - m * mp) * iv_ref[i];
                corr_ip[i] = ai;
                b[i] = mp - ai * m;
            }
            let mut ma = vec![0.0f32; cn];
            let mut mb = vec![0.0f32; cn];
            box_blur(&corr_ip, &mut ma, &mut tmp, cw, ch, cr_eff);
            box_blur(&b, &mut mb, &mut tmp, cw, ch, cr_eff);
            (h_cb.join().unwrap(), (ma, mb))
        });

        (h_y.join().unwrap(), (a_cb, b_cb, a_cr, b_cr))
    });
    let (ma_cb, mb_cb, ma_cr, mb_cr) = chroma_res;
    ((ma_cb, mb_cb), (ma_cr, mb_cr), (cw, ch, c_shift), y_ab)
}

#[cfg(test)]
fn guided_coeffs(guide: &[f32], p: &[f32], w: usize, h: usize, radius: usize, eps: f32, same_guide: bool) -> (Vec<f32>, Vec<f32>) {
    if same_guide {
        guided_coeffs_self(guide, w, h, radius, eps)
    } else {
        let ((a, b), _, _, _) = guided_coeffs_all(guide, p, p, w, h, radius, eps, 0, eps);
        (a, b)
    }
}

/// Filmic sRGB transfer is now implemented via the 4096-entry LUT `filmic_srgb()`
/// near the top of this module.

/// Full-resolution still ISP pipeline on a linear black-subtracted GRBG Bayer
/// frame (single or burst-merged). Memory-optimized (~70 MB peak for 5 MP) and
/// parallelized across 4 CPU threads for fast execution on quad-core ARMv7.
pub fn develop_still(
    bayer: Vec<f32>,
    w: usize,
    h: usize,
    nvm: Option<&NvmCal>,
    n_frames: u32,
    fallback_ae: Option<&Ae>,
    use_auto_params: bool,
) -> Vec<u8> {
    develop_still_ev(bayer, w, h, nvm, n_frames, fallback_ae, use_auto_params, 0.0)
}

/// Full-resolution still ISP pipeline with optional exposure compensation `ev` (stops).
/// Returns RGBA8 (`w * h * 4` bytes).
pub fn develop_still_ev(
    bayer: Vec<f32>,
    w: usize,
    h: usize,
    nvm: Option<&NvmCal>,
    n_frames: u32,
    fallback_ae: Option<&Ae>,
    use_auto_params: bool,
    ev: f32,
) -> Vec<u8> {
    develop_still_ev_fmt(bayer, w, h, nvm, n_frames, fallback_ae, use_auto_params, ev, 4)
}

/// Full-resolution still ISP pipeline outputting packed RGB8 (`w * h * 3` bytes),
/// saving 5 MB allocation and eliminating the RGBA->RGB copy before JPEG encoding.
pub fn develop_still_ev_rgb(
    bayer: Vec<f32>,
    w: usize,
    h: usize,
    nvm: Option<&NvmCal>,
    n_frames: u32,
    fallback_ae: Option<&Ae>,
    use_auto_params: bool,
    ev: f32,
) -> Vec<u8> {
    develop_still_ev_fmt(bayer, w, h, nvm, n_frames, fallback_ae, use_auto_params, ev, 3)
}

fn develop_still_ev_fmt(
    mut bayer: Vec<f32>,
    w: usize,
    h: usize,
    nvm: Option<&NvmCal>,
    n_frames: u32,
    fallback_ae: Option<&Ae>,
    use_auto_params: bool,
    ev: f32,
    bpp: usize,
) -> Vec<u8> {
    // 1. Hot/cold pixel despike + defect column concealment (4-way parallel)
    despike_bayer(&mut bayer, w, h);

    // 2. Factory OTP NVM Lens Shading Correction (4-way parallel)
    let lsc_luma = nvm.map(|cal| apply_nvm_lsc(&mut bayer, w, h, cal));

    // 3. White balance, exposure scaling, and veiling glare
    let (wb, scale, glare) = if use_auto_params {
        estimate_still_params(&bayer, w, h, nvm, lsc_luma.as_deref(), fallback_ae, ev)
    } else {
        let ae = fallback_ae.cloned().unwrap_or_default();
        ([ae.wb[0], 1.0, ae.wb[1]], ae.gain / (WHITE - BLACK), 0.008)
    };
    let inv_glare = 1.0 / (1.0 - glare).max(0.5);
    let k_r = wb[0] * scale;
    let k_g = wb[1] * scale;
    let k_b = wb[2] * scale;
    let min_wb = wb[0].min(wb[1]).min(wb[2]);

    // 4. Fused Malvar-He-Cutler 5x5 demosaicing -> WB + glare + CCM + filmic sRGB
    // -> full-res Y plane (u16 = 10 MB, half DRAM traffic!) + 2x2 half-res (Y_sub, Cb_sub, Cr_sub)
    let hw = (w / 2).max(1);
    let hh = (h / 2).max(1);
    let mut y_full = vec![0u16; w * h];
    let mut y_sub = vec![0.0f32; hw * hh];
    let mut cb_sub = vec![0.0f32; hw * hh];
    let mut cr_sub = vec![0.0f32; hw * hh];

    let srgb_lut = filmic_srgb_lut();
    let bayer_ref: &[f32] = &bayer;
    let lsc_luma_ref: Option<&[f32]> = lsc_luma.as_deref();
    let wm1 = (w - 1) as isize;
    let hm1 = (h - 1) as isize;
    let n_threads = if h >= 64 { 4 } else { 1 };
    let pair_rows = (hh + n_threads - 1) / n_threads;

    let c00 = CCM[0][0]; let c01 = CCM[0][1]; let c02 = CCM[0][2];
    let c10 = CCM[1][0]; let c11 = CCM[1][1]; let c12 = CCM[1][2];
    let c20 = CCM[2][0]; let c21 = CCM[2][1]; let c22 = CCM[2][2];

    std::thread::scope(|sc| {
        let mut y_rem = &mut y_full[..];
        let mut ys_rem = &mut y_sub[..];
        let mut cb_rem = &mut cb_sub[..];
        let mut cr_rem = &mut cr_sub[..];
        for t in 0..n_threads {
            let sy0 = t * pair_rows;
            if sy0 >= hh {
                break;
            }
            let sy1 = ((t + 1) * pair_rows).min(hh);
            let y0 = sy0 * 2;
            let y1 = if t + 1 == n_threads || sy1 >= hh { h } else { sy1 * 2 };
            let (y_chunk, y_next) = y_rem.split_at_mut((y1 - y0) * w);
            y_rem = y_next;
            let (ys_chunk, ys_next) = ys_rem.split_at_mut((sy1 - sy0) * hw);
            ys_rem = ys_next;
            let (cb_chunk, cb_next) = cb_rem.split_at_mut((sy1 - sy0) * hw);
            cb_rem = cb_next;
            let (cr_chunk, cr_next) = cr_rem.split_at_mut((sy1 - sy0) * hw);
            cr_rem = cr_next;

            sc.spawn(move || {
                let at = |x: isize, y: isize| -> f32 {
                    bayer_ref[(y.clamp(0, hm1) as usize) * w + (x.clamp(0, wm1) as usize)]
                };
                let shade = |rv: f32, gv: f32, bv: f32, sat_lsc: f32| -> (f32, f32, f32) {
                    let mut r_l = ((rv.max(0.0) * k_r) - glare).max(0.0) * inv_glare;
                    let mut g_l = ((gv.max(0.0) * k_g) - glare).max(0.0) * inv_glare;
                    let mut b_l = ((bv.max(0.0) * k_b) - glare).max(0.0) * inv_glare;
                    let raw_max = rv.max(gv).max(bv);
                    if raw_max > 0.90 * sat_lsc {
                        let clip_lin = ((sat_lsc * min_wb * scale) - glare).max(0.05) * inv_glare;
                        r_l = r_l.min(clip_lin);
                        g_l = g_l.min(clip_lin);
                        b_l = b_l.min(clip_lin);
                        let sat_t = ((raw_max - 0.92 * sat_lsc) / (0.08 * sat_lsc)).clamp(0.0, 1.0);
                        if sat_t > 0.0 {
                            let hi = r_l.max(g_l).max(b_l);
                            let mn = r_l.min(g_l).min(b_l);
                            let ratio = (mn / hi.max(1e-4)).clamp(0.0, 1.0);
                            let desat = sat_t * sat_t * (0.40 + 0.60 * ratio);
                            r_l += (hi - r_l) * desat;
                            g_l += (hi - g_l) * desat;
                            b_l += (hi - b_l) * desat;
                        }
                    }
                    let rs = filmic_srgb_with_lut(srgb_lut, c00 * r_l + c01 * g_l + c02 * b_l);
                    let gs = filmic_srgb_with_lut(srgb_lut, c10 * r_l + c11 * g_l + c12 * b_l);
                    let bs = filmic_srgb_with_lut(srgb_lut, c20 * r_l + c21 * g_l + c22 * b_l);
                    let yv = 0.299 * rs + 0.587 * gs + 0.114 * bs;
                    let cb = -0.168736 * rs - 0.331264 * gs + 0.5 * bs;
                    let cr = 0.5 * rs - 0.418688 * gs - 0.081312 * bs;
                    (yv, cb, cr)
                };

                for y in y0..y1 {
                    let yi = y as isize;
                    let ro = y * w;
                    let local_ro = (y - y0) * w;
                    let sy = (y / 2).min(sy1 - 1) - sy0;
                    let sub_ro = sy * hw;
                    let g_sub_ro = (y / 2).min(hh - 1) * hw;
                    let odd_y = (y & 1) != 0;
                    let interior_y = y >= 2 && y + 2 < h && w >= 6;

                    if interior_y {
                        let rm2 = (y - 2) * w;
                        let rm1 = (y - 1) * w;
                        let rp1 = (y + 1) * w;
                        let rp2 = (y + 2) * w;
                        let r_m2 = &bayer_ref[rm2..rm2 + w];
                        let r_m1 = &bayer_ref[rm1..rm1 + w];
                        let r_0 = &bayer_ref[ro..ro + w];
                        let r_p1 = &bayer_ref[rp1..rp1 + w];
                        let r_p2 = &bayer_ref[rp2..rp2 + w];
                        let y_dst = &mut y_chunk[local_ro..local_ro + w];

                        // Left border (x = 0, 1)
                        for x in 0..2 {
                            let xi = x as isize;
                            let c = at(xi, yi);
                            let h_avg = 0.5 * (at(xi - 1, yi) + at(xi + 1, yi));
                            let v_avg = 0.5 * (at(xi, yi - 1) + at(xi, yi + 1));
                            let d_avg = 0.25 * (at(xi - 1, yi - 1) + at(xi + 1, yi - 1) + at(xi - 1, yi + 1) + at(xi + 1, yi + 1));
                            let g_avg = 0.5 * (h_avg + v_avg);
                            let (rv, gv, bv) = match (odd_y, (x & 1) != 0) {
                                (false, false) => (h_avg, c, v_avg),
                                (false, true) => (c, g_avg, d_avg),
                                (true, false) => (d_avg, g_avg, c),
                                (true, true) => (v_avg, c, h_avg),
                            };
                            let sx_sub = x >> 1;
                            let sat_lsc = SAT_RAW * lsc_luma_ref.map_or(1.0, |t| t[g_sub_ro + sx_sub]);
                            let (yv, cb, cr) = shade(rv, gv, bv, sat_lsc);
                            y_dst[x] = (yv * 65535.0 + 0.5) as u16;
                            let sidx = sub_ro + sx_sub;
                            ys_chunk[sidx] += 0.25 * yv;
                            cb_chunk[sidx] += 0.25 * cb;
                            cr_chunk[sidx] += 0.25 * cr;
                        }

                        // Branchless paired interior (x = 2, 4, ..., even_end - 2)
                        let even_end = (w - 2) & !1;
                        if !odd_y {
                            // Even row: (x = Gr, x+1 = R)
                            let mut x = 2;
                            while x < even_end {
                                let sx_sub = x >> 1;
                                let sat_lsc = SAT_RAW * lsc_luma_ref.map_or(1.0, |t| t[g_sub_ro + sx_sub]);
                                // Pixel x: Gr (even_y, even_x)
                                let c0 = r_0[x];
                                let diag0 = r_m1[x - 1] + r_m1[x + 1] + r_p1[x - 1] + r_p1[x + 1];
                                let h2_0 = r_0[x - 2] + r_0[x + 2];
                                let v2_0 = r_m2[x] + r_p2[x];
                                let r_h = (5.0 * c0 + 4.0 * (r_0[x - 1] + r_0[x + 1]) - (diag0 + h2_0) + 0.5 * v2_0) * 0.125;
                                let b_v = (5.0 * c0 + 4.0 * (r_m1[x] + r_p1[x]) - (diag0 + v2_0) + 0.5 * h2_0) * 0.125;
                                let (yv0, cb0, cr0) = shade(r_h, c0, b_v, sat_lsc);
                                y_dst[x] = (yv0 * 65535.0 + 0.5) as u16;

                                // Pixel x+1: R (even_y, odd_x)
                                let x1 = x + 1;
                                let c1 = r_0[x1];
                                let hv2 = r_m2[x1] + r_p2[x1] + r_0[x1 - 2] + r_0[x1 + 2];
                                let g_i = (4.0 * c1 + 2.0 * (r_m1[x1] + r_p1[x1] + r_0[x1 - 1] + r_0[x1 + 1]) - hv2) * 0.125;
                                let b_d = (6.0 * c1 + 2.0 * (r_m1[x1 - 1] + r_m1[x1 + 1] + r_p1[x1 - 1] + r_p1[x1 + 1]) - 1.5 * hv2) * 0.125;
                                let (yv1, cb1, cr1) = shade(c1, g_i, b_d, sat_lsc);
                                y_dst[x1] = (yv1 * 65535.0 + 0.5) as u16;

                                let sidx = sub_ro + sx_sub;
                                ys_chunk[sidx] += 0.25 * (yv0 + yv1);
                                cb_chunk[sidx] += 0.25 * (cb0 + cb1);
                                cr_chunk[sidx] += 0.25 * (cr0 + cr1);
                                x += 2;
                            }
                        } else {
                            // Odd row: (x = B, x+1 = Gb)
                            let mut x = 2;
                            while x < even_end {
                                let sx_sub = x >> 1;
                                let sat_lsc = SAT_RAW * lsc_luma_ref.map_or(1.0, |t| t[g_sub_ro + sx_sub]);
                                // Pixel x: B (odd_y, even_x)
                                let c0 = r_0[x];
                                let hv2 = r_m2[x] + r_p2[x] + r_0[x - 2] + r_0[x + 2];
                                let g_i = (4.0 * c0 + 2.0 * (r_m1[x] + r_p1[x] + r_0[x - 1] + r_0[x + 1]) - hv2) * 0.125;
                                let r_d = (6.0 * c0 + 2.0 * (r_m1[x - 1] + r_m1[x + 1] + r_p1[x - 1] + r_p1[x + 1]) - 1.5 * hv2) * 0.125;
                                let (yv0, cb0, cr0) = shade(r_d, g_i, c0, sat_lsc);
                                y_dst[x] = (yv0 * 65535.0 + 0.5) as u16;

                                // Pixel x+1: Gb (odd_y, odd_x)
                                let x1 = x + 1;
                                let c1 = r_0[x1];
                                let diag1 = r_m1[x1 - 1] + r_m1[x1 + 1] + r_p1[x1 - 1] + r_p1[x1 + 1];
                                let h2_1 = r_0[x1 - 2] + r_0[x1 + 2];
                                let v2_1 = r_m2[x1] + r_p2[x1];
                                let r_v = (5.0 * c1 + 4.0 * (r_m1[x1] + r_p1[x1]) - (diag1 + v2_1) + 0.5 * h2_1) * 0.125;
                                let b_h = (5.0 * c1 + 4.0 * (r_0[x1 - 1] + r_0[x1 + 1]) - (diag1 + h2_1) + 0.5 * v2_1) * 0.125;
                                let (yv1, cb1, cr1) = shade(r_v, c1, b_h, sat_lsc);
                                y_dst[x1] = (yv1 * 65535.0 + 0.5) as u16;

                                let sidx = sub_ro + sx_sub;
                                ys_chunk[sidx] += 0.25 * (yv0 + yv1);
                                cb_chunk[sidx] += 0.25 * (cb0 + cb1);
                                cr_chunk[sidx] += 0.25 * (cr0 + cr1);
                                x += 2;
                            }
                        }

                        // Right border (even_end..w)
                        for x in even_end..w {
                            let xi = x as isize;
                            let c = at(xi, yi);
                            let h_avg = 0.5 * (at(xi - 1, yi) + at(xi + 1, yi));
                            let v_avg = 0.5 * (at(xi, yi - 1) + at(xi, yi + 1));
                            let d_avg = 0.25 * (at(xi - 1, yi - 1) + at(xi + 1, yi - 1) + at(xi - 1, yi + 1) + at(xi + 1, yi + 1));
                            let g_avg = 0.5 * (h_avg + v_avg);
                            let (rv, gv, bv) = match (odd_y, (x & 1) != 0) {
                                (false, false) => (h_avg, c, v_avg),
                                (false, true) => (c, g_avg, d_avg),
                                (true, false) => (d_avg, g_avg, c),
                                (true, true) => (v_avg, c, h_avg),
                            };
                            let sx_sub = (x >> 1).min(hw - 1);
                            let sat_lsc = SAT_RAW * lsc_luma_ref.map_or(1.0, |t| t[g_sub_ro + sx_sub]);
                            let (yv, cb, cr) = shade(rv, gv, bv, sat_lsc);
                            y_dst[x] = (yv * 65535.0 + 0.5) as u16;
                            let sidx = sub_ro + sx_sub;
                            ys_chunk[sidx] += 0.25 * yv;
                            cb_chunk[sidx] += 0.25 * cb;
                            cr_chunk[sidx] += 0.25 * cr;
                        }
                    } else {
                        for x in 0..w {
                            let xi = x as isize;
                            let c = at(xi, yi);
                            let h_avg = 0.5 * (at(xi - 1, yi) + at(xi + 1, yi));
                            let v_avg = 0.5 * (at(xi, yi - 1) + at(xi, yi + 1));
                            let d_avg = 0.25 * (at(xi - 1, yi - 1) + at(xi + 1, yi - 1) + at(xi - 1, yi + 1) + at(xi + 1, yi + 1));
                            let g_avg = 0.5 * (h_avg + v_avg);
                            let (rv, gv, bv) = match (odd_y, (x & 1) != 0) {
                                (false, false) => (h_avg, c, v_avg),
                                (false, true) => (c, g_avg, d_avg),
                                (true, false) => (d_avg, g_avg, c),
                                (true, true) => (v_avg, c, h_avg),
                            };
                            let sx_sub = (x / 2).min(hw - 1);
                            let sat_lsc = SAT_RAW * lsc_luma_ref.map_or(1.0, |t| t[g_sub_ro + sx_sub]);
                            let (yv, cb, cr) = shade(rv, gv, bv, sat_lsc);
                            y_chunk[local_ro + x] = (yv * 65535.0 + 0.5) as u16;
                            let sidx = sub_ro + sx_sub;
                            ys_chunk[sidx] += 0.25 * yv;
                            cb_chunk[sidx] += 0.25 * cb;
                            cr_chunk[sidx] += 0.25 * cr;
                        }
                    }
                }
            });
        }
    });
    drop(bayer);
    drop(lsc_luma);

    // 5. Fast guided filter on Cb, Cr (quarter-res coefficients + full-res guide!) and half-res Luma Y
    let c_rad = if hw >= 16 && hh >= 16 { 5 } else { 1 };
    let y_rad = if hw >= 8 && hh >= 8 { 1 } else { 0 };
    let noise_lvl = (scale * 200.0) / (n_frames.max(1) as f32).sqrt();
    let luma_eps = (0.00050 * noise_lvl).clamp(0.00035, 0.0018);

    let ((a_cb, b_cb), (a_cr, b_cr), (cw, ch, c_shift), y_ab) = guided_coeffs_all(&y_sub, &cb_sub, &cr_sub, hw, hh, c_rad, 0.0022, y_rad, luma_eps);
    drop(y_sub);
    drop(cb_sub);
    drop(cr_sub);

    // 6+7+8 FUSED: single-pass row-streaming guided luma + separable [1,2,1]/4 unsharp +
    // guided Cb/Cr recombination -> RGB/RGBA output (4-way parallel, L1-resident 3-row ring!).
    // Zero-init (calloc) avoids single-threaded 15 MB memset(0xff) when outputting RGB8!
    let mut out = if bpp == 3 {
        vec![0u8; w * h * 3]
    } else {
        vec![255u8; w * h * 4]
    };
    let y0_ref: &[u16] = &y_full;
    let ay_ref: Option<&[f32]> = y_ab.as_ref().map(|(a, _)| a.as_slice());
    let by_ref: Option<&[f32]> = y_ab.as_ref().map(|(_, b)| b.as_slice());
    let acb_ref: &[f32] = &a_cb;
    let bcb_ref: &[f32] = &b_cb;
    let acr_ref: &[f32] = &a_cr;
    let bcr_ref: &[f32] = &b_cr;
    let do_blur = w >= 4 && h >= 4;
    let rows_per = (h + n_threads - 1) / n_threads;

    std::thread::scope(|sc| {
        for (t, out_chunk) in out.chunks_mut(rows_per * w * bpp).enumerate() {
            let y0 = t * rows_per;
            let n_rows = out_chunk.len() / (w * bpp);
            sc.spawn(move || {
                const INV_U16: f32 = 1.0 / 65535.0;
                let eval_row = |y: usize, yd_buf: &mut [f32], hb_buf: &mut [f32]| {
                    let y_row = &y0_ref[y * w..(y + 1) * w];
                    if let (Some(ay), Some(by)) = (ay_ref, by_ref) {
                        let sro = (y / 2).min(hh - 1) * hw;
                        let ay_row = &ay[sro..sro + hw];
                        let by_row = &by[sro..sro + hw];
                        let pairs = w / 2;
                        for sx in 0..pairs {
                            let a = ay_row[sx] * INV_U16;
                            let b = by_row[sx];
                            let x = sx * 2;
                            yd_buf[x] = (a * y_row[x] as f32 + b).max(0.0).min(1.0);
                            yd_buf[x + 1] = (a * y_row[x + 1] as f32 + b).max(0.0).min(1.0);
                        }
                        if (w & 1) != 0 {
                            let sx = hw - 1;
                            yd_buf[w - 1] = (ay_row[sx] * INV_U16 * y_row[w - 1] as f32 + by_row[sx]).max(0.0).min(1.0);
                        }
                    } else {
                        for x in 0..w {
                            yd_buf[x] = y_row[x] as f32 * INV_U16;
                        }
                    }
                    if do_blur {
                        hb_buf[0] = 0.75 * yd_buf[0] + 0.25 * yd_buf[1];
                        for x in 1..w - 1 {
                            hb_buf[x] = 0.25 * yd_buf[x - 1] + 0.5 * yd_buf[x] + 0.25 * yd_buf[x + 1];
                        }
                        hb_buf[w - 1] = 0.25 * yd_buf[w - 2] + 0.75 * yd_buf[w - 1];
                    } else {
                        hb_buf.copy_from_slice(yd_buf);
                    }
                };

                let mut yd_cur = vec![0.0f32; w];
                let mut yd_nxt = vec![0.0f32; w];
                let mut hb_up = vec![0.0f32; w];
                let mut hb_cur = vec![0.0f32; w];
                let mut hb_dn = vec![0.0f32; w];

                if n_rows == 0 {
                    return;
                }
                if y0 == 0 {
                    eval_row(0, &mut yd_cur, &mut hb_cur);
                    hb_up.copy_from_slice(&hb_cur);
                } else {
                    eval_row(y0 - 1, &mut yd_nxt, &mut hb_up);
                    eval_row(y0, &mut yd_cur, &mut hb_cur);
                }

                let cwm1 = cw - 1;
                let chm1 = ch - 1;
                for dy in 0..n_rows {
                    let y = y0 + dy;
                    if y + 1 < h {
                        eval_row(y + 1, &mut yd_nxt, &mut hb_dn);
                    } else {
                        hb_dn.copy_from_slice(&hb_cur);
                    }

                    let y_orig = &y0_ref[y * w..(y + 1) * w];
                    let sub_ro = (y >> c_shift).min(chm1) * cw;
                    let acb = &acb_ref[sub_ro..sub_ro + cw];
                    let bcb = &bcb_ref[sub_ro..sub_ro + cw];
                    let acr = &acr_ref[sub_ro..sub_ro + cw];
                    let bcr = &bcr_ref[sub_ro..sub_ro + cw];
                    let out_row = &mut out_chunk[dy * w * bpp..(dy + 1) * w * bpp];

                    let step = 1usize << c_shift;
                    let mut x = 0usize;
                    let mut sx = 0usize;
                    while x < w {
                        let c_a_cb = acb[sx] * INV_U16;
                        let c_b_cb = bcb[sx];
                        let c_a_cr = acr[sx] * INV_U16;
                        let c_b_cr = bcr[sx];
                        let x_end = (x + step).min(w);
                        while x < x_end {
                            let yv0 = y_orig[x] as f32;
                            let yd = yd_cur[x];
                            let y_out = if do_blur {
                                let y_blur = 0.25 * hb_up[x] + 0.5 * hb_cur[x] + 0.25 * hb_dn[x];
                                let det = yd - y_blur;
                                if det > 0.005 {
                                    (yd + 0.80 * (det - 0.005)).min(1.0)
                                } else if det < -0.005 {
                                    (yd + 0.80 * (det + 0.005)).max(0.0)
                                } else {
                                    yd
                                }
                            } else {
                                yd
                            };

                            let sat_w = ((y_out - 0.03) * (1.0 / 0.16)).max(0.42).min(1.0);
                            let cb = (c_a_cb * yv0 + c_b_cb) * sat_w;
                            let cr = (c_a_cr * yv0 + c_b_cr) * sat_w;

                            let y255 = y_out * 255.0 + 0.5;
                            let rf = (y255 + 357.51 * cr).max(0.0).min(255.0);
                            let gf = (y255 - 87.75468 * cb - 182.10468 * cr).max(0.0).min(255.0);
                            let bf = (y255 + 451.86 * cb).max(0.0).min(255.0);
                            let d = x * bpp;
                            out_row[d] = rf as u8;
                            out_row[d + 1] = gf as u8;
                            out_row[d + 2] = bf as u8;
                            x += 1;
                        }
                        if sx < cwm1 {
                            sx += 1;
                        }
                    }

                    std::mem::swap(&mut yd_cur, &mut yd_nxt);
                    std::mem::swap(&mut hb_up, &mut hb_cur);
                    std::mem::swap(&mut hb_cur, &mut hb_dn);
                }
            });
        }
    });
    out
}

/// Full-size GRBG still development using the supplied `Dev` exposure/WB
/// (kept for direct single-frame callers and unit tests).
pub fn full_rgba(raw: &[u8], w: usize, h: usize, bpl: usize, dev: &Dev) -> Vec<u8> {
    let px = unpack_raw10(raw, w, h, bpl);
    let bayer: Vec<f32> = px.into_iter().map(|v| (v as f32 - BLACK).max(0.0)).collect();
    let k = (dev.mul_q8[1] as f32 / 256.0) * (WHITE - BLACK) / 1023.0;
    let wb_r = if dev.mul_q8[1] > 0 { dev.mul_q8[0] as f32 / dev.mul_q8[1] as f32 } else { 1.0 };
    let wb_b = if dev.mul_q8[1] > 0 { dev.mul_q8[2] as f32 / dev.mul_q8[1] as f32 } else { 1.0 };
    let ae = Ae { exposure: 100, gain: k.max(0.1), wb: [wb_r, wb_b] };
    develop_still(bayer, w, h, None, 1, Some(&ae), false)
}

/// NV12 frame statistics for hardware-ISP AE and closed-loop AWB
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Nv12Stats {
    pub lin_luma: f32,
    pub p96_luma: f32,
    pub clipped: f32,
    pub cb_err: f32,
    pub cr_err: f32,
    pub neutral_n: u32,
}

fn inv_srgb_lut() -> &'static [f32; 256] {
    static LUT: OnceLock<[f32; 256]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = [0.0f32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let s = i as f32 / 255.0;
            *slot = if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) };
        }
        t
    })
}

/// Fast subsampled AE & neutral-chroma AWB statistics on an NV12 frame (`< 0.05 ms` at 640x480)
pub fn nv12_stats_and_awb(nv12: &[u8], w: usize, h: usize, bpl: usize) -> Nv12Stats {
    let uv_off = bpl * h;
    if w < 16 || h < 16 || nv12.len() < uv_off + bpl * (h / 2) {
        return Nv12Stats::default();
    }
    let lut = inv_srgb_lut();
    let step = if w > 1200 { 32 } else { 16 };
    let x0 = (w / 24) & !1;
    let x1 = (w - x0) & !1;
    let y0 = (h / 24) & !1;
    let y1 = (h - y0) & !1;
    let (mut lin_sum, mut clip, mut n) = (0.0f64, 0u32, 0u32);
    // Two-tier luminance-weighted AWB accumulator:
    // - Bright neutral pixels (plates, rice, white walls: Y >= 150) get 12x weight so
    //   large mid/dark brown wooden tables cannot hijack AWB and push whites cyan.
    // - Tight neutral window (|Cb|+|Cr| < 26) is used whenever >= 32 samples exist;
    //   wide fallback (< 90) handles cold-start under strong 2700K tungsten casts.
    let (mut cb_t, mut cr_t, mut wt_t, mut n_t) = (0.0f64, 0.0f64, 0.0f64, 0u32);
    let (mut cb_w, mut cr_w, mut wt_w, mut n_w) = (0.0f64, 0.0f64, 0.0f64, 0u32);
    let mut hist = [0u32; 256];
    for y in (y0..y1).step_by(step) {
        let y_row = &nv12[y * bpl..];
        let uv_row = &nv12[uv_off + (y >> 1) * bpl..];
        for x in (x0..x1).step_by(step) {
            let yv = y_row[x];
            hist[yv as usize] += 1;
            lin_sum += lut[yv as usize] as f64;
            if yv >= 248 {
                clip += 1;
            }
            n += 1;
            if (24..=236).contains(&yv) {
                let uxi = x & !1;
                let cb = uv_row[uxi] as i32 - 128;
                let cr = uv_row[uxi + 1] as i32 - 128;
                let chroma = cb.abs() + cr.abs();
                if chroma < 90 {
                    let mut wy = if yv >= 150 {
                        12.0
                    } else if yv >= 95 {
                        3.0
                    } else if yv >= 40 {
                        1.0
                    } else {
                        0.5
                    };
                    // De-weight dark/midtone warm brown surfaces (wood tables, sauces)
                    if yv < 130 && cb < -6 && cr > 4 {
                        wy = 0.5;
                    }
                    cb_w += cb as f64 * wy;
                    cr_w += cr as f64 * wy;
                    wt_w += wy;
                    n_w += 1;
                    if chroma < 26 {
                        cb_t += cb as f64 * wy;
                        cr_t += cr as f64 * wy;
                        wt_t += wy;
                        n_t += 1;
                    }
                }
            }
        }
    }
    let n_f = n.max(1) as f64;
    let p96_target = ((n as u64 * 96) / 100) as u32;
    let mut acc = 0u32;
    let mut p96_bin = 255usize;
    for (v, &c) in hist.iter().enumerate() {
        acc += c;
        if acc >= p96_target {
            p96_bin = v;
            break;
        }
    }
    let (cb_err, cr_err, neutral_n) = if n_t >= 32 && wt_t > 0.0 {
        ((cb_t / wt_t) as f32, (cr_t / wt_t) as f32, n_t)
    } else if wt_w > 0.0 {
        ((cb_w / wt_w) as f32, (cr_w / wt_w) as f32, n_w)
    } else {
        (0.0, 0.0, 0)
    };
    Nv12Stats {
        lin_luma: (lin_sum / n_f) as f32,
        p96_luma: lut[p96_bin],
        clipped: clip as f32 / n_f as f32,
        cb_err,
        cr_err,
        neutral_n,
    }
}

/// Locally-normalized Tenengrad contrast focus score on the Y plane of an NV12 frame.
/// Uses a 2x2 box pre-smooth before taking a 2-step gradient (`d = 2` on 640x480
/// preview, `d = 4` on 5 MP stills) so high-gain shot noise and 1-px column stripes
/// do not mask the true optical focus peak in low light.
pub fn focus_score_nv12_roi(nv12: &[u8], w: usize, h: usize, bpl: usize, roi: (f32, f32)) -> f32 {
    if w < 20 || h < 20 || nv12.len() < bpl * h {
        return 0.0;
    }
    let step = if w > 1200 { 4 } else { 2 };
    let sample_step = if w > 1200 { 2 } else { 1 };
    let half = 0.13f32;
    let cx = roi.0.clamp(half, 1.0 - half);
    let cy = roi.1.clamp(half, 1.0 - half);
    let pad = step + 2;
    let x0 = ((w as f32 * (cx - half)) as usize).max(2);
    let x1 = ((w as f32 * (cx + half)) as usize).min(w.saturating_sub(pad));
    let y0 = ((h as f32 * (cy - half)) as usize).max(2);
    let y1 = ((h as f32 * (cy + half)) as usize).min(h.saturating_sub(pad));
    if x1 <= x0 || y1 <= y0 {
        return 0.0;
    }
    let box2 = |y: usize, x: usize| -> f64 {
        let r0 = &nv12[y * bpl..];
        let r1 = &nv12[(y + 1) * bpl..];
        0.25 * (r0[x] as f64 + r0[x + 1] as f64 + r1[x] as f64 + r1[x + 1] as f64)
    };
    let (mut grad2, mut sum, mut n) = (0.0f64, 0.0f64, 0u32);
    for y in (y0..y1).step_by(sample_step) {
        for x in (x0..x1).step_by(sample_step) {
            let v0 = box2(y, x);
            let dx = v0 - box2(y, x + step);
            let dy = v0 - box2(y + step, x);
            grad2 += (dx * dx + dy * dy) / (v0 + 16.0);
            sum += v0;
            n += 1;
        }
    }
    if n == 0 {
        return 0.0;
    }
    let mean = sum / n as f64 + 4.0;
    (grad2 / (n as f64 * mean)) as f32
}

/// Detect and neutralize fixed sensor column chroma defects (e.g. blue/red
/// 1–2 px vertical ADC stripes that span the entire sensor height) in a 5 MP
/// NV12 frame before GPU/CPU conversion.
///
/// Samples 4 vertical bands across the UV plane; a column is corrected only
/// when all 4 bands share the same sign of deviation from its ±2-column
/// neighbours (preventing false triggers on real vertical scene objects).
/// Subtracts the constant median bias from that column so underlying subject
/// colours remain intact. Returns the number of UV channel columns corrected.
pub fn fix_nv12_column_defects(nv12: &mut [u8], w: usize, h: usize, bpl: usize) -> usize {
    let uv_w = w / 2;
    let uv_h = h / 2;
    let uv_off = bpl * h;
    if uv_w < 8 || uv_h < 16 || nv12.len() < uv_off + bpl * uv_h {
        return 0;
    }
    const BANDS: usize = 4;
    let band_h = uv_h / BANDS;
    let rows_per_band = 12usize.min(band_h).max(1);
    let r_step = (band_h / rows_per_band).max(1);

    let mut cb_band = vec![0.0f32; BANDS * uv_w];
    let mut cr_band = vec![0.0f32; BANDS * uv_w];
    for b in 0..BANDS {
        let y_start = b * band_h;
        let y_end = (y_start + band_h).min(uv_h);
        let mut cnt = 0u32;
        let cb_row = &mut cb_band[b * uv_w..(b + 1) * uv_w];
        let cr_row = &mut cr_band[b * uv_w..(b + 1) * uv_w];
        for y in (y_start..y_end).step_by(r_step) {
            let src = &nv12[uv_off + y * bpl..uv_off + y * bpl + uv_w * 2];
            for x in 0..uv_w {
                cb_row[x] += src[x * 2] as f32;
                cr_row[x] += src[x * 2 + 1] as f32;
            }
            cnt += 1;
        }
        let inv = 1.0 / cnt.max(1) as f32;
        for x in 0..uv_w {
            cb_row[x] *= inv;
            cr_row[x] *= inv;
        }
    }

    // Helper: median of 4 outer neighbours [x-3, x-2, x+2, x+3] (immune to
    // 1- or 2-column defects without producing fake opposite-sign echoes at x±2).
    let outer_med4 = |row: &[f32], x: usize| -> f32 {
        let mut nb = [row[x - 3], row[x - 2], row[x + 2], row[x + 3]];
        nb.sort_by(|a, b| a.total_cmp(b));
        0.5 * (nb[1] + nb[2])
    };

    // For each channel (0=Cb, 1=Cr), find columns with consistent full-height bias
    let mut corr: Vec<(usize, usize, i32)> = Vec::new();
    for (ch, bands) in [(0usize, &cb_band), (1usize, &cr_band)] {
        let mut deltas = vec![0.0f32; uv_w];
        for x in 3..(uv_w - 3) {
            let mut ds = [0.0f32; BANDS];
            for b in 0..BANDS {
                let row = &bands[b * uv_w..(b + 1) * uv_w];
                ds[b] = row[x] - outer_med4(row, x);
            }
            let all_pos = ds.iter().all(|&v| v > 1.2);
            let all_neg = ds.iter().all(|&v| v < -1.2);
            if !(all_pos || all_neg) {
                continue;
            }
            ds.sort_by(|a, b| a.total_cmp(b));
            let med = 0.5 * (ds[1] + ds[2]);
            let strong_bands = ds.iter().filter(|&&v| v.abs() >= 2.8).count();
            if med.abs() >= 3.5 && strong_bands >= 3 {
                deltas[x] = med;
            }
        }
        // Also capture 1-column demosaic bleed immediately adjacent to a flagged defect column
        let primary = deltas.clone();
        for x in 3..(uv_w - 3) {
            if primary[x] != 0.0 {
                continue;
            }
            let near_p = primary[x - 1] != 0.0 || primary[x + 1] != 0.0;
            if !near_p {
                continue;
            }
            let sign = if primary[x - 1] != 0.0 { primary[x - 1].signum() } else { primary[x + 1].signum() };
            let mut ds = [0.0f32; BANDS];
            for b in 0..BANDS {
                let row = &bands[b * uv_w..(b + 1) * uv_w];
                ds[b] = row[x] - outer_med4(row, x);
            }
            if ds.iter().all(|&v| v * sign > 0.8) {
                ds.sort_by(|a, b| a.total_cmp(b));
                let med = 0.5 * (ds[1] + ds[2]);
                if med.abs() >= 2.0 {
                    deltas[x] = med;
                }
            }
        }
        for x in 3..(uv_w - 3) {
            if deltas[x] != 0.0 {
                corr.push((x, ch, deltas[x].round() as i32));
            }
        }
    }

    for &(x, ch, delta) in &corr {
        let col_off = x * 2 + ch;
        for y in 0..uv_h {
            let idx = uv_off + y * bpl + col_off;
            let v = (nv12[idx] as i32 - delta).clamp(0, 255) as u8;
            nv12[idx] = v;
        }
    }
    corr.len()
}

/// Fast 4-thread cache-tiled integer BT.601 NV12 -> rotated/mirrored RGBA8 (for preview & recorder)
pub fn nv12_to_rgba_rot(nv12: &[u8], w: usize, h: usize, bpl: usize, rot: u32, mirror: bool) -> (u32, u32, Vec<u8>) {
    let (ow, oh) = turned_size(w, h, rot);
    let mut out = vec![255u8; ow * oh * 4];
    let uv_off = bpl * h;
    if w == 0 || h == 0 || nv12.len() < uv_off + bpl * (h / 2) {
        return (ow as u32, oh as u32, out);
    }
    let rot_m = rot % 360;
    let n_threads = if oh >= 64 { 4 } else { 1 };
    let rows_per = (oh + n_threads - 1) / n_threads;
    std::thread::scope(|sc| {
        for (t, chunk) in out.chunks_mut(rows_per * ow * 4).enumerate() {
            let oy0 = t * rows_per;
            let n_rows = chunk.len() / (ow * 4);
            sc.spawn(move || match rot_m {
                0 | 180 => {
                    for dy in 0..n_rows {
                        let oy = oy0 + dy;
                        let sy = if rot_m == 180 { h - 1 - oy } else { oy };
                        let y_row = &nv12[sy * bpl..];
                        let uv_row = &nv12[uv_off + (sy >> 1) * bpl..];
                        let dst_row = &mut chunk[dy * ow * 4..(dy + 1) * ow * 4];
                        let flip_x = (rot_m == 180) ^ mirror;
                        for ox in 0..ow {
                            let sx = if flip_x { w - 1 - ox } else { ox };
                            let c = y_row[sx] as i32;
                            let uxi = sx & !1;
                            let d = uv_row[uxi] as i32 - 128;
                            let e = uv_row[uxi + 1] as i32 - 128;
                            let p = ox * 4;
                            dst_row[p] = (c + ((359 * e + 128) >> 8)).clamp(0, 255) as u8;
                            dst_row[p + 1] = (c - ((88 * d + 183 * e + 128) >> 8)).clamp(0, 255) as u8;
                            dst_row[p + 2] = (c + ((454 * d + 128) >> 8)).clamp(0, 255) as u8;
                        }
                    }
                }
                90 | 270 => {
                    // Cache-tiled 32x32 transpose from NV12 into rotated output rows
                    const TILE: usize = 32;
                    let flip_ox = (rot_m == 90) ^ mirror;
                    let mut ox_tile = 0usize;
                    while ox_tile < ow {
                        let ox_end = (ox_tile + TILE).min(ow);
                        for dy in 0..n_rows {
                            let oy = oy0 + dy;
                            let sx = if rot_m == 270 { w - 1 - oy } else { oy };
                            let uxi = sx & !1;
                            let dst_row = &mut chunk[dy * ow * 4..(dy + 1) * ow * 4];
                            for ox in ox_tile..ox_end {
                                let sy = if flip_ox { h - 1 - ox } else { ox };
                                let c = nv12[sy * bpl + sx] as i32;
                                let uv_idx = uv_off + (sy >> 1) * bpl + uxi;
                                let d = nv12[uv_idx] as i32 - 128;
                                let e = nv12[uv_idx + 1] as i32 - 128;
                                let p = ox * 4;
                                dst_row[p] = (c + ((359 * e + 128) >> 8)).clamp(0, 255) as u8;
                                dst_row[p + 1] = (c - ((88 * d + 183 * e + 128) >> 8)).clamp(0, 255) as u8;
                                dst_row[p + 2] = (c + ((454 * d + 128) >> 8)).clamp(0, 255) as u8;
                            }
                        }
                        ox_tile += TILE;
                    }
                }
                _ => {}
            });
        }
    });
    (ow as u32, oh as u32, out)
}

/// Fast 4-thread integer BT.601 NV12 -> packed RGB8 (or RGBA8 when `bpp == 4`)
pub fn nv12_to_packed(nv12: &[u8], w: usize, h: usize, bpl: usize, bpp: usize) -> Vec<u8> {
    let mut out = vec![255u8; w * h * bpp];
    let uv_off = bpl * h;
    if w < 2 || h < 2 || nv12.len() < uv_off + bpl * (h / 2) {
        return out;
    }
    let hh = h / 2;
    let n_threads = if hh >= 32 { 4 } else { 1 };
    let pair_rows = (hh + n_threads - 1) / n_threads;
    std::thread::scope(|sc| {
        for (t, chunk) in out.chunks_mut(pair_rows * 2 * w * bpp).enumerate() {
            let py0 = t * pair_rows;
            let n_pairs = chunk.len() / (2 * w * bpp);
            sc.spawn(move || {
                for dp in 0..n_pairs {
                    let py = py0 + dp;
                    let y0_row = &nv12[(py * 2) * bpl..];
                    let y1_row = &nv12[(py * 2 + 1) * bpl..];
                    let uv_row = &nv12[uv_off + py * bpl..];
                    let (dst0, dst1) = chunk[dp * 2 * w * bpp..(dp + 1) * 2 * w * bpp].split_at_mut(w * bpp);
                    for px in 0..(w / 2) {
                        let x = px * 2;
                        let d = uv_row[x] as i32 - 128;
                        let e = uv_row[x + 1] as i32 - 128;
                        let cr_r = (359 * e + 128) >> 8;
                        let cbcr_g = (88 * d + 183 * e + 128) >> 8;
                        let cb_b = (454 * d + 128) >> 8;

                        let c00 = y0_row[x] as i32;
                        let p00 = x * bpp;
                        dst0[p00] = (c00 + cr_r).clamp(0, 255) as u8;
                        dst0[p00 + 1] = (c00 - cbcr_g).clamp(0, 255) as u8;
                        dst0[p00 + 2] = (c00 + cb_b).clamp(0, 255) as u8;

                        let c01 = y0_row[x + 1] as i32;
                        let p01 = p00 + bpp;
                        dst0[p01] = (c01 + cr_r).clamp(0, 255) as u8;
                        dst0[p01 + 1] = (c01 - cbcr_g).clamp(0, 255) as u8;
                        dst0[p01 + 2] = (c01 + cb_b).clamp(0, 255) as u8;

                        let c10 = y1_row[x] as i32;
                        dst1[p00] = (c10 + cr_r).clamp(0, 255) as u8;
                        dst1[p00 + 1] = (c10 - cbcr_g).clamp(0, 255) as u8;
                        dst1[p00 + 2] = (c10 + cb_b).clamp(0, 255) as u8;

                        let c11 = y1_row[x + 1] as i32;
                        dst1[p01] = (c11 + cr_r).clamp(0, 255) as u8;
                        dst1[p01 + 1] = (c11 - cbcr_g).clamp(0, 255) as u8;
                        dst1[p01 + 2] = (c11 + cb_b).clamp(0, 255) as u8;
                    }
                }
            });
        }
    });
    out
}

/// The sensor's media entities and device nodes
#[derive(Clone, Debug, PartialEq)]
pub struct Nodes {
    pub media: PathBuf,
    pub video: PathBuf,
    /// Optional VFE 4.0 hardware-ISP PIX capture node (`/dev/video3`, NV12)
    pub pix_video: Option<PathBuf>,
    /// Optional VFE 4.0 hardware-ISP PIX subdevice (`msm_vfe0_pix`, live WB/gain controls)
    pub pix_subdev: Option<PathBuf>,
    /// The pixel array subdevice: exposure, blanking and built-in AF
    pub sensor: PathBuf,
    /// Optional sysfs OTP NVM file (`/sys/class/video4linux/<subdev>/device/nvm`)
    pub nvm: Option<PathBuf>,
    /// Optional sysfs runtime PM status (`/sys/class/video4linux/<subdev>/device/power/runtime_status`)
    pub pm_status: Option<PathBuf>,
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
pub use real::{find, night_mode, reset_controls, set_ev, set_exposing_sink, set_gpu_preview_sink, set_night_mode, Preview, Still};

#[cfg(feature = "native")]
mod real {
    use super::*;
    use crate::camera::Rec;
    use crate::media;
    use gstreamer as gst;
    use gstreamer::prelude::*;
    use gstreamer_app as gst_app;
    use std::fs::File;
    use std::os::fd::AsRawFd;
    use std::path::Path;
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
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
    static AF_ROI: Mutex<(f32, f32)> = Mutex::new((0.5, 0.5));
    static EV_COMP: Mutex<f32> = Mutex::new(0.0);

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

    fn af_clear() {
        if let Ok(mut g) = AF_POS.lock() {
            *g = None;
        }
    }

    fn roi_get() -> (f32, f32) {
        AF_ROI.lock().ok().map(|g| *g).unwrap_or((0.5, 0.5))
    }

    fn roi_put(roi: (f32, f32)) {
        if let Ok(mut g) = AF_ROI.lock() {
            *g = (roi.0.clamp(0.0, 1.0), roi.1.clamp(0.0, 1.0));
        }
    }

    fn ev_get() -> f32 {
        EV_COMP.lock().ok().map(|g| *g).unwrap_or(0.0)
    }

    /// Set exposure compensation in stops (`-2.0..=+2.0`) for subsequent captures
    pub fn set_ev(ev: f32) {
        if let Ok(mut g) = EV_COMP.lock() {
            *g = ev.clamp(-2.0, 2.0);
        }
    }

    /// Reset touch-focus ROI and EV compensation back to defaults (centre / 0 EV)
    pub fn reset_controls() {
        roi_put((0.5, 0.5));
        set_ev(0.0);
    }

    type GpuPreviewSink = Arc<dyn Fn(crate::camera_gpu::GpuPreviewFrame) + Send + Sync>;
    static GPU_PREVIEW_SINK: Mutex<Option<GpuPreviewSink>> = Mutex::new(None);
    static NIGHT_MODE: AtomicBool = AtomicBool::new(false);
    type ExposingSink = Arc<dyn Fn(bool) + Send + Sync>;
    static EXPOSING_SINK: Mutex<Option<ExposingSink>> = Mutex::new(None);

    /// Enable or disable night mode (allows still exposures up to ~2.0 s).
    pub fn set_night_mode(on: bool) {
        NIGHT_MODE.store(on, Ordering::Release);
    }

    /// Whether night mode is currently enabled for still captures.
    pub fn night_mode() -> bool {
        NIGHT_MODE.load(Ordering::Acquire)
    }

    /// Register a callback invoked with `true` while the camera shutter is actively
    /// exposing frames and `false` once exposure ends (before GPU/JPEG post-processing).
    pub fn set_exposing_sink(sink: Option<ExposingSink>) {
        if let Ok(mut g) = EXPOSING_SINK.lock() {
            *g = sink;
        }
    }

    fn emit_exposing(on: bool) {
        if let Some(cb) = EXPOSING_SINK.lock().ok().and_then(|g| g.clone()) {
            cb(on);
        }
    }

    struct ExposingGuard;
    impl ExposingGuard {
        fn start() -> Self {
            emit_exposing(true);
            ExposingGuard
        }
    }
    impl Drop for ExposingGuard {
        fn drop(&mut self) {
            emit_exposing(false);
        }
    }

    /// Register a zero-copy GPU preview sink (called by `ctl_camera` when the
    /// shell is running on the Adreno GLES renderer).
    pub fn set_gpu_preview_sink(sink: Option<GpuPreviewSink>) {
        if let Ok(mut g) = GPU_PREVIEW_SINK.lock() {
            *g = sink;
        }
    }

    fn gpu_preview_sink_get() -> Option<GpuPreviewSink> {
        GPU_PREVIEW_SINK.lock().ok().and_then(|g| g.clone())
    }

    fn load_nvm(nodes: &Nodes) -> Option<NvmCal> {
        let p = nodes.nvm.as_ref()?;
        let data = std::fs::read(p).ok()?;
        NvmCal::parse(&data)
    }

    fn sys_name(p: &Path) -> String {
        std::fs::read_to_string(p.join("name")).unwrap_or_default().trim().to_string()
    }

    /// The nodes of the sensor at device tree path `id` ("/base/soc/...")
    pub fn find(id: &str) -> Option<Nodes> {
        let node = std::fs::canonicalize(format!("/sys/firmware/devicetree{id}")).ok()?;
        let (mut scaler, mut binner, mut sensor) = (None, None, None);
        let mut nvm = None;
        let mut pm_status = None;
        let mut video = None;
        let mut pix_video = None;
        let mut pix_subdev = None;
        for e in std::fs::read_dir("/sys/class/video4linux").ok()?.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            let name = sys_name(&e.path());
            if n.starts_with("video") {
                if name == "msm_vfe0_video0" {
                    video = Some(Path::new("/dev").join(&n));
                } else if name == "msm_vfe0_video3" {
                    pix_video = Some(Path::new("/dev").join(&n));
                }
            }
            if !n.starts_with("v4l-subdev") {
                continue;
            }
            if name == "msm_vfe0_pix" {
                pix_subdev = Some(Path::new("/dev").join(&n));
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
                let cand = e.path().join("device/nvm");
                if cand.exists() {
                    nvm = Some(cand);
                }
                let pms = e.path().join("device/power/runtime_status");
                if pms.exists() {
                    pm_status = Some(pms);
                }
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
                return Some(Nodes { media, video, pix_video, pix_subdev, sensor, nvm, pm_status, scaler, binner, csiphy, native });
            }
        }
        None
    }

    fn use_hw_preview(nodes: &Nodes) -> bool {
        nodes.pix_video.is_some() && std::env::var("CHEIP_CAM_ISP").as_deref() != Ok("sw")
    }

    fn use_hw_still(nodes: &Nodes) -> bool {
        nodes.pix_video.is_some() && !matches!(std::env::var("CHEIP_CAM_ISP").as_deref(), Ok("sw") | Ok("hybrid"))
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

    const CID_RED_BALANCE: u32 = 0x0098_090e;
    const CID_BLUE_BALANCE: u32 = 0x0098_090f;
    const CID_EXPOSURE: u32 = 0x0098_0911;
    const CID_GAIN: u32 = 0x0098_0913;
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
        gain_min: i32,
        gain_max: i32,
        dg_max: i32,
        applied: (i32, i32),
        applied_gain: i32,
        applied_dg: i32,
        focus_max: Option<i32>,
    }

    impl Sensor {
        fn open(nodes: &Nodes) -> Result<Self, String> {
            let f = std::fs::OpenOptions::new().read(true).write(true).open(&nodes.sensor).map_err(|e| format!("{}: {e}", nodes.sensor.display()))?;
            let _ = set_ctrl(&f, CID_TEST_PATTERN, 0);
            let (gmin, gmax) = query(&f, CID_ANALOGUE_GAIN).unwrap_or((66, 528));
            let _ = set_ctrl(&f, CID_ANALOGUE_GAIN, gmin);
            let dg_max = query(&f, CID_DIGITAL_GAIN).map(|q| q.1).unwrap_or(1023).max(256);
            let _ = set_ctrl(&f, CID_DIGITAL_GAIN, 256);
            let vb_min = query(&f, CID_VBLANK).map(|q| q.0).unwrap_or(28);
            let focus_max = query(&f, CID_FOCUS_ABSOLUTE).map(|q| q.1);
            Ok(Sensor {
                f,
                pa_height: nodes.native.1 as i32,
                vb_min,
                gain_min: gmin,
                gain_max: gmax,
                dg_max,
                applied: (-1, -1),
                applied_gain: gmin,
                applied_dg: 256,
                focus_max,
            })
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

        /// Apply exposure + optional modest sensor analogue gain (up to `max_analog_mult`)
        /// + sensor 10-bit digital gain (`CID_DIGITAL_GAIN`, up to 4.0x, zero FPN / zero
        /// black-pedestal lift on Toshiba 0x0c-563a), returning `(vfe_dig_gain, post_gain)`.
        fn apply_with_hw_gain(&mut self, ae: &Ae, max_analog_mult: f32) -> (f32, f32) {
            self.apply(ae);
            let g_want = ae.gain.max(1.0);
            let analog_mult = g_want.min(max_analog_mult.max(1.0));
            let raw_ag = ((self.gain_min as f32 * analog_mult).round() as i32).clamp(self.gain_min, self.gain_max);
            if raw_ag != self.applied_gain {
                let _ = set_ctrl(&self.f, CID_ANALOGUE_GAIN, raw_ag);
                self.applied_gain = raw_ag;
            }
            let actual_analog = raw_ag as f32 / self.gain_min.max(1) as f32;
            let rem_gain = (g_want / actual_analog).max(1.0);
            let (mut dg_raw, mut vfe_g, mut post_g) = split_hw_digital_gain(rem_gain, ae.wb, self.dg_max);
            // Small hysteresis on sensor digital_gain (2-frame latency) so tiny AWB drift
            // is absorbed seamlessly by VFE WB (1-frame VSYNC latency) without flicker.
            if dg_raw != self.applied_dg
                && dg_raw != 256
                && dg_raw != self.dg_max
                && (dg_raw - self.applied_dg).abs() < 10
            {
                let cur_dg = self.applied_dg as f32 / 256.0;
                let max_ch = ae.wb[0].clamp(0.70, 2.8).max(ae.wb[1].clamp(0.70, 2.9)).max(1.0);
                let vfe_cap = (3.95 / max_ch).max(1.0);
                let cand_vfe = rem_gain / cur_dg;
                if (1.0..=vfe_cap).contains(&cand_vfe) {
                    dg_raw = self.applied_dg;
                    vfe_g = cand_vfe;
                    post_g = 1.0;
                }
            }
            if dg_raw != self.applied_dg {
                let _ = set_ctrl(&self.f, CID_DIGITAL_GAIN, dg_raw);
                self.applied_dg = dg_raw;
            }
            (vfe_g, post_g)
        }

        fn set_focus(&self, pos: i32) {
            if let Some(max) = self.focus_max {
                let _ = set_ctrl(&self.f, CID_FOCUS_ABSOLUTE, pos.clamp(0, max));
            }
        }
    }

    /// Live VFE 4.0 hardware-ISP white balance & digital gain control handle (`msm_vfe0_pix`)
    struct PixCtrl {
        f: File,
        applied: (i32, i32, i32),
    }

    impl PixCtrl {
        fn open(nodes: &Nodes) -> Option<Self> {
            let p = nodes.pix_subdev.as_ref()?;
            let f = std::fs::OpenOptions::new().read(true).write(true).open(p).ok()?;
            Some(PixCtrl { f, applied: (-1, -1, -1) })
        }

        fn apply(&mut self, dig_gain: f32, wb: [f32; 2]) -> f32 {
            // Q7 fixed point (128 = 1.0x, hardware max 511 = 3.99x).
            // Clamp digital gain so R/G/B never saturate their 9-bit Q7 WB multipliers.
            let wb_r = wb[0].clamp(0.70, 2.8);
            let wb_b = wb[1].clamp(0.70, 2.9);
            let max_ch = wb_r.max(wb_b).max(1.0);
            let g_eff = dig_gain.clamp(1.0, (3.95 / max_ch).max(1.0));
            let gg = (g_eff * 128.0).round().clamp(32.0, 511.0) as i32;
            let rg = (g_eff * wb_r * 128.0).round().clamp(32.0, 511.0) as i32;
            let bg = (g_eff * wb_b * 128.0).round().clamp(32.0, 511.0) as i32;
            if (rg, gg, bg) == self.applied {
                return gg as f32 / 128.0;
            }
            if rg != self.applied.0 {
                let _ = set_ctrl(&self.f, CID_RED_BALANCE, rg);
            }
            if bg != self.applied.2 {
                let _ = set_ctrl(&self.f, CID_BLUE_BALANCE, bg);
            }
            if gg != self.applied.1 {
                let _ = set_ctrl(&self.f, CID_GAIN, gg);
            }
            self.applied = (rg, gg, bg);
            gg as f32 / 128.0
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

    /// Links and formats for `w` x `h` on RDI0 (raw Bayer) with `bin` x `bin` sensor binning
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

    /// Links and formats for VFE 4.0 hardware-ISP PIX path (`SGRBG10_1X10` -> `NV12`),
    /// with optional hardware downscale (`compose`) and left-edge crop (`crop_left`) to
    /// remove the Toshiba 0x0c-563a sensor's stuck binned column in hardware.
    fn set_mode_pix(nodes: &Nodes, w: u32, h: u32, bin: u32, out_w: u32, out_h: u32, crop_left: u32) -> Result<(), String> {
        let (nw, nh) = nodes.native;
        let links = format!(
            "\"{}\":1->\"msm_csid0\":0[1],\"msm_csid0\":1->\"msm_ispif0\":0[1],\"msm_ispif0\":1->\"msm_vfe0_pix\":0[1]",
            nodes.csiphy
        );
        let (bw, bh) = (nw / bin, nh / bin);
        let (l, t) = ((bw - w) / 4 * 2, (bh - h) / 4 * 2);
        let comp_w = out_w + crop_left;
        let fmt = format!("fmt:SGRBG10_1X10/{w}x{h} field:none");
        let pads = format!(
            "\"{}\":0[compose:(0,0)/{bw}x{bh}],\"{}\":1[fmt:SGRBG10_1X10/{bw}x{bh}],\"{}\":0[crop:({l},{t})/{w}x{h}],\"{}\":0[{fmt}],\"msm_csid0\":0[{fmt}],\"msm_ispif0\":0[{fmt}],\"msm_vfe0_pix\":0[{fmt} compose:(0,0)/{comp_w}x{out_h}],\"msm_vfe0_pix\":1[fmt:YUYV8_1_5X8/{out_w}x{out_h} field:none crop:({crop_left},0)/{out_w}x{out_h}]",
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
    const DMABUF: u32 = 4;

    /// Frames from the video node, memory mapped or zero-copy GBM DMABUF
    struct Stream {
        f: File,
        maps: Vec<(*mut libc::c_void, usize)>,
        dmabuf: Option<Arc<crate::camera_gpu::GbmNv12Pool>>,
        memory: u32,
        bpl: usize,
        on: bool,
        cached: bool,
    }

    impl Stream {
        fn open(video: &Path, w: u32, h: u32) -> Result<Self, String> {
            Self::open_fourcc(video, w, h, *b"pgAA", 3)
        }

        fn open_nv12(video: &Path, w: u32, h: u32, count: u32) -> Result<Self, String> {
            Self::open_fourcc(video, w, h, *b"NV12", count)
        }

        /// Zero-copy NV12 V4L2 stream backed by physically contiguous linear GBM
        /// buffer objects: VFE 4.0 DMA-writes directly into Adreno 305B VRAM.
        fn open_nv12_dmabuf(video: &Path, w: u32, h: u32, pool: Arc<crate::camera_gpu::GbmNv12Pool>) -> Result<Self, String> {
            let f = std::fs::OpenOptions::new().read(true).write(true).custom_flags_nonblock().open(video).map_err(|e| format!("{}: {e}", video.display()))?;
            let mut fmt = [0u8; 204];
            let put = |b: &mut [u8; 204], at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_ne_bytes());
            put(&mut fmt, 0, MPLANE);
            put(&mut fmt, 4, w);
            put(&mut fmt, 8, h);
            put(&mut fmt, 12, u32::from_le_bytes(*b"NV12"));
            put(&mut fmt, 16, 1); // V4L2_FIELD_NONE
            fmt[184] = 1; // num_planes
            ioctl(&f, iowr(5, 204), &mut fmt).map_err(|e| format!("set format: {e}"))?;
            let got_w = u32::from_ne_bytes(fmt[4..8].try_into().unwrap());
            let got_h = u32::from_ne_bytes(fmt[8..12].try_into().unwrap());
            let bpl = u32::from_ne_bytes(fmt[28..32].try_into().unwrap()) as usize;
            if (got_w, got_h) != (w, h) || bpl != pool.stride as usize {
                return Err(format!("dmabuf format {got_w}x{got_h} bpl={bpl}, pool {}x{} stride={}", pool.w, pool.h, pool.stride));
            }
            let count = pool.len() as u32;
            let mut rb = ReqBufs { count, typ: MPLANE, memory: DMABUF, caps: 0, flags: 0, reserved: [0; 3] };
            ioctl(&f, iowr(8, std::mem::size_of::<ReqBufs>()), &mut rb).map_err(|e| format!("dmabuf reqbufs: {e}"))?;
            if rb.count < 3 {
                return Err(format!("dmabuf reqbufs gave only {}", rb.count));
            }
            let mut s = Stream { f, maps: Vec::new(), dmabuf: Some(pool), memory: DMABUF, bpl, on: false, cached: true };
            for i in 0..rb.count {
                s.queue(i)?;
            }
            let mut t = MPLANE as i32;
            ioctl(&s.f, iow(18, 4), &mut t).map_err(|e| format!("stream on: {e}"))?;
            s.on = true;
            Ok(s)
        }

        fn open_fourcc(video: &Path, w: u32, h: u32, fourcc: [u8; 4], count: u32) -> Result<Self, String> {
            let f = std::fs::OpenOptions::new().read(true).write(true).custom_flags_nonblock().open(video).map_err(|e| format!("{}: {e}", video.display()))?;
            let mut fmt = [0u8; 204];
            let put = |b: &mut [u8; 204], at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_ne_bytes());
            put(&mut fmt, 0, MPLANE);
            put(&mut fmt, 4, w);
            put(&mut fmt, 8, h);
            put(&mut fmt, 12, u32::from_le_bytes(fourcc));
            put(&mut fmt, 16, 1); // V4L2_FIELD_NONE
            fmt[184] = 1; // num_planes
            ioctl(&f, iowr(5, 204), &mut fmt).map_err(|e| format!("set format: {e}"))?;
            let got_w = u32::from_ne_bytes(fmt[4..8].try_into().unwrap());
            let got_h = u32::from_ne_bytes(fmt[8..12].try_into().unwrap());
            if (got_w, got_h) != (w, h) {
                return Err(format!("format {got_w}x{got_h}, wanted {w}x{h}"));
            }
            let bpl = u32::from_ne_bytes(fmt[28..32].try_into().unwrap()) as usize;
            const V4L2_MEMORY_FLAG_NON_COHERENT: u8 = 1;
            let mut rb = ReqBufs { count, typ: MPLANE, memory: MMAP, caps: 0, flags: V4L2_MEMORY_FLAG_NON_COHERENT, reserved: [0; 3] };
            ioctl(&f, iowr(8, std::mem::size_of::<ReqBufs>()), &mut rb).map_err(|e| format!("buffers: {e}"))?;
            let cached = (rb.flags & V4L2_MEMORY_FLAG_NON_COHERENT) != 0;
            let mut s = Stream { f, maps: Vec::new(), dmabuf: None, memory: MMAP, bpl, on: false, cached };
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
                memory: self.memory,
                planes: pl.as_mut_ptr(),
                length: 1,
                reserved2: 0,
                request_fd: 0,
            }
        }

        fn queue(&self, i: u32) -> Result<(), String> {
            let (len, fd_or_off) = if let Some(ref pool) = self.dmabuf {
                (pool.byte_len(i as usize) as u32, pool.fd(i as usize) as u32)
            } else {
                (0, 0)
            };
            let mut pl = [Plane { bytesused: 0, length: len, mem_offset: fd_or_off, data_offset: 0, reserved: [0; 11] }];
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
            if let Some(ref pool) = self.dmabuf {
                return pool.data(i as usize);
            }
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
            let mut rb = ReqBufs { count: 0, typ: MPLANE, memory: self.memory, caps: 0, flags: 0, reserved: [0; 3] };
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

    struct PreviewCtrl {
        roi: Mutex<(f32, f32)>,
        focus_seq: AtomicU32,
        focus_locked: AtomicBool,
        ev_bits: AtomicU32,
    }

    /// The running preview (and optional recording): a thread with the stream
    pub struct Preview {
        stop: Arc<AtomicBool>,
        th: Option<std::thread::JoinHandle<()>>,
        err: Arc<Mutex<Option<String>>>,
        rec: Option<Arc<Mutex<Recorder>>>,
        ctrl: Arc<PreviewCtrl>,
    }

    impl Preview {
        pub fn start<F>(nodes: &Nodes, rot: u32, mirror: bool, rec: Option<Rec>, on_frame: F) -> Result<Self, String>
        where
            F: Fn(u32, u32, Vec<u8>) + Send + Sync + 'static,
        {
            if use_hw_preview(nodes) {
                return Self::start_pix(nodes, rot, mirror, rec, on_frame);
            }
            Self::start_rdi(nodes, rot, mirror, rec, on_frame)
        }

        /// VFE 4.0 hardware-ISP preview: 1280x960 Bayer10 -> HW demosaic/WB/CCM/gamma/BT.601
        /// + HW downscale + left-column crop -> 640x480 NV12 at up to 31.25 fps.
        fn start_pix<F>(nodes: &Nodes, rot: u32, mirror: bool, rec: Option<Rec>, on_frame: F) -> Result<Self, String>
        where
            F: Fn(u32, u32, Vec<u8>) + Send + Sync + 'static,
        {
            let (w, h, bin) = PREVIEW;
            let (out_w, out_h) = (w / 2, h / 2); // 640x480
            let crop_left = if bin > 1 { 16 } else { 0 };
            let recorder = match &rec {
                Some(r) => Some(Arc::new(Mutex::new(Recorder::start(r, out_w as usize, out_h as usize)?))),
                None => None,
            };
            let nvm = load_nvm(nodes);
            set_mode_pix(nodes, w, h, bin, out_w, out_h, crop_left)?;
            let mut sensor = Sensor::open(nodes)?;
            let mut pix_ctrl = PixCtrl::open(nodes);
            let mut ae = ae_get();
            let (dig, _) = sensor.apply_with_hw_gain(&ae, 1.0);
            if let Some(ref mut pc) = pix_ctrl {
                pc.apply(dig, ae.wb);
            }
            let mut af = sensor.focus_max.map(|mx| {
                let (lo, hi) = nvm.as_ref().and_then(|c| c.af_range).unwrap_or((150, 640));
                let a = Af::with_range(af_get(), lo.saturating_sub(20), hi.min(mx));
                sensor.set_focus(a.pos);
                a
            });
            let pix_dev = nodes.pix_video.as_ref().ok_or("no VFE PIX video node")?;
            let gpu_sink = if recorder.is_none() { gpu_preview_sink_get() } else { None };
            let (stream, gpu_pool) = if gpu_sink.is_some() {
                if let Some(pool) = crate::camera_gpu::GbmNv12Pool::new(out_w, out_h, 4).map(Arc::new) {
                    match Stream::open_nv12_dmabuf(pix_dev, out_w, out_h, pool.clone()) {
                        Ok(s) => {
                            eprintln!("camera_raw: preview zero-copy VFE->Adreno GBM DMABUF ({out_w}x{out_h} stride={})", pool.stride);
                            (s, Some(pool))
                        }
                        Err(e) => {
                            eprintln!("camera_raw: dmabuf preview unavailable ({e}), falling back to mmap");
                            (Stream::open_nv12(pix_dev, out_w, out_h, 4)?, None)
                        }
                    }
                } else {
                    (Stream::open_nv12(pix_dev, out_w, out_h, 4)?, None)
                }
            } else {
                (Stream::open_nv12(pix_dev, out_w, out_h, 4)?, None)
            };
            let stop = Arc::new(AtomicBool::new(false));
            let err = Arc::new(Mutex::new(None));
            let init_ev = ev_get();
            let init_roi = roi_get();
            let ctrl = Arc::new(PreviewCtrl {
                roi: Mutex::new(init_roi),
                focus_seq: AtomicU32::new(0),
                focus_locked: AtomicBool::new(af.is_none()),
                ev_bits: AtomicU32::new(init_ev.to_bits()),
            });
            let (stop2, err2, ctrl2) = (stop.clone(), err.clone(), ctrl.clone());
            let rec2 = recorder.clone();
            let (ow_u, oh_u) = (out_w as usize, out_h as usize);
            let th = std::thread::spawn(move || {
                let mut n = 0u32;
                let mut quiet = Instant::now();
                let mut cur_ev = init_ev;
                let mut cur_roi = init_roi;
                let mut last_focus_seq = 0u32;
                let mut ae_ready = false;
                let (rel_tx, rel_rx) = std::sync::mpsc::channel::<usize>();
                let mut in_flight = 0usize;
                while !stop2.load(Ordering::Acquire) {
                    while let Ok(done_idx) = rel_rx.try_recv() {
                        in_flight = in_flight.saturating_sub(1);
                        let _ = stream.queue(done_idx as u32);
                    }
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
                    let want_ev = f32::from_bits(ctrl2.ev_bits.load(Ordering::Acquire)).clamp(-2.0, 2.0);
                    if (want_ev - cur_ev).abs() > 1e-3 {
                        ae.apply_ev_delta(want_ev - cur_ev, MAX_FRAME_LINES_BIN);
                        let (dig, _) = sensor.apply_with_hw_gain(&ae, 1.0);
                        if let Some(ref mut pc) = pix_ctrl {
                            pc.apply(dig, ae.wb);
                        }
                        ae_put(&ae);
                        cur_ev = want_ev;
                    }
                    let seq = ctrl2.focus_seq.load(Ordering::Acquire);
                    if seq != last_focus_seq {
                        last_focus_seq = seq;
                        if let Ok(g) = ctrl2.roi.lock() {
                            cur_roi = *g;
                        }
                        if let Some(ref mut a) = af {
                            ae_ready = true;
                            let next_pos = a.retrigger();
                            sensor.set_focus(next_pos);
                            ctrl2.focus_locked.store(false, Ordering::Release);
                        } else {
                            ctrl2.focus_locked.store(true, Ordering::Release);
                        }
                    }
                    let nv12 = stream.data(i);
                    let bpl = stream.bpl;
                    let mut handed_to_gpu = false;
                    if nv12.len() >= bpl * oh_u * 3 / 2 {
                        n += 1;
                        // Hold AE/AWB constant while an AF sweep is actively comparing lens
                        // positions so an exposure ramp cannot create a fake sharpness peak
                        // at the macro end (especially during cold-start in low light).
                        let af_sweeping = ae_ready && af.as_ref().is_some_and(|a| a.is_sweeping());
                        // AE + live VSYNC-latched hardware AWB every 3 frames
                        if n % 3 == 0 && !af_sweeping {
                            let prev_total = ae.exposure as f32 * ae.gain;
                            let st = nv12_stats_and_awb(nv12, ow_u, oh_u, bpl);
                            // Fast initial ramp on cold-start (first 2 AE updates) so preview
                            // reaches proper exposure before AF starts sweeping.
                            if !ae_ready && n <= 6 {
                                ae.update_nv12_still_ev(&st, MAX_FRAME_LINES_BIN, nvm.as_ref(), cur_ev);
                            } else {
                                ae.update_nv12_ev(&st, MAX_FRAME_LINES_BIN, nvm.as_ref(), cur_ev);
                            }
                            let (dig, _) = sensor.apply_with_hw_gain(&ae, 1.0);
                            if let Some(ref mut pc) = pix_ctrl {
                                pc.apply(dig, ae.wb);
                            }
                            ae_put(&ae);
                            let new_total = ae.exposure as f32 * ae.gain;
                            let rel_change = (new_total - prev_total).abs() / prev_total.max(1.0);
                            // Wait for initial AE ramp to settle (at most ~15 frames) before starting AF
                            if n >= 9 && (rel_change < 0.12 || n >= 15) {
                                ae_ready = true;
                            }
                        }
                        // Contrast AF directly on hardware-demosaiced Y plane once AE settled
                        if ae_ready {
                            if let Some(ref mut a) = af {
                                let sc = focus_score_nv12_roi(nv12, ow_u, oh_u, bpl, cur_roi);
                                if let Some(next_pos) = a.step(sc) {
                                    sensor.set_focus(next_pos);
                                }
                                let locked = a.is_locked();
                                ctrl2.focus_locked.store(locked, Ordering::Release);
                                if locked {
                                    af_put(a.pos);
                                }
                            }
                        }
                        if let (Some(ref pool), Some(ref sink)) = (&gpu_pool, &gpu_sink) {
                            // Keep at least 2 buffers queued to VFE at all times
                            if in_flight < 2 {
                                in_flight += 1;
                                handed_to_gpu = true;
                                sink(crate::camera_gpu::GpuPreviewFrame {
                                    pool: pool.clone(),
                                    buf_idx: i as usize,
                                    rot,
                                    mirror,
                                    release: Some(rel_tx.clone()),
                                });
                            }
                        } else {
                            let (ow, oh, rgba) = nv12_to_rgba_rot(nv12, ow_u, oh_u, bpl, rot, mirror);
                            if let Some(ref r_arc) = rec2 {
                                if let Ok(r) = r_arc.lock() {
                                    if !mirror && r.rot == rot {
                                        r.push(rgba.clone());
                                    } else {
                                        let (_, _, rec_rgba) = nv12_to_rgba_rot(nv12, ow_u, oh_u, bpl, r.rot, false);
                                        r.push(rec_rgba);
                                    }
                                }
                            }
                            on_frame(ow, oh, rgba);
                        }
                    }
                    if !handed_to_gpu {
                        let _ = stream.queue(i);
                    }
                }
                ae_put(&ae);
                if let Some(ref a) = af {
                    if a.is_locked() {
                        af_put(a.pos);
                    } else if let Some(best) = a.best_hint() {
                        af_put(best);
                    }
                }
                drop(stream);
            });
            Ok(Preview { stop, th: Some(th), err, rec: recorder, ctrl })
        }

        fn start_rdi<F>(nodes: &Nodes, rot: u32, mirror: bool, rec: Option<Rec>, on_frame: F) -> Result<Self, String>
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
            let nvm = load_nvm(nodes);
            let lsc_lut = nvm.as_ref().map(|c| c.preview_lsc_q8(sw, sh, 0.80));
            set_mode(nodes, w, h, bin)?;
            let mut sensor = Sensor::open(nodes)?;
            let mut ae = ae_get();
            sensor.apply(&ae);
            let mut af = sensor.focus_max.map(|mx| {
                let (lo, hi) = nvm.as_ref().and_then(|c| c.af_range).unwrap_or((150, 640));
                let a = Af::with_range(af_get(), lo.saturating_sub(20), hi.min(mx));
                sensor.set_focus(a.pos);
                a
            });
            let stream = Stream::open(&nodes.video, w, h)?;
            let stop = Arc::new(AtomicBool::new(false));
            let err = Arc::new(Mutex::new(None));
            let init_ev = ev_get();
            let init_roi = roi_get();
            let ctrl = Arc::new(PreviewCtrl {
                roi: Mutex::new(init_roi),
                focus_seq: AtomicU32::new(0),
                focus_locked: AtomicBool::new(af.is_none()),
                ev_bits: AtomicU32::new(init_ev.to_bits()),
            });
            let (stop2, err2, ctrl2) = (stop.clone(), err.clone(), ctrl.clone());
            let rec2 = recorder.clone();
            let skip_left = bin > 1;
            let th = std::thread::spawn(move || {
                let mut n = 0u32;
                let mut quiet = Instant::now();
                let mut cur_ev = init_ev;
                let mut cur_roi = init_roi;
                let mut last_focus_seq = 0u32;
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
                    // Apply EV slider changes immediately so viewfinder responds on the next frame
                    let want_ev = f32::from_bits(ctrl2.ev_bits.load(Ordering::Acquire)).clamp(-2.0, 2.0);
                    if (want_ev - cur_ev).abs() > 1e-3 {
                        ae.apply_ev_delta(want_ev - cur_ev, MAX_FRAME_LINES_BIN);
                        sensor.apply(&ae);
                        ae_put(&ae);
                        cur_ev = want_ev;
                    }
                    // Handle touch-focus trigger immediately
                    let seq = ctrl2.focus_seq.load(Ordering::Acquire);
                    if seq != last_focus_seq {
                        last_focus_seq = seq;
                        if let Ok(g) = ctrl2.roi.lock() {
                            cur_roi = *g;
                        }
                        if let Some(ref mut a) = af {
                            let next_pos = a.retrigger();
                            sensor.set_focus(next_pos);
                            ctrl2.focus_locked.store(false, Ordering::Release);
                        } else {
                            ctrl2.focus_locked.store(true, Ordering::Release);
                        }
                    }
                    let raw = stream.data(i);
                    let bpl = stream.bpl;
                    if raw.len() >= bpl * h as usize {
                        let dev = Dev::new(&ae);
                        let lsc_ref = lsc_lut.as_deref();
                        let (ow, oh, rgba) = preview_rgba_lsc(raw, w as usize, h as usize, bpl, PREVIEW_STEP, &dev, rot, mirror, skip_left, lsc_ref);
                        if let Some(ref r_arc) = rec2 {
                            if let Ok(r) = r_arc.lock() {
                                if !mirror && r.rot == rot {
                                    r.push(rgba.clone());
                                } else {
                                    let (_, _, rec_rgba) = preview_rgba_lsc(raw, w as usize, h as usize, bpl, PREVIEW_STEP, &dev, r.rot, false, skip_left, lsc_ref);
                                    r.push(rec_rgba);
                                }
                            }
                        }
                        n += 1;
                        // the sensor takes a new exposure two frames later
                        if n % 3 == 0 {
                            let st = stats_cal(raw, w as usize, h as usize, bpl, lsc_ref);
                            ae.update_max_cal_ev(&st, MAX_FRAME_LINES_BIN, nvm.as_ref(), cur_ev);
                            sensor.apply(&ae);
                            ae_put(&ae);
                        }
                        // Contrast autofocus (wait 3 frames for initial AE; only save AF_POS once locked!)
                        if n >= 3 {
                            if let Some(ref mut a) = af {
                                let sc = focus_score_roi(raw, w as usize, h as usize, bpl, cur_roi);
                                if let Some(next_pos) = a.step(sc) {
                                    sensor.set_focus(next_pos);
                                }
                                let locked = a.is_locked();
                                ctrl2.focus_locked.store(locked, Ordering::Release);
                                if locked {
                                    af_put(a.pos);
                                }
                            }
                        }
                        on_frame(ow, oh, rgba);
                    }
                    let _ = stream.queue(i);
                }
                ae_put(&ae);
                if let Some(ref a) = af {
                    if a.is_locked() {
                        af_put(a.pos);
                    } else if let Some(best) = a.best_hint() {
                        af_put(best);
                    }
                }
                drop(stream);
            });
            Ok(Preview { stop, th: Some(th), err, rec: recorder, ctrl })
        }

        /// Retrigger contrast autofocus around normalized sensor coordinates `(sx, sy)`
        pub fn set_focus_point(&self, sx: f32, sy: f32) {
            let roi = (sx.clamp(0.0, 1.0), sy.clamp(0.0, 1.0));
            if let Ok(mut g) = self.ctrl.roi.lock() {
                *g = roi;
            }
            roi_put(roi);
            af_clear();
            self.ctrl.focus_locked.store(false, Ordering::Release);
            self.ctrl.focus_seq.fetch_add(1, Ordering::AcqRel);
        }

        /// Update live exposure compensation in stops (`-2.0..=+2.0`)
        pub fn set_ev(&self, ev: f32) {
            let ev = ev.clamp(-2.0, 2.0);
            set_ev(ev);
            self.ctrl.ev_bits.store(ev.to_bits(), Ordering::Release);
        }

        /// Whether contrast AF is currently locked
        pub fn focus_locked(&self) -> bool {
            self.ctrl.focus_locked.load(Ordering::Acquire)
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

    /// Full-resolution still capture: settles exposure up to `MAX_FRAME_LINES_STILL`
    /// (~150 ms), runs autofocus if preview has not locked it yet, captures 1 frame
    /// in bright light or a 4-frame motion-rejected burst in indoor/low light, and
    /// develops through the full NVM LSC + Malvar + CCM + guided-denoise ISP.
    pub struct Still;

    /// Wait for the sensor's ccs runtime PM to power-cycle (`suspended`) before
    /// switching from 2x2 binning to 1x1 full-res. On the Toshiba 0x0c-563a module,
    /// leaving 2x2 binning without a sensor power-cycle leaves R/B column ADCs
    /// stuck with ~12x higher FPN stripes.
    fn wait_sensor_suspend(nodes: &Nodes) {
        let Some(ref p) = nodes.pm_status else { return };
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_millis(1600) {
            if let Ok(s) = std::fs::read_to_string(p) {
                if s.trim() == "suspended" {
                    return;
                }
            } else {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    impl Still {
        pub fn grab(nodes: &Nodes, settle: u32) -> Result<(u32, u32, Vec<u8>), String> {
            Self::grab_fmt(nodes, settle, 4)
        }

        /// Fast path returning packed RGB8 directly (saves 5 MB + RGBA->RGB copy)
        pub fn grab_rgb(nodes: &Nodes, settle: u32) -> Result<(u32, u32, Vec<u8>), String> {
            Self::grab_fmt(nodes, settle, 3)
        }

        fn grab_fmt(nodes: &Nodes, settle: u32, bpp: usize) -> Result<(u32, u32, Vec<u8>), String> {
            if use_hw_still(nodes) {
                return Self::grab_pix_fmt(nodes, settle, bpp);
            }
            Self::grab_rdi_fmt(nodes, settle, bpp)
        }

        /// Full-resolution 5MP (2592x1944) hardware-ISP still capture via VFE 4.0 PIX NV12.
        fn grab_pix_fmt(nodes: &Nodes, settle: u32, bpp: usize) -> Result<(u32, u32, Vec<u8>), String> {
            let t_all = Instant::now();
            wait_sensor_suspend(nodes);
            let t_susp = t_all.elapsed();
            let nvm = load_nvm(nodes);
            let (w, h, bin) = PHOTO;
            let t_mode0 = Instant::now();
            set_mode_pix(nodes, w, h, bin, w, h, 0)?;
            let t_mode = t_mode0.elapsed();
            let mut sensor = Sensor::open(nodes)?;
            let mut pix_ctrl = PixCtrl::open(nodes);
            let ev = ev_get();
            let roi = roi_get();
            let night = night_mode();
            let max_still_lines = if night { MAX_FRAME_LINES_STILL_NIGHT } else { MAX_FRAME_LINES_STILL };
            let mut ae = ae_get().scaled_max(0.5, max_still_lines, MAX_HW_GAIN_STILL);
            let micro_af_off = std::env::var("CHEIP_CAM_MICRO_AF").ok().as_deref() == Some("0");
            let mut af = if let Some(pos) = af_get() {
                sensor.set_focus(pos);
                // Refine preview AF at full 5 MP resolution in daylight / normal indoor light
                // (adds ~0.4 s at 15 fps and eliminates 640x480 -> 5 MP focus offset).
                if !micro_af_off && ae.exposure < 3200 {
                    sensor.focus_max.map(|mx| {
                        let (lo, hi) = nvm.as_ref().and_then(|c| c.af_range).unwrap_or((150, 640));
                        Af::micro_around(pos, lo.saturating_sub(20), hi.min(mx))
                    })
                } else {
                    None
                }
            } else {
                sensor.focus_max.map(|mx| {
                    let (lo, hi) = nvm.as_ref().and_then(|c| c.af_range).unwrap_or((150, 640));
                    let a = Af::with_range(None, lo.saturating_sub(20), hi.min(mx));
                    sensor.set_focus(a.pos);
                    a
                })
            };
            let (dig, mut post_gain) = sensor.apply_with_hw_gain(&ae, 1.0);
            let mut vfe_g_eff = dig;
            if let Some(ref mut pc) = pix_ctrl {
                vfe_g_eff = pc.apply(dig, ae.wb);
            }
            let pix_dev = nodes.pix_video.as_ref().ok_or("no VFE PIX video node")?;
            let exposing = ExposingGuard::start();
            let stream = Stream::open_nv12(pix_dev, w, h, 3)?;
            let is_cached = stream.cached;
            let bpl = stream.bpl;
            let t_open = t_all.elapsed();
            let t0 = Instant::now();
            let mut n = 0u32;
            let mut min_settle = settle.clamp(2, 2);
            let mut ae_checks = 0u32;
            let mut next_ae_check = 2u32;
            let max_wait = if night {
                Duration::from_secs(if af.is_some() { 28 } else { 24 })
            } else if af.is_some() {
                Duration::from_secs(14)
            } else {
                Duration::from_secs(8)
            };
            let nv12_len = bpl * (h as usize) * 3 / 2;

            enum Captured {
                Single(Vec<u8>),
                Burst(Vec<Vec<u8>>),
                Hdr { normal: Vec<u8>, under: Vec<u8>, ev_ratio: f32 },
            }
            let mut captured: Option<Captured> = None;
            let mut burst_bufs: Vec<Vec<u8>> = Vec::new();
            let mut want_burst = 0usize;
            let mut hdr_normal: Option<Vec<u8>> = None;
            let mut hdr_wait_until = 0u32;
            let mut hdr_ratio = 1.0f32;

            let gpu_off = std::env::var("CHEIP_CAM_GPU").ok().as_deref() == Some("0");
            let force_hdr = std::env::var("CHEIP_CAM_HDR").ok().as_deref() == Some("1");
            let force_burst = std::env::var("CHEIP_CAM_BURST").ok().as_deref() == Some("1");

            while t0.elapsed() < max_wait {
                // Scale poll timeout to accommodate long night-mode exposures (up to ~2.0 s/frame)
                let exp_ms = (ae.exposure as f32 * 0.0324).ceil() as i32;
                let poll_ms = (exp_ms + 800).clamp(700, 3500);
                let Some(i) = stream.next(poll_ms)? else { continue };
                let frame = stream.data(i);
                n += 1;

                // Collecting HDR underexposed bracket frame
                if let Some(norm) = hdr_normal.as_ref() {
                    if n >= hdr_wait_until && frame.len() >= nv12_len {
                        let under = frame[..nv12_len].to_vec();
                        let _ = norm;
                        captured = Some(Captured::Hdr {
                            normal: hdr_normal.take().unwrap(),
                            under,
                            ev_ratio: hdr_ratio,
                        });
                        break;
                    }
                    stream.queue(i)?;
                    continue;
                }

                // Collecting remaining frames of a low-light multi-frame burst
                if want_burst > 0 {
                    if frame.len() >= nv12_len {
                        burst_bufs.push(frame[..nv12_len].to_vec());
                    }
                    if burst_bufs.len() >= want_burst {
                        captured = Some(Captured::Burst(std::mem::take(&mut burst_bufs)));
                        break;
                    }
                    stream.queue(i)?;
                    continue;
                }

                let af_done = if let Some(ref mut a) = af {
                    if n >= 2 && !a.is_locked() {
                        let sc = focus_score_nv12_roi(frame, w as usize, h as usize, bpl, roi);
                        if let Some(next_pos) = a.step(sc) {
                            sensor.set_focus(next_pos);
                        }
                        if a.is_locked() {
                            af_put(a.pos);
                        }
                    }
                    a.is_locked()
                } else {
                    true
                };
                if ae_checks < 2 && n >= next_ae_check {
                    ae_checks += 1;
                    let prev_exp = ae.exposure;
                    let prev_gain = ae.gain;
                    let st = nv12_stats_and_awb(frame, w as usize, h as usize, bpl);
                    ae.update_nv12_still_ev(&st, max_still_lines, nvm.as_ref(), ev);
                    let (dig, pg) = sensor.apply_with_hw_gain(&ae, 1.0);
                    post_gain = pg;
                    if let Some(ref mut pc) = pix_ctrl {
                        vfe_g_eff = pc.apply(dig, ae.wb);
                    }
                    let exp_delta = (ae.exposure - prev_exp).abs();
                    let gain_changed = (ae.gain - prev_gain).abs() > prev_gain * 0.12;
                    if exp_delta * 10 > prev_exp.max(1) || gain_changed {
                        min_settle = (n + 2).min(6);
                        // For very long night exposures (>~0.39 s), settle in one shot
                        // rather than waiting multiple extra multi-second frames.
                        let big_jump = ae.exposure <= 12000
                            && ((ae.gain - prev_gain).abs() > prev_gain * 0.35
                                || exp_delta * 3 > prev_exp.max(1));
                        next_ae_check = if big_jump { n + 2 } else { u32::MAX };
                    } else {
                        next_ae_check = u32::MAX;
                    }
                }
                if n >= min_settle && af_done && frame.len() >= nv12_len {
                    // Refresh highlight clip check on the settled frame
                    let st = nv12_stats_and_awb(frame, w as usize, h as usize, bpl);
                    if !gpu_off && (force_hdr || (st.clipped > 0.015 && ae.exposure >= 30 && ae.gain <= 1.25 && ae.exposure <= 12000)) {
                        let exp_under = ((ae.exposure as f32) / 2.8).round().max(4.0) as i32;
                        hdr_ratio = (ae.exposure as f32 / exp_under as f32).clamp(1.5, 4.0);
                        hdr_normal = Some(frame[..nv12_len].to_vec());
                        let under_ae = Ae { exposure: exp_under, gain: 1.0, wb: ae.wb };
                        let (dig, _) = sensor.apply_with_hw_gain(&under_ae, 1.0);
                        if let Some(ref mut pc) = pix_ctrl {
                            pc.apply(dig, ae.wb);
                        }
                        hdr_wait_until = n + 3;
                        stream.queue(i)?;
                        continue;
                    }
                    // Long night exposures (>~0.39 s) already gather far more photons in
                    // one frame, so capture a single frame instead of a 4-frame multi-second burst.
                    if !gpu_off && (force_burst || (ae.exposure <= 12000 && (ae.gain > 1.05 || ae.exposure >= 3600))) {
                        burst_bufs.push(frame[..nv12_len].to_vec());
                        want_burst = 4;
                        stream.queue(i)?;
                        continue;
                    }
                    captured = Some(Captured::Single(frame[..nv12_len].to_vec()));
                    break;
                }
                stream.queue(i)?;
            }

            let t_cap = t0.elapsed();
            let actual_dg = sensor.applied_dg as f32 / 256.0;
            drop(stream);
            drop(exposing);
            ae_put(&ae.scaled_max(2.0, MAX_FRAME_LINES_BIN, MAX_HW_GAIN_PREVIEW));

            let cap = captured.ok_or("no frame from the camera")?;
            let t_conv0 = Instant::now();
            let (mode_tag, pixels) = match cap {
                Captured::Single(mut nv12) => {
                    let _ = fix_nv12_column_defects(&mut nv12, w as usize, h as usize, bpl);
                    let gpu_px = if !gpu_off {
                        crate::camera_gpu::process_still_gpu(crate::camera_gpu::StillGpuJob::SingleSharpen {
                            nv12: nv12.clone(),
                            w,
                            h,
                            bpl,
                            bpp,
                            sharp_amount: 0.92,
                        })
                    } else {
                        None
                    };
                    match gpu_px {
                        Some(p) => ("gpu-sharp", p),
                        None => ("cpu", nv12_to_packed(&nv12, w as usize, h as usize, bpl, bpp)),
                    }
                }
                Captured::Burst(mut frames) => {
                    for f in &mut frames {
                        let _ = fix_nv12_column_defects(f, w as usize, h as usize, bpl);
                    }
                    let nf = frames.len();
                    let sigma_t = (0.048 + 0.018 * (ae.gain - 1.0).max(0.0)).min(0.14);
                    let fallback = frames[0].clone();
                    let gpu_px = crate::camera_gpu::process_still_gpu(crate::camera_gpu::StillGpuJob::BurstNr {
                        frames,
                        w,
                        h,
                        bpl,
                        bpp,
                        sigma_t,
                        sharp_amount: 0.90,
                        post_gain,
                    });
                    match gpu_px {
                        Some(p) => (if nf >= 4 { "gpu-nr4" } else { "gpu-nr" }, p),
                        None => ("cpu-fb", nv12_to_packed(&fallback, w as usize, h as usize, bpl, bpp)),
                    }
                }
                Captured::Hdr { mut normal, mut under, ev_ratio } => {
                    let _ = fix_nv12_column_defects(&mut normal, w as usize, h as usize, bpl);
                    let _ = fix_nv12_column_defects(&mut under, w as usize, h as usize, bpl);
                    let fallback = normal.clone();
                    let gpu_px = crate::camera_gpu::process_still_gpu(crate::camera_gpu::StillGpuJob::HdrFusion {
                        normal,
                        under,
                        ev_ratio,
                        w,
                        h,
                        bpl,
                        bpp,
                        sharp_amount: 0.85,
                    });
                    match gpu_px {
                        Some(p) => ("gpu-hdr", p),
                        None => ("cpu-fb", nv12_to_packed(&fallback, w as usize, h as usize, bpl, bpp)),
                    }
                }
            };
            let t_conv = t_conv0.elapsed();
            eprintln!(
                "camera_raw: still-hw[{mode_tag}] exp={} gain={:.2} (dg={:.2}x vfe={:.2}x post={:.2}x) wb=[{:.2},{:.2}] af={:?} cached={} susp={:.2}s mode={:.2}s open={:.2}s cap={:.2}s conv={:.2}s",
                ae.exposure,
                ae.gain,
                actual_dg,
                vfe_g_eff,
                post_gain,
                ae.wb[0],
                ae.wb[1],
                af_get(),
                is_cached,
                t_susp.as_secs_f32(),
                t_mode.as_secs_f32(),
                t_open.as_secs_f32(),
                t_cap.as_secs_f32(),
                t_conv.as_secs_f32()
            );
            Ok((w, h, pixels))
        }

        fn grab_rdi_fmt(nodes: &Nodes, settle: u32, bpp: usize) -> Result<(u32, u32, Vec<u8>), String> {
            let t_all = Instant::now();
            wait_sensor_suspend(nodes);
            let t_susp = t_all.elapsed();
            let nvm = load_nvm(nodes);
            let (w, h, bin) = PHOTO;
            let t_mode0 = Instant::now();
            set_mode(nodes, w, h, bin)?;
            let t_mode = t_mode0.elapsed();
            let mut sensor = Sensor::open(nodes)?;
            let mut af = if let Some(pos) = af_get() {
                sensor.set_focus(pos);
                None
            } else {
                sensor.focus_max.map(|mx| {
                    let (lo, hi) = nvm.as_ref().and_then(|c| c.af_range).unwrap_or((150, 640));
                    let a = Af::with_range(None, lo.saturating_sub(20), hi.min(mx));
                    sensor.set_focus(a.pos);
                    a
                })
            };
            let ev = ev_get();
            let roi = roi_get();
            let night = night_mode();
            let max_still_lines = if night { MAX_FRAME_LINES_STILL_NIGHT } else { MAX_FRAME_LINES_STILL };
            // Convert binned preview exposure (2x pixel rate) to full-res lines,
            // converting software gain into real hardware exposure up to `max_still_lines`
            let mut ae = ae_get().scaled(0.5, max_still_lines);
            sensor.apply(&ae);
            let exposing = ExposingGuard::start();
            let stream = Stream::open(&nodes.video, w, h)?;
            let is_cached = stream.cached;
            let bpl = stream.bpl;
            let t_open = t_all.elapsed();
            let t0 = Instant::now();
            let mut n = 0u32;
            let mut burst: Option<BurstAcc> = None;
            let mut single_bayer: Option<Vec<f32>> = None;
            let mut want_burst = 1u32;
            // Preview already transferred accurate exposure before STREAMON:
            // check AE on frame 2; if exposure barely changes, start burst immediately
            // on frame 2 instead of discarding 5-6 frames (~0.9 s saved in low light).
            let mut min_settle = settle.clamp(2, 2);
            let mut ae_checked = false;
            let max_wait = if night {
                Duration::from_secs(if af.is_some() { 28 } else { 24 })
            } else if af.is_some() {
                Duration::from_secs(14)
            } else {
                Duration::from_secs(8)
            };

            while t0.elapsed() < max_wait {
                let exp_ms = (ae.exposure as f32 * 0.0324).ceil() as i32;
                let poll_ms = (exp_ms + 800).clamp(400, 3500);
                let Some(i) = stream.next(poll_ms)? else { continue };
                let raw_slice = stream.data(i);
                let mut raw_copy = Vec::new();
                let raw: &[u8] = if is_cached {
                    raw_slice
                } else {
                    raw_copy.extend_from_slice(&raw_slice[..bpl * h as usize]);
                    &raw_copy
                };
                n += 1;
                let af_done = if let Some(ref mut a) = af {
                    if n >= 2 && !a.is_locked() {
                        let sc = focus_score_roi(raw, w as usize, h as usize, bpl, roi);
                        if let Some(next_pos) = a.step(sc) {
                            sensor.set_focus(next_pos);
                        }
                        if a.is_locked() {
                            af_put(a.pos);
                        }
                    }
                    a.is_locked()
                } else {
                    true
                };

                if burst.is_none() && single_bayer.is_none() {
                    if !ae_checked && n >= 2 {
                        ae_checked = true;
                        let prev_exp = ae.exposure;
                        ae.update_max_cal_ev(&stats(raw, w as usize, h as usize, bpl), max_still_lines, nvm.as_ref(), ev);
                        sensor.apply(&ae);
                        // If sensor exposure shifted > 15%, wait 2 frames for it to take effect
                        let delta = (ae.exposure - prev_exp).abs();
                        if delta * 7 > prev_exp.max(1) {
                            min_settle = (n + 2).min(5);
                        }
                    }
                    if n >= min_settle && af_done {
                        // Bright scenes (short exposure) or long night exposures (>~0.39 s): 1 frame.
                        // Indoor / low-light scenes: 4-frame burst with motion rejection (+6 dB SNR).
                        want_burst = if (1200..=12000).contains(&ae.exposure) { 4 } else { 1 };
                        if want_burst <= 1 {
                            single_bayer = Some(raw10_to_bayer_f32(raw, w as usize, h as usize, bpl));
                            break;
                        }
                        burst = Some(BurstAcc::new(raw, w as usize, h as usize, bpl));
                    }
                } else if let Some(ref mut acc) = burst {
                    acc.add_frame(raw, bpl);
                    if acc.count >= want_burst {
                        break;
                    }
                }
                stream.queue(i)?;
            }
            let t_cap = t0.elapsed();
            drop(stream);
            drop(exposing);
            // Convert exposure back to 2x2 binned line units for the next preview
            ae_put(&ae.scaled(2.0, MAX_FRAME_LINES_BIN));
            let t_bayer0 = Instant::now();
            let (n_frames, bayer) = if let Some(b) = single_bayer {
                (1u32, b)
            } else {
                let acc = burst.ok_or("no frame from the camera")?;
                (acc.count, acc.into_bayer())
            };
            let t_bayer = t_bayer0.elapsed();
            let t_dev0 = Instant::now();
            let pixels = if bpp == 3 {
                develop_still_ev_rgb(bayer, w as usize, h as usize, nvm.as_ref(), n_frames, Some(&ae), true, ev)
            } else {
                develop_still_ev(bayer, w as usize, h as usize, nvm.as_ref(), n_frames, Some(&ae), true, ev)
            };
            eprintln!(
                "camera_raw: still exp={} burst={} af={:?} cached={} susp={:.2}s mode={:.2}s open={:.2}s cap={:.2}s bayer={:.2}s dev={:.2}s",
                ae.exposure,
                n_frames,
                af_get(),
                is_cached,
                t_susp.as_secs_f32(),
                t_mode.as_secs_f32(),
                t_open.as_secs_f32(),
                t_cap.as_secs_f32(),
                t_bayer.as_secs_f32(),
                t_dev0.elapsed().as_secs_f32()
            );
            Ok((w, h, pixels))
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
        let (ow, oh, rgba) = preview_rgba(&rows, w, h, w * 5 / 4, 2, &dev, 0, false);
        assert_eq!((ow, oh), (2, 1));
        assert!(rgba[0] > 200 && rgba[1] < 60 && rgba[2] < 60, "{:?}", &rgba[..4]);
        let st = stats(&rows, w, h, w * 5 / 4);
        assert!(st.r > 0.8 && st.g < 0.01 && st.b < 0.01);
    }

    #[test]
    fn preview_skip_left_hides_stuck_quad() {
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
        ae.update(&Stats { r: 0.04, g: 0.04, b: 0.04, clipped: 0.0 });
        assert!(ae.exposure > 500);
        let before = ae.exposure;
        ae.update(&Stats { r: 0.9, g: 0.9, b: 0.9, clipped: 0.3 });
        assert!(ae.exposure < before);
        for _ in 0..40 {
            ae.update(&Stats { r: 0.001, g: 0.001, b: 0.001, clipped: 0.0 });
        }
        assert_eq!(ae.exposure, MAX_FRAME_LINES - 8);
        assert!(ae.gain > 1.0 && ae.gain <= MAX_SOFT_GAIN);
        assert_eq!(ae.vblank(1948, 28), MAX_FRAME_LINES - 1948);
        assert_eq!(Ae { exposure: 100, ..Ae::default() }.vblank(1948, 28), 28);
        let full = Ae { exposure: 1000, gain: 1.0, wb: [1.5, 1.6] }.scaled(0.5, MAX_FRAME_LINES);
        assert_eq!(full.exposure, 500);
        assert!((full.gain - 1.0).abs() < 1e-3);
    }

    #[test]
    fn median5_all_permutations() {
        let vals = [-5, 0, 7, 42, 999];
        for a in 0..5 {
            for b in 0..5 {
                if b == a { continue; }
                for c in 0..5 {
                    if c == a || c == b { continue; }
                    for d in 0..5 {
                        if d == a || d == b || d == c { continue; }
                        let e = 10 - a - b - c - d;
                        assert_eq!(median5(vals[a], vals[b], vals[c], vals[d], vals[e]), 7);
                    }
                }
            }
        }
    }

    #[test]
    fn full_rgba_hides_defect_column_and_hot_pixel() {
        let (w, h) = (16, 12);
        let bpl = w * 5 / 4;
        let mut lit = Vec::new();
        for y in 0..h {
            let row: Vec<u16> = (0..w)
                .map(|x| {
                    let base = 200 + (x as u16) * 2;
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
        assert!((rgba[d + 2] as i32 - rgba[d + 1] as i32).abs() <= 8, "defect col leaked: {:?}", &rgba[d..d + 4]);
        // Isolated hot green pixel at (10, 4) should be despiked back to grey
        let hpx = (4 * w + 10) * 4;
        assert!((rgba[hpx + 1] as i32 - rgba[hpx] as i32).abs() <= 8, "hot px leaked: {:?}", &rgba[hpx..hpx + 4]);
    }

    #[test]
    fn burst_merge_reduces_noise_and_rejects_motion() {
        let (w, h) = (8, 4);
        let bpl = w * 5 / 4;
        let f0 = pack(&vec![264u16; w * h]);
        let mut f1_px = vec![274u16; w * h];
        // Pixel 0 moves dramatically (+300 DN): must be rejected by motion check!
        f1_px[0] = 564;
        let f1 = pack(&f1_px);
        let mut acc = BurstAcc::new(&f0, w, h, bpl);
        acc.add_frame(&f1, bpl);
        let bayer = acc.into_bayer();
        // Steady pixels averaged between 264 and 274 -> ~269 - 63.3 = 205.7
        assert!((bayer[1] - (269.0 - BLACK)).abs() < 1.0, "steady avg {}", bayer[1]);
        // Moving pixel stayed at ref (264 - 63.3 = 200.7), not dragged toward 564
        assert!((bayer[0] - (264.0 - BLACK)).abs() < 1.0, "motion leaked {}", bayer[0]);
    }

    #[test]
    fn box_blur_preserves_constant_and_guided_preserves_step_edge() {
        let (w, h) = (16, 16);
        let src = vec![0.42f32; w * h];
        let mut dst = vec![0.0f32; w * h];
        let mut tmp = vec![0.0f32; w * h];
        box_blur(&src, &mut dst, &mut tmp, w, h, 2);
        for &v in &dst {
            assert!((v - 0.42).abs() < 1e-5);
        }
        // Step edge image: left half 0.1, right half 0.9
        let mut edge = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                edge[y * w + x] = if x < 8 { 0.1 } else { 0.9 };
            }
        }
        let (a, b) = guided_coeffs(&edge, &edge, w, h, 2, 0.001, true);
        let left = a[8 * w + 7] * edge[8 * w + 7] + b[8 * w + 7];
        let right = a[8 * w + 8] * edge[8 * w + 8] + b[8 * w + 8];
        assert!(left < 0.25 && right > 0.75, "edge smeared: {left} vs {right}");
    }

    #[test]
    fn nvm_parse_and_locus_constrain() {
        // Synthesize a valid 1088-byte NVM blob with smooth 9x7 grids
        let mut buf = vec![0u8; 1088];
        for &(base, c10) in &[(0x000eu32, [510u16, 673, 598, 676]), (0x010e, [699, 671, 368, 660])] {
            let base = base as usize;
            for idx in 0..63 {
                let r = idx / 9;
                let c = idx % 9;
                let d2 = ((r as f32 - 3.0).powi(2) / 9.0 + (c as f32 - 4.0).powi(2) / 16.0).min(1.0);
                let val = (192.0 - 130.0 * d2) as u8;
                if idx < 31 {
                    for ch in 0..4 { buf[base + idx * 4 + ch] = val; }
                } else if idx == 31 {
                    let co = base + 31 * 4;
                    let mut lo = 0u8;
                    for i in 0..4 {
                        buf[co + i] = (c10[i] >> 2) as u8;
                        lo |= ((c10[i] & 3) as u8) << (2 * i);
                    }
                    buf[co + 4] = lo;
                } else {
                    let o = base + 31 * 4 + 5 + (idx - 32) * 4;
                    for ch in 0..4 { buf[o + ch] = val; }
                }
            }
        }
        buf[0x022e..0x0230].copy_from_slice(&672u16.to_le_bytes());
        buf[0x0232..0x0234].copy_from_slice(&179u16.to_le_bytes());
        let cal = NvmCal::parse(&buf).expect("valid synthetic NVM");
        assert_eq!(cal.af_range, Some((179, 672)));
        assert!(cal.wb_d[0] > 1.3 && cal.wb_d[1] < 1.2);
        assert!(cal.wb_a[0] < 1.0 && cal.wb_a[1] > 1.9);
        // Warm LED and cool LED estimates inside the ±0.12 Duv deadzone stay accurate
        let warm = cal.constrain_wb([0.91, 1.85]);
        assert!((warm[0] - 0.91).abs() < 0.01 && (warm[1] - 1.85).abs() < 0.01, "warm LED distorted: {:?}", warm);
        let cool = cal.constrain_wb([1.41, 1.35]);
        assert!((cool[0] - 1.41).abs() < 0.01 && (cool[1] - 1.35).abs() < 0.01, "cool LED distorted: {:?}", cool);
        // Strong green-biased estimate outside the deadzone gets pulled back toward factory locus
        let fixed = cal.constrain_wb([0.78, 1.15]);
        assert!(fixed[0] > 0.86 && fixed[1] > 1.24, "expected pull toward locus, got {:?}", fixed);
        // Reject zeroed NVM
        assert!(NvmCal::parse(&vec![0u8; 1088]).is_none());
    }

    #[test]
    fn clipped_highlights_stay_white_not_magenta() {
        let (w, h) = (32, 32);
        // All channels saturated at Toshiba sensor ceiling (~950 over black)
        let bayer = vec![950.0f32; w * h];
        // Both daylight-ish (R>1, B>1) and tungsten-ish (R<1, B>>1) WBs must yield neutral white
        for wb in [[1.35, 1.35], [0.90, 1.85]] {
            let ae = Ae { exposure: 200, gain: 0.7, wb };
            let rgba = develop_still(bayer.clone(), w, h, None, 1, Some(&ae), false);
            let idx = ((h / 2) * w + (w / 2)) * 4;
            let (r, g, b) = (rgba[idx] as i32, rgba[idx + 1] as i32, rgba[idx + 2] as i32);
            assert!(r > 200 && g > 200 && b > 200, "wb={wb:?} too dark: [{r},{g},{b}]");
            assert!((r - g).abs() <= 4 && (b - g).abs() <= 4, "wb={wb:?} highlight colour cast: [{r},{g},{b}]");
        }
    }

    #[test]
    fn despike_removes_dark_hot_pair() {
        let (w, h) = (16, 16);
        let mut bayer = vec![1.0f32; w * h];
        // Vertical 2-pixel same-phase hot pair on dark background
        bayer[6 * w + 5] = 19.0;
        bayer[8 * w + 5] = 84.0;
        despike_bayer(&mut bayer, w, h);
        assert!(bayer[6 * w + 5] < 3.0, "upper hot pair survived: {}", bayer[6 * w + 5]);
        assert!(bayer[8 * w + 5] < 3.0, "lower hot pair survived: {}", bayer[8 * w + 5]);
    }

    #[test]
    fn spotlight_hdr_preserves_midtone_scale() {
        let (w, h) = (128, 128);
        let mut bayer = vec![45.0f32; w * h];
        // Top 6.25% of sampled quads (rows 0..8) saturated by a bright spotlight
        for y in 0..8 {
            for x in 0..w {
                bayer[y * w + x] = 950.0;
            }
        }
        let (_wb, scale, _glare) = estimate_still_params(&bayer, w, h, None, None, None, 0.0);
        // Without HDR midtone protection, 0.58/950 = 0.00061; with protection it stays >= 0.002
        assert!(scale > 0.0020, "spotlight crushed midtone scale: {scale}");
    }

    #[test]
    fn view_to_sensor_inverts_dst_of() {
        let (sw, sh) = (100usize, 100usize);
        for rot in [0u32, 90, 180, 270] {
            for mirror in [false, true] {
                let (ow, oh) = turned_size(sw, sh, rot);
                for &(sx, sy) in &[(10usize, 20usize), (80, 15), (25, 75), (90, 85)] {
                    let (ox, oy) = dst_of(sx, sy, sw, sh, rot, mirror);
                    let vx = (ox as f32 + 0.5) / ow as f32;
                    let vy = (oy as f32 + 0.5) / oh as f32;
                    let (rsx, rsy) = view_to_sensor(vx, vy, rot, mirror, false);
                    let exp_x = (sx as f32 + 0.5) / sw as f32;
                    let exp_y = (sy as f32 + 0.5) / sh as f32;
                    assert!(
                        (rsx - exp_x).abs() < 0.02 && (rsy - exp_y).abs() < 0.02,
                        "rot={rot} mirror={mirror}: got ({rsx:.3},{rsy:.3}) expected ({exp_x:.3},{exp_y:.3})"
                    );
                }
            }
        }
        // Wide 9:16 portrait crop maps vx=0..1 to sensor vertical-axis [0.125..0.875]
        let (sx0, sy0) = view_to_sensor(0.0, 0.5, 270, false, true);
        let (sx1, sy1) = view_to_sensor(1.0, 0.5, 270, false, true);
        assert!((sx0 - 0.5).abs() < 0.01 && (sx1 - 0.5).abs() < 0.01);
        assert!((sy0 - 0.125).abs() < 0.01 && (sy1 - 0.875).abs() < 0.01);
    }

    #[test]
    fn touch_roi_focus_and_ev_compensation() {
        // 1. Focus score ROI distinguishes sharp region on left vs flat right
        let (w, h) = (64usize, 64usize);
        let bpl = w * 5 / 4;
        let mut raw = Vec::new();
        for y in 0..h {
            let row: Vec<u16> = (0..w)
                .map(|x| if x < 24 && ((x / 2 + y / 2) % 2 == 0) { 600 } else { 200 })
                .collect();
            raw.extend(pack(&row));
        }
        let s_left = focus_score_roi(&raw, w, h, bpl, (0.20, 0.50));
        let s_right = focus_score_roi(&raw, w, h, bpl, (0.80, 0.50));
        assert!(s_left > s_right * 5.0 + 0.01, "left={s_left} vs right={s_right}");

        // 2. Af::retrigger restarts locked AF and finds a new peak
        let mut af = Af::with_range(None, 160, 640);
        let mut cur = af.pos;
        for _ in 0..80 {
            if let Some(next) = af.step(1.0 / (1.0 + ((cur - 300) as f32 / 50.0).powi(2))) { cur = next; }
            if af.is_locked() { break; }
        }
        assert!(af.is_locked() && (af.pos - 300).abs() <= 8);
        cur = af.retrigger();
        assert!(!af.is_locked());
        for _ in 0..80 {
            if let Some(next) = af.step(1.0 / (1.0 + ((cur - 520) as f32 / 50.0).powi(2))) { cur = next; }
            if af.is_locked() { break; }
        }
        assert!(af.is_locked() && (af.pos - 520).abs() <= 8, "retrigger settled at {}", af.pos);

        // 3. EV compensation scales both still development and AE
        let bayer = vec![120.0f32; 64 * 64];
        let (_, sc0, _) = estimate_still_params(&bayer, 64, 64, None, None, None, 0.0);
        let (_, sc_hi, _) = estimate_still_params(&bayer, 64, 64, None, None, None, 1.0);
        let (_, sc_lo, _) = estimate_still_params(&bayer, 64, 64, None, None, None, -1.0);
        assert!((sc_hi / sc0 - 2.0).abs() < 0.05, "ev +1 ratio {}", sc_hi / sc0);
        assert!((sc_lo / sc0 - 0.5).abs() < 0.05, "ev -1 ratio {}", sc_lo / sc0);
    }

    #[test]
    fn af_finds_sharpness_peak_parabolic() {
        let mut af = Af::with_range(None, 160, 640);
        // Synthetic lens whose true focus peak is at position 437 (between coarse & fine samples)
        let synth = |p: i32| 1.0 / (1.0 + ((p - 437) as f32 / 55.0).powi(2));
        let mut cur = af.pos;
        for _ in 0..80 {
            if let Some(next) = af.step(synth(cur)) {
                cur = next;
            }
            if af.is_locked() {
                break;
            }
        }
        assert!(af.is_locked());
        assert!((af.pos - 437).abs() <= 6, "af settled at {} (expected ~437)", af.pos);
    }

    #[test]
    fn csiphy_from_media_ctl() {
        let p = "- entity 80: smiapp scaler 2-0010 (2 pads, 2 links, 0 routes)\n\tpad1: SOURCE\n\t\t-> \"msm_csiphy0\":0 [ENABLED,IMMUTABLE]\n- entity 83: smiapp binner 2-0010 (2 pads)\n";
        assert_eq!(csiphy_of(p, "smiapp scaler 2-0010").as_deref(), Some("msm_csiphy0"));
        assert_eq!(csiphy_of(p, "smiapp binner 2-0010"), None);
        assert!(is_raw("smia") && !is_raw("imx519"));
    }

    #[test]
    fn nv12_convert_stats_and_focus() {
        let (w, h) = (64, 48);
        let mut nv12 = vec![0u8; w * h * 3 / 2];
        // Pure red in full-range BT.601: Y=76, Cb=85, Cr=255
        for y in 0..h {
            for x in 0..w {
                nv12[y * w + x] = 76;
            }
        }
        for y in 0..(h / 2) {
            for x in 0..(w / 2) {
                nv12[w * h + y * w + x * 2] = 85;
                nv12[w * h + y * w + x * 2 + 1] = 255;
            }
        }
        let rgb = nv12_to_packed(&nv12, w, h, w, 3);
        assert!(rgb[0] > 240 && rgb[1] < 15 && rgb[2] < 15, "red pixel: {:?}", &rgb[..3]);

        // Put a bright white corner at (0, 0) and verify 90/180/270 rotation matches dst_of
        nv12[0] = 250;
        nv12[w * h] = 128;
        nv12[w * h + 1] = 128;
        for rot in [0u32, 90, 180, 270] {
            for mirror in [false, true] {
                let (ow, oh, rgba) = nv12_to_rgba_rot(&nv12, w, h, w, rot, mirror);
                let (dx, dy) = dst_of(0, 0, w, h, rot, mirror);
                let off = (dy * ow as usize + dx) * 4;
                assert!(rgba[off] > 235 && rgba[off + 1] > 235 && rgba[off + 2] > 235 && rgba[off + 3] == 255,
                    "rot={rot} mirror={mirror} ({ow}x{oh}) at ({dx},{dy}): {:?}", &rgba[off..off + 4]);
            }
        }

        // Neutral grey frame -> lin_luma near ~0.22, near-zero Cb/Cr error
        let mut grey = vec![128u8; w * h * 3 / 2];
        for i in 0..(w * h) {
            grey[i] = 128;
        }
        let st = nv12_stats_and_awb(&grey, w, h, w);
        assert!((st.lin_luma - 0.215).abs() < 0.02, "lin_luma={}", st.lin_luma);
        assert!(st.cb_err.abs() < 0.1 && st.cr_err.abs() < 0.1);

        // Checkerboard Y plane has much higher NV12 focus score than flat grey
        let flat_sc = focus_score_nv12_roi(&grey, w, h, w, (0.5, 0.5));
        for y in 0..h {
            for x in 0..w {
                grey[y * w + x] = if ((x / 2) + (y / 2)) % 2 == 0 { 220 } else { 40 };
            }
        }
        let sharp_sc = focus_score_nv12_roi(&grey, w, h, w, (0.5, 0.5));
        assert!(sharp_sc > flat_sc + 1.0, "flat={flat_sc} sharp={sharp_sc}");
    }

    #[test]
    fn ae_nv12_stable_on_high_contrast_scene() {
        // High-contrast scene with both large black (35%) and bright white (7%)
        // areas + 2-frame sensor exposure latency must converge with zero flicker.
        let srgb_u8 = |x: f32| -> u8 {
            let x = x.clamp(0.0, 1.0);
            let y = if x <= 0.0031308 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 };
            (y * 255.0).round() as u8
        };
        let lut = inv_srgb_lut();
        let mut ae = Ae { exposure: 1000, gain: 1.0, wb: [1.2, 1.35] };
        let mut pipe = [1000.0f32, 1000.0f32];
        let mut tail = Vec::new();
        for f in 0..90 {
            let cur = pipe[0];
            pipe[0] = pipe[1];
            let s = cur / 1000.0;
            let yd = srgb_u8(0.02 * s);
            let ym = srgb_u8(0.14 * s);
            let yw = srgb_u8(0.95 * s);
            let st = Nv12Stats {
                lin_luma: 0.35 * lut[yd as usize] + 0.58 * lut[ym as usize] + 0.07 * lut[yw as usize],
                p96_luma: lut[yw as usize],
                clipped: if yw >= 248 { 0.07 } else { 0.0 },
                cb_err: 0.0,
                cr_err: 0.0,
                neutral_n: 0,
            };
            if f >= 45 {
                tail.push(cur);
            }
            if f % 3 == 0 {
                ae.update_nv12_ev(&st, MAX_FRAME_LINES_BIN, None, 0.0);
            }
            pipe[1] = ae.exposure as f32 * ae.gain;
        }
        let min_e = tail.iter().copied().fold(f32::INFINITY, f32::min);
        let max_e = tail.iter().copied().fold(0.0f32, f32::max);
        assert!(max_e - min_e < max_e * 0.02, "AE oscillated: min={min_e} max={max_e}");
    }

    #[test]
    fn af_micro_refines_preview_offset() {
        // Preview locked 32 steps short of true 5 MP peak (282 vs 314):
        // micro_around should extend outward and lock accurately on ~314 quickly.
        let synth = |p: i32| 1.0 / (1.0 + ((p - 314) as f32 / 35.0).powi(2));
        let mut af = Af::micro_around(282, 160, 672);
        let mut cur = af.pos;
        let mut frames = 0;
        for _ in 0..30 {
            frames += 1;
            if let Some(next) = af.step(synth(cur)) {
                cur = next;
            }
            if af.is_locked() {
                break;
            }
        }
        assert!(af.is_locked() && frames <= 20, "locked={} frames={frames}", af.is_locked());
        assert!((af.pos - 314).abs() <= 5, "micro AF settled at {} (expected ~314)", af.pos);

        // Already at true peak: locks within 10 frames with no extra extension
        let mut af2 = Af::micro_around(314, 160, 672);
        let mut cur2 = af2.pos;
        let mut frames2 = 0;
        for _ in 0..20 {
            frames2 += 1;
            if let Some(next) = af2.step(synth(cur2)) {
                cur2 = next;
            }
            if af2.is_locked() {
                break;
            }
        }
        assert!(af2.is_locked() && frames2 <= 10, "at-peak locked={} frames={frames2}", af2.is_locked());
        assert!((af2.pos - 314).abs() <= 4, "at-peak settled at {}", af2.pos);
    }

    #[test]
    fn nv12_column_defect_fix_preserves_objects() {
        let (w, h) = (64, 64);
        let mut nv12 = vec![128u8; w * h * 3 / 2];
        let uv_off = w * h;
        let uv_h = h / 2;
        // Full-height blue defect column at UV x=10 (Cb +12 across all rows)
        for y in 0..uv_h {
            nv12[uv_off + y * w + 10 * 2] = 140;
        }
        // Real blue object occupying only the top half at UV x=20 (Cb +25)
        for y in 0..(uv_h / 2) {
            nv12[uv_off + y * w + 20 * 2] = 153;
        }
        let fixed = fix_nv12_column_defects(&mut nv12, w, h, w);
        assert_eq!(fixed, 1, "expected 1 defect column fixed, got {fixed}");
        // Defect column neutralized back to ~128
        assert!((nv12[uv_off + 5 * w + 10 * 2] as i32 - 128).abs() <= 1);
        // Real half-height blue object untouched
        assert_eq!(nv12[uv_off + 5 * w + 20 * 2], 153);
    }

    #[test]
    fn awb_nv12_preserves_tungsten_warmth_and_resists_brown_wood() {
        // 1. Bright-neutral weighting: a frame that is 75% warm-brown wood (Y=85, Cb=-14, Cr=+10)
        //    and 25% bright white plate (Y=200, Cb=+4, Cr=-4) must be dominated by the plate,
        //    not hijacked by the brown wood.
        let (w, h) = (128, 128);
        let mut nv12 = vec![0u8; w * h * 3 / 2];
        let uv_off = w * h;
        for y in 0..h {
            let is_plate = y < h / 4;
            for x in 0..w {
                nv12[y * w + x] = if is_plate { 200 } else { 85 };
            }
        }
        for y in 0..(h / 2) {
            let is_plate = y < h / 8;
            for x in 0..(w / 2) {
                nv12[uv_off + y * w + x * 2] = if is_plate { 132 } else { 114 };
                nv12[uv_off + y * w + x * 2 + 1] = if is_plate { 124 } else { 138 };
            }
        }
        let st = nv12_stats_and_awb(&nv12, w, h, w);
        assert!(st.neutral_n >= 32, "neutral_n={}", st.neutral_n);
        assert!(st.cb_err > 1.0 && st.cr_err < -1.0, "wood hijacked bright white: cb={} cr={}", st.cb_err, st.cr_err);

        // 2. Closed-loop tungsten vs daylight convergence using Lumia 636 factory NVM locus:
        //    under 2850K tungsten, white settles warm-appetizing (Cb ~ -7..-9, Cr ~ +2..+4),
        //    whereas under daylight D65, white stays crisp neutral (Cb ~ -1..-4).
        let cal = NvmCal {
            lsc_d: [[[200.0; 4]; 9]; 7],
            lsc_a: [[[200.0; 4]; 9]; 7],
            wb_d: [1.369, 1.143],
            wb_a: [0.947, 1.979],
            af_range: Some((179, 672)),
        };
        assert!(cal.tungsten_factor(cal.wb_d) < 0.05);
        assert!(cal.tungsten_factor(cal.wb_a) > 0.95);

        let sim_white = |ill_wb: [f32; 2], wb: [f32; 2]| -> (f32, f32) {
            let r = 0.6 * wb[0] / ill_wb[0];
            let g = 0.6;
            let b = 0.6 * wb[1] / ill_wb[1];
            let g_o = ((184.0 * g - 15.0 * b - 41.0 * r) / 128.0).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0;
            let b_o = ((-89.0 * g + 231.0 * b - 14.0 * r) / 128.0).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0;
            let r_o = ((-67.0 * g - 42.0 * b + 237.0 * r) / 128.0).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0;
            let cb = -0.1687 * r_o - 0.3313 * g_o + 0.5 * b_o;
            let cr = 0.5 * r_o - 0.4187 * g_o - 0.0813 * b_o;
            (cb, cr)
        };

        // Cold-start under tungsten from daylight WB -> must converge smoothly to warm tungsten
        let mut ae_t = Ae { exposure: 1000, gain: 1.0, wb: cal.wb_d };
        for _ in 0..50 {
            let (cb, cr) = sim_white(cal.wb_a, ae_t.wb);
            let st = Nv12Stats { lin_luma: 0.30, p96_luma: 0.60, clipped: 0.0, cb_err: cb, cr_err: cr, neutral_n: 100 };
            ae_t.update_nv12_ev(&st, MAX_FRAME_LINES_BIN, Some(&cal), 0.0);
        }
        let (cb_t, cr_t) = sim_white(cal.wb_a, ae_t.wb);
        assert!(cb_t < -5.5 && cb_t > -11.0, "tungsten white Cb should stay warmly tinted: {cb_t}");
        assert!(cr_t > 1.5 && cr_t < 5.0, "tungsten white Cr should stay warmly tinted: {cr_t}");

        // Under daylight D65 -> must stay crisp neutral
        let mut ae_d = Ae { exposure: 1000, gain: 1.0, wb: [1.25, 1.35] };
        for _ in 0..50 {
            let (cb, cr) = sim_white(cal.wb_d, ae_d.wb);
            let st = Nv12Stats { lin_luma: 0.30, p96_luma: 0.60, clipped: 0.0, cb_err: cb, cr_err: cr, neutral_n: 100 };
            ae_d.update_nv12_ev(&st, MAX_FRAME_LINES_BIN, Some(&cal), 0.0);
        }
        let (cb_d, cr_d) = sim_white(cal.wb_d, ae_d.wb);
        assert!(cb_d.abs() < 3.5 && cr_d.abs() < 3.0, "daylight white should stay neutral: cb={cb_d} cr={cr_d}");
    }

    #[test]
    fn split_hw_digital_gain_uses_vfe_then_sensor_then_post() {
        let wb_tung = [0.86, 1.90]; // restaurant tungsten
        // Moderate gain stays purely inside VFE 12-bit block (sensor DG = 256 = 1.0x)
        let (dg, vfe, post) = split_hw_digital_gain(1.5, wb_tung, 1023);
        assert_eq!(dg, 256);
        assert!((vfe - 1.5).abs() < 0.01);
        assert!((post - 1.0).abs() < 1e-4);

        // Dark tungsten (4.0x) splits cleanly across sensor DG + VFE with no post-gain needed
        let (dg4, vfe4, post4) = split_hw_digital_gain(4.0, wb_tung, 1023);
        assert!(dg4 > 400 && dg4 <= 1023, "dg4={dg4}");
        assert!((dg4 as f32 / 256.0 * vfe4 - 4.0).abs() < 0.05, "total={}", dg4 as f32 / 256.0 * vfe4);
        assert!((post4 - 1.0).abs() < 1e-4);
        assert!(vfe4 * wb_tung[1] <= 3.96, "VFE blue channel must stay within 9-bit Q7 ceiling");

        // Very dark tungsten (8.0x) stays 100% in hardware (sensor DG ~ 4x * VFE ~ 2x)
        let (dg8, vfe8, post8) = split_hw_digital_gain(8.0, wb_tung, 1023);
        assert!(dg8 >= 1000 && dg8 <= 1023, "dg8={dg8}");
        assert!((dg8 as f32 / 256.0 * vfe8 * post8 - 8.0).abs() < 0.08);
        assert!((post8 - 1.0).abs() < 0.05);

        // Extreme dark (12.0x) maxes out sensor DG + VFE and hands remainder cleanly to post-burst GPU
        let (dg12, vfe12, post12) = split_hw_digital_gain(12.0, wb_tung, 1023);
        assert_eq!(dg12, 1023);
        assert!(post12 > 1.3 && post12 <= 2.2, "post12={post12}");
        assert!((dg12 as f32 / 256.0 * vfe12 * post12 - 12.0).abs() < 0.12);
    }

    #[test]
    fn ae_nv12_still_jump_reaches_high_gain_from_clamped_preview() {
        // Preview clamped at max (3942 lines * 8.0x) in a dim restaurant:
        // handoff to 5 MP (6400 lines) starts at exp=6392, gain=2.47.
        // One fast still-AE step must jump straight up instead of stalling at 2.47.
        let prev = Ae { exposure: MAX_FRAME_LINES_BIN - 8, gain: MAX_HW_GAIN_PREVIEW, wb: [0.86, 1.90] };
        let mut still = prev.scaled_max(0.5, MAX_FRAME_LINES_STILL, MAX_HW_GAIN_STILL);
        assert_eq!(still.exposure, MAX_FRAME_LINES_STILL - 8);
        assert!(still.gain < 3.0, "handoff starts around 2.47x, got {}", still.gain);

        // Scene is still 3x too dark at 2.47x (lin_luma=0.09 vs target 0.30, p96=0.18)
        let st = Nv12Stats { lin_luma: 0.09, p96_luma: 0.18, clipped: 0.0, cb_err: 0.0, cr_err: 0.0, neutral_n: 0 };
        still.update_nv12_still_ev(&st, MAX_FRAME_LINES_STILL, None, 0.0);
        assert_eq!(still.exposure, MAX_FRAME_LINES_STILL - 8);
        assert!(still.gain > 7.5, "fast still AE should jump straight to ~8x, got {}", still.gain);
    }
}
