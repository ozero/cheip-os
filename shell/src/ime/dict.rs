//! Kana to kanji with a dictionary in the format of Igo (a double array trie,
//! the words, the cost of every pair of neighbours), read in place: the
//! system keeps in memory only the pages in use and can take them back.
//! Every access is checked, so a damaged file gives poor words, not a crash

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};
use std::path::Path;

/// A text to choose and how many characters of the reading it stands for
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub text: String,
    pub len: usize,
}

/// The most candidates shown at once
const MOST: usize = 30;
/// Cost of a character that is in no word, left as it is
const UNKNOWN: i32 = 30000;

/// A file of the dictionary mapped in memory, for as long as the shell runs
struct Map(&'static [u8]);

impl Map {
    fn open(p: &Path) -> Option<Map> {
        use std::os::fd::AsRawFd;
        let f = std::fs::File::open(p).ok()?;
        let len = usize::try_from(f.metadata().ok()?.len()).ok()?;
        if len == 0 {
            return None;
        }
        // SAFETY: a private read-only mapping of a whole file. It is unmapped
        // only in Drop, and the slice never leaves the Dict that owns it
        unsafe {
            let m = libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_PRIVATE, f.as_raw_fd(), 0);
            if m == libc::MAP_FAILED {
                return None;
            }
            Some(Map(std::slice::from_raw_parts(m as *const u8, len)))
        }
    }
}

impl Drop for Map {
    fn drop(&mut self) {
        // SAFETY: the mapping made in open
        unsafe { libc::munmap(self.0.as_ptr() as *mut libc::c_void, self.0.len()) };
    }
}

/// Where an array of numbers starts in its file, and how many there are
#[derive(Clone, Copy)]
struct Arr {
    at: usize,
    n: usize,
}

impl Map {
    fn i32(&self, a: Arr, i: usize) -> i32 {
        if i >= a.n {
            return 0;
        }
        let p = a.at + i * 4;
        self.0.get(p..p + 4).map_or(0, |b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn u16(&self, a: Arr, i: usize) -> u16 {
        if i >= a.n {
            return 0;
        }
        let p = a.at + i * 2;
        self.0.get(p..p + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
    }
    fn i16(&self, a: Arr, i: usize) -> i16 {
        self.u16(a, i) as i16
    }
    /// A count in the header of a file
    fn count(&self, i: usize) -> Option<usize> {
        usize::try_from(i32::from_le_bytes(self.0.get(i * 4..i * 4 + 4)?.try_into().ok()?)).ok()
    }
}

pub struct Dict {
    trie: Map,
    begs: Arr,
    base: Arr,
    lens: Arr,
    chck: Arr,
    tail: Arr,
    /// the words of each reading: reading i has words index[i]..index[i + 1]
    index: Map,
    readings: usize,
    info: Map,
    words: usize,
    text: Map,
    links: Map,
    left: usize,
    right: usize,
}

struct Node {
    /// None: a character in no word
    word: Option<usize>,
    start: usize,
    end: usize,
    left: i16,
    right: i16,
    own: i32,
    /// the cheapest way from the start to here
    cost: i32,
}

/// A word of a conversion: its text and where its reading ends
struct Part {
    text: String,
    end: usize,
}

impl Dict {
    /// None when a file is missing or the sizes do not add up
    pub fn open(dir: &Path) -> Option<Dict> {
        let trie = Map::open(&dir.join("word2id"))?;
        let (nodes, readings, tails) = (trie.count(0)?, trie.count(1)?, trie.count(2)?);
        let mut at = 12usize;
        let mut cut = |n: usize, size: usize| -> Option<Arr> {
            let a = Arr { at, n };
            at = at.checked_add(n.checked_mul(size)?)?;
            Some(a)
        };
        let begs = cut(readings, 4)?;
        let base = cut(nodes, 4)?;
        let lens = cut(readings, 2)?;
        let chck = cut(nodes, 2)?;
        let tail = cut(tails, 2)?;
        if at != trie.0.len() {
            return None;
        }
        let index = Map::open(&dir.join("word.ary.idx"))?;
        let info = Map::open(&dir.join("word.inf"))?;
        let words = info.0.len() / 10;
        let text = Map::open(&dir.join("word.dat"))?;
        let links = Map::open(&dir.join("matrix.bin"))?;
        let (left, right) = (links.count(0)?, links.count(1)?);
        // index.n is the readings and one more; the last says how many words.
        // The last word of word.inf only says where the texts end
        let last = index.i32(Arr { at: 0, n: readings + 1 }, readings);
        let ends = info.i32(Arr { at: 0, n: words }, words.checked_sub(1)?);
        if info.0.len() % 10 != 0
            || index.0.len() != readings.checked_add(1)?.checked_mul(4)?
            || usize::try_from(last).ok()? + 1 != words
            || usize::try_from(ends).ok()?.checked_mul(2)? != text.0.len()
            || left.checked_mul(right)?.checked_mul(2)?.checked_add(8)? != links.0.len()
        {
            return None;
        }
        Some(Dict { trie, begs, base, lens, chck, tail, index, readings, info, words, text, links, left, right })
    }

    /// The cost of a word with right side `r` followed by one with left side `l`
    fn link(&self, r: i16, l: i16) -> i32 {
        let (r, l) = (r as u16 as usize, l as u16 as usize);
        if r >= self.left || l >= self.right {
            return UNKNOWN;
        }
        self.links.i16(Arr { at: 8, n: self.left * self.right }, l * self.left + r) as i32
    }

    fn word(&self, w: usize) -> String {
        let off = Arr { at: 0, n: self.words };
        let (a, b) = (self.info.i32(off, w).max(0) as usize, self.info.i32(off, w + 1).max(0) as usize);
        let all = Arr { at: 0, n: self.text.0.len() / 2 };
        let units: Vec<u16> = (a..b.min(a.saturating_add(64))).map(|i| self.text.u16(all, i)).collect();
        String::from_utf16_lossy(&units)
    }

    /// Every reading in the dictionary that `t` starts with: its length, its number
    fn starts(&self, t: &[u16], mut found: impl FnMut(usize, usize)) {
        let mut node = self.trie.i32(self.base, 0);
        let mut p = 0;
        while let Ok(n) = usize::try_from(node) {
            // a reading that ends here
            if n < self.base.n && self.trie.u16(self.chck, n) == 0 {
                found(p, (-(self.trie.i32(self.base, n) as i64) - 1).max(0) as usize);
            }
            let Some(&c) = t.get(p) else { return };
            let next = n + c as usize;
            if c == 0 || self.trie.u16(self.chck, next) != c {
                return;
            }
            p += 1;
            node = self.trie.i32(self.base, next);
        }
        // one reading left on this branch: the rest of it is in the tail
        let k = (-(node as i64) - 1) as usize;
        let (b, n) = (self.trie.i32(self.begs, k).max(0) as usize, self.trie.u16(self.lens, k) as usize);
        if p + n <= t.len() && (0..n).all(|j| self.trie.u16(self.tail, b + j) == t[p + j]) {
            found(p + n, k);
        }
    }

    /// The words of a reading
    fn words_of(&self, reading: usize) -> std::ops::Range<usize> {
        if reading >= self.readings {
            return 0..0;
        }
        let a = Arr { at: 0, n: self.readings + 1 };
        let (from, to) = (self.index.i32(a, reading).max(0) as usize, self.index.i32(a, reading + 1).max(0) as usize);
        from..to.min(self.words).min(from.saturating_add(1000))
    }

    /// The text as a list of words, the `most` cheapest ways. `t` is UTF-16
    fn convert(&self, t: &[u16], most: usize) -> Vec<Vec<Part>> {
        let n = t.len();
        let mut nodes = vec![Node { word: None, start: 0, end: 0, left: 0, right: 0, own: 0, cost: 0 }];
        let mut ending: Vec<Vec<usize>> = vec![Vec::new(); n + 1];
        ending[0].push(0);
        let lefts = Arr { at: self.words * 4, n: self.words };
        let rights = Arr { at: self.words * 6, n: self.words };
        let costs = Arr { at: self.words * 8, n: self.words };
        for i in 0..n {
            if ending[i].is_empty() {
                continue;
            }
            let mut add = Vec::new();
            self.starts(&t[i..], |len, k| {
                if len > 0 {
                    add.extend(self.words_of(k).map(|w| (Some(w), len, self.info.i16(lefts, w), self.info.i16(rights, w), self.info.i16(costs, w) as i32)));
                }
            });
            // half of a character outside the basic plane never stands alone
            let one = if (0xD800..0xDC00).contains(&t[i]) && i + 1 < n { 2 } else { 1 };
            add.push((None, one, 0, 0, UNKNOWN));
            for (word, len, left, right, own) in add {
                let before = ending[i].iter().map(|&q| nodes[q].cost + self.link(nodes[q].right, left)).min().unwrap_or(0);
                nodes.push(Node { word, start: i, end: i + len, left, right, own, cost: before + own });
                ending[i + len].push(nodes.len() - 1);
            }
        }
        // from the end back to the start; the cost to the start is known
        // exactly, so the ways come out cheapest first
        let mut steps: Vec<(usize, usize)> = Vec::new();
        let mut open = BinaryHeap::new();
        for &q in &ending[n] {
            let g = self.link(nodes[q].right, 0);
            steps.push((q, usize::MAX));
            open.push(Reverse((g + nodes[q].cost, g, steps.len() - 1)));
        }
        let mut out: Vec<Vec<Part>> = Vec::new();
        let mut seen = HashSet::new();
        for _ in 0..4000 {
            if out.len() >= most {
                break;
            }
            let Some(Reverse((_, g, s))) = open.pop() else { break };
            let q = steps[s].0;
            if q != 0 {
                let g = g + nodes[q].own;
                for &z in &ending[nodes[q].start] {
                    let g = g + self.link(nodes[z].right, nodes[q].left);
                    steps.push((z, s));
                    open.push(Reverse((g + nodes[z].cost, g, steps.len() - 1)));
                }
                continue;
            }
            let mut way = Vec::new();
            let mut s = steps[s].1;
            while s != usize::MAX {
                let x = &nodes[steps[s].0];
                let text = x.word.map(|w| self.word(w)).unwrap_or_else(|| String::from_utf16_lossy(&t[x.start..x.end]));
                way.push(Part { text, end: x.end });
                s = steps[s].1;
            }
            if seen.insert(way.iter().map(|p| p.text.as_str()).collect::<String>()) {
                out.push(way);
            }
        }
        out
    }

    /// What the reading can become: the whole of it, its first phrase in a
    /// few ways, two phrases, the whole in other ways, then single words
    pub fn candidates(&self, reading: &str) -> Vec<Candidate> {
        let t: Vec<u16> = reading.encode_utf16().collect();
        if t.is_empty() {
            return Vec::new();
        }
        let chars = |units: usize| String::from_utf16_lossy(&t[..units]).chars().count();
        let mut out: Vec<Candidate> = Vec::new();
        let mut add = |text: String, units: usize| {
            let c = Candidate { text, len: chars(units) };
            if out.len() < MOST && !c.text.is_empty() && !out.iter().any(|o| *o == c) {
                out.push(c);
            }
        };
        let whole = self.convert(&t, 3);
        let join = |w: &[Part]| w.iter().map(|p| p.text.as_str()).collect::<String>();
        if let Some(w) = whole.first() {
            add(join(w), t.len());
        }
        // a phrase: a word and what follows it in hiragana only (は, ています)
        let best = whole.first().map(|w| w.as_slice()).unwrap_or(&[]);
        let mut phrases = (1..best.len()).filter(|&i| best[i].text.chars().any(|c| !('ぁ'..='ゖ').contains(&c)));
        if let Some(i) = phrases.next() {
            let end = best[i - 1].end;
            for w in self.convert(&t[..end], 6) {
                add(join(&w), end);
            }
            add(String::from_utf16_lossy(&t[..end]), end);
            if let Some(i) = phrases.next() {
                add(join(&best[..i]), best[i - 1].end);
            }
        }
        for w in whole.iter().skip(1) {
            add(join(w), t.len());
        }
        add(reading.to_string(), t.len());
        add(super::romaji::katakana(reading), t.len());
        let costs = Arr { at: self.words * 8, n: self.words };
        let mut words = Vec::new();
        self.starts(&t, |len, k| {
            if len > 0 {
                words.extend(self.words_of(k).map(|w| (Reverse(len), self.info.i16(costs, w), w)));
            }
        });
        words.sort();
        for (Reverse(len), _, w) in words.into_iter().take(MOST * 2) {
            add(self.word(w), len);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    /// (reading, text, cost). Every word joins every other at no cost
    const WORDS: &[(&str, &str, i16)] = &[
        ("あした", "明日", 100),
        ("あした", "朝", 900),
        ("あした", "あした", 500),
        ("の", "の", 10),
        ("の", "野", 800),
        ("ごご", "午後", 100),
        ("ごごご", "語ご語", 3000),
        ("に", "に", 10),
        ("えき", "駅", 100),
        ("えき", "液", 300),
        ("で", "で", 10),
        ("まつ", "待つ", 100),
        ("まつ", "松", 200),
        ("あ", "亜", 2000),
    ];

    /// Writes a dictionary in Igo's format. A reading with a first letter of
    /// its own goes in the tail, the others one letter a step
    fn write(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        let mut by: BTreeMap<Vec<u16>, Vec<(&str, i16)>> = BTreeMap::new();
        for (r, t, c) in WORDS {
            by.entry(r.encode_utf16().collect()).or_default().push((t, *c));
        }
        let keys: Vec<_> = by.keys().cloned().collect();
        let (mut base, mut chck) = (vec![0i32; 1 << 20], vec![1u16; 1 << 20]);
        let (mut begs, mut lens, mut tail) = (vec![0i32; keys.len()], vec![0i16; keys.len()], Vec::<u16>::new());
        let mut free = 1usize;
        // (the slot that points to this node, the letters so far)
        let mut todo = vec![(0usize, Vec::<u16>::new())];
        while let Some((slot, pre)) = todo.pop() {
            let under: Vec<usize> = (0..keys.len()).filter(|&i| keys[i].starts_with(&pre)).collect();
            if under.len() == 1 && !pre.is_empty() {
                let k = under[0];
                begs[k] = tail.len() as i32;
                lens[k] = (keys[k].len() - pre.len()) as i16;
                tail.extend(&keys[k][pre.len()..]);
                base[slot] = -(k as i32) - 1;
                continue;
            }
            // a block of its own for every node: big, simple, never clashes
            let b = free;
            free += 0x3100;
            base[slot] = b as i32;
            let mut next: Vec<u16> = Vec::new();
            for &k in &under {
                match keys[k].get(pre.len()) {
                    None => {
                        chck[b] = 0;
                        base[b] = -(k as i32) - 1;
                    }
                    Some(&c) if !next.contains(&c) => next.push(c),
                    _ => {}
                }
            }
            for c in next {
                chck[b + c as usize] = c;
                let mut p = pre.clone();
                p.push(c);
                todo.push((b + c as usize, p));
            }
        }
        base.truncate(free);
        chck.truncate(free);
        let mut f = Vec::new();
        for v in [free as i32, keys.len() as i32, tail.len() as i32].iter().chain(&begs).chain(&base) {
            f.extend(v.to_le_bytes());
        }
        lens.iter().for_each(|v| f.extend(v.to_le_bytes()));
        chck.iter().chain(&tail).for_each(|v| f.extend(v.to_le_bytes()));
        std::fs::write(dir.join("word2id"), f).unwrap();
        let (mut index, mut off, mut cost, mut text) = (vec![0i32], Vec::<i32>::new(), Vec::<i16>::new(), Vec::<u16>::new());
        for k in &keys {
            for (t, c) in &by[k] {
                off.push(text.len() as i32);
                cost.push(*c);
                text.extend(t.encode_utf16());
            }
            index.push(off.len() as i32);
        }
        off.push(text.len() as i32);
        cost.push(0);
        let mut f: Vec<u8> = off.iter().flat_map(|v| v.to_le_bytes()).collect();
        f.extend(vec![0u8; off.len() * 4]);
        f.extend(cost.iter().flat_map(|v| v.to_le_bytes()));
        std::fs::write(dir.join("word.inf"), f).unwrap();
        std::fs::write(dir.join("word.ary.idx"), index.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        std::fs::write(dir.join("word.dat"), text.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        std::fs::write(dir.join("matrix.bin"), [1u8, 0, 0, 0, 1, 0, 0, 0, 0, 0]).unwrap();
    }

    /// A folder in the temporary one, gone with the test
    struct Temp(PathBuf);
    impl std::ops::Deref for Temp {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn folder(name: &str) -> Temp {
        let d = std::env::temp_dir().join(format!("cheip-ime-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        write(&d);
        Temp(d)
    }

    const FILES: [&str; 5] = ["word2id", "word.ary.idx", "word.inf", "word.dat", "matrix.bin"];

    #[test]
    fn whole_sentence_then_first_phrase() {
        let d = Dict::open(&folder("order")).unwrap();
        let c = d.candidates("あしたのごごに");
        assert_eq!(c[0], Candidate { text: "明日の午後に".into(), len: 7 });
        assert_eq!(c[1], Candidate { text: "明日の".into(), len: 4 });
        assert_eq!(c.iter().filter(|x| x.len == 7).count(), 5, "three ways, hiragana, katakana");
        assert!(c.contains(&Candidate { text: "あしたの".into(), len: 4 }));
        assert!(c.contains(&Candidate { text: "あしたのごごに".into(), len: 7 }));
        assert!(c.contains(&Candidate { text: "アシタノゴゴニ".into(), len: 7 }));
        let at = |t: &str| c.iter().position(|x| x.text == t).unwrap();
        // single words: the longer reading first, then the cheaper
        assert!(at("明日") < at("朝") && at("朝") < at("亜"));
        assert!(c.len() <= MOST);
        for (i, a) in c.iter().enumerate() {
            assert!(!c[..i].contains(a), "twice: {a:?}");
        }
    }

    #[test]
    fn unknown_characters_stay() {
        let d = Dict::open(&folder("unknown")).unwrap();
        assert_eq!(d.candidates("3えきで")[0].text, "3駅で");
        assert_eq!(d.candidates("ぴ")[0], Candidate { text: "ぴ".into(), len: 1 });
        assert_eq!(d.candidates("😀えき")[0], Candidate { text: "😀駅".into(), len: 3 });
        assert!(d.candidates("").is_empty());
    }

    #[test]
    fn missing_or_cut_files_are_no_dictionary() {
        assert!(Dict::open(Path::new("/nonexistent")).is_none());
        for f in FILES {
            let d = folder(&format!("missing-{f}"));
            std::fs::remove_file(d.join(f)).unwrap();
            assert!(Dict::open(&d).is_none(), "{f} missing");
            let d = folder(&format!("cut-{f}"));
            let b = std::fs::read(d.join(f)).unwrap();
            std::fs::write(d.join(f), &b[..b.len() / 2]).unwrap();
            assert!(Dict::open(&d).is_none(), "{f} cut");
            std::fs::write(d.join(f), b"").unwrap();
            assert!(Dict::open(&d).is_none(), "{f} empty");
        }
    }

    #[test]
    fn scrambled_files_never_crash() {
        let long = "あしたのごごにえきでまつ".repeat(5);
        for f in FILES {
            for seed in 0..6u32 {
                let d = folder(&format!("bad-{f}-{seed}"));
                let mut b = std::fs::read(d.join(f)).unwrap();
                let mut r = seed.wrapping_mul(2654435761) | 1;
                // the sizes at the start stay right, so the file is opened
                let keep = if f == "word2id" { 12 } else if f == "matrix.bin" { 8 } else { 0 };
                for x in b.iter_mut().skip(keep) {
                    r ^= r << 13;
                    r ^= r >> 17;
                    r ^= r << 5;
                    *x = if seed == 0 { 0xFF } else { r as u8 };
                }
                std::fs::write(d.join(f), b).unwrap();
                if let Some(d) = Dict::open(&d) {
                    let t = std::time::Instant::now();
                    d.candidates(&long);
                    assert!(t.elapsed().as_secs() < 2, "{f} {seed}");
                }
            }
        }
    }

    /// The real dictionary is not in the repository: CHEIP_IME_DIC=<folder>
    /// cargo test ime::dict::tests::real -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real() {
        let d = Dict::open(Path::new(&std::env::var("CHEIP_IME_DIC").unwrap())).unwrap();
        for s in ["きょうはいいてんきですね", "あしたのごごさんじにえきでまっています", "わたしのなまえはなかのです", "でんしゃがおくれているのですこしおそくなります", "すまほ", "こんばんのごはんはなにがいい", "りょうかいです", "ありがとうございます", "かいぎのしりょうをめーるでおくってください", "か", "あ"] {
            let t = std::time::Instant::now();
            let c = d.candidates(s);
            println!("{s} {:?}\n   {}", t.elapsed(), c.iter().map(|c| format!("{}/{}", c.text, c.len)).collect::<Vec<_>>().join("  "));
        }
        let t = std::time::Instant::now();
        d.candidates(&"あしたのごごさんじにえきでまっています".repeat(4).chars().take(60).collect::<String>());
        println!("60 characters: {:?}", t.elapsed());
    }
}
