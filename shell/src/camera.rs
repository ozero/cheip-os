//! Camera: libcamera through GStreamer (libcamerasrc). The phone's sensors
//! come from the device tree (each one says where it faces and how it is
//! turned on the board), the picture is turned upright here before it goes
//! to the interface, to the photo or to the video file.
//!
//! Preview: 1280x960 frames (less from a smaller sensor), turned, to an
//! appsink in RGBA.
//! Photo: the preview stops, the camera runs once more at the sensor's full
//! size for a few frames (the exposure settles), the last one is saved as
//! JPEG in ~/Pictures.
//! Video: the same preview with a second branch to H.264 + AAC in MP4, in
//! ~/Videos.
//!
//! A camera with its own ISP that libcamera has no pipeline for (the
//! Galaxy S4's m10mo gives finished NV21 frames on a plain capture node) is
//! read with v4l2src instead: the device names that node in its shell.env
//! with CHEIP_CAMERA_DEV, for its rear camera (and CHEIP_CAMERA_ROTATE,
//! degrees clockwise, when its frames do not come the way the device tree
//! rotation says). CHEIP_CAMERA_TURN=90, 180 or 270 turns the pictures of
//! every camera that much more, clockwise.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// Current digital zoom percentage (100 = 1x, 200 = 2x, 400 = 4x)
static ZOOM_PCT: AtomicU32 = AtomicU32::new(100);

pub fn set_zoom(pct: u32) {
    ZOOM_PCT.store(pct.clamp(100, 400), Ordering::Relaxed);
}

pub fn zoom() -> u32 {
    ZOOM_PCT.load(Ordering::Relaxed)
}

/// Center-crop RGBA buffer by `zoom_pct` percent (>= 100) for crisp digital zoom
pub fn apply_zoom_rgba(w: u32, h: u32, rgba: Vec<u8>, zoom_pct: u32) -> (u32, u32, Vec<u8>) {
    apply_zoom_bpp(w, h, rgba, zoom_pct, 4)
}

/// The same for packed RGB8, the photos of the raw path
pub fn apply_zoom_rgb(w: u32, h: u32, rgb: Vec<u8>, zoom_pct: u32) -> (u32, u32, Vec<u8>) {
    apply_zoom_bpp(w, h, rgb, zoom_pct, 3)
}

/// A point on the zoomed picture (0..1), on the whole frame
pub fn unzoom(x: f32, y: f32, zoom_pct: u32) -> (f32, f32) {
    let z = 100.0 / zoom_pct.max(100) as f32;
    (0.5 + (x - 0.5) * z, 0.5 + (y - 0.5) * z)
}

fn apply_zoom_bpp(w: u32, h: u32, rgba: Vec<u8>, zoom_pct: u32, bpp: usize) -> (u32, u32, Vec<u8>) {
    if zoom_pct <= 100 || w < 8 || h < 8 {
        return (w, h, rgba);
    }
    let nw = ((w * 100 / zoom_pct) & !1).max(2);
    let nh = ((h * 100 / zoom_pct) & !1).max(2);
    if nw >= w || nh >= h {
        return (w, h, rgba);
    }
    let x0 = ((w - nw) / 2) as usize;
    let y0 = ((h - nh) / 2) as usize;
    let src_stride = w as usize * bpp;
    let dst_stride = nw as usize * bpp;
    let mut out = vec![0u8; dst_stride * nh as usize];
    for y in 0..nh as usize {
        let s = (y0 + y) * src_stride + x0 * bpp;
        let d = y * dst_stride;
        if let Some(slice) = rgba.get(s..s + dst_stride) {
            out[d..d + dst_stride].copy_from_slice(slice);
        }
    }
    (nw, nh, out)
}

#[derive(Clone, Debug, PartialEq)]
pub struct CamInfo {
    /// libcamera's camera id: the sensor's device tree path
    pub id: String,
    pub front: bool,
    /// Degrees clockwise the picture needs to stand upright on the phone
    pub rotation: u32,
    /// "imx363", "s5k3m3"... from the compatible
    pub model: String,
    /// Largest frame the sensor gives (0 when unknown)
    pub max: (u32, u32),
    /// A V4L2 capture node read directly, without libcamera (CHEIP_CAMERA_DEV)
    pub dev: Option<String>,
    /// The sensor subdevice when it exposes V4L2_CID_FOCUS_ABSOLUTE
    pub focus_dev: Option<PathBuf>,
}

impl CamInfo {
    /// Rear lenses by what they are, as a zoom label
    pub fn lens_label(&self) -> &'static str {
        match self.model.as_str() {
            "s5k3m3" => "0.5×",
            _ => "1×",
        }
    }
    /// Megapixels of a photo
    pub fn mp(&self) -> u32 {
        ((self.max.0 as u64 * self.max.1 as u64 + 500_000) / 1_000_000) as u32
    }
}

/// Sensors from the V4L2 subdevices that carry a device tree "orientation"
/// (the camera sensors; the camss blocks have none). Rear first, the main
/// lens before the others.
pub fn list() -> Vec<CamInfo> {
    let mut out = Vec::new();
    let Ok(dir) = std::fs::read_dir("/sys/class/video4linux") else { return out };
    for e in dir.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.starts_with("v4l-subdev") {
            continue;
        }
        let Ok(node) = std::fs::canonicalize(e.path().join("device/of_node")) else { continue };
        let Some(orient) = read_u32(&node.join("orientation")) else { continue };
        let node_s = node.to_string_lossy().to_string();
        let Some(i) = node_s.find("/devicetree/base/") else { continue };
        let id = format!("/base/{}", &node_s[i + "/devicetree/base/".len()..]);
        // a sensor can have more than one subdevice (ccs: pixel array,
        // binner, scaler), all on the same node
        if out.iter().any(|c: &CamInfo| c.id == id) {
            continue;
        }
        let model = std::fs::read(node.join("compatible"))
            .ok()
            .and_then(|c| c.split(|b| *b == 0).next().map(|s| String::from_utf8_lossy(s).to_string()))
            .map(|c| c.rsplit(',').next().unwrap_or("").to_string())
            .unwrap_or_default();
        let subdev = Path::new("/dev").join(&name);
        let max = if crate::camera_raw::is_raw(&model) {
            crate::camera_raw::PHOTO_SIZE
        } else {
            max_size(&subdev).unwrap_or((0, 0))
        };
        let focus_dev = has_focus(&subdev).then_some(subdev);
        out.push(CamInfo { id, front: orient == 0, rotation: read_u32(&node.join("rotation")).unwrap_or(0) % 360, model, max, dev: None, focus_dev });
    }
    // Where the pictures of every camera come out turned (#265: the device
    // tree's degrees are counter-clockwise, and some ports already make up for
    // it in their own), the device's shell.env adds the degrees missing
    if let Some(t) = std::env::var("CHEIP_CAMERA_TURN").ok().and_then(|v| v.trim().parse::<u32>().ok()) {
        for c in &mut out {
            c.rotation = turned(c.rotation, t);
        }
    }
    let rank = |c: &CamInfo| (c.front, c.lens_label() != "1×", c.id.clone());
    out.sort_by_key(rank);
    if let Some(dev) = std::env::var("CHEIP_CAMERA_DEV").ok().filter(|d| !d.is_empty() && Path::new(d).exists()) {
        if let Some(c) = out.iter_mut().find(|c| !c.front) {
            c.dev = Some(dev);
            // the module's ISP may already turn the frames: then the device
            // tree rotation (calibrated for libcamera) is off, and the device
            // gives the right one, degrees clockwise
            if let Some(r) = std::env::var("CHEIP_CAMERA_ROTATE").ok().and_then(|v| v.trim().parse::<u32>().ok()) {
                c.rotation = r % 360 / 90 * 90;
            }
        }
    }
    out
}

/// Whether the V4L2 subdevice has an absolute focus control
#[cfg(feature = "native")]
fn has_focus(dev: &Path) -> bool {
    use std::os::fd::AsRawFd;
    #[repr(C)]
    struct QueryCtrl {
        id: u32,
        type_: u32,
        name: [u8; 32],
        minimum: i32,
        maximum: i32,
        step: i32,
        default_value: i32,
        flags: u32,
        reserved: [u32; 2],
    }
    // _IOWR('V', 36, struct v4l2_queryctrl)
    const QUERYCTRL: u64 = 0xc0445624;
    const FOCUS_ABSOLUTE: u32 = 0x009a090a;
    let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).open(dev) else { return false };
    let mut q = QueryCtrl { id: FOCUS_ABSOLUTE, type_: 0, name: [0; 32], minimum: 0, maximum: 0, step: 0, default_value: 0, flags: 0, reserved: [0; 2] };
    // SAFETY: the structure matches the kernel's struct v4l2_queryctrl
    unsafe { libc::ioctl(f.as_raw_fd(), QUERYCTRL as _, &mut q) == 0 }
}

#[cfg(not(feature = "native"))]
fn has_focus(_dev: &Path) -> bool {
    false
}

/// Move the lens to an absolute focus position (sensor driver units)
#[cfg(feature = "native")]
pub fn set_focus(cam: &CamInfo, position: i32) -> bool {
    use std::os::fd::AsRawFd;
    let Some(dev) = &cam.focus_dev else { return false };
    let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).open(dev) else { return false };
    #[repr(C)]
    struct Control {
        id: u32,
        value: i32,
    }
    // _IOWR('V', 28, struct v4l2_control)
    const S_CTRL: u64 = 0xc008561c;
    const FOCUS_ABSOLUTE: u32 = 0x009a090a;
    let mut ctrl = Control { id: FOCUS_ABSOLUTE, value: position };
    // SAFETY: the structure matches the kernel's struct v4l2_control
    unsafe { libc::ioctl(f.as_raw_fd(), S_CTRL as _, &mut ctrl) == 0 }
}

#[cfg(not(feature = "native"))]
pub fn set_focus(_cam: &CamInfo, _position: i32) -> bool {
    false
}

/// Contrast score of a preview frame for contrast-detect autofocus: 8x8
/// block-averaged luminance gradients over the central area, normalised by
/// mean luminance so AGC gain changes do not bias the scan.  The large
/// blocks average out the high sensor noise at max gain, where 2x2 blocks
/// were dominated by noise instead of focus.
pub fn focus_score(w: u32, h: u32, rgba: &[u8]) -> u32 {
    let (w, h) = (w as usize, h as usize);
    const B: usize = 8;
    if w < 32 || h < 32 || rgba.len() < w * h * 4 {
        return 0;
    }
    let x0 = w / 5;
    let x1 = (w * 4 / 5).max(x0 + B);
    let y0 = h / 5;
    let y1 = (h * 4 / 5).max(y0 + B);
    let mut sum_diff = 0u64;
    let mut sum_luma = 0u64;
    let mut prev_row: Vec<u32> = Vec::new();
    let mut y = y0;
    while y + B <= y1 {
        let mut row: Vec<u32> = Vec::new();
        let mut prev_x: Option<u32> = None;
        let mut x = x0;
        while x + B <= x1 {
            let mut s = 0u32;
            for dy in 0..B {
                let base = ((y + dy) * w + x) * 4;
                for dx in 0..B {
                    let i = base + dx * 4;
                    s += (rgba[i] as u32 + 2 * rgba[i + 1] as u32 + rgba[i + 2] as u32) >> 2;
                }
            }
            let l = s / (B * B) as u32;
            sum_luma += l as u64;
            if let Some(p) = prev_x {
                sum_diff += l.abs_diff(p) as u64;
            }
            if let Some(&up) = prev_row.get(row.len()) {
                sum_diff += l.abs_diff(up) as u64;
            }
            row.push(l);
            prev_x = Some(l);
            x += B;
        }
        prev_row = row;
        y += B;
    }
    if sum_luma == 0 {
        return 0;
    }
    (sum_diff.saturating_mul(10_000) / sum_luma) as u32
}

/// Degrees clockwise, plus a quarter, half or three quarter turn
fn turned(rotation: u32, by: u32) -> u32 {
    (rotation + by % 360 / 90 * 90) % 360
}

/// A big-endian u32 device tree property
fn read_u32(p: &Path) -> Option<u32> {
    let b = std::fs::read(p).ok()?;
    Some(u32::from_be_bytes(b.get(..4)?.try_into().ok()?))
}

/// The largest frame size the sensor lists on its pad 0
#[cfg(feature = "native")]
fn max_size(dev: &Path) -> Option<(u32, u32)> {
    use std::os::fd::AsRawFd;
    #[repr(C)]
    #[derive(Default)]
    struct CodeEnum {
        index: u32,
        pad: u32,
        code: u32,
        which: u32,
        flags: u32,
        stream: u32,
        reserved: [u32; 6],
    }
    #[repr(C)]
    #[derive(Default)]
    struct SizeEnum {
        index: u32,
        pad: u32,
        code: u32,
        min_width: u32,
        max_width: u32,
        min_height: u32,
        max_height: u32,
        which: u32,
        stream: u32,
        reserved: [u32; 7],
    }
    // _IOWR('V', 2, struct v4l2_subdev_mbus_code_enum), _IOWR('V', 74, struct v4l2_subdev_frame_size_enum)
    const ENUM_CODE: u32 = (3 << 30) | ((std::mem::size_of::<CodeEnum>() as u32) << 16) | (0x56 << 8) | 2;
    const ENUM_SIZE: u32 = (3 << 30) | ((std::mem::size_of::<SizeEnum>() as u32) << 16) | (0x56 << 8) | 74;
    const WHICH_ACTIVE: u32 = 1;
    let f = std::fs::File::open(dev).ok()?;
    let mut best = (0u32, 0u32);
    for ci in 0..16 {
        let mut c = CodeEnum { index: ci, which: WHICH_ACTIVE, ..Default::default() };
        // SAFETY: the struct matches the kernel's layout for this ioctl
        if unsafe { libc::ioctl(f.as_raw_fd(), ENUM_CODE as _, &mut c) } != 0 {
            break;
        }
        for si in 0..16 {
            let mut s = SizeEnum { index: si, code: c.code, which: WHICH_ACTIVE, ..Default::default() };
            // SAFETY: as above
            if unsafe { libc::ioctl(f.as_raw_fd(), ENUM_SIZE as _, &mut s) } != 0 {
                break;
            }
            if s.max_width as u64 * s.max_height as u64 > best.0 as u64 * best.1 as u64 {
                best = (s.max_width, s.max_height);
            }
        }
    }
    (best.0 > 0).then_some(best)
}

#[cfg(not(feature = "native"))]
fn max_size(_dev: &Path) -> Option<(u32, u32)> {
    None
}

/// The preview's size: 1280x960, or what a smaller sensor gives (the software
/// ISP leaves a few columns out at the edge, and scales nothing up)
#[cfg(any(feature = "native", test))]
fn preview_size((w, h): (u32, u32)) -> (u32, u32) {
    if w == 0 {
        return (1280, 960);
    }
    (((w - 8) & !3).min(1280), (h & !1).min(960))
}

/// videoflip method for `deg` clockwise, then a left-right mirror
pub fn flip_method(deg: u32, mirror: bool) -> &'static str {
    match (deg % 360, mirror) {
        (0, false) => "none",
        (90, false) => "clockwise",
        (180, false) => "rotate-180",
        (270, false) => "counterclockwise",
        (0, true) => "horizontal-flip",
        (90, true) => "upper-left-diagonal",
        (180, true) => "vertical-flip",
        _ => "upper-right-diagonal",
    }
}

/// Turn an RGBA frame `deg` clockwise, then mirror it left-right if asked.
/// In small squares: a quarter turn that walks whole lines misses the cache
/// at every pixel, and on a slow CPU that alone held the preview at 4 fps.
pub fn turn(w: u32, h: u32, rgba: Vec<u8>, deg: u32, mirror: bool) -> (u32, u32, Vec<u8>) {
    let deg = deg % 360;
    let (sw, sh) = (w as usize, h as usize);
    if (deg == 0 && !mirror) || sw == 0 || sh == 0 || rgba.len() != sw * sh * 4 {
        return (w, h, rgba);
    }
    let (dw, dh) = if deg == 90 || deg == 270 { (sh, sw) } else { (sw, sh) };
    // the source pixel of the top left corner, and the steps from there to
    // the next one on the right and to the one below
    let (iw, ih) = (sw as isize, sh as isize);
    let (mut first, mut right, down) = match deg {
        90 => ((ih - 1) * iw, -iw, 1),
        180 => (ih * iw - 1, -1, -iw),
        270 => (iw - 1, iw, -1),
        _ => (0, 1, iw),
    };
    if mirror {
        first += right * (dw as isize - 1);
        right = -right;
    }
    let mut out = vec![0u8; rgba.len()];
    const B: usize = 16;
    for by in (0..dh).step_by(B) {
        for bx in (0..dw).step_by(B) {
            let ex = (bx + B).min(dw);
            for y in by..(by + B).min(dh) {
                let mut from = first + right * bx as isize + down * y as isize;
                for px in out[(y * dw + bx) * 4..(y * dw + ex) * 4].chunks_exact_mut(4) {
                    let i = from as usize * 4;
                    px.copy_from_slice(&rgba[i..i + 4]);
                    from += right;
                }
            }
        }
    }
    (dw as u32, dh as u32, out)
}

/// ~/Pictures/IMG_20261207_153012.jpg (a _2, _3... when taken in the same second)
pub fn new_path(dir: &str, prefix: &str, ext: &str) -> PathBuf {
    let d = crate::files::home().join(dir);
    let _ = std::fs::create_dir_all(&d);
    let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S").to_string();
    let mut p = d.join(format!("{prefix}_{stamp}.{ext}"));
    let mut n = 2;
    while p.exists() {
        p = d.join(format!("{prefix}_{stamp}_{n}.{ext}"));
        n += 1;
    }
    p
}

/// The newest photo or video the camera saved, for the thumbnail
pub fn latest() -> Option<PathBuf> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for (dir, pre) in [("Pictures", "IMG_"), ("Videos", "VID_")] {
        let Ok(rd) = std::fs::read_dir(crate::files::home().join(dir)) else { continue };
        for e in rd.flatten() {
            if !e.file_name().to_string_lossy().starts_with(pre) {
                continue;
            }
            let Ok(t) = e.metadata().and_then(|m| m.modified()) else { continue };
            if best.as_ref().is_none_or(|(bt, _)| t > *bt) {
                best = Some((t, e.path()));
            }
        }
    }
    best.map(|(_, p)| p)
}

/// The torch/flash LED (white:flash on the G8X), with its top brightness
pub fn torch_led() -> Option<(PathBuf, u32)> {
    let rd = std::fs::read_dir("/sys/class/leds").ok()?;
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().to_lowercase();
        if n.contains("flash") || n.contains("torch") {
            let max = std::fs::read_to_string(e.path().join("max_brightness")).ok()?.trim().parse().ok()?;
            return Some((e.path(), max));
        }
    }
    None
}

pub fn set_torch(on: bool) {
    if let Some((p, max)) = torch_led() {
        let _ = std::fs::write(p.join("brightness"), if on { max.to_string() } else { "0".into() });
    }
}

/// The middle of a frame at 16:9 (the sensor gives 4:3): the long side
/// stays, the short one is cut
pub fn crop_16_9(w: u32, h: u32, rgba: Vec<u8>) -> (u32, u32, Vec<u8>) {
    crop_16_9_bpp(w, h, rgba, 4)
}

/// Center 16:9 crop for packed RGB8 frames without intermediate RGBA cloning
pub fn crop_16_9_rgb(w: u32, h: u32, rgb: Vec<u8>) -> (u32, u32, Vec<u8>) {
    crop_16_9_bpp(w, h, rgb, 3)
}

fn crop_16_9_bpp(w: u32, h: u32, buf: Vec<u8>, bpp: usize) -> (u32, u32, Vec<u8>) {
    let (nw, nh) = if w >= h { (w, (w * 9 / 16).min(h)) } else { ((h * 9 / 16).min(w), h) };
    if nw == w && nh == h {
        return (w, h, buf);
    }
    let (w_u, h_u, nw_u, nh_u) = (w as usize, h as usize, nw as usize, nh as usize);
    if buf.len() < w_u * h_u * bpp {
        return (w, h, buf);
    }
    let x0 = (w_u - nw_u) / 2;
    let y0 = (h_u - nh_u) / 2;
    let mut out = vec![0u8; nw_u * nh_u * bpp];
    let row_bytes = nw_u * bpp;
    for y in 0..nh_u {
        let src_off = ((y0 + y) * w_u + x0) * bpp;
        let dst_off = y * row_bytes;
        out[dst_off..dst_off + row_bytes].copy_from_slice(&buf[src_off..src_off + row_bytes]);
    }
    (nw, nh, out)
}

/// Read device Make & Model from `/sys/firmware/devicetree/base/model`
fn device_make_model() -> (String, String) {
    let raw = std::fs::read("/sys/firmware/devicetree/base/model").ok().unwrap_or_default();
    let model = String::from_utf8_lossy(&raw).trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string();
    if model.is_empty() {
        return ("Cheip OS".into(), "Cheip OS Camera".into());
    }
    let make = model.split_whitespace().next().unwrap_or("Cheip OS").to_string();
    (make, model)
}

/// Build a standards-compliant EXIF APP1 JPEG segment (big-endian TIFF) with
/// `Orientation = 1` (pixels are already physically upright), `Make`, `Model`,
/// `Software`, `DateTime*`, `ColorSpace = sRGB`, and `PixelX/YDimension`.
pub fn build_exif_app1(width: u32, height: u32, make: &str, model: &str, datetime: &str) -> Vec<u8> {
    fn ascii_nul(s: &str) -> Vec<u8> {
        let mut b: Vec<u8> = s.bytes().filter(|&c| c != 0).collect();
        b.push(0);
        b
    }
    fn put_entry(out: &mut Vec<u8>, tag: u16, typ: u16, count: u32, val_or_off: u32) {
        out.extend_from_slice(&tag.to_be_bytes());
        out.extend_from_slice(&typ.to_be_bytes());
        out.extend_from_slice(&count.to_be_bytes());
        out.extend_from_slice(&val_or_off.to_be_bytes());
    }
    fn pack_inline(b: &[u8]) -> u32 {
        let mut a = [0u8; 4];
        for (i, &v) in b.iter().take(4).enumerate() {
            a[i] = v;
        }
        u32::from_be_bytes(a)
    }

    let make_b = ascii_nul(make);
    let model_b = ascii_nul(model);
    let soft_b = ascii_nul("Cheip OS");
    let dt_b = ascii_nul(datetime);

    // TIFF layout (offsets relative to TIFF header start):
    //   0..8:   TIFF header ("MM", 0x002A, IFD0 offset = 8)
    //   8..86:  IFD0 (2B count=6 + 6*12B entries + 4B next=0 = 78B)
    //   86..:   IFD0 string data (Make, Model, Software, DateTime)
    //   sub_off: Exif SubIFD (2B count=5 + 5*12B entries + 4B next=0 = 66B)
    let ifd0_entries = 6u16;
    let ifd0_size = 2 + (ifd0_entries as usize) * 12 + 4;
    let mut data_off = 8 + ifd0_size;

    let mut alloc = |bytes: &[u8], data: &mut Vec<u8>| -> (u32, u32) {
        let cnt = bytes.len() as u32;
        if bytes.len() <= 4 {
            (cnt, pack_inline(bytes))
        } else {
            let off = data_off as u32;
            data.extend_from_slice(bytes);
            if bytes.len() % 2 == 1 {
                data.push(0);
            }
            data_off = 8 + ifd0_size + data.len();
            (cnt, off)
        }
    };

    let mut ifd0_data = Vec::new();
    let (make_c, make_v) = alloc(&make_b, &mut ifd0_data);
    let (model_c, model_v) = alloc(&model_b, &mut ifd0_data);
    let (soft_c, soft_v) = alloc(&soft_b, &mut ifd0_data);
    let (dt_c, dt_v) = alloc(&dt_b, &mut ifd0_data);
    let sub_off = data_off as u32;

    let mut tiff = Vec::with_capacity(256);
    // TIFF Header
    tiff.extend_from_slice(b"MM");
    tiff.extend_from_slice(&42u16.to_be_bytes());
    tiff.extend_from_slice(&8u32.to_be_bytes());
    // IFD0 (tags strictly ascending)
    tiff.extend_from_slice(&ifd0_entries.to_be_bytes());
    put_entry(&mut tiff, 0x010F, 2, make_c, make_v); // Make
    put_entry(&mut tiff, 0x0110, 2, model_c, model_v); // Model
    put_entry(&mut tiff, 0x0112, 3, 1, 1u32 << 16); // Orientation = 1 (Horizontal/normal)
    put_entry(&mut tiff, 0x0131, 2, soft_c, soft_v); // Software
    put_entry(&mut tiff, 0x0132, 2, dt_c, dt_v); // DateTime
    put_entry(&mut tiff, 0x8769, 4, 1, sub_off); // ExifIFDPointer
    tiff.extend_from_slice(&0u32.to_be_bytes()); // Next IFD = 0
    tiff.extend_from_slice(&ifd0_data);
    debug_assert_eq!(tiff.len(), sub_off as usize);

    // Exif SubIFD (tags strictly ascending; DateTimeOriginal & Digitized share dt_v)
    let sub_entries = 5u16;
    tiff.extend_from_slice(&sub_entries.to_be_bytes());
    put_entry(&mut tiff, 0x9003, 2, dt_c, dt_v); // DateTimeOriginal
    put_entry(&mut tiff, 0x9004, 2, dt_c, dt_v); // DateTimeDigitized
    put_entry(&mut tiff, 0xA001, 3, 1, 1u32 << 16); // ColorSpace = 1 (sRGB)
    put_entry(&mut tiff, 0xA002, 4, 1, width); // PixelXDimension
    put_entry(&mut tiff, 0xA003, 4, 1, height); // PixelYDimension
    tiff.extend_from_slice(&0u32.to_be_bytes());

    let payload_len = 6 + tiff.len(); // "Exif\0\0" + TIFF
    let mut app1 = Vec::with_capacity(4 + payload_len);
    app1.extend_from_slice(&[0xFF, 0xE1]);
    app1.extend_from_slice(&((payload_len + 2) as u16).to_be_bytes());
    app1.extend_from_slice(b"Exif\0\0");
    app1.extend_from_slice(&tiff);
    app1
}

/// Cache-friendly 4-threaded 32x32 tiled clockwise rotation for packed RGB8.
/// ~10x faster than `image::imageops::rotate270` on ARMv7 Cortex-A7.
fn rotate_rgb_tiled(src: Vec<u8>, w: u32, h: u32, rot: u32) -> (u32, u32, Vec<u8>) {
    let rot = rot % 360;
    if rot == 0 {
        return (w, h, src);
    }
    let (wu, hu) = (w as usize, h as usize);
    let (ow, oh) = if rot == 90 || rot == 270 { (hu, wu) } else { (wu, hu) };
    let mut dst = vec![0u8; ow * oh * 3];
    let src_ref: &[u8] = &src;
    let n_threads = if oh >= 64 { 4 } else { 1 };
    const TILE: usize = 32;
    let rows_per = ((oh + n_threads - 1) / n_threads + TILE - 1) & !(TILE - 1);
    let rows_per = rows_per.max(TILE);

    std::thread::scope(|sc| {
        for (t, dst_chunk) in dst.chunks_mut(rows_per * ow * 3).enumerate() {
            let oy0 = t * rows_per;
            let n_rows = dst_chunk.len() / (ow * 3);
            let oy1 = oy0 + n_rows;
            sc.spawn(move || match rot {
                270 => {
                    // dst(ox, oy) = src(wu - 1 - oy, ox)
                    for ty in (oy0..oy1).step_by(TILE) {
                        let ty_end = (ty + TILE).min(oy1);
                        for tx in (0..ow).step_by(TILE) {
                            let tx_end = (tx + TILE).min(ow);
                            for oy in ty..ty_end {
                                let sx = wu - 1 - oy;
                                let drow = (oy - oy0) * ow;
                                for ox in tx..tx_end {
                                    let s = (ox * wu + sx) * 3;
                                    let d = (drow + ox) * 3;
                                    dst_chunk[d] = src_ref[s];
                                    dst_chunk[d + 1] = src_ref[s + 1];
                                    dst_chunk[d + 2] = src_ref[s + 2];
                                }
                            }
                        }
                    }
                }
                90 => {
                    // dst(ox, oy) = src(oy, hu - 1 - ox)
                    for ty in (oy0..oy1).step_by(TILE) {
                        let ty_end = (ty + TILE).min(oy1);
                        for tx in (0..ow).step_by(TILE) {
                            let tx_end = (tx + TILE).min(ow);
                            for oy in ty..ty_end {
                                let drow = (oy - oy0) * ow;
                                for ox in tx..tx_end {
                                    let sy = hu - 1 - ox;
                                    let s = (sy * wu + oy) * 3;
                                    let d = (drow + ox) * 3;
                                    dst_chunk[d] = src_ref[s];
                                    dst_chunk[d + 1] = src_ref[s + 1];
                                    dst_chunk[d + 2] = src_ref[s + 2];
                                }
                            }
                        }
                    }
                }
                180 => {
                    // dst(ox, oy) = src(wu - 1 - ox, hu - 1 - oy)
                    for oy in oy0..oy1 {
                        let sy = hu - 1 - oy;
                        let srow = sy * wu;
                        let drow = (oy - oy0) * ow;
                        for ox in 0..ow {
                            let s = (srow + (wu - 1 - ox)) * 3;
                            let d = (drow + ox) * 3;
                            dst_chunk[d] = src_ref[s];
                            dst_chunk[d + 1] = src_ref[s + 1];
                            dst_chunk[d + 2] = src_ref[s + 2];
                        }
                    }
                }
                _ => {}
            });
        }
    });
    (ow as u32, oh as u32, dst)
}

/// Fast box-averaged RGBA thumbnail (<= `max_dim` on the long edge) directly
/// from packed RGB8. Takes < 3 ms on 5 MP vs ~800 ms for `DynamicImage::thumbnail`.
fn fast_thumb_rgb(rgb: &[u8], w: u32, h: u32, max_dim: u32) -> (u32, u32, Vec<u8>) {
    let (wu, hu) = (w as usize, h as usize);
    if wu == 0 || hu == 0 {
        return (0, 0, Vec::new());
    }
    let (tw, th) = if w >= h {
        let tw = max_dim.min(w).max(1);
        let th = ((h as u64 * tw as u64 + w as u64 / 2) / w as u64).max(1) as u32;
        (tw as usize, th as usize)
    } else {
        let th = max_dim.min(h).max(1);
        let tw = ((w as u64 * th as u64 + h as u64 / 2) / h as u64).max(1) as u32;
        (tw as usize, th as usize)
    };
    let mut out = vec![255u8; tw * th * 4];
    for ty in 0..th {
        let y0 = ty * hu / th;
        let y1 = ((ty + 1) * hu / th).max(y0 + 1).min(hu);
        let ystep = ((y1 - y0) / 4).max(1);
        for tx in 0..tw {
            let x0 = tx * wu / tw;
            let x1 = ((tx + 1) * wu / tw).max(x0 + 1).min(wu);
            let xstep = ((x1 - x0) / 4).max(1);
            let (mut sr, mut sg, mut sb, mut cnt) = (0u32, 0u32, 0u32, 0u32);
            let mut y = y0;
            while y < y1 {
                let row = y * wu;
                let mut x = x0;
                while x < x1 {
                    let s = (row + x) * 3;
                    sr += rgb[s] as u32;
                    sg += rgb[s + 1] as u32;
                    sb += rgb[s + 2] as u32;
                    cnt += 1;
                    x += xstep;
                }
                y += ystep;
            }
            let d = (ty * tw + tx) * 4;
            out[d] = (sr / cnt) as u8;
            out[d + 1] = (sg / cnt) as u8;
            out[d + 2] = (sb / cnt) as u8;
        }
    }
    (tw as u32, th as u32, out)
}

/// Optional ARM-NEON / SIMD accelerated JPEG encoding via runtime `dlopen` of
/// `libjpeg.so.8` (libjpeg-turbo 3.x installed on Cheip OS). Falls back cleanly
/// to the pure-Rust encoder on hosts/builds without `libjpeg.so.8`.
#[cfg(all(feature = "native", target_os = "linux"))]
fn encode_jpeg_turbo(rgb: &[u8], w: u32, h: u32, quality: i32, app1: &[u8]) -> Option<Vec<u8>> {
    use std::ffi::c_void;
    use std::sync::OnceLock;

    #[repr(C, align(8))]
    struct Aligned<const N: usize>([u8; N]);

    #[cfg(target_pointer_width = "32")]
    const CINFO_SIZE: usize = 432;
    #[cfg(target_pointer_width = "32")]
    const JERR_SIZE: usize = 132;
    #[cfg(target_pointer_width = "32")]
    const OFF_W: usize = 28;
    #[cfg(target_pointer_width = "32")]
    const OFF_H: usize = 32;
    #[cfg(target_pointer_width = "32")]
    const OFF_COMP: usize = 36;
    #[cfg(target_pointer_width = "32")]
    const OFF_CS: usize = 40;
    #[cfg(target_pointer_width = "32")]
    const OFF_NEXT: usize = 260;

    #[cfg(target_pointer_width = "64")]
    const CINFO_SIZE: usize = 584;
    #[cfg(target_pointer_width = "64")]
    const JERR_SIZE: usize = 168;
    #[cfg(target_pointer_width = "64")]
    const OFF_W: usize = 48;
    #[cfg(target_pointer_width = "64")]
    const OFF_H: usize = 52;
    #[cfg(target_pointer_width = "64")]
    const OFF_COMP: usize = 56;
    #[cfg(target_pointer_width = "64")]
    const OFF_CS: usize = 60;
    #[cfg(target_pointer_width = "64")]
    const OFF_NEXT: usize = 340;

    struct LibJpeg {
        std_error: unsafe extern "C" fn(*mut u8) -> *mut u8,
        create_compress: unsafe extern "C" fn(*mut u8, libc::c_int, usize),
        mem_dest: unsafe extern "C" fn(*mut u8, *mut *mut u8, *mut libc::c_ulong),
        set_defaults: unsafe extern "C" fn(*mut u8),
        set_quality: unsafe extern "C" fn(*mut u8, libc::c_int, libc::c_int),
        start_compress: unsafe extern "C" fn(*mut u8, libc::c_int),
        write_marker: unsafe extern "C" fn(*mut u8, libc::c_int, *const u8, libc::c_uint),
        write_scanlines: unsafe extern "C" fn(*mut u8, *mut *const u8, libc::c_uint) -> libc::c_uint,
        finish_compress: unsafe extern "C" fn(*mut u8),
        destroy_compress: unsafe extern "C" fn(*mut u8),
    }

    static LIB: OnceLock<Option<LibJpeg>> = OnceLock::new();
    let lib = LIB.get_or_init(|| unsafe {
        let h = libc::dlopen(b"libjpeg.so.8\0".as_ptr() as *const libc::c_char, libc::RTLD_LAZY);
        if h.is_null() {
            return None;
        }
        macro_rules! sym {
            ($name:literal) => {{
                let p = libc::dlsym(h, $name.as_ptr() as *const libc::c_char);
                if p.is_null() {
                    return None;
                }
                std::mem::transmute(p)
            }};
        }
        Some(LibJpeg {
            std_error: sym!(b"jpeg_std_error\0"),
            create_compress: sym!(b"jpeg_CreateCompress\0"),
            mem_dest: sym!(b"jpeg_mem_dest\0"),
            set_defaults: sym!(b"jpeg_set_defaults\0"),
            set_quality: sym!(b"jpeg_set_quality\0"),
            start_compress: sym!(b"jpeg_start_compress\0"),
            write_marker: sym!(b"jpeg_write_marker\0"),
            write_scanlines: sym!(b"jpeg_write_scanlines\0"),
            finish_compress: sym!(b"jpeg_finish_compress\0"),
            destroy_compress: sym!(b"jpeg_destroy_compress\0"),
        })
    })
    .as_ref()?;

    let stride = (w as usize).checked_mul(3)?;
    if rgb.len() < stride.checked_mul(h as usize)? {
        return None;
    }

    let mut cinfo = Aligned([0u8; CINFO_SIZE]);
    let mut jerr = Aligned([0u8; JERR_SIZE]);
    let mut out_buf: *mut u8 = std::ptr::null_mut();
    let mut out_size: libc::c_ulong = 0;

    unsafe {
        let cptr = cinfo.0.as_mut_ptr();
        let err_ptr = (lib.std_error)(jerr.0.as_mut_ptr());
        *(cptr as *mut *mut u8) = err_ptr;
        (lib.create_compress)(cptr, 80, CINFO_SIZE);
        (lib.mem_dest)(cptr, &mut out_buf, &mut out_size);
        *(cptr.add(OFF_W) as *mut u32) = w;
        *(cptr.add(OFF_H) as *mut u32) = h;
        *(cptr.add(OFF_COMP) as *mut i32) = 3;
        *(cptr.add(OFF_CS) as *mut i32) = 2; // JCS_RGB
        (lib.set_defaults)(cptr);
        (lib.set_quality)(cptr, quality, 1);
        (lib.start_compress)(cptr, 1);
        // Embed EXIF APP1 payload (strip the 4-byte 0xFF 0xE1 length prefix)
        if app1.len() > 4 && app1[0] == 0xFF && app1[1] == 0xE1 {
            (lib.write_marker)(cptr, 0xE1, app1.as_ptr().add(4), (app1.len() - 4) as libc::c_uint);
        }
        let mut rows: Vec<*const u8> = (0..h as usize).map(|y| rgb.as_ptr().add(y * stride)).collect();
        loop {
            let next = *(cptr.add(OFF_NEXT) as *const u32) as usize;
            if next >= h as usize {
                break;
            }
            let rem = (h as usize - next).min(64) as libc::c_uint;
            (lib.write_scanlines)(cptr, rows.as_mut_ptr().add(next), rem);
        }
        (lib.finish_compress)(cptr);
        (lib.destroy_compress)(cptr);

        if out_buf.is_null() || out_size == 0 {
            if !out_buf.is_null() {
                libc::free(out_buf as *mut c_void);
            }
            return None;
        }
        let res = std::slice::from_raw_parts(out_buf, out_size as usize).to_vec();
        libc::free(out_buf as *mut c_void);
        Some(res)
    }
}

#[cfg(not(all(feature = "native", target_os = "linux")))]
fn encode_jpeg_turbo(_rgb: &[u8], _w: u32, _h: u32, _quality: i32, _app1: &[u8]) -> Option<Vec<u8>> {
    None
}

/// Turn a captured packed RGB8 frame upright and save it as JPEG with standard
/// EXIF metadata (`Orientation = 1`, `Make`, `Model`, `DateTime*`, dimensions);
/// gives back a small RGBA thumbnail of it.
pub fn save_jpeg_rgb(w: u32, h: u32, rgb: Vec<u8>, rot: u32, dst: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    let (ow, oh, rgb) = rotate_rgb_tiled(rgb, w, h, rot);
    let (make, model) = device_make_model();
    let dt = chrono::Local::now().format("%Y:%m:%d %H:%M:%S").to_string();
    let app1 = build_exif_app1(ow, oh, &make, &model, &dt);

    let tmp = dst.with_extension("part");
    if let Some(jpeg) = encode_jpeg_turbo(&rgb, ow, oh, 92, &app1) {
        std::fs::write(&tmp, &jpeg).map_err(|e| e.to_string())?;
    } else {
        let img = image::RgbImage::from_raw(ow, oh, rgb.clone()).ok_or("bad frame")?;
        let mut jpeg = Vec::with_capacity((ow * oh / 4) as usize);
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 92).encode_image(&img).map_err(|e| e.to_string())?;
        use std::io::Write;
        let f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let mut wr = std::io::BufWriter::new(f);
        if jpeg.len() >= 2 && jpeg[0] == 0xFF && jpeg[1] == 0xD8 {
            wr.write_all(&jpeg[..2]).map_err(|e| e.to_string())?;
            wr.write_all(&app1).map_err(|e| e.to_string())?;
            wr.write_all(&jpeg[2..]).map_err(|e| e.to_string())?;
        } else {
            wr.write_all(&jpeg).map_err(|e| e.to_string())?;
        }
        wr.flush().map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, dst).map_err(|e| e.to_string())?;
    Ok(fast_thumb_rgb(&rgb, ow, oh, 160))
}

/// Turn a captured RGBA frame upright and save it as JPEG with standard EXIF
/// metadata (`Orientation = 1`, `Make`, `Model`, `DateTime*`, dimensions);
/// gives back a small RGBA thumbnail of it.
pub fn save_jpeg(w: u32, h: u32, rgba: Vec<u8>, rot: u32, dst: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    let n_px = (w as usize) * (h as usize);
    if rgba.len() < n_px * 4 {
        return Err("bad frame".into());
    }
    // Strip alpha in parallel across 4 cores
    let mut rgb = vec![0u8; n_px * 3];
    let n_threads = if h >= 64 { 4 } else { 1 };
    let px_per = (n_px + n_threads - 1) / n_threads;
    std::thread::scope(|sc| {
        for (t, dst_ch) in rgb.chunks_mut(px_per * 3).enumerate() {
            let start = t * px_per;
            let cnt = dst_ch.len() / 3;
            let src_ch = &rgba[start * 4..(start + cnt) * 4];
            sc.spawn(move || {
                for i in 0..cnt {
                    dst_ch[i * 3] = src_ch[i * 4];
                    dst_ch[i * 3 + 1] = src_ch[i * 4 + 1];
                    dst_ch[i * 3 + 2] = src_ch[i * 4 + 2];
                }
            });
        }
    });
    drop(rgba);
    save_jpeg_rgb(w, h, rgb, rot, dst)
}

#[cfg(feature = "native")]
pub use real::{Preview, Rec, Still};

#[cfg(feature = "native")]
mod real {
    use super::{flip_method, turn, CamInfo};
    use crate::media;
    use gstreamer as gst;
    use gstreamer::prelude::*;
    use gstreamer_app as gst_app;
    use std::path::Path;
    use std::time::{Duration, Instant};

    fn make(name: &str) -> Result<gst::Element, String> {
        gst::ElementFactory::make(name).build().map_err(|_| format!("GStreamer element {name} missing"))
    }

    fn source(cam: &CamInfo) -> Result<gst::Element, String> {
        if let Some(dev) = &cam.dev {
            // the ISP's own format, scaled and converted on all the cores
            // (one core does ~8 fps at 1440x1080 on a Krait)
            let desc = format!("v4l2src device={dev} ! videoscale n-threads=4 ! videoconvert n-threads=4");
            return gst::parse::bin_from_description(&desc, true).map(|b| b.upcast()).map_err(|e| format!("camera {dev}: {e}"));
        }
        let src = make("libcamerasrc")?;
        src.set_property("camera-name", &cam.id);
        Ok(src)
    }

    fn rgba_caps(w: u32, h: u32) -> gst::Caps {
        gst::Caps::builder("video/x-raw").field("format", "RGBA").field("width", w as i32).field("height", h as i32).build()
    }

    /// Frames may have room to spare at the end of their lines. Unless told so, libcamerasrc
    /// copies every frame first, and never frees the three it copies into (libcamera 0.8):
    /// each 13 MP photo kept 155 MB
    fn takes_padding(sink: gst_app::AppSink) -> gst_app::AppSink {
        if let Some(pad) = sink.static_pad("sink") {
            pad.add_probe(gst::PadProbeType::QUERY_DOWNSTREAM, |_, info| match info.query_mut().map(|q| q.view_mut()) {
                Some(gst::QueryViewMut::Allocation(q)) => {
                    q.add_allocation_meta::<gstreamer_video::VideoMeta>(None);
                    gst::PadProbeReturn::Handled
                }
                _ => gst::PadProbeReturn::Ok,
            });
        }
        sink
    }

    fn appsink<F>(on_frame: F) -> gst_app::AppSink
    where
        F: Fn(u32, u32, Vec<u8>) + Send + Sync + 'static,
    {
        let sink = gst_app::AppSink::builder()
            .caps(&gst::Caps::builder("video/x-raw").field("format", "RGBA").build())
            .max_buffers(1)
            .drop(true)
            .sync(false)
            .build();
        sink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |s| {
                    let sample = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    if let Some((w, h, data)) = media::sample_rgba(&sample) {
                        on_frame(w, h, data);
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );
        takes_padding(sink)
    }

    /// The running camera: preview only, or preview and recording
    pub struct Preview {
        pipe: Option<gst::Pipeline>,
        /// A camera libcamera cannot drive: frames straight from V4L2
        raw: Option<crate::camera_raw::Preview>,
        pub recording: bool,
        started: Instant,
    }

    /// The media nodes of a camera on the raw path, or None for libcamera
    fn raw_nodes(cam: &CamInfo) -> Option<Result<crate::camera_raw::Nodes, String>> {
        crate::camera_raw::is_raw(&cam.model).then(|| crate::camera_raw::find(&cam.id).ok_or_else(|| "camera pipeline not found".to_string()))
    }

    pub struct Rec<'a> {
        pub path: &'a Path,
        /// Degrees clockwise for the file
        pub rot: u32,
        pub audio: bool,
    }

    impl Preview {
        /// `rot` clockwise and `mirror` for the screen; with `rec`, the file
        /// gets its own turned (never mirrored) copy of the frames
        pub fn start<F>(cam: &CamInfo, rot: u32, mirror: bool, rec: Option<Rec>, on_frame: F) -> Result<Self, String>
        where
            F: Fn(u32, u32, Vec<u8>) + Send + Sync + 'static,
        {
            if let Some(nodes) = raw_nodes(cam) {
                let recording = rec.is_some();
                // the GPU preview zooms while it draws (camera_gpu)
                let on_frame = move |w: u32, h: u32, data: Vec<u8>| {
                    let (w, h, data) = super::apply_zoom_rgba(w, h, data, super::zoom());
                    on_frame(w, h, data)
                };
                let raw = crate::camera_raw::Preview::start(&nodes?, rot, mirror, rec, on_frame)?;
                return Ok(Preview { pipe: None, raw: Some(raw), recording, started: Instant::now() });
            }
            if !media::gst_ready() {
                return Err("GStreamer not available".into());
            }
            let pipe = gst::Pipeline::new();
            let src = source(cam)?;
            let caps = make("capsfilter")?;
            // a CHEIP_CAMERA_DEV node is scaled by its own pipeline
            let (w, h) = if cam.dev.is_some() { (1280, 960) } else { super::preview_size(cam.max) };
            caps.set_property("caps", rgba_caps(w, h));
            let sink = appsink(move |w, h, data| {
                let (w, h, data) = turn(w, h, data, rot, mirror);
                let (zw, zh, zdata) = super::apply_zoom_rgba(w, h, data, super::zoom());
                on_frame(zw, zh, zdata)
            });
            pipe.add_many([&src, &caps, sink.upcast_ref()]).map_err(|e| e.to_string())?;
            let recording = rec.is_some();
            if let Some(r) = rec {
                let tee = make("tee")?;
                let q1 = make("queue")?;
                q1.set_property_from_str("leaky", "downstream");
                q1.set_property("max-size-buffers", 2u32);
                let q2 = make("queue")?;
                q2.set_property("max-size-time", 2_000_000_000u64);
                q2.set_property("max-size-buffers", 0u32);
                q2.set_property("max-size-bytes", 0u32);
                let vflip = make("videoflip")?;
                vflip.set_property_from_str("method", flip_method(r.rot, false));
                let conv = make("videoconvert")?;
                if conv.find_property("n-threads").is_some() {
                    conv.set_property("n-threads", 4u32);
                }
                let i420 = make("capsfilter")?;
                i420.set_property("caps", gst::Caps::builder("video/x-raw").field("format", "I420").build());
                let q_enc = make("queue")?;
                q_enc.set_property("max-size-time", 2_000_000_000u64);
                q_enc.set_property("max-size-buffers", 0u32);
                q_enc.set_property("max-size-bytes", 0u32);
                let enc = make("openh264enc")?;
                enc.set_property("bitrate", 6_000_000u32);
                enc.set_property_from_str("complexity", "low");
                let cores = std::thread::available_parallelism().map_or(1, |n| n.get()).min(4);
                if enc.find_property("multi-thread").is_some() {
                    enc.set_property("multi-thread", cores as u32);
                }
                if enc.find_property("slice-mode").is_some() {
                    enc.set_property_from_str("slice-mode", "auto");
                }
                if enc.find_property("usage-type").is_some() {
                    enc.set_property_from_str("usage-type", "camera");
                }
                if enc.find_property("background-detection").is_some() {
                    enc.set_property("background-detection", false);
                }
                if enc.find_property("adaptive-quantization").is_some() {
                    enc.set_property("adaptive-quantization", false);
                }
                if enc.find_property("gop-size").is_some() {
                    enc.set_property("gop-size", 30u32);
                }
                let parse = make("h264parse")?;
                let mux = make("mp4mux")?;
                let file = make("filesink")?;
                file.set_property("location", r.path.to_string_lossy().to_string());
                pipe.add_many([&tee, &q1, &q2, &vflip, &conv, &i420, &q_enc, &enc, &parse, &mux, &file]).map_err(|e| e.to_string())?;
                gst::Element::link_many([&src, &caps, &tee]).map_err(|e| e.to_string())?;
                gst::Element::link_many([&tee, &q1, sink.upcast_ref()]).map_err(|e| e.to_string())?;
                // turned after the conversion: videoflip is several times
                // faster on I420 planes than on RGBA
                gst::Element::link_many([&tee, &q2, &conv, &i420, &vflip, &q_enc, &enc, &parse, &mux]).map_err(|e| e.to_string())?;
                mux.link(&file).map_err(|e| e.to_string())?;
                if r.audio {
                    let asrc = make("alsasrc")?;
                    let aconv = make("audioconvert")?;
                    let ares = make("audioresample")?;
                    let acaps = make("capsfilter")?;
                    acaps.set_property("caps", gst::Caps::builder("audio/x-raw").field("rate", 48000i32).field("channels", 1i32).build());
                    let aq = make("queue")?;
                    let aenc = make("fdkaacenc").or_else(|_| make("avenc_aac"))?;
                    pipe.add_many([&asrc, &aconv, &ares, &acaps, &aq, &aenc]).map_err(|e| e.to_string())?;
                    gst::Element::link_many([&asrc, &aconv, &ares, &acaps, &aq, &aenc, &mux]).map_err(|e| e.to_string())?;
                }
            } else {
                gst::Element::link_many([&src, &caps, sink.upcast_ref()]).map_err(|e| e.to_string())?;
            }
            pipe.set_state(gst::State::Playing).map_err(|e| format!("camera did not start: {e}"))?;
            Ok(Preview { pipe: Some(pipe), raw: None, recording, started: Instant::now() })
        }

        pub fn elapsed(&self) -> Duration {
            self.started.elapsed()
        }

        /// The first error on the bus, if any
        pub fn error(&self) -> Option<String> {
            if let Some(r) = &self.raw {
                return r.error();
            }
            let bus = self.pipe.as_ref()?.bus()?;
            while let Some(msg) = bus.pop() {
                if let gst::MessageView::Error(e) = msg.view() {
                    return Some(format!("{} ({})", e.error(), e.debug().map(|d| d.to_string()).unwrap_or_default()));
                }
            }
            None
        }

        /// Retrigger touch autofocus around normalized sensor coordinates `(sx, sy)`
        pub fn set_focus_point(&self, sx: f32, sy: f32) {
            if let Some(r) = &self.raw {
                r.set_focus_point(sx, sy);
            }
        }

        /// Update live exposure compensation in stops (`-2.0..=+2.0`)
        pub fn set_ev(&self, ev: f32) {
            if let Some(r) = &self.raw {
                r.set_ev(ev);
            }
        }

        /// Whether contrast AF is locked (`None` when managed externally by libcamera)
        pub fn focus_locked(&self) -> Option<bool> {
            self.raw.as_ref().map(|r| r.focus_locked())
        }

        /// End the file cleanly (the muxer writes its index on EOS), then stop
        pub fn finish(mut self) {
            if let Some(r) = self.raw.take() {
                r.finish();
            }
            let Some(pipe) = self.pipe.take() else { return };
            if self.recording {
                pipe.send_event(gst::event::Eos::new());
                if let Some(bus) = pipe.bus() {
                    let _ = bus.timed_pop_filtered(gst::ClockTime::from_seconds(5), &[gst::MessageType::Eos, gst::MessageType::Error]);
                }
            }
            let _ = pipe.set_state(gst::State::Null);
        }
    }

    impl Drop for Preview {
        fn drop(&mut self) {
            if let Some(p) = &self.pipe {
                let _ = p.set_state(gst::State::Null);
            }
        }
    }

    /// One full-size frame, after `settle` frames for the exposure
    pub struct Still;

    impl Still {
        /// `light` turns the torch/flash on after the first sensor frame
        /// (turning it on before stream start faults the shared camera rails).
        pub fn grab(cam: &CamInfo, settle: u32, light: bool) -> Result<(u32, u32, Vec<u8>), String> {
            if let Some(nodes) = raw_nodes(cam) {
                if light {
                    crate::camera::set_torch(true);
                }
                let res = crate::camera_raw::Still::grab(&nodes?, settle);
                if light {
                    crate::camera::set_torch(false);
                }
                return res;
            }
            if !media::gst_ready() {
                return Err("GStreamer not available".into());
            }
            let (mw, mh) = if cam.max.0 > 0 { cam.max } else { (1280, 960) };
            if cam.dev.is_some() {
                // a camera with its own ISP gives its full size as it is
                return Self::try_size(cam, mw, mh, settle, light);
            }
            // the software ISP leaves a few columns out at the edge: try the
            // sensor's size less 8, then smaller steps
            let mut last_err = String::new();
            for (w, h) in [((mw - 8) & !3, mh & !1), ((mw - 16) & !3, (mh - 8) & !1), (mw / 2 & !3, mh / 2 & !1)] {
                match Self::try_size(cam, w, h, settle, light) {
                    Ok(f) => return Ok(f),
                    Err(e) => last_err = e,
                }
            }
            Err(last_err)
        }

        /// Fast path returning packed RGB8 (zero RGBA->RGB conversion on SMIA raw cameras)
        pub fn grab_rgb(cam: &CamInfo, settle: u32, light: bool) -> Result<(u32, u32, Vec<u8>), String> {
            if let Some(nodes) = raw_nodes(cam) {
                if light {
                    crate::camera::set_torch(true);
                }
                let res = crate::camera_raw::Still::grab_rgb(&nodes?, settle);
                if light {
                    crate::camera::set_torch(false);
                }
                return res;
            }
            let (w, h, rgba) = Self::grab(cam, settle, light)?;
            let n = (w as usize) * (h as usize);
            let mut rgb = vec![0u8; n * 3];
            for i in 0..n {
                rgb[i * 3] = rgba[i * 4];
                rgb[i * 3 + 1] = rgba[i * 4 + 1];
                rgb[i * 3 + 2] = rgba[i * 4 + 2];
            }
            Ok((w, h, rgb))
        }

        fn try_size(cam: &CamInfo, w: u32, h: u32, settle: u32, light: bool) -> Result<(u32, u32, Vec<u8>), String> {
            let pipe = gst::Pipeline::new();
            let src = source(cam)?;
            let caps = make("capsfilter")?;
            caps.set_property("caps", rgba_caps(w, h));
            let sink = takes_padding(gst_app::AppSink::builder().max_buffers(1).drop(true).sync(false).build());
            pipe.add_many([&src, &caps, sink.upcast_ref()]).map_err(|e| e.to_string())?;
            gst::Element::link_many([&src, &caps, sink.upcast_ref()]).map_err(|e| e.to_string())?;
            let stop = |p: &gst::Pipeline| {
                let _ = p.set_state(gst::State::Null);
                if light {
                    super::set_torch(false);
                }
            };
            if pipe.set_state(gst::State::Playing).is_err() {
                stop(&pipe);
                return Err(format!("{w}x{h}: did not start"));
            }
            let t0 = Instant::now();
            let mut n = 0;
            let mut lit = false;
            let mut got = None;
            while t0.elapsed() < Duration::from_secs(4) {
                if let Some(bus) = pipe.bus() {
                    while let Some(msg) = bus.pop() {
                        if let gst::MessageView::Error(e) = msg.view() {
                            stop(&pipe);
                            return Err(format!("{w}x{h}: {}", e.error()));
                        }
                    }
                }
                if let Some(s) = sink.try_pull_sample(gst::ClockTime::from_mseconds(200)) {
                    if light && !lit {
                        super::set_torch(true);
                        lit = true;
                        n = 0;
                    }
                    n += 1;
                    got = Some(s);
                    if n > settle {
                        break;
                    }
                }
            }
            let frame = got.as_ref().and_then(media::sample_rgba);
            stop(&pipe);
            frame.ok_or_else(|| format!("{w}x{h}: no frame"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::imageops::{flip_horizontal, rotate180, rotate270, rotate90};

    #[test]
    fn exif_app1_has_valid_header_and_orientation() {
        let app1 = build_exif_app1(2592, 1944, "Microsoft", "Microsoft Lumia 636", "2026:12:12 21:55:00");
        assert_eq!(&app1[0..2], &[0xFF, 0xE1]);
        let seg_len = u16::from_be_bytes([app1[2], app1[3]]) as usize;
        assert_eq!(seg_len + 2, app1.len());
        assert_eq!(&app1[4..10], b"Exif\0\0");
        assert_eq!(&app1[10..14], &[b'M', b'M', 0, 42]);
        // IFD0 entry 2 (index 2, offset 10 + 8 + 2 + 2*12 = 44): Orientation = 1
        let o = 10 + 8 + 2 + 2 * 12;
        assert_eq!(u16::from_be_bytes([app1[o], app1[o + 1]]), 0x0112);
        assert_eq!(u16::from_be_bytes([app1[o + 8], app1[o + 9]]), 1);
    }

    #[test]
    fn rotate_rgb_tiled_matches_imageops() {
        let (w, h) = (73u32, 51u32);
        let mut rgb = vec![0u8; (w * h * 3) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 3) as usize;
                rgb[i] = (x * 3) as u8;
                rgb[i + 1] = (y * 5) as u8;
                rgb[i + 2] = ((x + y) * 7) as u8;
            }
        }
        let orig = image::RgbImage::from_raw(w, h, rgb.clone()).unwrap();
        for rot in [0u32, 90, 180, 270] {
            let (ow, oh, got) = rotate_rgb_tiled(rgb.clone(), w, h, rot);
            let exp = match rot {
                90 => image::imageops::rotate90(&orig),
                180 => image::imageops::rotate180(&orig),
                270 => image::imageops::rotate270(&orig),
                _ => orig.clone(),
            };
            assert_eq!((ow, oh), exp.dimensions(), "rot={rot} dimensions");
            assert_eq!(got, exp.into_raw(), "rot={rot} pixels");
        }
    }

    #[test]
    fn fast_thumb_rgb_preserves_aspect_and_color() {
        let (w, h) = (640u32, 480u32);
        let mut rgb = vec![0u8; (w * h * 3) as usize];
        for px in rgb.chunks_exact_mut(3) {
            px[0] = 40;
            px[1] = 120;
            px[2] = 200;
        }
        let (tw, th, rgba) = fast_thumb_rgb(&rgb, w, h, 160);
        assert_eq!((tw, th), (160, 120));
        assert_eq!(rgba.len(), (tw * th * 4) as usize);
        assert_eq!(&rgba[0..4], &[40, 120, 200, 255]);
    }

    #[test]
    fn a_device_can_turn_its_cameras() {
        // the Pixel 3a XL: rear 90 and front 270, both upside down (#265)
        assert_eq!((turned(90, 180), turned(270, 180)), (270, 90));
        assert_eq!((turned(90, 0), turned(0, 450)), (90, 90));
    }

    #[test]
    fn a_small_sensor_gets_a_small_preview() {
        assert_eq!(preview_size((0, 0)), (1280, 960));
        assert_eq!(preview_size((4032, 3024)), (1280, 960));
        // as wide as the preview, so the edge columns are still missing
        assert_eq!(preview_size((1280, 960)), (1272, 960));
        // a VGA sensor
        assert_eq!(preview_size((640, 480)), (632, 480));
    }

    #[test]
    fn turn_matches_the_image_crate() {
        // sizes that do not fill the last square
        for (w, h) in [(37u32, 21u32), (16, 48), (1, 5)] {
            let src = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([x as u8, y as u8, (x * y) as u8, 255]));
            for deg in [0, 90, 180, 270] {
                for mirror in [false, true] {
                    let want = match deg {
                        90 => rotate90(&src),
                        180 => rotate180(&src),
                        270 => rotate270(&src),
                        _ => src.clone(),
                    };
                    let want = if mirror { flip_horizontal(&want) } else { want };
                    let (gw, gh, got) = turn(w, h, src.clone().into_raw(), deg, mirror);
                    assert_eq!((gw, gh), want.dimensions(), "{w}x{h} {deg} {mirror}");
                    assert_eq!(got, want.into_raw(), "{w}x{h} {deg} {mirror}");
                }
            }
        }
    }

    #[test]
    fn turn_leaves_a_bad_frame_alone() {
        assert_eq!(turn(4, 4, vec![1, 2, 3], 90, false), (4, 4, vec![1, 2, 3]));
    }

    #[test]
    fn apply_zoom_rgba_noop_and_center_crop() {
        let mut src = Vec::with_capacity(8 * 8 * 4);
        for y in 0..8u8 {
            for x in 0..8u8 {
                src.extend_from_slice(&[x, y, 0, 255]);
            }
        }
        assert_eq!(super::apply_zoom_rgba(8, 8, src.clone(), 100), (8, 8, src.clone()));
        let (zw, zh, cropped) = super::apply_zoom_rgba(8, 8, src, 200);
        assert_eq!((zw, zh), (4, 4));
        // Top-left pixel of 4x4 center crop from 8x8 is (x=2, y=2)
        assert_eq!(&cropped[0..4], &[2, 2, 0, 255]);
        // Bottom-right pixel of 4x4 center crop from 8x8 is (x=5, y=5)
        let last = (4 * 4 - 1) * 4;
        assert_eq!(&cropped[last..last + 4], &[5, 5, 0, 255]);
    }

    #[test]
    fn zoom_rgb_takes_the_same_middle_as_rgba() {
        let rgba: Vec<u8> = (0..16u8 * 12).flat_map(|i| [i, i / 2, 255 - i, 255]).collect();
        let rgb: Vec<u8> = rgba.chunks(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        let (w, h, a) = apply_zoom_rgba(16, 12, rgba, 200);
        let (w3, h3, b) = apply_zoom_rgb(16, 12, rgb.clone(), 200);
        assert_eq!((w, h), (w3, h3));
        assert_eq!(b, a.chunks(4).flat_map(|p| [p[0], p[1], p[2]]).collect::<Vec<u8>>());
        assert_eq!(apply_zoom_rgb(16, 12, rgb.clone(), 100), (16, 12, rgb));
    }

    #[test]
    fn a_tap_on_the_zoomed_picture_is_nearer_the_middle() {
        assert_eq!(unzoom(0.0, 1.0, 100), (0.0, 1.0));
        assert_eq!(unzoom(0.0, 1.0, 200), (0.25, 0.75));
        assert_eq!(unzoom(0.5, 0.5, 400), (0.5, 0.5));
    }
}
