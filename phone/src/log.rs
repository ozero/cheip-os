use std::fs::{self, OpenOptions};
use std::io::Write;
use std::sync::Mutex;

const MAX_LOG_BYTES: u64 = 200_000;

static LOG_FILE: Mutex<Option<String>> = Mutex::new(None);

pub fn init(path: Option<&str>) {
    let mut g = LOG_FILE.lock().unwrap_or_else(|e| e.into_inner());
    *g = path.map(|s| s.to_string());
}

/// Masks personal/identifying values (IPv6, IPv4, phone numbers, IMSI, IMEI,
/// SIP usernames, Digest auth values, and long digit runs) before logging.
pub fn mask(input: &str) -> String {
    let mut s = input.to_string();
    // 1. Sensitive quoted auth attributes: nonce="...", response="...", etc.
    for key in ["nonce=", "auts=", "response=", "cnonce=", "username=", "opaque="] {
        s = mask_quoted_attr(&s, key);
    }
    // 2. imei:...
    s = mask_after_prefix_ci(&s, "imei:", "<imei>", |c| c.is_ascii_digit() || c == '-');
    // 3. sip:user@ / sips:user@ / tel:number
    s = mask_sip_user(&s);
    s = mask_after_prefix_ci(&s, "tel:", "<number>", |c| c.is_ascii_digit() || c == '+' || c == '-');
    // 4. IPv6 literals (at least 2 colons in a hex-colon token of len >= 4)
    s = mask_ipv6(&s);
    // 5. IPv4 literals
    s = mask_ipv4(&s);
    // 6. Any remaining run of 6+ digits (IMSI, ICCID, phone number, SPI-like secrets)
    s = mask_long_digits(&s, 6);
    s
}

fn mask_quoted_attr(s: &str, key: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if let Some(rel) = lower[i..].find(key) {
            let start = i + rel;
            let after_key = start + key.len();
            if s.as_bytes().get(after_key) == Some(&b'"') {
                if let Some(end_rel) = s[after_key + 1..].find('"') {
                    out.push_str(&s[i..after_key]);
                    out.push_str("\"<…>\"");
                    i = after_key + 1 + end_rel + 1;
                    continue;
                }
            }
            out.push_str(&s[i..after_key]);
            i = after_key;
        } else {
            out.push_str(&s[i..]);
            break;
        }
    }
    out
}

fn mask_after_prefix_ci<F: Fn(char) -> bool>(s: &str, prefix: &str, repl: &str, pred: F) -> String {
    let lower = s.to_ascii_lowercase();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if let Some(rel) = lower[i..].find(prefix) {
            let start = i + rel;
            let val_start = start + prefix.len();
            let mut val_end = val_start;
            for (off, ch) in s[val_start..].char_indices() {
                if pred(ch) {
                    val_end = val_start + off + ch.len_utf8();
                } else {
                    break;
                }
            }
            if val_end > val_start {
                out.push_str(&s[i..val_start]);
                out.push_str(repl);
                i = val_end;
                continue;
            }
            out.push_str(&s[i..val_start]);
            i = val_start;
        } else {
            out.push_str(&s[i..]);
            break;
        }
    }
    out
}

fn mask_sip_user(s: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let next_sip = lower[i..].find("sip:").map(|p| (i + p, 4));
        let next_sips = lower[i..].find("sips:").map(|p| (i + p, 5));
        let found = match (next_sip, next_sips) {
            (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let Some((pos, plen)) = found else {
            out.push_str(&s[i..]);
            break;
        };
        let after = pos + plen;
        // Scan until '@', whitespace, '>', ';', ','
        let mut at_pos = None;
        for (off, ch) in s[after..].char_indices() {
            if ch == '@' {
                at_pos = Some(after + off);
                break;
            }
            if ch.is_whitespace() || matches!(ch, '>' | ';' | ',') {
                break;
            }
        }
        if let Some(at) = at_pos {
            if at > after {
                out.push_str(&s[i..after]);
                out.push_str("<user>@");
                i = at + 1;
                continue;
            }
        }
        out.push_str(&s[i..after]);
        i = after;
    }
    out
}

fn mask_ipv6(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if is_v6_char(bytes[i]) {
            let start = i;
            while i < bytes.len() && is_v6_char(bytes[i]) {
                i += 1;
            }
            let tok = &s[start..i];
            let colons = tok.bytes().filter(|&b| b == b':').count();
            let has_hex = tok.bytes().any(|b| b.is_ascii_hexdigit());
            // Avoid masking timestamps like 15:06:10 (all digits with exactly 2 colons and length 8)
            let is_hms = tok.len() == 8
                && colons == 2
                && bytes[start + 2] == b':'
                && bytes[start + 5] == b':'
                && tok.bytes().all(|b| b == b':' || b.is_ascii_digit());
            if colons >= 2 && has_hex && !is_hms && (colons >= 3 || tok.contains("::")) {
                out.push_str("<ipv6>");
            } else {
                out.push_str(tok);
            }
        } else {
            let ch = s[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn is_v6_char(b: u8) -> bool {
    b.is_ascii_hexdigit() || b == b':'
}

fn mask_ipv4(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            let tok = &s[start..i];
            let parts: Vec<&str> = tok.split('.').collect();
            if parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.len() <= 3 && p.parse::<u8>().is_ok()) {
                out.push_str("<ipv4>");
            } else {
                out.push_str(tok);
            }
        } else {
            let ch = s[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn mask_long_digits(s: &str, min_len: usize) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i - start >= min_len {
                out.push_str("<digits>");
            } else {
                out.push_str(&s[start..i]);
            }
        } else {
            let ch = s[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

pub fn line(msg: &str) {
    let safe = mask(msg);
    let ts = format_utc_hms();
    let full = format!("{ts} {safe}");
    eprintln!("{full}");
    if let Ok(g) = LOG_FILE.lock() {
        if let Some(path) = g.as_deref() {
            if fs::metadata(path).map(|m| m.len()).unwrap_or(0) >= MAX_LOG_BYTES {
                let _ = fs::write(path, "");
            }
            if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
                let _ = writeln!(f, "{full}");
            }
        }
    }
}

fn format_utc_hms() -> String {
    let mut tv = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe {
        libc::clock_gettime(libc::CLOCK_REALTIME, &mut tv);
    }
    let s = tv.tv_sec.rem_euclid(86400);
    format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

#[macro_export]
macro_rules! log_info {
    ($($arg:tt)*) => {
        $crate::log::line(&format!($($arg)*))
    };
}

#[cfg(test)]
mod tests {
    use super::mask;

    #[test]
    fn masks_all_identifying_values() {
        let cases = [
            ("<sip:440110123456789@ims.mnc011.mcc440.3gppnetwork.org>", "0123456789"),
            ("sip:+819012345678@x", "8190"),
            ("tel:+819012345678", "8190"),
            ("[240b:c010:1:2:3:4:5:6]:5060", "c010"),
            ("240b:c010::7", "c010"),
            ("192.168.100.21", "192.168"),
            ("username=\"440110123456789@x\"", "440110"),
            ("nonce=\"abcdef123456==\"", "abcdef"),
            ("imei:35999999-123456-0", "35999999"),
            ("imei:35999999-123456-0", "123456"),
        ];
        for (raw, secret) in cases {
            let masked = mask(raw);
            assert!(!masked.contains(secret), "leaked {secret} in {masked}");
        }
        // Keeps normal timestamps and status codes readable
        assert!(mask("15:06:10 <- SIP/2.0 200 OK").contains("15:06:10"));
        assert!(mask("15:06:10 <- SIP/2.0 200 OK").contains("200 OK"));
    }
}
