# Japanese input Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Romaji typing with a candidate bar on the shell's keyboard, converted on the phone.

**Architecture:** A pure state machine (`ime::Composer`) turns keys into a reading and commits; a pure converter (`ime::dict::Dict`) turns a reading into candidates from an Igo dictionary read through mmap; `ctl_ime` joins both to Slint with one worker thread. Committed text leaves by the path every key already takes.

**Tech Stack:** Rust (std, libc), Slint, vendored smithay 0.7.

**Spec:** `docs/superpowers/specs/2026-12-14-japanese-input-design.md`

## Global Constraints

- No network. No new crates. Everything under `feature = "native"`.
- Dictionary in `/usr/share/cheip/ime/ja/`, five files, never in the repository. Without it nothing looks or behaves differently.
- Conversion and opening the dictionary off the interface thread; no timers.
- Colours from `Theme`, icons from `Icons`. Key legends (あ, 変換, 空白, 、, 。, ー) are the layout itself, not translated text.
- A reading holds at most 60 characters, a bar at most 30 candidates.
- Not committed unless the user asks.

## Review Focus

- Fast typing: a key or a space pressed before the candidates arrive must not be lost or reordered (Task 3).
- A candidate tapped just after another key was typed must replace only the reading it was made for (Task 3).
- Moving from a normal field to a password field with a word half typed: the word must not land in the password (Tasks 4, 5).
- A truncated or scrambled dictionary must not crash or hang the shell (Task 2).
- Numbers inside a Japanese sentence ("3.5", "03-1234") keep their own point and dash (Task 1).

---

### Task 1: Romaji

**Files:** Create `shell/src/ime/romaji.rs`, `shell/src/ime/mod.rs`; modify `shell/src/lib.rs` (`#[cfg(feature = "native")] pub mod ime;`)

**Interfaces:** Produces `pub fn feed(kana: &mut String, pending: &mut String, c: char)`, `pub fn finish(kana: &mut String, pending: &mut String)`, `pub fn katakana(s: &str) -> String`.

- [ ] Test `typed(s)` (feed every char, then finish): `kyouhaiitenkidesune`→`きょうはいいてんきですね`; `gakkou`→`がっこう`; `matcha`→`まっちゃ`; `konnnichiha`→`こんにちは`; `kon'ya`→`こんや`; `kanpai`→`かんぱい`; `hon`→`ほん`; `sumaho-`→`すまほー`; `thi-`→`てぃー`; `fairu`→`ふぁいる`; `Wi-Fi`→`Wi-Fi`; `3.5`→`3.5`; `03-1234`→`03-1234`; `a,b`→`あ、b`; `iku.`→`いく。`. Without finish, `k` leaves kana empty and pending `k`.
- [ ] Run, see it fail; implement with one static table, longest match; a dash, point or comma after an ASCII character stays ASCII; run, see it pass.

### Task 2: Dictionary

**Files:** Create `shell/src/ime/dict.rs`

**Interfaces:** Produces `pub struct Candidate { pub text: String, pub len: usize }` (`len` = characters of the reading it stands for), `Dict::open(dir: &Path) -> Option<Dict>`, `Dict::candidates(&self, reading: &str) -> Vec<Candidate>`.

- [ ] Test helper writes a small Igo dictionary (trie with one-character steps, no tails, plus one entry with a tail) to a temp folder.
- [ ] Tests: whole sentence first with `len` = whole reading; then the first phrase (a word and the hiragana-only words after it) and its alternatives; hiragana and katakana of the whole reading present; no duplicates; at most 30; unknown characters come out as they are; a missing file, a file cut in half → `open` is `None`; every file filled with 0xFF / pseudo-random bytes after valid headers → no panic, returns in under a second; reading of 60 characters returns in under a second.
- [ ] Implement: lattice + backwards A* (as the measured prototype), every array access checked, pops capped at 4000. Order: 3 whole sentences; first phrase and 5 alternatives; first two phrases; hiragana; katakana; dictionary words from the start, longest first, then by cost.
- [ ] `CHEIP_IME_DIC=<dir>` test, ignored by default, prints the ten sentences of the measurement with the real dictionary.

### Task 3: Composer

**Files:** Modify `shell/src/ime/mod.rs`

**Interfaces:** Produces
`enum Out { Commit(String), Pass(String) }`;
`Composer::{key(&mut self, &str) -> Vec<Out>, pick(&mut self, usize) -> Vec<Out>, results(&mut self, reading: &str, Vec<Candidate>) -> Vec<Out>, flush(&mut self) -> Vec<Out>, reset(&mut self), reading(&self) -> String, wanted(&self) -> &str, candidates(&self) -> &[Candidate]}`.
`reading` includes the unfinished romaji, `wanted` does not.

- [ ] Tests, one per row of the spec's key table, plus: space before the results arrive commits once they do, and keys typed meanwhile follow in order; results for an older reading are ignored; a pick after one more key removes only its own characters; character 61 commits the first 60 as kana.
- [ ] Implement, run.

### Task 4: Which field is being typed into

**Files:** Modify `shell/vendor/smithay-0.7.0/src/wayland/text_input/text_input_handle.rs`, `shell/src/wl.rs`, `shell/src/ctl_wl.rs`, `shell/ui/data.slint`, `shell/ui/components.slint`, `shell/ui/mail.slint`

**Interfaces:** Produces `TextInputHandle::active_field(&self) -> Option<(u32, ContentPurpose)>` (a number that changes at each enable, the purpose); `ToUi::Field { latin: bool }`; `Shell.wl-latin` (true by default); `Field.latin` (default `kind != text`), counted in `Kbd.latin-fields`.

- [ ] Purposes Digits, Number, Phone, Url, Email, Password, Pin, Date, Time, Datetime, Terminal, and no active text input, count as latin.
- [ ] A new enable after a touch in the app resets the composer; one without a touch does not (an app may enable again on a commit).
- [ ] The mail set-up fields are latin.

### Task 5: Keyboard and wiring

**Files:** Create `shell/src/ctl_ime.rs`; modify `shell/ui/keyboard.slint`, `shell/ui/main.slint`, `shell/src/controller.rs`, `shell/src/bin/screens.rs`

**Interfaces:** Consumes everything above. `Kbd` gains `ja-able`, `ja`, `ja-on`, `reading`, `cands: [string]`, `latin-fields: int`, callbacks `pick(int)`, `flush()`, `reset()`. `ctl_ime::wire(&AppWindow)`, `ctl_ime::key(&AppWindow, &str) -> bool`.

- [ ] `on_key`: `ctl_ime::key` first; commits go to a function `send_key(&AppWindow, SharedString)` holding what `on_key` does today.
- [ ] Keyboard as drawn in the spec; the mode saved with `Sys.pref("kbd_ja", …)`.
- [ ] Reset when `kb-open` turns false and when a `Field` gains or loses the focus.
- [ ] Screens: `chrome-keyboard` unchanged pixel for pixel without a dictionary; new `chrome-keyboard-ja`, `chrome-keyboard-ja-typing`; upright, 1280x720, landscape phone, dark.

### Task 6: On the Lumia 636

- [ ] armv7 build, dictionary in place, old shell kept beside the new one, capabilities set again (see memory note on setcap).
- [ ] Messages, browser search field, web password field; conversion time and shell memory before and after. Anything with sound or vibration waits for the user's OK.
