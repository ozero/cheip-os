//! Slint UI controller, Host interface, background workers, and demo mode for Fedi.

use super::{api, media, model};
use model::{attach_max_w, LinkItem, MediaItem, NotifItem, Post, Session, MAX_FEED, MAX_NOTIFS};
use slint::{ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::OnceLock;

pub type Win = crate::AppWindow;

/// System capabilities supplied by `shell/src/ctl_fedi.rs`.
pub struct Host {
    pub tr: fn(&str) -> String,
    pub net_ok: fn() -> bool,
    pub standby: fn() -> bool,
    pub open_url: fn(&Win, &str),
    pub raise: fn(&Win),
    pub copy: fn(&str),
    pub toast: fn(&Win, &str),
    pub vault_get: fn(&str) -> Option<String>,
    pub vault_set: fn(&str, Option<&str>) -> bool,
    pub downloads_dir: fn() -> PathBuf,
    pub screen_px_w: fn(&Win) -> u32,
}

pub static HOST: OnceLock<Host> = OnceLock::new();

fn tr(s: &str) -> String {
    HOST.get().map(|h| (h.tr)(s)).unwrap_or_else(|| s.to_string())
}

fn net_ok() -> bool {
    HOST.get().map(|h| (h.net_ok)()).unwrap_or(true)
}

fn standby() -> bool {
    HOST.get().map(|h| (h.standby)()).unwrap_or(false)
}

fn toast(ui: &Win, msg: &str) {
    if let Some(h) = HOST.get() {
        (h.toast)(ui, msg);
    }
    ui.global::<crate::FediG>().set_toast(msg.into());
}

fn rgba_to_slint(img: &media::RgbaImageBuf) -> Image {
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(img.w, img.h);
    buf.make_mut_bytes().copy_from_slice(&img.pixels);
    Image::from_rgba8(buf)
}

#[derive(Default)]
struct State {
    session: Session,
    /// 0 = Home, 1 = Local, 2 = Federated, 3 = Alert, 4 = Profile
    tab: i32,
    home: Vec<Post>,
    local: Vec<Post>,
    federated: Vec<Post>,
    notifs: Vec<NotifItem>,
    /// Currently open post in the detail modal (or right pane on wide screens).
    detail: Option<Post>,
    /// Generation counter so late image loads from a closed modal are dropped.
    detail_gen: u64,
    /// Currently decoded attachment images (cleared immediately when modal closes).
    detail_imgs: Vec<Option<Image>>,
    /// Decoded 32px avatars keyed by URL.
    avatars: HashMap<String, Image>,
    avatar_inflight: HashSet<String>,
    loading: bool,
    reply_to_id: String,
    reply_to_author: String,
    demo: bool,
}

thread_local! {
    static ST: RefCell<State> = RefCell::new(State::default());
}

fn vault_get(k: &str) -> Option<String> {
    HOST.get().and_then(|h| (h.vault_get)(k))
}

fn vault_set(k: &str, v: Option<&str>) {
    if let Some(h) = HOST.get() {
        (h.vault_set)(k, v);
    }
}

fn load_session() -> Session {
    Session {
        instance: vault_get("fedi:instance").unwrap_or_default(),
        client_id: vault_get("fedi:client_id").unwrap_or_default(),
        client_secret: vault_get("fedi:client_secret").unwrap_or_default(),
        token: vault_get("fedi:token").unwrap_or_default(),
        acct: vault_get("fedi:acct").unwrap_or_default(),
        display_name: vault_get("fedi:display_name").unwrap_or_default(),
    }
}

fn save_session(s: &Session) {
    vault_set("fedi:instance", (!s.instance.is_empty()).then_some(s.instance.as_str()));
    vault_set("fedi:client_id", (!s.client_id.is_empty()).then_some(s.client_id.as_str()));
    vault_set("fedi:client_secret", (!s.client_secret.is_empty()).then_some(s.client_secret.as_str()));
    vault_set("fedi:token", (!s.token.is_empty()).then_some(s.token.as_str()));
    vault_set("fedi:acct", (!s.acct.is_empty()).then_some(s.acct.as_str()));
    vault_set("fedi:display_name", (!s.display_name.is_empty()).then_some(s.display_name.as_str()));
}

pub fn forget() {
    vault_set("fedi:instance", None);
    vault_set("fedi:client_id", None);
    vault_set("fedi:client_secret", None);
    vault_set("fedi:token", None);
    vault_set("fedi:acct", None);
    vault_set("fedi:display_name", None);
    vault_set("fedi:oauth_state", None);
    media::clear_cache();
    ST.with(|st| *st.borrow_mut() = State::default());
}

fn initials(name: &str) -> String {
    name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into())
}

fn badge_text(p: &Post) -> String {
    let mut parts = Vec::new();
    if !p.cw.is_empty() {
        parts.push("CW".to_string());
    }
    if p.is_reply {
        parts.push("↩".to_string());
    }
    if !p.media.is_empty() {
        let has_video = p.media.iter().any(|m| matches!(m.kind.as_str(), "video" | "gifv"));
        if has_video {
            parts.push(format!("▶ {}", p.media.len()));
        } else {
            parts.push(format!("▣ {}", p.media.len()));
        }
    }
    if !p.links.is_empty() {
        parts.push(format!("↗ {}", p.links.len()));
    }
    parts.join("  ")
}

fn to_row(p: &Post, avatars: &HashMap<String, Image>) -> crate::FediRow {
    let av = avatars.get(&p.avatar_url).cloned();
    let has_av = av.is_some();
    crate::FediRow {
        id: p.id.clone().into(),
        entry_id: p.entry_id.clone().into(),
        author: p.author_name.clone().into(),
        acct: p.author_acct.clone().into(),
        booster: p.booster_name.clone().into(),
        preview: p.preview.clone().into(),
        time: p.time_short.clone().into(),
        badges: badge_text(p).into(),
        initials: initials(&p.author_name).into(),
        avatar: av.unwrap_or_default(),
        has_avatar: has_av,
        favourited: p.favourited,
        reblogged: p.reblogged,
    }
}

fn notif_label(kind: &str) -> String {
    match kind {
        "mention" => tr("mentioned you"),
        "favourite" => tr("favourited your post"),
        "reblog" => tr("boosted your post"),
        "follow" => tr("followed you"),
        "poll" => tr("poll ended"),
        "update" => tr("edited a post"),
        "status" => tr("posted"),
        _ => kind.to_string(),
    }
}

fn push_state(ui: &Win) {
    let g = ui.global::<crate::FediG>();
    ST.with(|st| {
        let s = st.borrow();
        g.set_signed_in(s.session.signed_in());
        g.set_instance(s.session.instance.clone().into());
        g.set_me_name(s.session.display_name.clone().into());
        g.set_me_acct(s.session.acct.clone().into());
        g.set_tab(s.tab);
        g.set_loading(s.loading);

        let rows: Vec<crate::FediRow> = match s.tab {
            1 => s.local.iter().map(|p| to_row(p, &s.avatars)).collect(),
            2 => s.federated.iter().map(|p| to_row(p, &s.avatars)).collect(),
            _ => s.home.iter().map(|p| to_row(p, &s.avatars)).collect(),
        };
        g.set_rows(ModelRc::new(VecModel::from(rows)));

        let notifs: Vec<crate::FediNotif> = s
            .notifs
            .iter()
            .map(|n| {
                let av = s.avatars.get(&n.avatar_url).cloned();
                let has_av = av.is_some();
                let preview = n.post.as_ref().map(|p| p.preview.clone()).unwrap_or_default();
                let pid = n.post.as_ref().map(|p| p.id.clone()).unwrap_or_default();
                crate::FediNotif {
                    id: n.id.clone().into(),
                    post_id: pid.into(),
                    actor: n.actor_name.clone().into(),
                    kind_label: notif_label(&n.kind).into(),
                    preview: preview.into(),
                    time: n.time_short.clone().into(),
                    initials: initials(&n.actor_name).into(),
                    avatar: av.unwrap_or_default(),
                    has_avatar: has_av,
                }
            })
            .collect();
        g.set_notifs(ModelRc::new(VecModel::from(notifs)));

        let has_more = match s.tab {
            0 => !s.home.is_empty(),
            1 => !s.local.is_empty(),
            2 => !s.federated.is_empty(),
            3 => !s.notifs.is_empty(),
            _ => false,
        };
        g.set_has_more(has_more);

        if let Some(p) = &s.detail {
            let av = s.avatars.get(&p.avatar_url).cloned();
            let has_av = av.is_some();
            let links: Vec<crate::FediLink> = p
                .links
                .iter()
                .map(|l| crate::FediLink { label: l.label.clone().into(), url: l.url.clone().into() })
                .collect();
            let media_rows: Vec<crate::FediMedia> = p
                .media
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    let img = s.detail_imgs.get(i).and_then(|o| o.clone());
                    let has_img = img.is_some();
                    let is_video = matches!(m.kind.as_str(), "video" | "gifv");
                    crate::FediMedia {
                        id: m.id.clone().into(),
                        url: m.url.clone().into(),
                        alt: m.alt.clone().into(),
                        is_video,
                        has_image: has_img,
                        image: img.unwrap_or_default(),
                    }
                })
                .collect();
            g.set_detail(crate::FediDetail {
                id: p.id.clone().into(),
                url: p.url.clone().into(),
                author: p.author_name.clone().into(),
                acct: p.author_acct.clone().into(),
                booster: p.booster_name.clone().into(),
                cw: p.cw.clone().into(),
                text: p.text.clone().into(),
                time_full: p.time_full.clone().into(),
                initials: initials(&p.author_name).into(),
                avatar: av.unwrap_or_default(),
                has_avatar: has_av,
                favourited: p.favourited,
                reblogged: p.reblogged,
                bookmarked: p.bookmarked,
                fav_count: p.favourites_count as i32,
                boost_count: p.reblogs_count as i32,
                reply_count: p.replies_count as i32,
                links: ModelRc::new(VecModel::from(links)),
                media: ModelRc::new(VecModel::from(media_rows)),
            });
            g.set_detail_open(true);
        } else {
            g.set_detail_open(false);
        }
    });
}

fn queue_avatars(urls: Vec<String>) {
    if !net_ok() || standby() {
        return;
    }
    let todo: Vec<String> = ST.with(|st| {
        let mut s = st.borrow_mut();
        if s.demo {
            return Vec::new();
        }
        let mut out = Vec::new();
        for u in urls {
            if u.is_empty() || s.avatars.contains_key(&u) || s.avatar_inflight.contains(&u) {
                continue;
            }
            if out.len() >= 12 {
                break;
            }
            s.avatar_inflight.insert(u.clone());
            out.push(u);
        }
        out
    });
    if todo.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        for url in todo {
            if standby() {
                ST.with(|st| { st.borrow_mut().avatar_inflight.remove(&url); });
                continue;
            }
            let res = media::fetch_avatar(&url);
            let _ = slint::invoke_from_event_loop(move || {
                ST.with(|st| {
                    let mut s = st.borrow_mut();
                    s.avatar_inflight.remove(&url);
                    if let Ok(buf) = res {
                        if s.avatars.len() >= model::AVATAR_CACHE_ITEMS {
                            if let Some(k) = s.avatars.keys().next().cloned() {
                                s.avatars.remove(&k);
                            }
                        }
                        s.avatars.insert(url, rgba_to_slint(&buf));
                    }
                });
                if let Some(ui) = crate::controller::ui_handle() {
                    if ui.global::<crate::Shell>().get_app_id().as_str() == "fedi" {
                        push_state(&ui);
                    }
                }
            });
        }
    });
}

fn refresh(ui: &Win, more: bool) {
    if !net_ok() {
        toast(ui, &tr("Network permission is off for Fedi"));
        return;
    }
    let (sess, tab, max_id) = ST.with(|st| {
        let mut s = st.borrow_mut();
        if s.loading || !s.session.signed_in() || s.demo || s.tab == 4 {
            return (None, s.tab, None);
        }
        let max_id = if more {
            match s.tab {
                0 => s.home.last().map(|p| p.entry_id.clone()),
                1 => s.local.last().map(|p| p.entry_id.clone()),
                2 => s.federated.last().map(|p| p.entry_id.clone()),
                3 => s.notifs.last().map(|n| n.id.clone()),
                _ => None,
            }
        } else {
            None
        };
        s.loading = true;
        (Some(s.session.clone()), s.tab, max_id)
    });
    let Some(sess) = sess else { return };
    toast(ui, &tr("Loading..."));
    push_state(ui);

    std::thread::spawn(move || {
        match tab {
            3 => {
                let res = api::fetch_notifications(&sess.instance, &sess.token, max_id.as_deref());
                let _ = slint::invoke_from_event_loop(move || {
                    let mut avs = Vec::new();
                    let mut notice: Option<String> = None;
                    ST.with(|st| {
                        let mut s = st.borrow_mut();
                        s.loading = false;
                        match res {
                            Ok(items) => {
                                for n in &items {
                                    avs.push(n.avatar_url.clone());
                                }
                                if more {
                                    let before = s.notifs.len();
                                    let hit_cap = before >= MAX_NOTIFS;
                                    for n in items {
                                        if !s.notifs.iter().any(|x| x.id == n.id) && s.notifs.len() < MAX_NOTIFS {
                                            s.notifs.push(n);
                                        }
                                    }
                                    if hit_cap {
                                        notice = Some(tr("Reached notification limit"));
                                    } else if s.notifs.len() == before {
                                        notice = Some(tr("No older notifications"));
                                    }
                                } else {
                                    s.notifs = items;
                                }
                            }
                            Err(e) => notice = Some(e),
                        }
                    });
                    if let Some(ui) = crate::controller::ui_handle() {
                        if let Some(m) = notice {
                            toast(&ui, &m);
                        }
                        push_state(&ui);
                    }
                    queue_avatars(avs);
                });
            }
            0 | 1 | 2 => {
                let kind = match tab {
                    1 => api::FeedKind::Local,
                    2 => api::FeedKind::Federated,
                    _ => api::FeedKind::Home,
                };
                let res = api::fetch_timeline(&sess.instance, &sess.token, kind, max_id.as_deref());
                let _ = slint::invoke_from_event_loop(move || {
                    let mut avs = Vec::new();
                    let mut notice: Option<String> = None;
                    ST.with(|st| {
                        let mut s = st.borrow_mut();
                        s.loading = false;
                        match res {
                            Ok(posts) => {
                                for p in &posts {
                                    avs.push(p.avatar_url.clone());
                                }
                                let list = match kind {
                                    api::FeedKind::Local => &mut s.local,
                                    api::FeedKind::Federated => &mut s.federated,
                                    api::FeedKind::Home => &mut s.home,
                                };
                                if more {
                                    let before = list.len();
                                    let hit_cap = before >= MAX_FEED;
                                    for p in posts {
                                        if !list.iter().any(|x| x.entry_id == p.entry_id) && list.len() < MAX_FEED {
                                            list.push(p);
                                        }
                                    }
                                    if hit_cap {
                                        notice = Some(tr("Reached post limit"));
                                    } else if list.len() == before {
                                        notice = Some(tr("No older posts"));
                                    }
                                } else {
                                    *list = posts;
                                }
                            }
                            Err(e) => notice = Some(e),
                        }
                    });
                    if let Some(ui) = crate::controller::ui_handle() {
                        if let Some(m) = notice {
                            toast(&ui, &m);
                        }
                        push_state(&ui);
                    }
                    queue_avatars(avs);
                });
            }
            _ => {
                let _ = slint::invoke_from_event_loop(|| {
                    ST.with(|st| { st.borrow_mut().loading = false; });
                    if let Some(ui) = crate::controller::ui_handle() {
                        push_state(&ui);
                    }
                });
            }
        }
    });
}

fn find_post(id: &str) -> Option<Post> {
    ST.with(|st| {
        let s = st.borrow();
        s.home
            .iter()
            .chain(s.local.iter())
            .chain(s.federated.iter())
            .chain(s.notifs.iter().filter_map(|n| n.post.as_ref()))
            .find(|p| p.id == id)
            .cloned()
    })
}

fn update_post(updated: &Post) {
    ST.with(|st| {
        let mut s = st.borrow_mut();
        let s = &mut *s;
        for p in s.home.iter_mut().chain(s.local.iter_mut()).chain(s.federated.iter_mut()) {
            if p.id == updated.id {
                p.favourited = updated.favourited;
                p.reblogged = updated.reblogged;
                p.bookmarked = updated.bookmarked;
                p.favourites_count = updated.favourites_count;
                p.reblogs_count = updated.reblogs_count;
                p.replies_count = updated.replies_count;
            }
        }
        if let Some(d) = &mut s.detail {
            if d.id == updated.id {
                d.favourited = updated.favourited;
                d.reblogged = updated.reblogged;
                d.bookmarked = updated.bookmarked;
                d.favourites_count = updated.favourites_count;
                d.reblogs_count = updated.reblogs_count;
                d.replies_count = updated.replies_count;
            }
        }
    });
}

fn open_detail(ui: &Win, id: &str) {
    let Some(post) = find_post(id) else { return };
    let (gen, media_list, demo) = ST.with(|st| {
        let mut s = st.borrow_mut();
        s.detail_gen = s.detail_gen.wrapping_add(1);
        s.detail_imgs = vec![None; post.media.len()];
        let list = post.media.clone();
        s.detail = Some(post);
        (s.detail_gen, list, s.demo)
    });
    push_state(ui);

    if demo || media_list.is_empty() || !net_ok() {
        return;
    }
    let screen_w = HOST.get().map(|h| (h.screen_px_w)(ui)).unwrap_or(model::DEFAULT_SCREEN_W);
    let max_w = attach_max_w(screen_w);
    std::thread::spawn(move || {
        for (idx, m) in media_list.into_iter().enumerate() {
            if standby() {
                break;
            }
            let res = media::fetch_attachment(&m.preview_url, &m.url, max_w);
            let _ = slint::invoke_from_event_loop(move || {
                let changed = ST.with(|st| {
                    let mut s = st.borrow_mut();
                    if s.detail_gen != gen {
                        return false;
                    }
                    if let (Ok(buf), Some(slot)) = (res, s.detail_imgs.get_mut(idx)) {
                        *slot = Some(rgba_to_slint(&buf));
                        return true;
                    }
                    false
                });
                if changed {
                    if let Some(ui) = crate::controller::ui_handle() {
                        push_state(&ui);
                    }
                }
            });
        }
    });
}

fn close_detail(ui: &Win) {
    ST.with(|st| {
        let mut s = st.borrow_mut();
        s.detail_gen = s.detail_gen.wrapping_add(1);
        s.detail = None;
        // Free decoded attachment images immediately so RAM returns right away.
        s.detail_imgs.clear();
    });
    push_state(ui);
}

fn start_browser_login(ui: &Win, raw_instance: &str) {
    if !net_ok() {
        toast(ui, &tr("Network permission is off for Fedi"));
        return;
    }
    let instance = match api::normalize_instance(raw_instance) {
        Ok(i) => i,
        Err(e) => {
            toast(ui, &e);
            return;
        }
    };
    let g = ui.global::<crate::FediG>();
    g.set_login_busy(true);
    g.set_login_error("".into());
    std::thread::spawn(move || {
        let res = api::register_app(&instance);
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = crate::controller::ui_handle() else { return };
            let g = ui.global::<crate::FediG>();
            g.set_login_busy(false);
            match res {
                Ok((client_id, client_secret)) => {
                    let state = api::random_state();
                    vault_set("fedi:instance", Some(&instance));
                    vault_set("fedi:client_id", Some(&client_id));
                    vault_set("fedi:client_secret", Some(&client_secret));
                    vault_set("fedi:oauth_state", Some(&state));
                    let auth_url = api::authorize_url(&instance, &client_id, &state);
                    g.set_login_error("".into());
                    toast(&ui, &tr("Continue sign-in in the browser"));
                    if let Some(h) = HOST.get() {
                        (h.open_url)(&ui, &auth_url);
                    }
                }
                Err(e) => {
                    g.set_login_error(e.into());
                }
            }
        });
    });
}

fn finish_token_login(ui: &Win, raw_instance: &str, raw_token: &str) {
    if !net_ok() {
        toast(ui, &tr("Network permission is off for Fedi"));
        return;
    }
    let instance = match api::normalize_instance(raw_instance) {
        Ok(i) => i,
        Err(e) => {
            toast(ui, &e);
            return;
        }
    };
    let token = raw_token.trim().to_string();
    if token.is_empty() {
        toast(ui, &tr("Paste an access token first"));
        return;
    }
    let g = ui.global::<crate::FediG>();
    g.set_login_busy(true);
    std::thread::spawn(move || {
        let res = api::verify_credentials(&instance, &token);
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = crate::controller::ui_handle() else { return };
            let g = ui.global::<crate::FediG>();
            g.set_login_busy(false);
            match res {
                Ok((acct, display_name)) => {
                    let sess = Session { instance, client_id: String::new(), client_secret: String::new(), token, acct, display_name };
                    save_session(&sess);
                    ST.with(|st| {
                        let mut s = st.borrow_mut();
                        s.session = sess;
                        s.tab = 0;
                        s.home.clear();
                        s.local.clear();
                        s.federated.clear();
                        s.notifs.clear();
                    });
                    g.set_login_error("".into());
                    push_state(&ui);
                    refresh(&ui, false);
                }
                Err(e) => g.set_login_error(e.into()),
            }
        });
    });
}

/// Handle `cheip-fedi://oauth?code=...&state=...` redirected from `cheip-web`.
pub fn on_oauth_callback(ui: &Win, uri: &str) {
    if let Some(h) = HOST.get() {
        (h.raise)(ui);
    }
    let expected = vault_get("fedi:oauth_state").unwrap_or_default();
    let code = match api::parse_oauth_callback(uri, &expected) {
        Ok(c) => c,
        Err(e) => {
            ui.global::<crate::FediG>().set_login_error(e.clone().into());
            toast(ui, &e);
            return;
        }
    };
    vault_set("fedi:oauth_state", None);
    let instance = vault_get("fedi:instance").unwrap_or_default();
    let client_id = vault_get("fedi:client_id").unwrap_or_default();
    let client_secret = vault_get("fedi:client_secret").unwrap_or_default();
    if instance.is_empty() || client_id.is_empty() || client_secret.is_empty() {
        toast(ui, &tr("Sign-in session expired. Please try again"));
        return;
    }
    let g = ui.global::<crate::FediG>();
    g.set_login_busy(true);
    std::thread::spawn(move || {
        let res = api::exchange_token(&instance, &client_id, &client_secret, &code)
            .and_then(|token| api::verify_credentials(&instance, &token).map(|acct| (token, acct)));
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = crate::controller::ui_handle() else { return };
            let g = ui.global::<crate::FediG>();
            g.set_login_busy(false);
            match res {
                Ok((token, (acct, display_name))) => {
                    let sess = Session { instance, client_id, client_secret, token, acct, display_name };
                    save_session(&sess);
                    ST.with(|st| {
                        let mut s = st.borrow_mut();
                        s.session = sess;
                        s.tab = 0;
                        s.home.clear();
                        s.local.clear();
                        s.federated.clear();
                        s.notifs.clear();
                    });
                    g.set_login_error("".into());
                    toast(&ui, &tr("Signed in"));
                    push_state(&ui);
                    refresh(&ui, false);
                }
                Err(e) => {
                    g.set_login_error(e.clone().into());
                    toast(&ui, &e);
                }
            }
        });
    });
}

fn do_action(ui: &Win, id: &str, kind: &str) {
    let Some(post) = find_post(id) else { return };
    let (sess, demo) = ST.with(|st| {
        let s = st.borrow();
        (s.session.clone(), s.demo)
    });
    if demo {
        let mut p = post;
        match kind {
            "fav" => {
                p.favourited = !p.favourited;
                p.favourites_count = if p.favourited { p.favourites_count + 1 } else { p.favourites_count.saturating_sub(1) };
            }
            "boost" => {
                p.reblogged = !p.reblogged;
                p.reblogs_count = if p.reblogged { p.reblogs_count + 1 } else { p.reblogs_count.saturating_sub(1) };
            }
            "bookmark" => p.bookmarked = !p.bookmarked,
            _ => {}
        }
        update_post(&p);
        push_state(ui);
        return;
    }
    if !net_ok() || !sess.signed_in() {
        return;
    }
    let endpoint = match kind {
        "fav" => if post.favourited { "unfavourite" } else { "favourite" },
        "boost" => if post.reblogged { "unreblog" } else { "reblog" },
        "bookmark" => if post.bookmarked { "unbookmark" } else { "bookmark" },
        _ => return,
    };
    let pid = post.id.clone();
    std::thread::spawn(move || {
        let res = api::set_action(&sess.instance, &sess.token, &pid, endpoint);
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = crate::controller::ui_handle() else { return };
            match res {
                Ok(p) => {
                    update_post(&p);
                    push_state(&ui);
                }
                Err(e) => toast(&ui, &e),
            }
        });
    });
}

pub fn wire(ui: &Win) {
    let g = ui.global::<crate::FediG>();
    g.on_opened(|| {
        let Some(ui) = crate::controller::ui_handle() else { return };
        let empty_signed_in = ST.with(|st| {
            let mut s = st.borrow_mut();
            if s.demo {
                return false;
            }
            if !s.session.signed_in() {
                s.session = load_session();
            }
            s.session.signed_in() && s.home.is_empty()
        });
        push_state(&ui);
        if empty_signed_in {
            refresh(&ui, false);
        }
    });
    g.on_select_tab(|tab| {
        let Some(ui) = crate::controller::ui_handle() else { return };
        let need_fetch = ST.with(|st| {
            let mut s = st.borrow_mut();
            s.tab = tab;
            !s.demo && s.session.signed_in() && match tab {
                0 => s.home.is_empty(),
                1 => s.local.is_empty(),
                2 => s.federated.is_empty(),
                3 => s.notifs.is_empty(),
                _ => false,
            }
        });
        push_state(&ui);
        if need_fetch {
            refresh(&ui, false);
        }
    });
    g.on_refresh(|| {
        if let Some(ui) = crate::controller::ui_handle() {
            refresh(&ui, false);
        }
    });
    g.on_load_more(|| {
        if let Some(ui) = crate::controller::ui_handle() {
            refresh(&ui, true);
        }
    });
    g.on_open_post(|id| {
        if let Some(ui) = crate::controller::ui_handle() {
            open_detail(&ui, id.as_str());
        }
    });
    g.on_close_detail(|| {
        if let Some(ui) = crate::controller::ui_handle() {
            close_detail(&ui);
        }
    });
    g.on_open_link(|url| {
        if let Some(ui) = crate::controller::ui_handle() {
            if let Some(h) = HOST.get() {
                (h.open_url)(&ui, url.as_str());
            }
        }
    });
    g.on_copy_text(|text| {
        if let Some(h) = HOST.get() {
            (h.copy)(text.as_str());
        }
        if let Some(ui) = crate::controller::ui_handle() {
            toast(&ui, &tr("Link copied"));
        }
    });
    g.on_download_media(|url| {
        if !net_ok() {
            if let Some(ui) = crate::controller::ui_handle() {
                toast(&ui, &tr("Network permission is off for Fedi"));
            }
            return;
        }
        let u = url.to_string();
        let Some(dir) = HOST.get().map(|h| (h.downloads_dir)()) else { return };
        if let Some(ui) = crate::controller::ui_handle() {
            toast(&ui, &tr("Downloading…"));
        }
        std::thread::spawn(move || {
            let res = media::download_to_dir(&u, &dir);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = crate::controller::ui_handle() {
                    match res {
                        Ok(p) => {
                            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("image");
                            toast(&ui, &format!("{}: {name}", tr("Saved to Downloads")));
                        }
                        Err(e) => toast(&ui, &e),
                    }
                }
            });
        });
    });
    g.on_action(|id, kind| {
        if let Some(ui) = crate::controller::ui_handle() {
            do_action(&ui, id.as_str(), kind.as_str());
        }
    });
    g.on_open_compose(|reply_id, author| {
        let Some(ui) = crate::controller::ui_handle() else { return };
        ST.with(|st| {
            let mut s = st.borrow_mut();
            s.reply_to_id = reply_id.to_string();
            s.reply_to_author = author.to_string();
        });
        let g = ui.global::<crate::FediG>();
        g.set_reply_author(author);
        g.set_compose_text(SharedString::default());
        g.set_compose_cw(SharedString::default());
        g.set_composing(true);
    });
    g.on_submit_post(|| {
        let Some(ui) = crate::controller::ui_handle() else { return };
        let g = ui.global::<crate::FediG>();
        let text = g.get_compose_text().to_string();
        let cw = g.get_compose_cw().to_string();
        if text.trim().is_empty() {
            toast(&ui, &tr("Write something first"));
            return;
        }
        let (sess, reply_to, demo) = ST.with(|st| {
            let s = st.borrow();
            (s.session.clone(), (!s.reply_to_id.is_empty()).then(|| s.reply_to_id.clone()), s.demo)
        });
        if demo {
            g.set_composing(false);
            toast(&ui, &tr("Posted"));
            return;
        }
        if !net_ok() || !sess.signed_in() {
            return;
        }
        g.set_compose_busy(true);
        std::thread::spawn(move || {
            let res = api::post_status(&sess.instance, &sess.token, &text, &cw, reply_to.as_deref());
            let _ = slint::invoke_from_event_loop(move || {
                let Some(ui) = crate::controller::ui_handle() else { return };
                let g = ui.global::<crate::FediG>();
                g.set_compose_busy(false);
                match res {
                    Ok(p) => {
                        g.set_composing(false);
                        ST.with(|st| {
                            st.borrow_mut().home.insert(0, p);
                        });
                        toast(&ui, &tr("Posted"));
                        push_state(&ui);
                    }
                    Err(e) => toast(&ui, &e),
                }
            });
        });
    });
    g.on_login_browser(|inst| {
        if let Some(ui) = crate::controller::ui_handle() {
            start_browser_login(&ui, inst.as_str());
        }
    });
    g.on_login_token(|inst, tok| {
        if let Some(ui) = crate::controller::ui_handle() {
            finish_token_login(&ui, inst.as_str(), tok.as_str());
        }
    });
    g.on_sign_out(|| {
        let Some(ui) = crate::controller::ui_handle() else { return };
        let sess = ST.with(|st| st.borrow().session.clone());
        forget();
        std::thread::spawn(move || {
            api::revoke_token(&sess.instance, &sess.client_id, &sess.client_secret, &sess.token);
        });
        push_state(&ui);
        toast(&ui, &tr("Signed out"));
    });
}

/// Sample posts and screens for `cheip-screens` (`CHEIP_ONLY=fedi`).
pub fn demo(ui: &Win, mode: &str) {
    let mut sample_img_buf = media::RgbaImageBuf { w: 320, h: 180, pixels: vec![0; 320 * 180 * 4] };
    for y in 0..180u32 {
        for x in 0..320u32 {
            let i = ((y * 320 + x) * 4) as usize;
            sample_img_buf.pixels[i] = (40 + x * 180 / 320) as u8;
            sample_img_buf.pixels[i + 1] = (90 + y * 130 / 180) as u8;
            sample_img_buf.pixels[i + 2] = 185;
            sample_img_buf.pixels[i + 3] = 255;
        }
    }
    let sample_img = rgba_to_slint(&sample_img_buf);

    let posts = vec![
        Post {
            entry_id: "1".into(),
            id: "1".into(),
            url: "https://mastodon.social/@alice/1".into(),
            author_name: "Alice".into(),
            author_acct: "alice@mastodon.social".into(),
            cw: String::new(),
            text: "Testing a super light Slint Mastodon client on a 1 GB phone!\n\nFixed-height timeline rows, 32px avatars, and links extracted into the detail modal make scrolling instant.\n\nRead more at https://cheipstudio.org and https://slint.dev.".into(),
            preview: "Testing a super light Slint Mastodon client on a 1 GB phone! Fixed-height timeline rows, 32px avatars, and links extracted…".into(),
            time_short: "4m".into(),
            time_full: "2027-01-02 22:45".into(),
            links: vec![
                LinkItem { label: "cheipstudio.org".into(), url: "https://cheipstudio.org".into() },
                LinkItem { label: "slint.dev".into(), url: "https://slint.dev".into() },
            ],
            media: vec![MediaItem {
                id: "m1".into(),
                kind: "image".into(),
                url: "https://example.org/photo.jpg".into(),
                preview_url: "https://example.org/photo-small.jpg".into(),
                alt: "Evening gradient test photo".into(),
            }],
            replies_count: 3,
            reblogs_count: 7,
            favourites_count: 18,
            favourited: true,
            ..Default::default()
        },
        Post {
            entry_id: "2".into(),
            id: "2".into(),
            booster_name: "Kenji".into(),
            author_name: "Mina".into(),
            author_acct: "mina@fedibird.com".into(),
            text: "Web 1.0 clients like brutaldon are surprisingly snappy on old hardware.".into(),
            preview: "Web 1.0 clients like brutaldon are surprisingly snappy on old hardware.".into(),
            time_short: "28m".into(),
            time_full: "2027-01-02 22:21".into(),
            replies_count: 1,
            reblogs_count: 4,
            favourites_count: 9,
            reblogged: true,
            ..Default::default()
        },
        Post {
            entry_id: "3".into(),
            id: "3".into(),
            author_name: "Sora".into(),
            author_acct: "sora@mstdn.jp".into(),
            cw: "Coffee photo".into(),
            text: "Late night espresso before debugging Wayland fences.".into(),
            preview: "CW: Coffee photo".into(),
            time_short: "2h".into(),
            time_full: "2027-01-02 20:50".into(),
            media: vec![
                MediaItem { id: "m2".into(), kind: "image".into(), url: "https://example.org/1.jpg".into(), preview_url: "https://example.org/1s.jpg".into(), alt: "Espresso".into() },
                MediaItem { id: "m3".into(), kind: "image".into(), url: "https://example.org/2.jpg".into(), preview_url: "https://example.org/2s.jpg".into(), alt: "Desk".into() },
            ],
            is_reply: true,
            ..Default::default()
        },
    ];
    let notifs = vec![
        NotifItem {
            id: "n1".into(),
            kind: "mention".into(),
            actor_name: "Alice".into(),
            time_short: "4m".into(),
            post: Some(posts[0].clone()),
            ..Default::default()
        },
        NotifItem {
            id: "n2".into(),
            kind: "reblog".into(),
            actor_name: "Kenji".into(),
            time_short: "19m".into(),
            post: Some(posts[1].clone()),
            ..Default::default()
        },
    ];

    let g = ui.global::<crate::FediG>();
    g.set_composing(false);
    g.set_login_error("".into());
    g.set_login_busy(false);

    ST.with(|st| {
        let mut s = st.borrow_mut();
        s.demo = true;
        s.home = posts.clone();
        s.local = posts.clone();
        s.federated = posts.clone();
        s.notifs = notifs;
        s.detail = None;
        s.detail_imgs.clear();
        s.tab = 0;
        if mode == "login" {
            s.session = Session::default();
        } else {
            s.session = Session {
                instance: "https://mastodon.social".into(),
                token: "demo".into(),
                acct: "demo@mastodon.social".into(),
                display_name: "Demo".into(),
                ..Default::default()
            };
        }
        match mode {
            "detail" => {
                s.detail = Some(posts[0].clone());
                s.detail_imgs = vec![Some(sample_img)];
            }
            "notif" => s.tab = 3,
            "compose" => {
                g.set_reply_author("Alice".into());
                g.set_compose_text("Nice! Smooth on my phone too.".into());
                g.set_composing(true);
            }
            _ => {}
        }
    });
    push_state(ui);
}
