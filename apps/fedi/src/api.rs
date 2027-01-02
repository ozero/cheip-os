//! Mastodon-compatible REST API client and OAuth 2.0 browser-flow helpers.
//! Pure `ureq` + `serde_json` (no tokio), reusing existing shell dependencies.

use super::html::{decode_entities, format_time, html_to_plain_and_links, make_preview, safe_http_url};
use super::model::{AccountProfile, MediaItem, NotifItem, Post, MAX_FEED, MAX_NOTIFS, OAUTH_REDIRECT_URI, OAUTH_SCHEME};
use chrono::Utc;
use serde_json::Value;
use std::time::Duration;

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(12))
        .timeout_read(Duration::from_secs(20))
        .timeout_write(Duration::from_secs(15))
        .user_agent("CheipOS-Fedi/0.1")
        .build()
}

/// Normalize a user-typed instance host/URL to `https://host` (no trailing slash).
pub fn normalize_instance(input: &str) -> Result<String, String> {
    let raw = input.trim();
    if raw.is_empty() || raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("Enter a server address, e.g. mastodon.social".into());
    }
    let with_scheme = if raw.contains("://") {
        raw.to_string()
    } else {
        format!("https://{raw}")
    };
    let lower = with_scheme.to_ascii_lowercase();
    let (scheme, rest) = if let Some(r) = lower.strip_prefix("https://") {
        ("https://", &with_scheme[8..8 + r.len()])
    } else if let Some(r) = lower.strip_prefix("http://") {
        ("http://", &with_scheme[7..7 + r.len()])
    } else {
        return Err("Only https:// servers are supported".into());
    };
    let host = rest.split('/').next().unwrap_or("").trim();
    if host.is_empty() || !host.contains('.') && !host.starts_with("localhost") && !host.starts_with("127.") {
        return Err("Enter a valid server address, e.g. mastodon.social".into());
    }
    Ok(format!("{scheme}{host}").trim_end_matches('/').to_string())
}

/// Percent-encode a query component (RFC 3986 unreserved kept as-is).
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

/// Percent-decode an `application/x-www-form-urlencoded` query component.
pub fn url_decode(s: &str) -> String {
    let mut bytes = Vec::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                bytes.push(v);
                i += 3;
                continue;
            }
        } else if b[i] == b'+' {
            bytes.push(b' ');
            i += 1;
            continue;
        }
        bytes.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Generate a random 128-bit hex CSRF state value for OAuth.
pub fn random_state() -> String {
    let mut buf = [0u8; 16];
    let _ = getrandom::getrandom(&mut buf);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(32);
    for b in buf {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

/// Build the browser `/oauth/authorize` URL.
pub fn authorize_url(instance: &str, client_id: &str, state: &str) -> String {
    format!(
        "{instance}/oauth/authorize?client_id={}&scope={}&redirect_uri={}&response_type=code&state={}",
        url_encode(client_id),
        url_encode("read write"),
        url_encode(OAUTH_REDIRECT_URI),
        url_encode(state),
    )
}

/// Parse a `cheip-fedi://oauth?code=...&state=...` callback URI and verify `state`.
pub fn parse_oauth_callback(uri: &str, expected_state: &str) -> Result<String, String> {
    let raw = uri.trim();
    if raw.chars().any(|c| c.is_control()) {
        return Err("Invalid sign-in link".into());
    }
    let Some((scheme, rest)) = raw.split_once("://") else {
        return Err("Invalid sign-in link".into());
    };
    if !scheme.eq_ignore_ascii_case(OAUTH_SCHEME) {
        return Err("Unexpected sign-in scheme".into());
    }
    let query = rest.split_once('?').map(|(_, q)| q).unwrap_or("");
    let query = query.split('#').next().unwrap_or(query);
    let mut code = None;
    let mut state = None;
    let mut error = None;
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        match k {
            "code" => code = Some(url_decode(v)),
            "state" => state = Some(url_decode(v)),
            "error_description" | "error" => error = Some(url_decode(v)),
            _ => {}
        }
    }
    if let Some(err) = error {
        return Err(err);
    }
    if expected_state.is_empty() || state.as_deref() != Some(expected_state) {
        return Err("Sign-in verification failed. Please try again".into());
    }
    code.filter(|c| !c.is_empty()).ok_or_else(|| "Missing authorization code".into())
}

fn http_err(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(code, resp) => {
            if let Ok(v) = resp.into_json::<Value>() {
                if let Some(msg) = v.get("error").and_then(|x| x.as_str()) {
                    return format!("{msg} ({code})");
                }
            }
            format!("Server returned {code}")
        }
        ureq::Error::Transport(t) => t.message().map(|m| m.to_string()).unwrap_or_else(|| "Network error".into()),
    }
}

/// Register the app dynamically on the Mastodon-compatible instance.
pub fn register_app(instance: &str) -> Result<(String, String), String> {
    let url = format!("{instance}/api/v1/apps");
    let resp = agent()
        .post(&url)
        .send_json(serde_json::json!({
            "client_name": "Cheip OS Fedi",
            "redirect_uris": OAUTH_REDIRECT_URI,
            "scopes": "read write",
            "website": "https://cheipstudio.org",
        }))
        .map_err(http_err)?;
    let v: Value = resp.into_json().map_err(|e| e.to_string())?;
    let id = v.get("client_id").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).ok_or("Missing client_id")?;
    let secret = v.get("client_secret").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).ok_or("Missing client_secret")?;
    Ok((id.to_string(), secret.to_string()))
}

/// Exchange an OAuth authorization code for an access token.
pub fn exchange_token(instance: &str, client_id: &str, client_secret: &str, code: &str) -> Result<String, String> {
    let url = format!("{instance}/oauth/token");
    let resp = agent()
        .post(&url)
        .send_json(serde_json::json!({
            "client_id": client_id,
            "client_secret": client_secret,
            "redirect_uri": OAUTH_REDIRECT_URI,
            "grant_type": "authorization_code",
            "code": code,
            "scope": "read write",
        }))
        .map_err(http_err)?;
    let v: Value = resp.into_json().map_err(|e| e.to_string())?;
    v.get("access_token")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .ok_or_else(|| "Missing access_token".into())
}

/// Best-effort token revocation on logout.
pub fn revoke_token(instance: &str, client_id: &str, client_secret: &str, token: &str) {
    if instance.is_empty() || client_id.is_empty() || client_secret.is_empty() || token.is_empty() {
        return;
    }
    let url = format!("{instance}/oauth/revoke");
    let _ = agent().post(&url).send_json(serde_json::json!({
        "client_id": client_id,
        "client_secret": client_secret,
        "token": token,
    }));
}

fn auth_get(url: &str, token: &str) -> Result<Value, String> {
    let resp = agent()
        .get(url)
        .set("Authorization", &format!("Bearer {token}"))
        .call()
        .map_err(http_err)?;
    resp.into_json::<Value>().map_err(|e| e.to_string())
}

fn auth_post(url: &str, token: &str, body: Option<Value>) -> Result<Value, String> {
    let req = agent().post(url).set("Authorization", &format!("Bearer {token}"));
    let resp = match body {
        Some(b) => req.send_json(b),
        None => req.call(),
    }
    .map_err(http_err)?;
    resp.into_json::<Value>().map_err(|e| e.to_string())
}

/// Parse a Mastodon account JSON object into `AccountProfile`.
pub fn parse_account(v: &Value) -> Option<AccountProfile> {
    let acct = v.get("acct").and_then(|x| x.as_str()).unwrap_or("").to_string();
    if acct.is_empty() {
        return None;
    }
    let id = v.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let dn = v.get("display_name").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    let display_name = if dn.is_empty() { acct.clone() } else { decode_entities(&dn) };
    let avatar_url = v
        .get("avatar_static")
        .or_else(|| v.get("avatar"))
        .and_then(|x| x.as_str())
        .and_then(safe_http_url)
        .unwrap_or_default();
    let note_html = v.get("note").and_then(|x| x.as_str()).unwrap_or("");
    let (note, _) = html_to_plain_and_links(note_html);
    let url = v.get("url").and_then(|x| x.as_str()).and_then(safe_http_url).unwrap_or_default();
    Some(AccountProfile {
        id,
        acct,
        display_name,
        avatar_url,
        note,
        url,
        followers_count: v.get("followers_count").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
        following_count: v.get("following_count").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
        statuses_count: v.get("statuses_count").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
    })
}

/// Verify credentials and return the signed-in user's full profile.
pub fn verify_credentials(instance: &str, token: &str) -> Result<AccountProfile, String> {
    let v = auth_get(&format!("{instance}/api/v1/accounts/verify_credentials"), token)?;
    parse_account(&v).ok_or_else(|| "Invalid account response".into())
}

/// Fetch any user's profile by account ID.
pub fn fetch_account(instance: &str, token: &str, account_id: &str) -> Result<AccountProfile, String> {
    let url = format!("{instance}/api/v1/accounts/{}", url_encode(account_id));
    let v = auth_get(&url, token)?;
    parse_account(&v).ok_or_else(|| "Invalid account response".into())
}

/// Fetch posts authored by `account_id`.
pub fn fetch_account_statuses(instance: &str, token: &str, account_id: &str, max_id: Option<&str>) -> Result<Vec<Post>, String> {
    let mut url = format!("{instance}/api/v1/accounts/{}/statuses?limit=25", url_encode(account_id));
    if let Some(m) = max_id.filter(|s| !s.is_empty()) {
        url.push_str("&max_id=");
        url.push_str(&url_encode(m));
    }
    let v = auth_get(&url, token)?;
    Ok(parse_timeline(&v, Utc::now()))
}

fn pick_author(acct_val: &Value) -> (String, String, String, String) {
    let id = acct_val.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let acct = acct_val.get("acct").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let dn = acct_val.get("display_name").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    let name = if dn.is_empty() { acct.clone() } else { decode_entities(&dn) };
    let avatar = acct_val
        .get("avatar_static")
        .or_else(|| acct_val.get("avatar"))
        .and_then(|x| x.as_str())
        .and_then(safe_http_url)
        .unwrap_or_default();
    (id, name, acct, avatar)
}

/// Parse a Mastodon status JSON object into a `Post`.
pub fn parse_status(v: &Value, now: chrono::DateTime<Utc>) -> Option<Post> {
    let entry_id = v.get("id")?.as_str()?.to_string();
    let (booster_name, target) = if let Some(rb) = v.get("reblog").filter(|x| x.is_object()) {
        let (_, bn, _, _) = pick_author(v.get("account").unwrap_or(&Value::Null));
        (bn, rb)
    } else {
        (String::new(), v)
    };
    let id = target.get("id")?.as_str()?.to_string();
    let (author_id, author_name, author_acct, avatar_url) = pick_author(target.get("account").unwrap_or(&Value::Null));
    let cw = decode_entities(target.get("spoiler_text").and_then(|x| x.as_str()).unwrap_or("").trim());
    let content_html = target.get("content").and_then(|x| x.as_str()).unwrap_or("");
    let (text, links) = html_to_plain_and_links(content_html);
    let preview_src = if !cw.is_empty() { format!("CW: {cw}") } else { text.clone() };
    let preview = make_preview(&preview_src, 140);
    let (time_short, time_full) = format_time(target.get("created_at").and_then(|x| x.as_str()).unwrap_or(""), now);
    let url = target.get("url").and_then(|x| x.as_str()).and_then(safe_http_url).unwrap_or_default();
    let mut media = Vec::new();
    if let Some(arr) = target.get("media_attachments").and_then(|x| x.as_array()) {
        for m in arr.iter().take(4) {
            let murl = m.get("url").and_then(|x| x.as_str()).and_then(safe_http_url).unwrap_or_default();
            let purl = m.get("preview_url").and_then(|x| x.as_str()).and_then(safe_http_url).unwrap_or_else(|| murl.clone());
            if murl.is_empty() && purl.is_empty() {
                continue;
            }
            media.push(MediaItem {
                id: m.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                kind: m.get("type").and_then(|x| x.as_str()).unwrap_or("unknown").to_string(),
                url: murl,
                preview_url: purl,
                alt: m.get("description").and_then(|x| x.as_str()).unwrap_or("").trim().to_string(),
            });
        }
    }
    Some(Post {
        entry_id,
        id,
        url,
        author_id,
        author_name,
        author_acct,
        avatar_url,
        booster_name,
        cw,
        text,
        preview,
        time_short,
        time_full,
        links,
        media,
        replies_count: target.get("replies_count").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
        reblogs_count: target.get("reblogs_count").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
        favourites_count: target.get("favourites_count").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
        favourited: target.get("favourited").and_then(|x| x.as_bool()).unwrap_or(false),
        reblogged: target.get("reblogged").and_then(|x| x.as_bool()).unwrap_or(false),
        bookmarked: target.get("bookmarked").and_then(|x| x.as_bool()).unwrap_or(false),
        is_reply: target.get("in_reply_to_id").is_some_and(|x| !x.is_null()),
    })
}

pub fn parse_timeline(v: &Value, now: chrono::DateTime<Utc>) -> Vec<Post> {
    v.as_array()
        .map(|arr| arr.iter().filter_map(|item| parse_status(item, now)).take(MAX_FEED).collect())
        .unwrap_or_default()
}

pub fn parse_notifications(v: &Value, now: chrono::DateTime<Utc>) -> Vec<NotifItem> {
    v.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let id = item.get("id")?.as_str()?.to_string();
                    let kind = item.get("type").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    let (actor_id, actor_name, _actor_acct, avatar_url) = pick_author(item.get("account").unwrap_or(&Value::Null));
                    let created_at = item.get("created_at").and_then(|x| x.as_str()).unwrap_or("");
                    let (time_short, _) = format_time(created_at, now);
                    let post = item.get("status").filter(|x| x.is_object()).and_then(|s| parse_status(s, now));
                    Some(NotifItem { id, kind, actor_id, actor_name, avatar_url, time_short, post })
                })
                .take(MAX_NOTIFS)
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedKind {
    Home,
    Local,
    Federated,
}

pub fn fetch_timeline(instance: &str, token: &str, kind: FeedKind, max_id: Option<&str>) -> Result<Vec<Post>, String> {
    let mut url = match kind {
        FeedKind::Home => format!("{instance}/api/v1/timelines/home?limit=25"),
        FeedKind::Local => format!("{instance}/api/v1/timelines/public?local=true&limit=25"),
        FeedKind::Federated => format!("{instance}/api/v1/timelines/public?limit=25"),
    };
    if let Some(m) = max_id.filter(|s| !s.is_empty()) {
        url.push_str("&max_id=");
        url.push_str(&url_encode(m));
    }
    let v = auth_get(&url, token)?;
    Ok(parse_timeline(&v, Utc::now()))
}

pub fn fetch_notifications(instance: &str, token: &str, max_id: Option<&str>) -> Result<Vec<NotifItem>, String> {
    let mut url = format!("{instance}/api/v1/notifications?limit=25");
    if let Some(m) = max_id.filter(|s| !s.is_empty()) {
        url.push_str("&max_id=");
        url.push_str(&url_encode(m));
    }
    let v = auth_get(&url, token)?;
    Ok(parse_notifications(&v, Utc::now()))
}

pub fn set_action(instance: &str, token: &str, id: &str, action: &str) -> Result<Post, String> {
    let allowed = matches!(action, "favourite" | "unfavourite" | "reblog" | "unreblog" | "bookmark" | "unbookmark");
    if !allowed {
        return Err("Unsupported action".into());
    }
    let url = format!("{instance}/api/v1/statuses/{}/{action}", url_encode(id));
    let v = auth_post(&url, token, None)?;
    parse_status(&v, Utc::now()).ok_or_else(|| "Invalid status response".into())
}

pub fn post_status(instance: &str, token: &str, text: &str, cw: &str, reply_to: Option<&str>) -> Result<Post, String> {
    let url = format!("{instance}/api/v1/statuses");
    let mut body = serde_json::json!({ "status": text });
    if !cw.trim().is_empty() {
        body["spoiler_text"] = Value::String(cw.trim().to_string());
    }
    if let Some(rid) = reply_to.filter(|s| !s.is_empty()) {
        body["in_reply_to_id"] = Value::String(rid.to_string());
    }
    let v = auth_post(&url, token, Some(body))?;
    parse_status(&v, Utc::now()).ok_or_else(|| "Invalid status response".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_instance_urls() {
        assert_eq!(normalize_instance("mastodon.social").unwrap(), "https://mastodon.social");
        assert_eq!(normalize_instance(" https://mstdn.jp/some/path ").unwrap(), "https://mstdn.jp");
        assert!(normalize_instance("").is_err());
        assert!(normalize_instance("ftp://example.com").is_err());
        assert!(normalize_instance("not a host").is_err());
    }

    #[test]
    fn oauth_url_and_callback_validation() {
        let url = authorize_url("https://mastodon.social", "abc 123", "stateXYZ");
        assert!(url.contains("client_id=abc%20123"));
        assert!(url.contains("redirect_uri=cheip-fedi%3A%2F%2Foauth"));
        assert!(url.contains("state=stateXYZ"));

        assert_eq!(parse_oauth_callback("cheip-fedi://oauth?code=tok%2B1&state=stateXYZ", "stateXYZ").unwrap(), "tok+1");
        assert!(parse_oauth_callback("cheip-fedi://oauth?code=tok&state=WRONG", "stateXYZ").is_err());
        assert!(parse_oauth_callback("https://evil.example/?code=tok&state=stateXYZ", "stateXYZ").is_err());
        assert!(parse_oauth_callback("cheip-fedi://oauth?error=access_denied&state=stateXYZ", "stateXYZ").is_err());
    }

    #[test]
    fn parses_reblog_and_media_and_cw() {
        let sample: Value = serde_json::from_str(
            r#"{
                "id": "999",
                "account": { "acct": "booster", "display_name": "Booster" },
                "reblog": {
                    "id": "123",
                    "url": "https://example.org/@alice/123",
                    "created_at": "2027-01-02T11:50:00Z",
                    "spoiler_text": "Spoilers",
                    "content": "<p>Hello <a href=\"https://rust-lang.org\">rust-lang.org</a></p>",
                    "in_reply_to_id": "100",
                    "replies_count": 2,
                    "reblogs_count": 5,
                    "favourites_count": 10,
                    "favourited": true,
                    "reblogged": false,
                    "bookmarked": false,
                    "account": { "acct": "alice", "display_name": "Alice &amp; Bob", "avatar_static": "https://example.org/av.png" },
                    "media_attachments": [
                        { "id": "m1", "type": "image", "url": "https://example.org/full.jpg", "preview_url": "https://example.org/small.jpg", "description": "A cat" }
                    ]
                }
            }"#,
        )
        .unwrap();
        let now = chrono::DateTime::parse_from_rfc3339("2027-01-02T12:00:00Z").unwrap().with_timezone(&Utc);
        let p = parse_status(&sample, now).unwrap();
        assert_eq!(p.entry_id, "999");
        assert_eq!(p.id, "123");
        assert_eq!(p.booster_name, "Booster");
        assert_eq!(p.author_name, "Alice & Bob");
        assert_eq!(p.cw, "Spoilers");
        assert!(p.preview.starts_with("CW: Spoilers"));
        assert!(p.is_reply);
        assert!(p.favourited);
        assert_eq!(p.links.len(), 1);
        assert_eq!(p.media.len(), 1);
        assert_eq!(p.media[0].preview_url, "https://example.org/small.jpg");
        assert_eq!(p.media[0].url, "https://example.org/full.jpg");
        assert_eq!(p.time_short, "10m");
    }

    #[test]
    fn parses_account_profile_with_html_bio() {
        let sample: Value = serde_json::from_str(
            r#"{
                "id": "42",
                "acct": "alice",
                "display_name": "Alice &amp; Co",
                "avatar_static": "https://example.org/a.png",
                "note": "<p>Hello<br/>Rust &lt;3</p>",
                "url": "https://example.org/@alice",
                "followers_count": 120,
                "following_count": 45,
                "statuses_count": 300
            }"#,
        )
        .unwrap();
        let a = parse_account(&sample).unwrap();
        assert_eq!(a.id, "42");
        assert_eq!(a.display_name, "Alice & Co");
        assert_eq!(a.note, "Hello\nRust <3");
        assert_eq!((a.followers_count, a.following_count, a.statuses_count), (120, 45, 300));
    }
}
