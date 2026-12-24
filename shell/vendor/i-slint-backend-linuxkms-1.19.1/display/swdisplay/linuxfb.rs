// Copyright © SixtyFPS GmbH <info@slint.dev>
// SPDX-License-Identifier: GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0

// cSpell:ignore mmap fbnum vinfo screeninfo errno fbioget vscreeninfo xres yres mmio finfo fscreeninfo xoffset yoffset bitfield nonstd pixclock vmode smem xpanstep ypanstep ywrapstep

use std::cell::{Cell, RefCell};
use std::os::fd::AsRawFd;
use std::sync::Arc;

use i_slint_core::platform::PlatformError;

pub struct LinuxFBDisplay {
    fb: RefCell<memmap2::MmapMut>,
    back_buffer: RefCell<Box<[u8]>>,
    width: u32,
    height: u32,
    line_length: u32,
    bpp: u32,
    presenter: Arc<crate::display::noop_presenter::NoopPresenter>,
    first_frame: Cell<bool>,
    format: drm::buffer::DrmFourcc,
    /// Cheip OS: the rectangles the renderer redrew this frame (x, y, w, h),
    /// None for the whole screen. The framebuffer of old phones and tablets
    /// is uncached memory (Galaxy Tab 3: ~100 MB/s, 40 ms for 1280x800x4),
    /// so only what changed is copied
    damage: RefCell<Option<Vec<(i32, i32, i32, i32)>>>,
}

impl LinuxFBDisplay {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(
        device_opener: &crate::DeviceOpener,
        renderer_formats: &[drm::buffer::DrmFourcc],
    ) -> Result<Arc<dyn super::SoftwareBufferDisplay>, PlatformError> {
        let mut fb_errors: Vec<String> = Vec::new();

        for fbnum in 0..10 {
            match Self::new_with_path(
                device_opener,
                std::path::Path::new(&format!("/dev/fb{fbnum}")),
                renderer_formats,
            ) {
                Ok(dsp) => return Ok(dsp),
                Err(e) => fb_errors.push(format!("Error using /dev/fb{fbnum}: {}", e)),
            }
        }

        Err(PlatformError::Other(format!(
            "Could not open any legacy framebuffers.\n{}",
            fb_errors.join("\n")
        )))
    }

    #[allow(clippy::arc_with_non_send_sync)]
    fn new_with_path(
        device_opener: &crate::DeviceOpener,
        path: &std::path::Path,
        renderer_formats: &[drm::buffer::DrmFourcc],
    ) -> Result<Arc<dyn super::SoftwareBufferDisplay>, PlatformError> {
        let fd = device_opener.open(path)?;

        let vinfo = unsafe {
            let mut vinfo: fb_var_screeninfo = std::mem::zeroed();
            fbioget_vscreeninfo(fd.as_raw_fd(), &mut vinfo as *mut _)
                .map_err(|errno| format!("Error reading framebuffer variable info: {errno}"))?;
            vinfo
        };

        let finfo = unsafe {
            let mut finfo: fb_fix_screeninfo = std::mem::zeroed();
            fbioget_fscreeninfo(fd.as_raw_fd(), &mut finfo as *mut _)
                .map_err(|errno| format!("Error reading framebuffer fixed info: {errno}"))?;
            finfo
        };

        let mut available_formats = Vec::new();

        if vinfo.bits_per_pixel == 32 {
            match (vinfo.red.offset, vinfo.green.offset, vinfo.blue.offset, vinfo.transp.offset) {
                // XRGB8888 / ARGB8888 - Red(16), Green(8), Blue(0)
                (16, 8, 0, _) => {
                    if vinfo.transp.length > 0 && vinfo.transp.offset == 24 {
                        available_formats.push(drm::buffer::DrmFourcc::Argb8888);
                    } else {
                        available_formats.push(drm::buffer::DrmFourcc::Xrgb8888);
                    }
                }
                // BGRX8888 / BGRA8888 - Blue(16), Green(8), Red(0)
                (0, 8, 16, _) => {
                    if vinfo.transp.length > 0 && vinfo.transp.offset == 24 {
                        available_formats.push(drm::buffer::DrmFourcc::Bgra8888);
                    } else {
                        available_formats.push(drm::buffer::DrmFourcc::Bgrx8888);
                    }
                }
                // RGBA8888 - Red(24), Green(16), Blue(8), Alpha(0)
                (24, 16, 8, 0) if vinfo.transp.length > 0 => {
                    available_formats.push(drm::buffer::DrmFourcc::Rgba8888);
                }
                _ => {}
            }
        } else if vinfo.bits_per_pixel == 16 {
            match (
                vinfo.red.offset,
                vinfo.red.length,
                vinfo.green.offset,
                vinfo.green.length,
                vinfo.blue.offset,
                vinfo.blue.length,
            ) {
                // RGB565: R(11-15)5, G(5-10)6, B(0-4)5
                (11, 5, 5, 6, 0, 5) => {
                    available_formats.push(drm::buffer::DrmFourcc::Rgb565);
                }
                // BGR565: B(11-15)5, G(5-10)6, R(0-4)5
                (0, 5, 5, 6, 11, 5) => {
                    available_formats.push(drm::buffer::DrmFourcc::Bgr565);
                }
                _ => {}
            }
        }

        if available_formats.is_empty() {
            return Err(format!(
                "Unsupported framebuffer format: {}-bpp with RGB layout r:{}/{} g:{}/{} b:{}/{}",
                vinfo.bits_per_pixel,
                vinfo.red.offset,
                vinfo.red.length,
                vinfo.green.offset,
                vinfo.green.length,
                vinfo.blue.offset,
                vinfo.blue.length
            )
            .into());
        }

        let format = super::negotiate_format(renderer_formats, &available_formats)
            .ok_or_else(|| PlatformError::Other(
                format!("No compatible format found for LinuxFB. Renderer supports: {:?}, FB supports: {:?}",
                        renderer_formats, available_formats)))?;

        let bpp = vinfo.bits_per_pixel / 8;

        let width = vinfo.xres;
        let height = vinfo.yres;
        let line_length = finfo.line_length;

        let min_line_length = width * bpp;
        if line_length < min_line_length {
            return Err(format!(
                "Error using linux framebuffer: line length ({}) is less than minimum required ({})",
                line_length, min_line_length
            ).into());
        }

        let fb_size_bytes = line_length as usize * height as usize;

        let back_buffer_size_bytes = width as usize * height as usize * bpp as usize;

        let fb = unsafe {
            memmap2::MmapOptions::new()
                .len(fb_size_bytes)
                .map_mut(&fd)
                .map_err(|err| format!("Error mapping framebuffer: {err}"))?
        };

        let back_buffer = RefCell::new(vec![0u8; back_buffer_size_bytes].into_boxed_slice());

        #[cfg(not(feature = "libseat"))]
        crate::calloop_backend::console::request_graphics_mode();

        Ok(Arc::new(Self {
            fb: RefCell::new(fb),
            back_buffer,
            width,
            height,
            line_length,
            bpp,
            presenter: crate::display::noop_presenter::NoopPresenter::new(),
            first_frame: Cell::new(true),
            format,
            damage: RefCell::new(None),
        }))
    }

    fn copy_to_framebuffer(&self) {
        let back_buffer = self.back_buffer.borrow();
        let mut fb = self.fb.borrow_mut();

        let pixel_row_size = self.width as usize * self.bpp as usize;
        let line_length = self.line_length as usize;

        // Cheip OS: only the redrawn rectangles
        if let Some(rects) = self.damage.borrow_mut().take() {
            let (sw, sh) = (self.width as i32, self.height as i32);
            let bpp = self.bpp as usize;
            let fb = fb.as_mut();
            for (x, y, w, h) in rects {
                let (x0, y0) = (x.clamp(0, sw), y.clamp(0, sh));
                let (x1, y1) = ((x + w).clamp(0, sw), (y + h).clamp(0, sh));
                if x1 <= x0 || y1 <= y0 {
                    continue;
                }
                let (bx0, bx1) = (x0 as usize * bpp, x1 as usize * bpp);
                for row in y0 as usize..y1 as usize {
                    let b = row * pixel_row_size;
                    let f = row * line_length;
                    to_fb(&mut fb[f + bx0..f + bx1], &back_buffer[b + bx0..b + bx1]);
                }
            }
            return;
        }

        if line_length == pixel_row_size {
            to_fb(fb.as_mut(), &back_buffer);
        } else {
            for y in 0..self.height as usize {
                let back_buffer_offset = y * pixel_row_size;
                let fb_offset = y * line_length;

                let back_row =
                    &back_buffer[back_buffer_offset..back_buffer_offset + pixel_row_size];
                let fb_row = &mut fb.as_mut()[fb_offset..fb_offset + pixel_row_size];

                to_fb(fb_row, back_row);
            }
        }
    }
}

impl super::SoftwareBufferDisplay for LinuxFBDisplay {
    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn set_damage(&self, rects: &[(i32, i32, i32, i32)]) {
        // the first frame fills the whole screen
        if !self.first_frame.get() {
            *self.damage.borrow_mut() = Some(rects.to_vec());
        }
    }

    fn map_back_buffer(
        &self,
        callback: &mut dyn FnMut(
            &'_ mut [u8],
            u8,
            drm::buffer::DrmFourcc,
        ) -> Result<(), PlatformError>,
    ) -> Result<(), PlatformError> {
        let age = if self.first_frame.get() { 0 } else { 1 };
        self.first_frame.set(false);

        let t0 = std::time::Instant::now();
        callback(self.back_buffer.borrow_mut().as_mut(), age, self.format)?;
        let t1 = std::time::Instant::now();
        self.copy_to_framebuffer();
        frame_stats::note(t1 - t0, t1.elapsed());

        Ok(())
    }

    fn is_write_combined_memory(&self) -> bool {
        // `map_back_buffer` hands out a regular heap buffer; only
        // `copy_to_framebuffer` touches the mmap'ed frame buffer.
        false
    }

    fn as_presenter(self: Arc<Self>) -> Arc<dyn crate::display::Presenter> {
        self.presenter.clone()
    }
}

const FBIOGET_VSCREENINFO: u32 = 0x4600;

#[repr(C)]
#[derive(Debug, PartialEq)]
#[allow(non_camel_case_types)]
pub struct fb_bitfield {
    offset: u32,
    length: u32,
    msb_right: u32,
}

#[repr(C)]
#[derive(Debug)]
#[allow(non_camel_case_types)]
pub struct fb_var_screeninfo {
    xres: u32,
    yres: u32,
    xres_virtual: u32,
    yres_virtual: u32,
    xoffset: u32,
    yoffset: u32,
    bits_per_pixel: u32,
    grayscale: u32,
    red: fb_bitfield,
    green: fb_bitfield,
    blue: fb_bitfield,
    transp: fb_bitfield,

    nonstd: u32,

    activate: u32,

    height: u32,
    width: u32,

    accel_flags: u32,

    pixclock: u32,
    left_margin: u32,
    right_margin: u32,
    upper_margin: u32,
    lower_margin: u32,
    hsync_len: u32,
    vsync_len: u32,
    sync: u32,
    vmode: u32,
    rotate: u32,
    colorspace: u32,
    reserved: [u32; 4],
}

nix::ioctl_read_bad!(fbioget_vscreeninfo, FBIOGET_VSCREENINFO, fb_var_screeninfo);

const FBIOGET_FSCREENINFO: u32 = 0x4602;

#[repr(C)]
#[derive(Debug)]
#[allow(non_camel_case_types)]
pub struct fb_fix_screeninfo {
    id: [u8; 16],
    smem_start: std::ffi::c_ulong,

    smem_len: u32,
    r#type: u32,
    type_aux: u32,
    visual: u32,
    xpanstep: u16,
    ypanstep: u16,
    ywrapstep: u16,
    line_length: u32,
    mmio_start: std::ffi::c_ulong,

    mmio_len: u32,
    accel: u32,

    capabilities: u16,
    reserved: [u16; 2],
}

nix::ioctl_read_bad!(fbioget_fscreeninfo, FBIOGET_FSCREENINFO, fb_fix_screeninfo);


/// Cheip OS: CHEIP_FRAME_STATS=1 logs, every 2 s with frames, the render and
/// copy times (ms: mean, p50, p90, max) and the frame count, to stderr
mod frame_stats {
    use std::cell::RefCell;
    use std::time::{Duration, Instant};

    struct Stats {
        since: Instant,
        render: Vec<f32>,
        copy: Vec<f32>,
    }

    thread_local! {
        static S: RefCell<Option<Stats>> = const { RefCell::new(None) };
    }

    fn on() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::var_os("CHEIP_FRAME_STATS").is_some())
    }

    fn summary(v: &mut [f32]) -> String {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let n = v.len();
        let mean = v.iter().sum::<f32>() / n as f32;
        format!("mean {:.1} p50 {:.1} p90 {:.1} max {:.1}", mean, v[n / 2], v[(n * 9 / 10).min(n - 1)], v[n - 1])
    }

    pub fn note(render: Duration, copy: Duration) {
        if !on() {
            return;
        }
        S.with(|s| {
            let mut s = s.borrow_mut();
            let st = s.get_or_insert_with(|| Stats { since: Instant::now(), render: Vec::new(), copy: Vec::new() });
            st.render.push(render.as_secs_f32() * 1000.0);
            st.copy.push(copy.as_secs_f32() * 1000.0);
            let el = st.since.elapsed();
            if el >= Duration::from_secs(2) {
                let n = st.render.len();
                eprintln!(
                    "frames: {n} in {:.1}s ({:.1}/s) | render {} | copy {}",
                    el.as_secs_f32(),
                    n as f32 / el.as_secs_f32(),
                    summary(&mut st.render),
                    summary(&mut st.copy)
                );
                *s = None;
            }
        });
    }
}

/// Cheip OS: copy into the framebuffer. The fbdev mapping of old devices is
/// uncached (the Galaxy Tab 3's psbfb: every store is its own bus write), so
/// the width of each store sets the speed: 16-byte SSE2 stores copy a
/// 1280x800 screen in 16 ms where memcpy's 4-byte ones take 40 ms
fn to_fb(dst: &mut [u8], src: &[u8]) {
    debug_assert_eq!(dst.len(), src.len());
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        #[cfg(target_arch = "x86")]
        use std::arch::x86::*;
        #[cfg(target_arch = "x86_64")]
        use std::arch::x86_64::*;
        if std::is_x86_feature_detected!("sse2") {
            let n = dst.len().min(src.len());
            // up to the first 16-byte boundary of the destination
            let head = (dst.as_ptr().align_offset(16)).min(n);
            dst[..head].copy_from_slice(&src[..head]);
            let body = (n - head) / 64 * 64;
            unsafe {
                let (d, s) = (dst.as_mut_ptr().add(head), src.as_ptr().add(head));
                let mut i = 0;
                while i < body {
                    let a = _mm_loadu_si128(s.add(i) as *const __m128i);
                    let b = _mm_loadu_si128(s.add(i + 16) as *const __m128i);
                    let c = _mm_loadu_si128(s.add(i + 32) as *const __m128i);
                    let e = _mm_loadu_si128(s.add(i + 48) as *const __m128i);
                    _mm_store_si128(d.add(i) as *mut __m128i, a);
                    _mm_store_si128(d.add(i + 16) as *mut __m128i, b);
                    _mm_store_si128(d.add(i + 32) as *mut __m128i, c);
                    _mm_store_si128(d.add(i + 48) as *mut __m128i, e);
                    i += 64;
                }
            }
            let done = head + body;
            dst[done..n].copy_from_slice(&src[done..n]);
            return;
        }
    }
    dst.copy_from_slice(src);
}
