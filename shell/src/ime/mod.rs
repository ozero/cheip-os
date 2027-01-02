//! Japanese input: what is being typed on the shell keyboard, before it
//! reaches the app. Nothing here knows the screen or the network

pub mod dict;
pub mod romaji;

pub use dict::Candidate;
use slint::platform::Key;
use std::collections::VecDeque;

/// The longest reading: one more character and it goes out as it is
const LONGEST: usize = 60;

/// What goes to the field being typed into
#[derive(Debug, PartialEq)]
pub enum Out {
    /// A finished text
    Commit(String),
    /// A key that is not for the composer, as it came
    Pass(String),
}

/// The text between the first letter typed and the choice of a candidate
#[derive(Default)]
pub struct Composer {
    kana: String,
    /// letters that are not a kana yet
    pending: String,
    cands: Vec<Candidate>,
    /// the reading the candidates were made for
    made_for: String,
    /// space pressed before the candidates came: the first one is taken as
    /// soon as they do, and the keys pressed meanwhile wait here
    waiting: Option<VecDeque<String>>,
}

impl Composer {
    /// What is being typed, for the eyes: the unfinished letters too
    pub fn reading(&self) -> String {
        format!("{}{}", self.kana, self.pending)
    }

    /// The reading to convert
    pub fn wanted(&self) -> &str {
        &self.kana
    }

    /// The candidates that still fit what is typed
    pub fn candidates(&self) -> &[Candidate] {
        &self.cands
    }

    fn fresh(&self) -> bool {
        self.made_for == self.kana
    }

    pub fn reset(&mut self) {
        *self = Composer::default();
    }

    /// What is typed goes out in kana
    pub fn flush(&mut self) -> Vec<Out> {
        // a space still waiting gets no candidate any more; the keys typed
        // after it go out too
        let keys = self.waiting.take().unwrap_or_default();
        let mut out = self.commit_kana();
        for k in keys {
            out.extend(self.key(&k));
            if self.waiting.take().is_some() {
                out.extend(self.commit_kana());
            }
        }
        out.extend(self.commit_kana());
        out
    }

    fn commit_kana(&mut self) -> Vec<Out> {
        romaji::finish(&mut self.kana, &mut self.pending);
        let t = std::mem::take(&mut self.kana);
        self.reset();
        if t.is_empty() { Vec::new() } else { vec![Out::Commit(t)] }
    }

    /// A key of the keyboard in Japanese mode
    pub fn key(&mut self, k: &str) -> Vec<Out> {
        if let Some(w) = &mut self.waiting {
            w.push_back(k.to_string());
            return Vec::new();
        }
        let is = |key: Key| k == slint::SharedString::from(key).as_str();
        let empty = self.kana.is_empty() && self.pending.is_empty();
        let mut one = k.chars();
        let c = match (one.next(), one.next()) {
            // Slint's arrows and the like are private characters
            (Some(c), None) if !c.is_control() && !('\u{F700}'..='\u{F8FF}').contains(&c) => c,
            _ if empty => return vec![Out::Pass(k.to_string())],
            _ if is(Key::Backspace) => {
                if self.pending.pop().is_none() {
                    self.kana.pop();
                }
                self.trim();
                return Vec::new();
            }
            _ if is(Key::Return) || k == "\n" || k == "\r" => return self.commit_kana(),
            // a pasted text, an arrow
            _ => {
                let mut out = self.commit_kana();
                out.push(Out::Pass(k.to_string()));
                return out;
            }
        };
        if c == ' ' {
            if empty {
                return vec![Out::Pass(k.to_string())];
            }
            romaji::finish(&mut self.kana, &mut self.pending);
            if self.fresh() {
                return self.pick(0);
            }
            self.waiting = Some(VecDeque::new());
            return Vec::new();
        }
        if empty && !c.is_ascii_alphabetic() {
            let mut t = String::new();
            romaji::feed(&mut t, &mut String::new(), c);
            return vec![if t == k { Out::Pass(t) } else { Out::Commit(t) }];
        }
        let mut out = Vec::new();
        if self.kana.chars().count() >= LONGEST && self.pending.is_empty() {
            out = self.commit_kana();
        }
        romaji::feed(&mut self.kana, &mut self.pending, c);
        self.trim();
        out
    }

    /// Only the candidates for a start of what is typed now can be chosen
    fn trim(&mut self) {
        let (kana, made) = (&self.kana, &self.made_for);
        self.cands.retain(|c| {
            let end = made.char_indices().nth(c.len).map_or(made.len(), |(i, _)| i);
            kana.starts_with(&made[..end])
        });
    }

    /// A candidate chosen: it goes out, the rest of the reading stays
    pub fn pick(&mut self, i: usize) -> Vec<Out> {
        if self.waiting.is_some() {
            return Vec::new();
        }
        let Some(c) = self.cands.get(i).cloned() else { return self.commit_kana() };
        self.kana = self.kana.chars().skip(c.len).collect();
        self.cands.clear();
        self.made_for.clear();
        vec![Out::Commit(c.text)]
    }

    /// The candidates of a reading, from the converter
    pub fn results(&mut self, reading: &str, cands: Vec<Candidate>) -> Vec<Out> {
        if reading != self.kana || reading.is_empty() {
            return Vec::new();
        }
        self.cands = cands;
        self.made_for = reading.to_string();
        let Some(keys) = self.waiting.take() else { return Vec::new() };
        let mut out = self.pick(0);
        for k in keys {
            out.extend(self.key(&k));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(text: &str, len: usize) -> Candidate {
        Candidate { text: text.into(), len }
    }
    fn commit(t: &str) -> Vec<Out> {
        vec![Out::Commit(t.into())]
    }
    fn key(k: Key) -> String {
        slint::SharedString::from(k).to_string()
    }
    /// Types every character as a key of its own
    fn typed(c: &mut Composer, s: &str) -> Vec<Out> {
        s.chars().flat_map(|k| c.key(&k.to_string())).collect()
    }
    /// あしたの typed, with its candidates
    fn ashitano() -> Composer {
        let mut c = Composer::default();
        assert!(typed(&mut c, "ashitano").is_empty());
        assert_eq!(c.wanted(), "あしたの");
        c.results("あしたの", vec![cand("明日の", 4), cand("明日", 3), cand("足", 2)]);
        c
    }

    #[test]
    fn choosing_a_part_leaves_the_rest() {
        let mut c = ashitano();
        assert_eq!(c.pick(1), commit("明日"));
        assert_eq!(c.reading(), "の");
        assert!(c.candidates().is_empty());
    }

    #[test]
    fn choosing_just_after_another_key() {
        let mut c = ashitano();
        typed(&mut c, "go");
        assert_eq!(c.pick(0), commit("明日の"));
        assert_eq!(c.reading(), "ご");
        // and after taking characters back only what still fits is offered
        let mut c = ashitano();
        c.key(&key(Key::Backspace));
        assert_eq!(c.candidates(), [cand("明日", 3), cand("足", 2)]);
    }

    #[test]
    fn space_takes_the_first() {
        let mut c = ashitano();
        assert_eq!(c.key(" "), commit("明日の"));
        assert_eq!(c.reading(), "");
        assert_eq!(c.key(" "), vec![Out::Pass(" ".into())]);
    }

    #[test]
    fn space_before_the_candidates() {
        let mut c = Composer::default();
        typed(&mut c, "hon");
        assert!(c.key(" ").is_empty());
        assert_eq!(c.wanted(), "ほん");
        // typed on while the converter works
        assert!(typed(&mut c, "wo yo").is_empty());
        assert_eq!(c.results("ほん", vec![cand("本", 2)]), commit("本"));
        assert_eq!(c.wanted(), "を");
        assert_eq!(c.results("を", vec![cand("を", 1)]), commit("を"));
        assert_eq!(c.reading(), "よ");
        // no converter at all: the kana, not a lost word
        c.key(" ");
        assert_eq!(c.results("よ", Vec::new()), commit("よ"));
    }

    #[test]
    fn flush_keeps_everything_in_order() {
        let mut c = Composer::default();
        typed(&mut c, "hon wo yon");
        let t: String = c.flush().into_iter().map(|o| match o { Out::Commit(t) | Out::Pass(t) => t }).collect();
        assert_eq!(t, "ほんをよん");
        assert_eq!(c.reading(), "");
        assert!(c.flush().is_empty());
    }

    #[test]
    fn old_results_are_ignored() {
        let mut c = Composer::default();
        typed(&mut c, "ka");
        assert!(c.results("か", vec![cand("蚊", 1)]).is_empty());
        typed(&mut c, "ki");
        assert!(c.results("か", vec![cand("課", 1)]).is_empty());
        assert_eq!(c.candidates(), [cand("蚊", 1)]);
        c.reset();
        assert!(c.results("かき", vec![cand("柿", 2)]).is_empty());
        assert!(c.candidates().is_empty());
    }

    #[test]
    fn enter_and_backspace() {
        let mut c = ashitano();
        assert_eq!(c.key(&key(Key::Return)), commit("あしたの"));
        assert_eq!(c.key(&key(Key::Return)), vec![Out::Pass(key(Key::Return))]);
        typed(&mut c, "kak");
        assert_eq!(c.reading(), "かk");
        c.key(&key(Key::Backspace));
        assert_eq!(c.reading(), "か");
        c.key(&key(Key::Backspace));
        assert_eq!(c.reading(), "");
        assert_eq!(c.key(&key(Key::Backspace)), vec![Out::Pass(key(Key::Backspace))]);
    }

    #[test]
    fn signs_numbers_and_the_rest() {
        let mut c = Composer::default();
        assert_eq!(c.key(","), commit("、"));
        assert_eq!(c.key("."), commit("。"));
        assert_eq!(c.key("-"), commit("ー"));
        assert_eq!(c.key("3"), vec![Out::Pass("3".into())]);
        assert_eq!(c.key("@"), vec![Out::Pass("@".into())]);
        assert_eq!(c.key("pasted text"), vec![Out::Pass("pasted text".into())]);
        typed(&mut c, "su-pa-3goude.");
        assert_eq!(c.wanted(), "すーぱー3ごうで。");
        assert_eq!(c.key("pasted text"), vec![Out::Commit("すーぱー3ごうで。".into()), Out::Pass("pasted text".into())]);
        typed(&mut c, "a");
        assert_eq!(c.key(&key(Key::LeftArrow)), vec![Out::Commit("あ".into()), Out::Pass(key(Key::LeftArrow))]);
    }

    #[test]
    fn a_very_long_reading_goes_out() {
        let mut c = Composer::default();
        assert!(typed(&mut c, &"a".repeat(60)).is_empty());
        assert_eq!(c.key("a"), commit(&"あ".repeat(60)));
        assert_eq!(c.reading(), "あ");
    }
}
