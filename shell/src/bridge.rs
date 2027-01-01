//! Cheip Bridge (experimental): an Android app as one process of ours, with no
//! second system behind it. The Android side is Android Translation Layer (ART
//! and the Android calls on plain Linux, from Alpine): an app starts like a
//! Linux app from the Store, in the same sandbox, and nothing runs when none
//! is open. Off until switched on in Settings > Android apps; apps that need
//! Google Play services or a call that is still missing do not start.
//!
//! Each app is "linux.bridge.<package>" for the shell, so its home, its
//! permissions and its removal are those of the Store's Linux apps.

use std::io::Read;
use std::path::{Path, PathBuf};

const PREFIX: &str = "linux.bridge.";
const ENGINE: &str = "/usr/bin/android-translation-layer";

/// The engine is on the phone: the switch in Settings is on
pub fn on() -> bool {
    Path::new(ENGINE).exists()
}

pub fn is(id: &str) -> bool {
    id.starts_with(PREFIX)
}

pub fn shell_id(package: &str) -> String {
    format!("{PREFIX}{package}")
}

/// A package name as Android allows it: it becomes a folder name
fn valid(package: &str) -> bool {
    package.contains('.')
        && !package.starts_with('.')
        && !package.contains("..")
        && package.len() < 200
        && package.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
}

/// Every app's APK, name and icon, out of the app's own reach
fn root() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share/cheip-bridge"))
}

fn dir(id: &str) -> Option<PathBuf> {
    let package = id.strip_prefix(PREFIX).filter(|p| valid(p))?;
    Some(root()?.join(package))
}

/// The processor's own native code, or none at all: there is no 32-bit side
/// on a 64-bit phone here
pub fn runs_here(abis: &[String]) -> bool {
    let want: &[&str] = if cfg!(target_arch = "aarch64") {
        &["arm64-v8a"]
    } else if cfg!(target_arch = "arm") {
        &["armeabi-v7a", "armeabi"]
    } else if cfg!(target_arch = "x86") {
        &["x86"]
    } else {
        &["x86_64"]
    };
    abis.is_empty() || abis.iter().any(|a| want.contains(&a.as_str()))
}

/// How good a picture of the APK is as the app's icon: launcher icons first,
/// then the densest one that is not a layer of an adaptive icon
fn icon_rank(name: &str) -> Option<i32> {
    let n = name.to_lowercase();
    let file = n.rsplit('/').next()?;
    if !n.starts_with("res/") || !(file.ends_with(".png") || file.ends_with(".webp")) || file.contains("foreground") || file.contains("background") || file.contains("monochrome") {
        return None;
    }
    let kind = if file.starts_with("ic_launcher.") { 300 } else if file.starts_with("ic_launcher") { 200 } else if n.contains("mipmap") { 150 } else if file.starts_with("icon.") || file.starts_with("app_icon") { 100 } else { return None };
    let dense = ["ldpi", "mdpi", "hdpi", "xhdpi", "xxhdpi", "xxxhdpi"].iter().rposition(|d| n.contains(&format!("-{d}"))).map(|i| i as i32).unwrap_or(0);
    Some(kind + dense * 10)
}

fn icon_of(apk: &Path) -> Option<image::DynamicImage> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(apk).ok()?).ok()?;
    let best = zip.file_names().filter_map(|n| n.ok().map(|n| n.to_string())).filter_map(|n| icon_rank(&n).map(|r| (r, n))).max()?.1;
    let mut buf = Vec::new();
    zip.by_name(&best).ok()?.take(4 << 20).read_to_end(&mut buf).ok()?;
    let img = image::load_from_memory(&buf).ok()?;
    (img.width() >= 24 && img.width() <= 2048 && img.height() <= 2048).then(|| img.thumbnail(192, 192))
}

/// Copy the APK in, with its name and icon: it is on the home from then on.
/// Again on an app that is there: an update, its data stays
pub fn install(apk: &Path) -> Result<(), String> {
    let info = crate::apk::read(apk)?;
    if !valid(&info.package) {
        return Err("This app has a name Cheip OS cannot use.".into());
    }
    if !runs_here(&info.abis) {
        return Err("This app has no code for this phone's processor.".into());
    }
    let d = dir(&shell_id(&info.package)).ok_or("No home folder")?;
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    // whole or not at all: a full disk leaves the old version in place
    let part = d.join("app.part");
    if let Err(e) = std::fs::copy(apk, &part).and_then(|_| std::fs::rename(&part, d.join("app.apk"))) {
        let _ = std::fs::remove_file(&part);
        return Err(e.to_string());
    }
    if let Some(i) = icon_of(apk) {
        let _ = i.save(d.join("icon.png"));
    }
    // the name last: an app without one is not listed
    std::fs::write(d.join("name"), info.label.trim()).map_err(|e| e.to_string())
}

/// Installed apps for the home: (shell id, name, icon)
pub fn installed_apps() -> Vec<(String, String, Option<PathBuf>)> {
    if !on() {
        return Vec::new();
    }
    let mut v: Vec<_> = root()
        .and_then(|r| std::fs::read_dir(r).ok())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let package = e.file_name().to_string_lossy().to_string();
            let name = std::fs::read_to_string(e.path().join("name")).ok()?;
            valid(&package).then(|| (shell_id(&package), if name.is_empty() { package } else { name }, Some(e.path().join("icon.png")).filter(|p| p.exists())))
        })
        .collect();
    v.sort();
    v
}

pub fn installed(package: &str) -> bool {
    dir(&shell_id(package)).is_some_and(|d| d.join("name").exists())
}

pub fn name(id: &str) -> Option<String> {
    std::fs::read_to_string(dir(id)?.join("name")).ok()
}

/// The command that opens it. Its data goes in the app's own home
pub fn command(id: &str) -> Option<Vec<String>> {
    let apk = dir(id)?.join("app.apk");
    (on() && apk.exists()).then(|| vec![ENGINE.to_string(), apk.to_string_lossy().to_string()])
}

/// The APK's folder as the app sees it: to read, not to change
pub fn binds(id: &str) -> Vec<String> {
    match dir(id) {
        Some(d) => {
            let d = d.to_string_lossy().to_string();
            vec!["--ro-bind".into(), d.clone(), d]
        }
        None => Vec::new(),
    }
}

/// The window's app_id is the package's name
pub fn matches_app_id(lower: &str) -> Option<String> {
    installed_apps().into_iter().map(|a| a.0).find(|id| id[PREFIX.len()..].to_lowercase() == lower)
}

/// The app's files here; its own home goes with the Store apps' ones
pub fn forget(id: &str) -> bool {
    dir(id).is_some_and(|d| std::fs::remove_dir_all(&d).is_ok() || !d.exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_are_folders() {
        assert!(valid("org.happysanta.gd"));
        for bad in ["", "app", "../etc", "a..b", ".a.b", "a/b.c", "a b.c"] {
            assert!(!valid(bad), "{bad}");
        }
        assert!(is("linux.bridge.org.a.b") && !is("linux.amberol"));
        assert!(dir("linux.bridge.../x").is_none());
    }

    #[test]
    fn the_best_icon() {
        let best = |l: &[&str]| l.iter().filter_map(|n| icon_rank(n).map(|r| (r, n.to_string()))).max().map(|x| x.1);
        assert_eq!(
            best(&["res/mipmap-mdpi-v4/ic_launcher.png", "res/mipmap-xxhdpi-v4/ic_launcher.png", "res/mipmap-xxxhdpi-v4/ic_launcher_foreground.png", "res/drawable/photo.png"]).as_deref(),
            Some("res/mipmap-xxhdpi-v4/ic_launcher.png")
        );
        assert_eq!(best(&["assets/ic_launcher.png", "res/a.png"]), None);
    }

    #[test]
    fn only_code_for_this_processor() {
        assert!(runs_here(&[]));
        assert!(!runs_here(&["mips".to_string()]));
    }
}
