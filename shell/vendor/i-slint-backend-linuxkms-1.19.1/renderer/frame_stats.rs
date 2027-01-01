// Cheip OS: the numbers of the frame rate overlay, for the renderers any
// phone can use (the MDP ones write their own)
// SPDX-License-Identifier: GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0

use std::time::Instant;

fn cpu_ms() -> f64 {
    let mut ts: nix::libc::timespec = unsafe { std::mem::zeroed() };
    unsafe { nix::libc::clock_gettime(nix::libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    ts.tv_sec as f64 * 1000. + ts.tv_nsec as f64 / 1_000_000.
}

/// A frame being drawn, counted when it goes out of scope
pub struct Frame {
    renderer: &'static str,
    start: Instant,
    cpu: f64,
}

impl Frame {
    pub fn start(renderer: &'static str) -> Self {
        Frame { renderer, start: Instant::now(), cpu: cpu_ms() }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        thread_local! {
            /// Frames, their CPU time, the time between their starts (ms), the last start
            static SUM: std::cell::Cell<(u32, f64, f64, Option<Instant>)> = const { std::cell::Cell::new((0, 0., 0., None)) };
        }
        let (mut n, mut cpu, mut interval, last) = SUM.get();
        let since = last.map_or(f64::MAX, |l| (self.start - l).as_secs_f64() * 1000.);
        // the first frame after a pause is left out: a pause is not frame time
        if since < 250. {
            (n, cpu, interval) = (n + 1, cpu + cpu_ms() - self.cpu, interval + since);
        }
        if n == 120 {
            let dir = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).filter(|d| d.is_dir()).unwrap_or_else(|| "/tmp".into());
            let line = format!("{} frames: cpu {:.1} ms, interval {:.1} ms\n", self.renderer, cpu / 120., interval / 120.);
            let _ = std::fs::write(dir.join("cheip-frames.txt"), line);
            (n, cpu, interval) = (0, 0., 0.);
        }
        SUM.set((n, cpu, interval, Some(self.start)));
    }
}
