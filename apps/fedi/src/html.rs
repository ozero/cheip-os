//! Lightweight HTML fragment -> plain text + extracted HTTP(S) links converter
//! and ISO-8601 timestamp formatter for Mastodon / ActivityPub statuses.

use super::model::LinkItem;
use chrono::{DateTime, Local, Utc};
use std::collections::HashSet;

/// Only allow http:// and https:// links in the extracted links list.
pub fn safe_http_url(url: &str) -> Option<String> {
    let u = url.trim();
    if u.is_empty() || u.len() > 2048 || u.chars().any(|c| c.is_control()) {
        return None;
    }
    let lower = u.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        Some(u.to_string())
    } else {
        None
    }
}

/// Decode common named and numeric HTML entities.
pub fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        if let Some(semi) = rest.as_bytes()[..rest.len().min(12)].iter().position(|&b| b == b';') {
            let ent = &rest[1..semi];
            let decoded: Option<char> = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32),
                _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &rest[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

/// Extract an attribute value (like `href`) from the inside of an HTML start tag.
fn extract_attr(tag_inner: &str, name: &str) -> Option<String> {
    let lower = tag_inner.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let nbytes = name.as_bytes();
    let mut i = 0;
    while i + nbytes.len() <= bytes.len() {
        let boundary = i == 0 || bytes[i - 1].is_ascii_whitespace();
        if boundary && &bytes[i..i + nbytes.len()] == nbytes {
            let mut j = i + nbytes.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'=' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j >= bytes.len() {
                    return None;
                }
                let q = bytes[j];
                let raw = if q == b'"' || q == b'\'' {
                    let start = j + 1;
                    let end = tag_inner[start..].find(q as char)? + start;
                    &tag_inner[start..end]
                } else {
                    let start = j;
                    let end = tag_inner[start..].find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/').map(|p| start + p).unwrap_or(tag_inner.len());
                    &tag_inner[start..end]
                };
                return Some(decode_entities(raw));
            }
        }
        i += 1;
    }
    None
}

/// Short readable label when an anchor has no usable label text.
fn fallback_label(url: &str) -> String {
    let s = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or(url);
    if s.chars().count() > 42 {
        let t: String = s.chars().take(41).collect();
        format!("{t}…")
    } else {
        s.to_string()
    }
}

/// Convert a Mastodon HTML content fragment into `(plain_text, links)`.
/// Paragraphs become blank-line breaks, `<br>` becomes `\n`, links are
/// collected once per unique `http`/`https` URL.
pub fn html_to_plain_and_links(html: &str) -> (String, Vec<LinkItem>) {
    let mut text = String::with_capacity(html.len());
    let mut links: Vec<LinkItem> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut cur_href: Option<String> = None;
    let mut cur_label = String::new();
    let mut rest = html;

    while let Some(lt) = rest.find('<') {
        let chunk = decode_entities(&rest[..lt]);
        text.push_str(&chunk);
        if cur_href.is_some() {
            cur_label.push_str(&chunk);
        }
        let after = &rest[lt + 1..];
        let Some(gt) = after.find('>') else {
            // Unclosed tag: treat as literal text
            text.push('<');
            text.push_str(&decode_entities(after));
            rest = "";
            break;
        };
        let raw_tag = after[..gt].trim();
        let lower = raw_tag.to_ascii_lowercase();
        let tag_name: String = lower.trim_start_matches('/').split(|c: char| c.is_ascii_whitespace() || c == '/').next().unwrap_or("").to_string();
        let is_close = lower.starts_with('/');

        match (is_close, tag_name.as_str()) {
            (false, "br") => {
                text.push('\n');
            }
            (true, "p") | (true, "div") | (true, "li") | (true, "blockquote") => {
                if !text.ends_with("\n\n") && !text.is_empty() {
                    if text.ends_with('\n') {
                        text.push('\n');
                    } else {
                        text.push_str("\n\n");
                    }
                }
            }
            (false, "li") => {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str("• ");
            }
            (false, "a") => {
                if let Some(href) = extract_attr(raw_tag, "href").and_then(|u| safe_http_url(&u)) {
                    cur_href = Some(href);
                    cur_label.clear();
                }
            }
            (true, "a") => {
                if let Some(url) = cur_href.take() {
                    if seen.insert(url.clone()) {
                        let clean = cur_label.split_whitespace().collect::<Vec<_>>().join(" ");
                        let label = if clean.is_empty() { fallback_label(&url) } else { clean };
                        links.push(LinkItem { label, url });
                    }
                    cur_label.clear();
                }
            }
            _ => {}
        }
        rest = &after[gt + 1..];
    }
    if !rest.is_empty() {
        let chunk = decode_entities(rest);
        text.push_str(&chunk);
        if cur_href.is_some() {
            cur_label.push_str(&chunk);
        }
    }
    if let Some(url) = cur_href.take() {
        if seen.insert(url.clone()) {
            let clean = cur_label.split_whitespace().collect::<Vec<_>>().join(" ");
            let label = if clean.is_empty() { fallback_label(&url) } else { clean };
            links.push(LinkItem { label, url });
        }
    }

    // Collapse trailing whitespace on each line and limit consecutive blank lines to 1.
    let mut normalized = String::with_capacity(text.len());
    let mut blank_run = 0u32;
    for line in text.replace('\r', "").split('\n') {
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            if !normalized.is_empty() && blank_run == 0 {
                normalized.push('\n');
                blank_run = 1;
            }
        } else {
            if !normalized.is_empty() {
                normalized.push('\n');
            }
            normalized.push_str(trimmed);
            blank_run = 0;
        }
    }
    (normalized.trim().to_string(), links)
}

/// Build a compact single-paragraph preview for fixed-height TL rows.
pub fn make_preview(plain: &str, max_chars: usize) -> String {
    let flat = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        flat
    } else {
        let mut s: String = flat.chars().take(max_chars.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

/// Format an ISO-8601 timestamp into `(short_relative, full_local)`.
pub fn format_time(iso: &str, now: DateTime<Utc>) -> (String, String) {
    let Ok(parsed) = DateTime::parse_from_rfc3339(iso) else {
        return (String::new(), iso.to_string());
    };
    let utc = parsed.with_timezone(&Utc);
    let local = parsed.with_timezone(&Local);
    let full = local.format("%Y-%m-%d %H:%M").to_string();
    let diff = now.signed_duration_since(utc).num_seconds();
    let short = if diff < 60 {
        "now".to_string()
    } else if diff < 3600 {
        format!("{}m", diff / 60)
    } else if diff < 86400 {
        format!("{}h", diff / 3600)
    } else if diff < 86400 * 7 {
        format!("{}d", diff / 86400)
    } else {
        local.format("%m/%d").to_string()
    };
    (short, full)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_paragraphs_entities_and_links() {
        let html = r#"<p>Hello &amp; welcome!<br/>Check <a href="https://example.com/a?x=1&amp;y=2"><span>example.com/</span>a</a> and <a href="https://example.com/a?x=1&amp;y=2">dup</a></p><p>Bad: <a href="javascript:alert(1)">nope</a></p><p>Tag <a href="https://mastodon.social/tags/rust">#rust</a> &lt;3</p>"#;
        let (text, links) = html_to_plain_and_links(html);
        assert_eq!(text, "Hello & welcome!\nCheck example.com/a and dup\n\nBad: nope\n\nTag #rust <3");
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].url, "https://example.com/a?x=1&y=2");
        assert_eq!(links[0].label, "example.com/a");
        assert_eq!(links[1].url, "https://mastodon.social/tags/rust");
        assert_eq!(links[1].label, "#rust");
    }

    #[test]
    fn decodes_numeric_entities_and_makes_preview() {
        assert_eq!(decode_entities("&#39;hi&#x21;&apos;"), "'hi!'");
        assert_eq!(make_preview("one\n\ntwo   three four", 10), "one two t…");
    }

    #[test]
    fn decodes_entities_with_multibyte_utf8_after_amp() {
        assert_eq!(decode_entities("A&B産業テスト&amp;OK"), "A&B産業テスト&OK");
        assert_eq!(decode_entities("12345678&あいうえお"), "12345678&あいうえお");
        assert_eq!(decode_entities("&産業;test"), "&産業;test");
    }

    #[test]
    fn formats_relative_and_full_times() {
        let now = DateTime::parse_from_rfc3339("2027-01-02T12:00:00Z").unwrap().with_timezone(&Utc);
        let (s, full) = format_time("2027-01-02T11:45:00Z", now);
        assert_eq!(s, "15m");
        assert!(!full.is_empty());
        assert_eq!(format_time("2027-01-02T09:00:00Z", now).0, "3h");
        assert_eq!(format_time("2026-12-30T12:00:00Z", now).0, "3d");
    }
}
