//! Japanese typing on the shell keyboard: joins the composer (`ime`) to the
//! keyboard and to the field being typed into. The dictionary is not part of
//! Cheip OS: without one in DIR nothing here runs and the key is not shown

use crate::ime::{dict::Dict, Composer, Out};
use crate::{AppWindow, Kbd, Sys};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::path::Path;
use std::sync::mpsc;

const DIR: &str = "/usr/share/cheip/ime/ja";

#[derive(Default)]
struct Ime {
    comp: Composer,
    /// readings to convert, to the one thread that does it
    tx: Option<mpsc::Sender<String>>,
    asked: String,
    /// a finger on the outside app since the last key typed here
    touched: bool,
}

thread_local! {
    static IME: RefCell<Ime> = RefCell::default();
}

/// Connects the keyboard; on a phone also looks for the dictionary
pub fn wire(ui: &AppWindow, live: bool) {
    let k = ui.global::<Kbd>();
    let w = ui.as_weak();
    k.on_pick(move |i| {
        if let Some(ui) = w.upgrade() {
            act(&ui, |c| c.pick(i.max(0) as usize));
        }
    });
    let w = ui.as_weak();
    k.on_reset(move || {
        if let Some(ui) = w.upgrade() {
            reset(&ui);
        }
    });
    let w = ui.as_weak();
    k.on_set_ja(move |on| {
        if let Some(ui) = w.upgrade() {
            act(&ui, |c| c.flush());
            ui.global::<Sys>().invoke_pref("kbd_ja".into(), on as i32);
        }
    });
    if !live {
        return;
    }
    let (tx, rx) = mpsc::channel::<String>();
    IME.with(|s| s.borrow_mut().tx = Some(tx));
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let Some(dict) = Dict::open(Path::new(DIR)) else { return };
        let _ = w.upgrade_in_event_loop(|ui| ui.global::<Kbd>().set_ja_able(true));
        while let Ok(mut reading) = rx.recv() {
            // only the last of what was typed meanwhile matters
            while let Ok(r) = rx.try_recv() {
                reading = r;
            }
            let cands = dict.candidates(&reading);
            let _ = w.upgrade_in_event_loop(move |ui| act(&ui, |c| c.results(&reading, cands)));
        }
    });
}

/// A key of the keyboard; true if the composer took it
pub fn key(ui: &AppWindow, t: &str) -> bool {
    if !ui.global::<Kbd>().get_ja_on() {
        return false;
    }
    IME.with(|s| s.borrow_mut().touched = false);
    act(ui, |c| c.key(t));
    true
}

/// A finger went down and up on an outside app
pub fn app_touched() {
    IME.with(|s| s.borrow_mut().touched = true);
}

/// An outside app says which field is active. After a touch that is another
/// field; without one the app only said it again (some do on every text)
pub fn field_changed(ui: &AppWindow) {
    if IME.with(|s| std::mem::take(&mut s.borrow_mut().touched)) {
        reset(ui);
    }
}

fn reset(ui: &AppWindow) {
    act(ui, |c| {
        c.reset();
        Vec::new()
    });
}

/// Does something to the composer, then sends out what it finished, asks for
/// the candidates of what is left and shows it
fn act(ui: &AppWindow, f: impl FnOnce(&mut Composer) -> Vec<Out>) {
    // the borrow ends before any text goes out: a field may answer at once
    let (out, reading, cands) = IME.with(|s| {
        let s = &mut *s.borrow_mut();
        let out = f(&mut s.comp);
        let wanted = s.comp.wanted();
        if wanted != s.asked {
            s.asked = wanted.to_string();
            if !wanted.is_empty() {
                if let Some(tx) = &s.tx {
                    let _ = tx.send(s.asked.clone());
                }
            }
        }
        (out, s.comp.reading(), s.comp.candidates().iter().map(|c| c.text.clone()).collect::<Vec<_>>())
    });
    for o in out {
        let (Out::Commit(t) | Out::Pass(t)) = o;
        crate::controller::send_key(ui, t.into());
    }
    let k = ui.global::<Kbd>();
    if k.get_reading() != reading.as_str() {
        k.set_reading(reading.into());
    }
    let shown = k.get_cands();
    if shown.row_count() != cands.len() || shown.iter().zip(&cands).any(|(a, b)| a != b.as_str()) {
        k.set_cands(ModelRc::new(VecModel::from(cands.into_iter().map(SharedString::from).collect::<Vec<_>>())));
    }
}
