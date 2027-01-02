//! Core data types and limits for Fedi (lightweight Mastodon / ActivityPub client).

/// Maximum posts kept in memory for each timeline tab.
pub const MAX_FEED: usize = 60;
/// Maximum notifications kept in memory.
pub const MAX_NOTIFS: usize = 40;
/// Fixed width/height cap for avatar images handed to the UI (32x32 RGBA = 4 KB).
pub const AVATAR_PX: u32 = 32;
/// Hard ceiling for attachment image width handed to the UI (clamped further by screen width).
pub const MAX_ATTACH_W: u32 = 640;
/// Fallback screen width in pixels if window size isn't known yet.
pub const DEFAULT_SCREEN_W: u32 = 480;
/// Maximum number of decoded 32px avatars kept in memory.
pub const AVATAR_CACHE_ITEMS: usize = 64;
/// Maximum total bytes kept in the avatar disk cache.
pub const AVATAR_DISK_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// Custom URI scheme used by Cheip Web to hand OAuth callbacks back to this app.
pub const OAUTH_SCHEME: &str = "cheip-fedi";
pub const OAUTH_REDIRECT_URI: &str = "cheip-fedi://oauth";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkItem {
    pub label: String,
    pub url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaItem {
    pub id: String,
    /// Kind: "image", "gifv", "video", "audio", "unknown".
    pub kind: String,
    /// Original full-size URL (used for download only, never decoded in the UI).
    pub url: String,
    /// Smaller preview URL preferred for modal display.
    pub preview_url: String,
    pub alt: String,
}

#[derive(Clone, Debug, Default)]
pub struct Post {
    /// Status ID of the timeline entry itself (for pagination max_id).
    pub entry_id: String,
    /// Target status ID (for boosts, this is the original boosted post's ID).
    pub id: String,
    pub url: String,
    pub author_id: String,
    pub author_name: String,
    pub author_acct: String,
    pub avatar_url: String,
    /// Non-empty when this entry is a boost / reblog.
    pub booster_name: String,
    /// Content warning / spoiler text; non-empty means CW is set.
    pub cw: String,
    /// Plain-text body (newlines preserved, HTML tags stripped).
    pub text: String,
    /// Compact preview for fixed-height TL rows (single/few lines, no excess whitespace).
    pub preview: String,
    /// Short relative time for TL rows ("5m", "2h", "3d", "01/02").
    pub time_short: String,
    /// Full local timestamp for the detail modal ("2027-01-02 22:30").
    pub time_full: String,
    pub links: Vec<LinkItem>,
    pub media: Vec<MediaItem>,
    pub replies_count: u32,
    pub reblogs_count: u32,
    pub favourites_count: u32,
    pub favourited: bool,
    pub reblogged: bool,
    pub bookmarked: bool,
    pub is_reply: bool,
}

#[derive(Clone, Debug, Default)]
pub struct NotifItem {
    pub id: String,
    /// "mention", "favourite", "reblog", "follow", "poll", "status", "update", ...
    pub kind: String,
    pub actor_id: String,
    pub actor_name: String,
    pub avatar_url: String,
    pub time_short: String,
    /// Optional associated status (for mention, fav, boost, etc.).
    pub post: Option<Post>,
}

#[derive(Clone, Debug, Default)]
pub struct AccountProfile {
    pub id: String,
    pub acct: String,
    pub display_name: String,
    pub avatar_url: String,
    pub note: String,
    pub url: String,
    pub followers_count: u32,
    pub following_count: u32,
    pub statuses_count: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Session {
    pub instance: String,
    pub client_id: String,
    pub client_secret: String,
    pub token: String,
    pub account_id: String,
    pub acct: String,
    pub display_name: String,
}

impl Session {
    pub fn signed_in(&self) -> bool {
        !self.instance.is_empty() && !self.token.is_empty()
    }
}

/// Compute the target attachment resize cap: `min(640, screen_px_width)`.
pub fn attach_max_w(screen_px_w: u32) -> u32 {
    let w = if screen_px_w == 0 { DEFAULT_SCREEN_W } else { screen_px_w };
    w.min(MAX_ATTACH_W).max(160)
}

/// Compute scaled `(w, h)` fitting within `max_w x max_h` without upscaling.
pub fn fit_size(src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if src_w == 0 || src_h == 0 || max_w == 0 || max_h == 0 {
        return (1, 1);
    }
    if src_w <= max_w && src_h <= max_h {
        return (src_w, src_h);
    }
    let sx = max_w as f64 / src_w as f64;
    let sy = max_h as f64 / src_h as f64;
    let s = sx.min(sy);
    (((src_w as f64 * s).round() as u32).max(1), ((src_h as f64 * s).round() as u32).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attach_width_clamps_to_screen_and_640() {
        assert_eq!(attach_max_w(0), 480);
        assert_eq!(attach_max_w(360), 360);
        assert_eq!(attach_max_w(480), 480);
        assert_eq!(attach_max_w(720), 640);
        assert_eq!(attach_max_w(1080), 640);
        assert_eq!(attach_max_w(100), 160);
    }

    #[test]
    fn fit_size_preserves_aspect_without_upscale() {
        assert_eq!(fit_size(24, 24, 32, 32), (24, 24));
        assert_eq!(fit_size(128, 64, 32, 32), (32, 16));
        assert_eq!(fit_size(1600, 900, 480, 960), (480, 270));
        assert_eq!(fit_size(900, 1800, 480, 960), (480, 960));
    }
}
