use crate::sip::Codec;
use std::collections::VecDeque;

const NB_BITS: [usize; 9] = [95, 103, 118, 134, 148, 159, 204, 244, 39];
const WB_BITS: [usize; 10] = [132, 177, 253, 285, 317, 365, 397, 461, 477, 40];

/// "NO_DATA" AMR frame (FT=15): tells the decoder to conceal a missing 20 ms frame.
pub const NO_DATA_FRAME: [u8; 1] = [15 << 3];

pub fn speech_bits(codec: Codec, ft: u8) -> usize {
    let idx = ft as usize;
    match codec {
        Codec::AmrNb => NB_BITS.get(idx).copied().unwrap_or(0),
        Codec::AmrWb => WB_BITS.get(idx).copied().unwrap_or(0),
    }
}

struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, bit_pos: 0 }
    }

    fn take_u8(&mut self, k: usize) -> Option<u8> {
        if k > 8 || self.bit_pos + k > self.data.len() * 8 {
            return None;
        }
        let mut v = 0u8;
        for _ in 0..k {
            let byte = self.data[self.bit_pos / 8];
            let bit = (byte >> (7 - (self.bit_pos % 8))) & 1;
            v = (v << 1) | bit;
            self.bit_pos += 1;
        }
        Some(v)
    }

    fn take_bits_padded(&mut self, k: usize) -> Option<Vec<u8>> {
        if self.bit_pos + k > self.data.len() * 8 {
            return None;
        }
        let nbytes = k.div_ceil(8);
        let mut out = vec![0u8; nbytes];
        for i in 0..k {
            let byte = self.data[self.bit_pos / 8];
            let bit = (byte >> (7 - (self.bit_pos % 8))) & 1;
            if bit != 0 {
                out[i / 8] |= 1 << (7 - (i % 8));
            }
            self.bit_pos += 1;
        }
        Some(out)
    }

    fn skip(&mut self, k: usize) -> Option<()> {
        if self.bit_pos + k > self.data.len() * 8 {
            return None;
        }
        self.bit_pos += k;
        Some(())
    }
}

struct BitWriter {
    out: Vec<u8>,
    bit_pos: usize,
}

impl BitWriter {
    fn new() -> Self {
        Self { out: Vec::new(), bit_pos: 0 }
    }

    fn push_bits(&mut self, val: u8, k: usize) {
        for i in (0..k).rev() {
            let bit = (val >> i) & 1;
            if self.bit_pos % 8 == 0 {
                self.out.push(0);
            }
            if bit != 0 {
                let last = self.out.len() - 1;
                self.out[last] |= 1 << (7 - (self.bit_pos % 8));
            }
            self.bit_pos += 1;
        }
    }

    fn push_slice_bits(&mut self, bytes: &[u8], k: usize) {
        for i in 0..k {
            let bit = (bytes[i / 8] >> (7 - (i % 8))) & 1;
            if self.bit_pos % 8 == 0 {
                self.out.push(0);
            }
            if bit != 0 {
                let last = self.out.len() - 1;
                self.out[last] |= 1 << (7 - (self.bit_pos % 8));
            }
            self.bit_pos += 1;
        }
    }
}

/// Unpacks an RFC 4867 AMR / AMR-WB RTP payload into storage-format frames (`.amr` style).
pub fn unpack_amr(payload: &[u8], codec: Codec, octet_aligned: bool) -> Option<Vec<Vec<u8>>> {
    let mut r = BitReader::new(payload);
    r.skip(if octet_aligned { 8 } else { 4 })?; // CMR (+ reserved bits)
    let mut toc = Vec::new();
    let mut more = 1u8;
    while more != 0 {
        more = r.take_u8(1)?;
        let ft = r.take_u8(4)?;
        let q = r.take_u8(1)?;
        if octet_aligned {
            r.skip(2)?;
        }
        toc.push((ft, q));
    }
    let mut frames = Vec::with_capacity(toc.len());
    for (ft, q) in toc {
        let k = speech_bits(codec, ft);
        let speech = r.take_bits_padded(k)?;
        if octet_aligned {
            let pad = (8 - (k % 8)) % 8;
            r.skip(pad)?;
        }
        let mut f = Vec::with_capacity(1 + speech.len());
        f.push((ft << 3) | (q << 2));
        f.extend_from_slice(&speech);
        frames.push(f);
    }
    Some(frames)
}

/// Packs one storage-format AMR / AMR-WB frame into an RFC 4867 RTP payload (CMR = 15).
pub fn pack_amr(frame: &[u8], codec: Codec, octet_aligned: bool) -> Option<Vec<u8>> {
    let head = *frame.first()?;
    let ft = (head >> 3) & 0x0F;
    let k = speech_bits(codec, ft);
    let speech = &frame[1..];
    if speech.len() * 8 < k {
        return None;
    }
    if octet_aligned {
        let mut out = Vec::with_capacity(2 + speech.len());
        out.push(0xF0);
        out.push(head & 0x7C);
        out.extend_from_slice(speech);
        return Some(out);
    }
    let mut w = BitWriter::new();
    w.push_bits(15, 4); // CMR = no request
    w.push_bits(0, 1); // F = 0 (last TOC entry)
    w.push_bits((head >> 2) & 0x1F, 5); // FT(4) + Q(1)
    w.push_slice_bits(speech, k);
    Some(w.out)
}

#[derive(Debug, PartialEq, Eq)]
pub struct RtpPacket<'a> {
    pub pt: u8,
    pub seq: u16,
    pub ts: u32,
    pub payload: &'a [u8],
}

pub fn parse_rtp(b: &[u8]) -> Option<RtpPacket<'_>> {
    if b.len() < 12 || (b[0] >> 6) != 2 {
        return None;
    }
    let mut at = 12 + 4 * ((b[0] & 0x0F) as usize);
    if (b[0] & 0x10) != 0 {
        if at + 4 > b.len() {
            return None;
        }
        let ext_words = u16::from_be_bytes([b[at + 2], b[at + 3]]) as usize;
        at += 4 + 4 * ext_words;
    }
    let pad = if (b[0] & 0x20) != 0 { *b.last()? as usize } else { 0 };
    let end = b.len().checked_sub(pad)?;
    if at >= end {
        return None;
    }
    Some(RtpPacket {
        pt: b[1] & 0x7F,
        seq: u16::from_be_bytes([b[2], b[3]]),
        ts: u32::from_be_bytes([b[4], b[5], b[6], b[7]]),
        payload: &b[at..end],
    })
}

pub fn build_rtp(pt: u8, marker: bool, seq: u16, ts: u32, ssrc: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + payload.len());
    out.push(0x80);
    out.push((pt & 0x7F) | if marker { 0x80 } else { 0 });
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(&ts.to_be_bytes());
    out.extend_from_slice(&ssrc.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

/// Converts a keypad character (`0`-`9`, `*`, `#`, `A`-`D`) to an RFC 4733 event code.
pub fn dtmf_event_code(ch: char) -> Option<u8> {
    match ch.to_ascii_uppercase() {
        '0'..='9' => Some((ch as u8) - b'0'),
        '*' => Some(10),
        '#' => Some(11),
        'A'..='D' => Some(12 + (ch.to_ascii_uppercase() as u8 - b'A')),
        _ => None,
    }
}

/// Builds a 4-byte RFC 4733 telephone-event payload.
pub fn build_dtmf_payload(event: u8, end: bool, volume: u8, duration: u16) -> [u8; 4] {
    let flags = (if end { 0x80 } else { 0 }) | (volume & 0x3F);
    let d = duration.to_be_bytes();
    [event, flags, d[0], d[1]]
}

/// Small playout jitter buffer for 20 ms AMR frames.
pub struct JitterBuf {
    q: VecDeque<Vec<u8>>,
    last_seq: Option<u16>,
    pub lost: u64,
    pub dropped: u64,
    pub max_frames: usize,
}

impl JitterBuf {
    pub fn new(max_frames: usize) -> Self {
        Self { q: VecDeque::new(), last_seq: None, lost: 0, dropped: 0, max_frames }
    }

    /// Returns false if the packet is a duplicate or too late.
    pub fn push(&mut self, seq: u16, frames: Vec<Vec<u8>>) -> bool {
        let step = match self.last_seq {
            None => 1u16,
            Some(last) => seq.wrapping_sub(last),
        };
        if step == 0 || step > 0x8000 {
            return false;
        }
        self.lost += (step - 1) as u64;
        self.last_seq = Some(seq);
        for f in frames {
            self.q.push_back(f);
            while self.q.len() > self.max_frames {
                self.q.pop_front();
                self.dropped += 1;
            }
        }
        true
    }

    pub fn pop(&mut self) -> Option<Vec<u8>> {
        self.q.pop_front()
    }

    pub fn len(&self) -> usize {
        self.q.len()
    }

    pub fn is_empty(&self) -> bool {
        self.q.is_empty()
    }
}

/// 180 Hz 2nd-order high-pass filter + automatic voice gain (6..40 dB) +
/// simple echo ducking (-18 dB when the far end is speaking and mic input is quiet).
pub struct MicMeter {
    b: f64,
    a1: f64,
    a2: f64,
    z: Option<(f64, f64)>,
    auto: bool,
    gain: f64,
    duck: f64,
    pub near_thresh_db: f64,
    pub duck_factor: f64,
    pub clipped: u64,
    pub ducked: u64,
}

impl MicMeter {
    const CUT_HZ: f64 = 180.0;
    const AUTO_TARGET_DB: f64 = -17.0;
    const MIN_GAIN_DB: f64 = 6.0;
    const MAX_GAIN_DB: f64 = 40.0;
    const QUIET_FLOOR_DB: f64 = -70.0;

    pub fn new(rate: u32, fixed_gain_db: Option<f64>) -> Self {
        let w = (std::f64::consts::PI * Self::CUT_HZ / rate as f64).tan();
        let d = 1.0 + std::f64::consts::SQRT_2 * w + w * w;
        let b = 1.0 / d;
        let a1 = 2.0 * (w * w - 1.0) / d;
        let a2 = (1.0 - std::f64::consts::SQRT_2 * w + w * w) / d;
        let auto = fixed_gain_db.is_none();
        let init_db = fixed_gain_db.unwrap_or(30.0);
        Self {
            b,
            a1,
            a2,
            z: None,
            auto,
            gain: 10f64.powf(init_db / 20.0),
            duck: 1.0,
            near_thresh_db: -47.0,
            duck_factor: 10f64.powf(-18.0 / 20.0),
            clipped: 0,
            ducked: 0,
        }
    }

    /// Stronger echo suppression when the loudspeaker is active instead of the earpiece.
    pub fn set_speaker_mode(&mut self, speaker: bool) {
        if speaker {
            self.near_thresh_db = -35.0;
            self.duck_factor = 10f64.powf(-26.0 / 20.0);
        } else {
            self.near_thresh_db = -47.0;
            self.duck_factor = 10f64.powf(-18.0 / 20.0);
        }
    }

    pub fn process(&mut self, pcm: &[i16], far_speaking: bool) -> Vec<i16> {
        if pcm.is_empty() {
            return Vec::new();
        }
        let (mut u, mut v) = self.z.unwrap_or((-self.b * pcm[0] as f64, self.b * pcm[0] as f64));
        let mut flat = vec![0.0f64; pcm.len()];
        let mut raw_energy = 0.0f64;
        for (i, &s) in pcm.iter().enumerate() {
            let h = self.b * s as f64;
            let y = h + u;
            u = v - 2.0 * h - self.a1 * y;
            v = h - self.a2 * y;
            flat[i] = y;
            raw_energy += y * y;
        }
        self.z = Some((u, v));

        let db = 10.0 * (raw_energy / pcm.len() as f64 / (32768.0 * 32768.0) + 1e-12).log10();
        let echo = self.auto && db < self.near_thresh_db && far_speaking;
        if echo {
            self.ducked += 1;
        }
        let mut g = self.gain;
        let mut step = 0.0;
        if self.auto && db > Self::QUIET_FLOOR_DB && !echo {
            let want = (Self::AUTO_TARGET_DB - db).clamp(Self::MIN_GAIN_DB, Self::MAX_GAIN_DB);
            let cur_db = 20.0 * g.log10();
            let next_db = want.min(cur_db + 0.2); // fast attack, +10 dB/s release
            self.gain = 10f64.powf(next_db / 20.0);
            g = g.min(self.gain * 1.4);
            step = (self.gain - g) / pcm.len() as f64;
        }
        let c_start = self.duck;
        let target = if echo { self.duck_factor } else { 1.0 };
        let next_duck = if target < c_start {
            target.max(c_start - 1.0)
        } else {
            target.min(c_start + 0.2)
        };
        let fade = (next_duck - c_start) / pcm.len() as f64;
        self.duck = next_duck;

        let mut c = c_start;
        let mut out = Vec::with_capacity(pcm.len());
        for y in flat {
            g += step;
            c += fade;
            let scaled = (y * g * c) as i32;
            let clamped = if scaled > 32767 {
                self.clipped += 1;
                32767
            } else if scaled < -32768 {
                self.clipped += 1;
                -32768
            } else {
                scaled as i16
            };
            out.push(clamped);
        }
        out
    }

    pub fn current_gain(&self) -> f64 {
        self.gain
    }
}

/// Tracks allowed AMR modes and follows far-end CMR requests smoothly (one step every 2 frames).
pub struct ModeTracker {
    modes: Vec<u8>,
    pub mode: u8,
    goal: u8,
    count: u64,
}

impl ModeTracker {
    pub fn new(codec: Codec, allowed: &[u8]) -> Self {
        let top = match codec {
            Codec::AmrNb => 7u8,
            Codec::AmrWb => 2u8,
        };
        let mut modes: Vec<u8> = if allowed.is_empty() {
            (0..=top).collect()
        } else {
            let mut v: Vec<u8> = allowed.iter().copied().filter(|&m| m <= top).collect();
            if v.is_empty() {
                v.push(*allowed.iter().min().unwrap());
            }
            v.sort_unstable();
            v.dedup();
            v
        };
        if modes.is_empty() {
            modes.push(0);
        }
        let init = *modes.last().unwrap();
        Self { modes, mode: init, goal: init, count: 0 }
    }

    pub fn wish(&mut self, cmr: u8) {
        if cmr == 15 {
            self.goal = *self.modes.last().unwrap();
        } else {
            self.goal = self
                .modes
                .iter()
                .copied()
                .filter(|&m| m <= cmr)
                .last()
                .unwrap_or(self.modes[0]);
        }
    }

    pub fn next_mode(&mut self) -> u8 {
        if self.count % 2 == 0 && self.mode != self.goal {
            if let Some(pos) = self.modes.iter().position(|&m| m == self.mode) {
                if self.goal > self.mode && pos + 1 < self.modes.len() {
                    self.mode = self.modes[pos + 1];
                } else if self.goal < self.mode && pos > 0 {
                    self.mode = self.modes[pos - 1];
                }
            }
        }
        self.count += 1;
        self.mode
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc4867_pack_unpack_roundtrip_nb_and_wb() {
        for codec in [Codec::AmrNb, Codec::AmrWb] {
            let ft = match codec {
                Codec::AmrNb => 7u8,
                Codec::AmrWb => 2u8,
            };
            let bits = speech_bits(codec, ft);
            let nbytes = bits.div_ceil(8);
            let mut frame = vec![(ft << 3) | 0x04];
            for i in 0..nbytes {
                frame.push(((i * 37 + 13) & 0xFF) as u8);
            }
            // Clear unused trailing bits in the last speech byte
            let rem = bits % 8;
            if rem != 0 {
                let mask = !((1u8 << (8 - rem)) - 1);
                *frame.last_mut().unwrap() &= mask;
            }
            for aligned in [false, true] {
                let wire = pack_amr(&frame, codec, aligned).unwrap();
                let back = unpack_amr(&wire, codec, aligned).unwrap();
                assert_eq!(back, vec![frame.clone()], "{codec:?} aligned={aligned}");
            }
            assert!(unpack_amr(&[0xF0, 0x00], codec, false).is_none());
        }
    }

    #[test]
    fn jitter_buffer_counts_loss_and_drops_duplicates() {
        let mut jb = JitterBuf::new(4);
        assert!(jb.push(65535, vec![vec![1]]));
        assert!(!jb.push(65535, vec![vec![1]])); // duplicate
        assert!(jb.push(1, vec![vec![2]])); // wrapped, seq 0 lost
        assert_eq!(jb.lost, 1);
        assert_eq!(jb.pop(), Some(vec![1]));
        assert_eq!(jb.pop(), Some(vec![2]));
    }

    #[test]
    fn mic_meter_removes_rumble_and_ducks_echo() {
        // 10 Hz rumble removed, 1000 Hz voice kept
        let sine = |hz: f64, frames: usize| -> Vec<i16> {
            (0..frames * 320)
                .map(|i| (8000.0 * (2.0 * std::f64::consts::PI * hz * i as f64 / 16000.0).sin()) as i16)
                .collect()
        };
        let mut m10 = MicMeter::new(16000, Some(0.0));
        let mut y10 = Vec::new();
        for ch in sine(10.0, 50).chunks(320) {
            y10.extend(m10.process(ch, false));
        }
        let peak10 = y10[8000..].iter().map(|&x| x.unsigned_abs()).max().unwrap();
        assert!(peak10 < 100, "10 Hz rumble peak too high: {peak10}");

        let mut m1k = MicMeter::new(16000, Some(0.0));
        let mut y1k = Vec::new();
        for ch in sine(1000.0, 50).chunks(320) {
            y1k.extend(m1k.process(ch, false));
        }
        let peak1k = y1k[8000..].iter().map(|&x| x.unsigned_abs()).max().unwrap();
        assert!(peak1k > 7500 && peak1k < 8200, "1000 Hz peak off: {peak1k}");

        // Echo ducking holds down quiet sound (-55 dBFS) while far end speaks
        let amp = 32768.0 * 10f64.powf(-55.0 / 20.0) * std::f64::consts::SQRT_2;
        let block: Vec<i16> = (0..320)
            .map(|i| (amp * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 16000.0).sin()) as i16)
            .collect();
        let mut m = MicMeter::new(16000, None);
        for _ in 0..100 {
            m.process(&block, false);
        }
        let gain_before = m.current_gain();
        let mut last_out = Vec::new();
        for _ in 0..20 {
            last_out = m.process(&block, true);
        }
        let rms_ducked = (last_out.iter().map(|&x| (x as f64) * (x as f64)).sum::<f64>() / 320.0).sqrt();
        assert!(m.ducked >= 15);
        assert_eq!(m.current_gain(), gain_before, "AGC must not pump during echo");
        assert!(rms_ducked < 1500.0, "echo not ducked enough: {rms_ducked}");
    }

    #[test]
    fn dtmf_payload_and_mode_tracker() {
        assert_eq!(dtmf_event_code('5'), Some(5));
        assert_eq!(dtmf_event_code('*'), Some(10));
        assert_eq!(dtmf_event_code('#'), Some(11));
        assert_eq!(build_dtmf_payload(11, true, 10, 1280), [11, 0x8A, 0x05, 0x00]);

        let mut mt = ModeTracker::new(Codec::AmrNb, &[0, 2, 4, 7]);
        assert_eq!(mt.mode, 7);
        mt.wish(5);
        assert_eq!(mt.next_mode(), 4);
    }
}
