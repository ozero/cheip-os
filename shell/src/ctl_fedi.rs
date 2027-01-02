//! Fedi (ultra-lightweight Mastodon / ActivityPub client) wired into Cheip OS.
//! Logic and UI live in `apps/fedi/`; here only system integration: vault,
//! browser OAuth callback, clipboard, Downloads, permissions, and standby.

#[path = "../../apps/fedi/src/model.rs"]
mod model;
#[path = "../../apps/fedi/src/html.rs"]
mod html;
#[path = "../../apps/fedi/src/api.rs"]
mod api;
#[path = "../../apps/fedi/src/media.rs"]
mod media;
#[path = "../../apps/fedi/src/ui.rs"]
mod ui;

use slint::ComponentHandle;

pub type Win = crate::AppWindow;

pub fn wire(ui: &Win) {
    let _ = ui::HOST.set(ui::Host {
        tr: crate::i18n::tr,
        net_ok: || crate::perms::allowed("fedi", "net"),
        standby: crate::ctl_wl::standby,
        open_url: |ui, url| crate::ctl_wl::open_url(ui, url),
        raise: |ui| {
            let g = ui.global::<crate::Shell>();
            let w = ui.window().size().to_logical(ui.window().scale_factor());
            g.invoke_open_app("fedi".into(), w.width / 2.0 - 28.0, 60.0, 56.0);
        },
        copy: crate::controller::clip_copied,
        toast: crate::controller::toast,
        vault_get: crate::vault::get,
        vault_set: crate::vault::set,
        downloads_dir: || crate::files::home().join("Downloads"),
        screen_px_w: |ui| ui.window().size().width,
    });
    ui::wire(ui);
}

/// Handle `cheip-fedi://oauth?...` returned from Cheip Web.
pub fn on_oauth_callback(ui: &Win, uri: &str) {
    ui::on_oauth_callback(ui, uri);
}

/// Uninstalled: drop vaulted credentials and cached avatars.
pub fn forget() {
    ui::forget();
}

/// Sample screens for `cheip-screens` (`CHEIP_ONLY=fedi`).
pub fn preview(ui: &Win, mode: &str) {
    ui::demo(ui, mode);
}
