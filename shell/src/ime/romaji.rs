//! Romaji to kana, one key at a time

/// Letters typed and the kana they make. A doubled consonant (っ) and a lone
/// n (ん) are handled in `feed`
const TABLE: &[(&str, &str)] = &[
    ("a", "あ"), ("i", "い"), ("u", "う"), ("e", "え"), ("o", "お"),
    ("ka", "か"), ("ki", "き"), ("ku", "く"), ("ke", "け"), ("ko", "こ"),
    ("sa", "さ"), ("si", "し"), ("shi", "し"), ("su", "す"), ("se", "せ"), ("so", "そ"),
    ("ta", "た"), ("ti", "ち"), ("chi", "ち"), ("tu", "つ"), ("tsu", "つ"), ("te", "て"), ("to", "と"),
    ("na", "な"), ("ni", "に"), ("nu", "ぬ"), ("ne", "ね"), ("no", "の"),
    ("ha", "は"), ("hi", "ひ"), ("hu", "ふ"), ("fu", "ふ"), ("he", "へ"), ("ho", "ほ"),
    ("ma", "ま"), ("mi", "み"), ("mu", "む"), ("me", "め"), ("mo", "も"),
    ("ya", "や"), ("yu", "ゆ"), ("yo", "よ"),
    ("ra", "ら"), ("ri", "り"), ("ru", "る"), ("re", "れ"), ("ro", "ろ"),
    ("wa", "わ"), ("wi", "うぃ"), ("we", "うぇ"), ("wo", "を"), ("nn", "ん"), ("n'", "ん"), ("xn", "ん"),
    ("ga", "が"), ("gi", "ぎ"), ("gu", "ぐ"), ("ge", "げ"), ("go", "ご"),
    ("za", "ざ"), ("zi", "じ"), ("ji", "じ"), ("zu", "ず"), ("ze", "ぜ"), ("zo", "ぞ"),
    ("da", "だ"), ("di", "ぢ"), ("du", "づ"), ("de", "で"), ("do", "ど"),
    ("ba", "ば"), ("bi", "び"), ("bu", "ぶ"), ("be", "べ"), ("bo", "ぼ"),
    ("pa", "ぱ"), ("pi", "ぴ"), ("pu", "ぷ"), ("pe", "ぺ"), ("po", "ぽ"),
    ("kya", "きゃ"), ("kyu", "きゅ"), ("kyo", "きょ"), ("gya", "ぎゃ"), ("gyu", "ぎゅ"), ("gyo", "ぎょ"),
    ("sya", "しゃ"), ("syu", "しゅ"), ("syo", "しょ"), ("sha", "しゃ"), ("shu", "しゅ"), ("sho", "しょ"), ("she", "しぇ"), ("sye", "しぇ"),
    ("zya", "じゃ"), ("zyu", "じゅ"), ("zyo", "じょ"), ("ja", "じゃ"), ("ju", "じゅ"), ("jo", "じょ"), ("je", "じぇ"),
    ("jya", "じゃ"), ("jyu", "じゅ"), ("jyo", "じょ"), ("zye", "じぇ"),
    ("tya", "ちゃ"), ("tyu", "ちゅ"), ("tyo", "ちょ"), ("cha", "ちゃ"), ("chu", "ちゅ"), ("cho", "ちょ"), ("che", "ちぇ"), ("tye", "ちぇ"),
    ("cya", "ちゃ"), ("cyu", "ちゅ"), ("cyo", "ちょ"),
    ("dya", "ぢゃ"), ("dyu", "ぢゅ"), ("dyo", "ぢょ"),
    ("nya", "にゃ"), ("nyu", "にゅ"), ("nyo", "にょ"), ("hya", "ひゃ"), ("hyu", "ひゅ"), ("hyo", "ひょ"),
    ("bya", "びゃ"), ("byu", "びゅ"), ("byo", "びょ"), ("pya", "ぴゃ"), ("pyu", "ぴゅ"), ("pyo", "ぴょ"),
    ("mya", "みゃ"), ("myu", "みゅ"), ("myo", "みょ"), ("rya", "りゃ"), ("ryu", "りゅ"), ("ryo", "りょ"),
    ("fa", "ふぁ"), ("fi", "ふぃ"), ("fe", "ふぇ"), ("fo", "ふぉ"), ("fyu", "ふゅ"),
    ("tha", "てゃ"), ("thi", "てぃ"), ("thu", "てゅ"), ("the", "てぇ"), ("tho", "てょ"), ("twu", "とぅ"),
    ("dha", "でゃ"), ("dhi", "でぃ"), ("dhu", "でゅ"), ("dhe", "でぇ"), ("dho", "でょ"), ("dwu", "どぅ"),
    ("tsa", "つぁ"), ("tsi", "つぃ"), ("tse", "つぇ"), ("tso", "つぉ"),
    ("va", "ゔぁ"), ("vi", "ゔぃ"), ("vu", "ゔ"), ("ve", "ゔぇ"), ("vo", "ゔぉ"),
    ("qa", "くぁ"), ("qi", "くぃ"), ("qu", "く"), ("qe", "くぇ"), ("qo", "くぉ"), ("ye", "いぇ"), ("who", "うぉ"), ("wha", "うぁ"),
    ("xa", "ぁ"), ("xi", "ぃ"), ("xu", "ぅ"), ("xe", "ぇ"), ("xo", "ぉ"), ("la", "ぁ"), ("li", "ぃ"), ("lu", "ぅ"), ("le", "ぇ"), ("lo", "ぉ"),
    ("xya", "ゃ"), ("xyu", "ゅ"), ("xyo", "ょ"), ("lya", "ゃ"), ("lyu", "ゅ"), ("lyo", "ょ"),
    ("xtu", "っ"), ("ltu", "っ"), ("xtsu", "っ"), ("ltsu", "っ"), ("xwa", "ゎ"),
];

fn kana_of(s: &str) -> Option<&'static str> {
    TABLE.iter().find(|(r, _)| *r == s).map(|(_, k)| *k)
}

fn starts_one(s: &str) -> bool {
    TABLE.iter().any(|(r, _)| r.len() > s.len() && r.starts_with(s))
}

/// One typed character: `pending` holds the letters that are not a kana yet
pub fn feed(kana: &mut String, pending: &mut String, c: char) {
    // Wi-Fi: a capital starts a Latin word, the small letters after it stay Latin
    let word = pending.is_empty() && kana.ends_with(|l: char| l.is_ascii_alphabetic());
    if word || !(c.is_ascii_lowercase() || (c == '\'' && pending == "n")) {
        finish(kana, pending);
        // 3.5, 03-1234: after a number or a Latin letter the sign stays as it is
        let latin = kana.ends_with(|l: char| l.is_ascii_alphanumeric());
        kana.push(match c {
            '-' if !latin => 'ー',
            '.' if !latin => '。',
            ',' if !latin => '、',
            '?' if !latin => '？',
            '!' if !latin => '！',
            c => c,
        });
        return;
    }
    pending.push(c);
    // the longest start that can still become a kana; what cannot is left as typed
    loop {
        if let Some(k) = kana_of(pending) {
            kana.push_str(k);
            pending.clear();
            return;
        }
        if pending.is_empty() || starts_one(pending) {
            return;
        }
        let first = pending.remove(0);
        let next = pending.chars().next();
        if first == 'n' {
            kana.push('ん');
        } else if next == Some(first) || (first == 't' && next == Some('c')) {
            kana.push('っ');
        } else {
            kana.push(first);
        }
    }
}

/// The end of the typing: a lone n is ん, other letters stay as they are
pub fn finish(kana: &mut String, pending: &mut String) {
    if pending == "n" {
        kana.push('ん');
    } else {
        kana.push_str(pending);
    }
    pending.clear();
}

pub fn katakana(s: &str) -> String {
    s.chars().map(|c| if ('ぁ'..='ゖ').contains(&c) { char::from_u32(c as u32 + 0x60).unwrap_or(c) } else { c }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(s: &str) -> String {
        let (mut k, mut p) = (String::new(), String::new());
        s.chars().for_each(|c| feed(&mut k, &mut p, c));
        finish(&mut k, &mut p);
        k
    }

    #[test]
    fn romaji_to_kana() {
        for (r, k) in [
            ("kyouhaiitenkidesune", "きょうはいいてんきですね"),
            ("gakkou", "がっこう"),
            ("matcha", "まっちゃ"),
            ("konnnichiha", "こんにちは"),
            ("kon'ya", "こんや"),
            ("kanpai", "かんぱい"),
            ("hon", "ほん"),
            ("sumaho-", "すまほー"),
            ("thi-", "てぃー"),
            ("fairu", "ふぁいる"),
            ("Wi-Fi", "Wi-Fi"),
            ("3.5", "3.5"),
            ("03-1234", "03-1234"),
            ("a,b", "あ、b"),
            ("iku.", "いく。"),
            ("nani?", "なに？"),
        ] {
            assert_eq!(typed(r), k, "{r}");
        }
    }

    #[test]
    fn unfinished_letters_wait() {
        let (mut k, mut p) = (String::new(), String::new());
        feed(&mut k, &mut p, 'k');
        assert_eq!((k.as_str(), p.as_str()), ("", "k"));
        feed(&mut k, &mut p, 'y');
        assert_eq!((k.as_str(), p.as_str()), ("", "ky"));
        feed(&mut k, &mut p, 'o');
        assert_eq!((k.as_str(), p.as_str()), ("きょ", ""));
    }

    #[test]
    fn every_row_of_the_table_can_be_typed() {
        for (r, k) in TABLE {
            assert_eq!(typed(r), *k, "{r}");
        }
    }

    #[test]
    fn to_katakana() {
        assert_eq!(katakana("すまほー、ゔ3"), "スマホー、ヴ3");
    }
}
