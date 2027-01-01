//! vCard (.vcf) files: the way contacts move between phones. Reads 2.1,
//! 3.0 and 4.0 (the name and every phone number with its kind), writes 3.0,
//! the version every Android and iPhone imports. The same code is meant for
//! CardDAV sync later. Plain text work, no interface: the callers run it off
//! the interface thread.

use crate::store::{Contact, PhoneNumber};

/// The contacts in a .vcf file. A card with no phone number is left out
/// (a contact here is reached by its number); a card with no name is named
/// by its first number
pub fn parse(text: &str) -> Vec<Contact> {
    let mut out = Vec::new();
    let mut card: Option<Card> = None;
    for line in logical_lines(text) {
        let Some((head, value)) = split_value(&line) else { continue };
        let mut parts = head.split(';');
        let prop = parts.next().unwrap_or("");
        // "item1.TEL" (Apple): the group before the dot is not needed
        let prop = prop.rsplit('.').next().unwrap_or(prop).to_ascii_uppercase();
        let params: Vec<&str> = parts.collect();
        match prop.as_str() {
            "BEGIN" if value.trim().eq_ignore_ascii_case("VCARD") => card = Some(Card::default()),
            "END" if value.trim().eq_ignore_ascii_case("VCARD") => {
                if let Some(c) = card.take().and_then(Card::finish) {
                    out.push(c);
                }
            }
            _ => {
                let Some(c) = card.as_mut() else { continue };
                match prop.as_str() {
                    "FN" => c.full = text_value(&params, value),
                    "N" => c.n = text_value(&params, value),
                    "ORG" => c.org = text_value(&params, value),
                    "TEL" => {
                        let raw = text_value(&params, value);
                        // 4.0 may write the number as a link: tel:+39...
                        let num = raw.trim().trim_start_matches("tel:").trim().to_string();
                        if !num.is_empty() {
                            c.numbers.push(PhoneNumber::new(&num, label(&params)));
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    out
}

#[derive(Default)]
struct Card {
    full: String,
    /// N: family;given;middle;prefix;suffix (still escaped)
    n: String,
    org: String,
    numbers: Vec<PhoneNumber>,
}

impl Card {
    fn finish(self) -> Option<Contact> {
        let mut numbers: Vec<PhoneNumber> = Vec::new();
        for n in self.numbers {
            if !numbers.iter().any(|x| crate::store::same_number(&x.number, &n.number)) {
                numbers.push(n);
            }
        }
        let first = numbers.first()?.number.clone();
        let name = [unescape(&self.full), name_from_n(&self.n), unescape(&self.org).replace(';', " ").trim().to_string()]
            .into_iter()
            .find(|s| !s.trim().is_empty())
            .unwrap_or(first);
        Some(Contact::new(name.trim(), numbers))
    }
}

/// "Rossi;Mario;;Dott.;" → "Dott. Mario Rossi"
fn name_from_n(n: &str) -> String {
    let f: Vec<String> = split_unescaped(n, ';').iter().map(|s| unescape(s).trim().to_string()).collect();
    let get = |i: usize| f.get(i).cloned().unwrap_or_default();
    [get(3), get(1), get(2), get(0), get(4)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
}

/// The kind of a number from its TYPE parameters: "TEL;TYPE=CELL",
/// "TEL;CELL;VOICE" (2.1), "TEL;TYPE=\"work,voice\"" (4.0)
fn label(params: &[&str]) -> &'static str {
    let mut types: Vec<String> = Vec::new();
    for p in params {
        let (k, v) = match p.split_once('=') {
            Some((k, v)) => (k.trim().to_ascii_uppercase(), v),
            None => ("TYPE".to_string(), *p),
        };
        if k == "TYPE" {
            types.extend(v.trim_matches('"').split(',').map(|t| t.trim().to_ascii_lowercase()));
        }
    }
    let has = |w: &[&str]| types.iter().any(|t| w.contains(&t.as_str()));
    if has(&["cell", "mobile", "iphone"]) {
        "mobile"
    } else if has(&["fax", "pager", "car", "isdn", "modem", "bbs", "video", "textphone", "main"]) {
        "other"
    } else if has(&["home"]) {
        "home"
    } else if has(&["work"]) {
        "work"
    } else if types.iter().all(|t| matches!(t.as_str(), "pref" | "text" | "msg" | "")) {
        // no kind at all: a mobile, as most numbers are today
        "mobile"
    } else {
        // "voice" alone (how Android writes "other"), or a word we do not know
        "other"
    }
}

/// The file as whole lines: folded lines joined (3.0/4.0: a line that
/// starts with a space or a tab goes on the one before), and 2.1
/// quoted-printable soft breaks (a line ending in "=") joined too
fn logical_lines(text: &str) -> Vec<String> {
    let text = text.trim_start_matches('\u{feff}');
    let mut out: Vec<String> = Vec::new();
    let mut soft = false;
    for raw in text.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if soft {
            if let Some(last) = out.last_mut() {
                last.pop(); // the "=" of the soft break
                last.push_str(line.trim_start());
            }
        } else if (line.starts_with(' ') || line.starts_with('\t')) && !out.is_empty() {
            out.last_mut().unwrap().push_str(&line[1..]);
        } else {
            out.push(line.to_string());
        }
        let last = out.last().map(|s| s.as_str()).unwrap_or("");
        soft = last.ends_with('=') && is_qp(last);
    }
    out.retain(|l| !l.trim().is_empty());
    out
}

fn is_qp(line: &str) -> bool {
    let head = split_value(line).map(|(h, _)| h).unwrap_or("");
    head.to_ascii_uppercase().contains("QUOTED-PRINTABLE")
}

/// "TEL;TYPE=\"a:b\":value" → ("TEL;TYPE=\"a:b\"", "value"): the first
/// colon outside quotes
fn split_value(line: &str) -> Option<(&str, &str)> {
    let mut quoted = false;
    for (i, ch) in line.char_indices() {
        match ch {
            '"' => quoted = !quoted,
            ':' if !quoted => return Some((&line[..i], &line[i + 1..])),
            _ => {}
        }
    }
    None
}

/// A text value, decoded: quoted-printable and the charset of old phones
/// (2.1); the escapes are kept, for N and ORG to split on
fn text_value(params: &[&str], value: &str) -> String {
    let upper: Vec<String> = params.iter().map(|p| p.to_ascii_uppercase()).collect();
    if !upper.iter().any(|p| p == "QUOTED-PRINTABLE" || p == "ENCODING=QUOTED-PRINTABLE") {
        return value.to_string();
    }
    let bytes = qp_decode(value);
    let latin = upper.iter().any(|p| p.starts_with("CHARSET=") && !p.contains("UTF-8") && !p.contains("UTF8"));
    match String::from_utf8(bytes) {
        Ok(s) if !latin => s,
        // ISO-8859-1 and Windows-1252: each byte is its own character
        Ok(s) => s.bytes().map(|b| b as char).collect(),
        Err(e) => e.into_bytes().into_iter().map(|b| b as char).collect(),
    }
}

fn qp_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'=' {
            if let (Some(h), Some(l)) = (hex(b.get(i + 1)), hex(b.get(i + 2))) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

fn hex(c: Option<&u8>) -> Option<u8> {
    (*c? as char).to_digit(16).map(|d| d as u8)
}

/// Splits on `sep` where it is not escaped with a backslash
fn split_unescaped(s: &str, sep: char) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut esc = false;
    for ch in s.chars() {
        if esc {
            out.last_mut().unwrap().push('\\');
            out.last_mut().unwrap().push(ch);
            esc = false;
        } else if ch == '\\' {
            esc = true;
        } else if ch == sep {
            out.push(String::new());
        } else {
            out.last_mut().unwrap().push(ch);
        }
    }
    out
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(ch) = it.next() {
        if ch == '\\' {
            match it.next() {
                Some('n') | Some('N') => out.push(' '),
                Some(c) => out.push(c),
                None => {}
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            c => out.push(c),
        }
    }
    out
}

/// Lines longer than 75 bytes are folded (a break, then a space), never in
/// the middle of a character
fn fold(line: &str, out: &mut String) {
    let mut n = 0;
    for ch in line.chars() {
        if n + ch.len_utf8() > 75 {
            out.push_str("\r\n ");
            n = 1;
        }
        out.push(ch);
        n += ch.len_utf8();
    }
    out.push_str("\r\n");
}

/// The contacts as one vCard 3.0 file
pub fn write(contacts: &[Contact]) -> String {
    let mut out = String::new();
    for c in contacts {
        out.push_str("BEGIN:VCARD\r\nVERSION:3.0\r\n");
        fold(&format!("FN:{}", escape(&c.name)), &mut out);
        fold(&format!("N:;{};;;", escape(&c.name)), &mut out);
        for n in &c.numbers {
            let t = match n.label.as_str() {
                "home" => "HOME",
                "work" => "WORK",
                "other" => "VOICE",
                _ => "CELL",
            };
            fold(&format!("TEL;TYPE={t}:{}", n.number), &mut out);
        }
        out.push_str("END:VCARD\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nums(c: &Contact) -> Vec<(&str, &str)> {
        c.numbers.iter().map(|n| (n.number.as_str(), n.label.as_str())).collect()
    }

    #[test]
    fn version_3_with_folded_lines() {
        let f = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ada Love\r\n lace\r\nN:Lovelace;Ada;;;\r\nTEL;TYPE=CELL:+39 333 1\r\nTEL;TYPE=WORK,VOICE:02 555 1\r\nTEL;TYPE=FAX:02 555 2\r\nEND:VCARD\r\n";
        let v = parse(f);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].name, "Ada Lovelace");
        assert_eq!(nums(&v[0]), vec![("+39 333 1", "mobile"), ("02 555 1", "work"), ("02 555 2", "other")]);
    }

    #[test]
    fn version_2_1_quoted_printable_from_old_phones() {
        // a Nokia: 2.1 bare types, a UTF-8 name in quoted-printable with a soft break
        let f = "BEGIN:VCARD\nVERSION:2.1\nN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:Ni=C3=B1o;Jos=\n=C3=A9;;;\nTEL;CELL;VOICE:+34600111222\nTEL;HOME:912345678\nEND:VCARD\n";
        let v = parse(f);
        assert_eq!(v[0].name, "José Niño");
        assert_eq!(nums(&v[0]), vec![("+34600111222", "mobile"), ("912345678", "home")]);
        // an older one in Latin-1
        let f = "BEGIN:VCARD\r\nVERSION:2.1\r\nFN;CHARSET=ISO-8859-1;ENCODING=QUOTED-PRINTABLE:Nicol=F2\r\nTEL:123\r\nEND:VCARD\r\n";
        assert_eq!(parse(f)[0].name, "Nicolò");
    }

    #[test]
    fn version_4_and_apple() {
        let f = "BEGIN:VCARD\nVERSION:4.0\nFN:Zoë 李\nTEL;VALUE=uri;TYPE=\"home,voice\":tel:+1-555-0100\nitem1.TEL;type=pref:+39 06 1\nitem1.X-ABLabel:_$!<Other>!$_\nPHOTO;ENCODING=b;TYPE=JPEG:AAAA\n BBBB\nEND:VCARD\n";
        let v = parse(f);
        assert_eq!(v[0].name, "Zoë 李");
        assert_eq!(nums(&v[0]), vec![("+1-555-0100", "home"), ("+39 06 1", "mobile")]);
    }

    #[test]
    fn names_and_cards_left_out() {
        let f = "BEGIN:VCARD\nVERSION:3.0\nN:Rossi;Mario;;Dott.;\nTEL:1\nEND:VCARD\n\
                 BEGIN:VCARD\nVERSION:3.0\nFN:No number\nEMAIL:a@b.c\nEND:VCARD\n\
                 BEGIN:VCARD\nVERSION:3.0\nORG:Pizzeria\\, Da Gino;\nTEL:2\nTEL:2\nEND:VCARD\n\
                 BEGIN:VCARD\nVERSION:3.0\nTEL:+39 3\nEND:VCARD\n";
        let v = parse(f);
        assert_eq!(v.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), vec!["Dott. Mario Rossi", "Pizzeria, Da Gino", "+39 3"]);
        assert_eq!(v[1].numbers.len(), 1);
    }

    #[test]
    fn write_then_read_back() {
        let long = "Bartholomew Ignatius Maximilian Featherstonehaugh-Cholmondeley, Jr; ñ";
        let list = vec![
            Contact::new(long, vec![PhoneNumber::new("+39 333 1", "mobile"), PhoneNumber::new("02 1", "work")]),
            Contact::new("Bea", vec![PhoneNumber::new("06 2", "home"), PhoneNumber::new("06 3", "other")]),
        ];
        let f = write(&list);
        assert!(f.lines().all(|l| l.len() <= 76));
        assert!(f.starts_with("BEGIN:VCARD\r\nVERSION:3.0\r\n"));
        assert_eq!(parse(&f), list);
    }
}
