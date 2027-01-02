//! Standalone desktop runner for Fedi (Cheip OS Mastodon / ActivityPub client).
//! The shell embeds the exact same modules from `shell/src/ctl_fedi.rs`.
//!
//! Preview sample screens without logging in:
//!   FEDI_DEMO=home cargo run
//!   FEDI_DEMO=detail cargo run
//!   FEDI_DEMO=notif cargo run
//!   FEDI_DEMO=profile cargo run
//!   FEDI_DEMO=user cargo run
//!   FEDI_DEMO=compose cargo run
//!   FEDI_DEMO=login cargo run

slint::include_modules!();

mod api;
mod html;
mod media;
mod model;
mod ui;

use slint::ComponentHandle;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

/// Minimal stand-in for `shell/src/controller.rs::ui_handle()` so `ui.rs`
/// stays identical between standalone builds and `cheip-shell`.
mod controller {
    use slint::{ComponentHandle, Weak};
    use std::cell::RefCell;

    thread_local! {
        static WIN: RefCell<Option<Weak<crate::AppWindow>>> = const { RefCell::new(None) };
    }

    pub fn set(ui: &crate::AppWindow) {
        WIN.with(|w| *w.borrow_mut() = Some(ui.as_weak()));
    }

    pub fn ui_handle() -> Option<crate::AppWindow> {
        WIN.with(|w| w.borrow().as_ref().and_then(|weak| weak.upgrade()))
    }
}

fn store_path() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("cheip-fedi").join("vault.json")
}

fn vault_map() -> &'static Mutex<BTreeMap<String, String>> {
    static MAP: OnceLock<Mutex<BTreeMap<String, String>>> = OnceLock::new();
    MAP.get_or_init(|| {
        let p = store_path();
        let m = std::fs::read_to_string(&p)
            .ok()
            .and_then(|s| serde_json::from_str::<BTreeMap<String, String>>(&s).ok())
            .unwrap_or_default();
        Mutex::new(m)
    })
}

fn vault_get(key: &str) -> Option<String> {
    vault_map().lock().ok()?.get(key).cloned()
}

fn vault_set(key: &str, val: Option<&str>) -> bool {
    let Ok(mut m) = vault_map().lock() else { return false };
    match val {
        Some(v) => {
            m.insert(key.to_string(), v.to_string());
        }
        None => {
            m.remove(key);
        }
    }
    let p = store_path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let Ok(json) = serde_json::to_string_pretty(&*m) else { return false };
    if std::fs::write(&p, json).is_err() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
    }
    true
}

fn downloads_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Downloads"))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn open_url(_: &AppWindow, url: &str) {
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

fn main() -> Result<(), slint::PlatformError> {
    slint::BackendSelector::new().select()?;
    if let Err(e) = slint::set_xdg_app_id("org.cheipos.fedi") {
        eprintln!("cheip-fedi: app id: {e}");
    }
    let ui = AppWindow::new()?;
    controller::set(&ui);
    let _ = ui::HOST.set(ui::Host {
        tr: |s| s.to_string(),
        net_ok: || true,
        standby: || false,
        open_url,
        raise: |_| {},
        copy: |text| eprintln!("fedi: copy: {text}"),
        toast: |_, msg| eprintln!("fedi: {msg}"),
        vault_get,
        vault_set,
        downloads_dir,
        screen_px_w: |ui| ui.window().size().width,
    });
    ui::wire(&ui);
    if let Ok(mode) = std::env::var("FEDI_DEMO") {
        ui::demo(&ui, &mode);
    }
    ui.run()
}
