//! Lightweight image fetcher, resizer, bounded avatar LRU/disk cache,
//! and full-size attachment downloader (streamed straight to Downloads without decoding).

use super::html::safe_http_url;
use super::model::{fit_size, AVATAR_CACHE_ITEMS, AVATAR_DISK_MAX_BYTES, AVATAR_PX};
use image::imageops::FilterType;
use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Max download sizes so a hostile/huge image cannot blow out 1 GB phone RAM.
const MAX_AVATAR_BYTES: u64 = 2 * 1024 * 1024;
const MAX_PREVIEW_BYTES: u64 = 6 * 1024 * 1024;

#[derive(Clone)]
pub struct RgbaImageBuf {
    pub w: u32,
    pub h: u32,
    pub pixels: Vec<u8>,
}

fn cache_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    let dir = base.join("cheip-fedi").join("avatars");
    let _ = std::fs::create_dir_all(&dir);
    Some(dir)
}

fn hash_url(url: &str) -> String {
    // Simple stable FNV-1a 64-bit hash for cache filenames (no extra crate).
    let mut h: u64 = 0xcbf29ce484222325;
    for b in url.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}.img")
}

fn mem_cache() -> &'static Mutex<VecDeque<(String, RgbaImageBuf)>> {
    static C: OnceLock<Mutex<VecDeque<(String, RgbaImageBuf)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn cache_get(url: &str) -> Option<RgbaImageBuf> {
    let mut c = mem_cache().lock().unwrap_or_else(|e| e.into_inner());
    let pos = c.iter().position(|(k, _)| k == url)?;
    let entry = c.remove(pos)?;
    let img = entry.1.clone();
    c.push_back(entry);
    Some(img)
}

fn cache_put(url: String, img: RgbaImageBuf) {
    let mut c = mem_cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = c.iter().position(|(k, _)| k == &url) {
        c.remove(pos);
    }
    while c.len() >= AVATAR_CACHE_ITEMS {
        c.pop_front();
    }
    c.push_back((url, img));
}

/// Remove all cached avatar files under `~/.cache/cheip-fedi` (on uninstall).
pub fn clear_cache() {
    if let Ok(mut c) = mem_cache().lock() {
        c.clear();
    }
    if let Some(d) = cache_dir().and_then(|d| d.parent().map(|p| p.to_path_buf())) {
        let _ = std::fs::remove_dir_all(d);
    }
}

fn prune_disk_cache(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            if !m.is_file() {
                return None;
            }
            Some((m.modified().unwrap_or(std::time::UNIX_EPOCH), m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, len, _)| *len).sum();
    if total <= AVATAR_DISK_MAX_BYTES {
        return;
    }
    files.sort_by_key(|(t, _, _)| *t);
    for (_, len, path) in files {
        if total <= AVATAR_DISK_MAX_BYTES {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

fn fetch_bytes(url: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
    let url = safe_http_url(url).ok_or("Invalid image URL")?;
    let resp = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(20))
        .user_agent("CheipOS-Fedi/0.1")
        .build()
        .get(&url)
        .call()
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    resp.into_reader()
        .take(max_bytes + 1)
        .read_to_end(&mut out)
        .map_err(|e| e.to_string())?;
    if out.len() as u64 > max_bytes {
        return Err("Image too large".into());
    }
    Ok(out)
}

/// Decode and resize image bytes to fit within `max_w x max_h` without upscaling.
pub fn decode_and_resize(bytes: &[u8], max_w: u32, max_h: u32) -> Result<RgbaImageBuf, String> {
    let img = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    let (tw, th) = fit_size(img.width(), img.height(), max_w, max_h);
    let resized = if tw == img.width() && th == img.height() {
        img
    } else {
        // Triangle is much faster than Lanczos3 on Cortex-A7 and looks crisp at 32px / <=640px.
        img.resize_exact(tw, th, FilterType::Triangle)
    };
    let rgba = resized.to_rgba8();
    Ok(RgbaImageBuf { w: rgba.width(), h: rgba.height(), pixels: rgba.into_raw() })
}

/// Fetch an avatar and return it resized to at most 32x32 px (cached in memory & disk).
pub fn fetch_avatar(url: &str) -> Result<RgbaImageBuf, String> {
    if let Some(hit) = cache_get(url) {
        return Ok(hit);
    }
    let disk_path = cache_dir().map(|d| d.join(hash_url(url)));
    if let Some(p) = &disk_path {
        if let Ok(bytes) = std::fs::read(p) {
            if let Ok(img) = decode_and_resize(&bytes, AVATAR_PX, AVATAR_PX) {
                cache_put(url.to_string(), img.clone());
                return Ok(img);
            }
        }
    }
    let bytes = fetch_bytes(url, MAX_AVATAR_BYTES)?;
    let img = decode_and_resize(&bytes, AVATAR_PX, AVATAR_PX)?;
    if let Some(p) = &disk_path {
        let _ = std::fs::write(p, &bytes);
        if let Some(dir) = p.parent() {
            prune_disk_cache(dir);
        }
    }
    cache_put(url.to_string(), img.clone());
    Ok(img)
}

/// Fetch an attachment for the detail modal, preferring `preview_url`,
/// resized to fit `max_w = min(640, screen_px_width)` wide (tall images capped at 2x width).
pub fn fetch_attachment(preview_url: &str, full_url: &str, max_w: u32) -> Result<RgbaImageBuf, String> {
    let target = if !preview_url.is_empty() { preview_url } else { full_url };
    let bytes = fetch_bytes(target, MAX_PREVIEW_BYTES)?;
    decode_and_resize(&bytes, max_w, max_w.saturating_mul(2))
}

/// Sanitize a filename taken from a URL path.
fn filename_from_url(url: &str) -> String {
    let path = url.split('?').next().unwrap_or(url).split('#').next().unwrap_or(url);
    let raw = path.rsplit('/').next().unwrap_or("image");
    let clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    if clean.is_empty() || clean.starts_with('.') {
        "fedi-media.jpg".into()
    } else {
        clean
    }
}

/// Stream the full-size attachment straight into `dest_dir` (never decoded into RAM).
pub fn download_to_dir(url: &str, dest_dir: &Path) -> Result<PathBuf, String> {
    let url = safe_http_url(url).ok_or("Invalid download URL")?;
    std::fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let name = filename_from_url(&url);
    let mut dest = dest_dir.join(&name);
    if dest.exists() {
        let stem = Path::new(&name).file_stem().and_then(|s| s.to_str()).unwrap_or("media");
        let ext = Path::new(&name).extension().and_then(|s| s.to_str()).unwrap_or("");
        for i in 1..1000 {
            let cand = if ext.is_empty() { format!("{stem}-{i}") } else { format!("{stem}-{i}.{ext}") };
            let p = dest_dir.join(cand);
            if !p.exists() {
                dest = p;
                break;
            }
        }
    }
    let resp = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(12))
        .timeout_read(Duration::from_secs(60))
        .user_agent("CheipOS-Fedi/0.1")
        .build()
        .get(&url)
        .call()
        .map_err(|e| e.to_string())?;
    let mut file = std::fs::File::create(&dest).map_err(|e| e.to_string())?;
    std::io::copy(&mut resp.into_reader(), &mut file).map_err(|e| e.to_string())?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x % 255) as u8, (y % 255) as u8, 128, 255]));
        let mut buf = Vec::new();
        let mut cur = std::io::Cursor::new(&mut buf);
        img.write_to(&mut cur, image::ImageFormat::Png).unwrap();
        buf
    }

    #[test]
    fn resizes_avatars_to_32px_and_attachments_to_cap() {
        let av_bytes = make_png(256, 128);
        let av = decode_and_resize(&av_bytes, AVATAR_PX, AVATAR_PX).unwrap();
        assert_eq!((av.w, av.h), (32, 16));
        assert_eq!(av.pixels.len(), (32 * 16 * 4) as usize);

        let att_bytes = make_png(1200, 800);
        let att480 = decode_and_resize(&att_bytes, 480, 960).unwrap();
        assert_eq!((att480.w, att480.h), (480, 320));

        let att640 = decode_and_resize(&att_bytes, 640, 1280).unwrap();
        assert_eq!((att640.w, att640.h), (640, 427));

        let small_bytes = make_png(200, 100);
        let small = decode_and_resize(&small_bytes, 480, 960).unwrap();
        assert_eq!((small.w, small.h), (200, 100));
    }

    #[test]
    fn filename_from_url_sanitizes() {
        assert_eq!(filename_from_url("https://example.org/a/b/cat.jpg?foo=1"), "cat.jpg");
        assert_eq!(filename_from_url("https://example.org/"), "fedi-media.jpg");
        assert_eq!(filename_from_url("https://example.org/../.hidden"), "fedi-media.jpg");
    }
}
