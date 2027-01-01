//! Settings > Accounts: adding, syncing and removing a calendar account
//! (CalDAV). The rows of its pages are in `ctl_settings::build`.
//!
//! An account is added only after its server let us in, and only when its
//! password got into the vault. The password goes from the field to the
//! check and the vault, and is kept nowhere else.

use chrono::{DateTime, Local};
use slint::ComponentHandle;
use std::cell::RefCell;

use crate::caldav::Found;
use crate::controller::{self, Shared, State};
use crate::ctl_caldav::{self, tell};
use crate::i18n::{tr, trf};
use crate::store::{Account, Data, Event, Store};
use crate::{accounts, calsync, AppWindow, Settings, Shell};

/// The key of an account's "Sync now" row, before its id
pub const SYNC: &str = "act:accsync:";
/// ...of "Change password"
pub const PASS: &str = "act:accpass:";
/// ...and of "Remove account"
pub const REMOVE: &str = "act:accask:";

/// What was typed, cleaned. Without the password: it must not end up in a
/// message or in the store by way of this
#[derive(Debug, Clone, PartialEq)]
struct Form {
    user: String,
    server: String,
}

/// Why an account the server took is not kept
#[derive(Debug, PartialEq)]
enum Refused {
    /// Here already
    Known,
    /// Its password could not be put in the vault
    Password,
}

/// The one check that may run, and whether its answer is still wanted
#[derive(Default)]
struct Checks {
    last: u64,
    running: Option<u64>,
}

impl Checks {
    /// None: one is running
    fn start(&mut self) -> Option<u64> {
        if self.running.is_some() {
            return None;
        }
        self.last += 1;
        self.running = Some(self.last);
        self.running
    }
    /// Its answer is not wanted any more
    fn cancel(&mut self) {
        self.running = None;
    }
    /// The answer to `id` is here. False: it was cancelled
    fn finish(&mut self, id: u64) -> bool {
        let wanted = self.running == Some(id);
        if wanted {
            self.running = None;
        }
        wanted
    }
}

thread_local! {
    static CHECKS: RefCell<Checks> = RefCell::default();
}

/// The server as typed, as the address to keep: https://, with no name,
/// password or key in it. The error says what to write, never what was typed
fn clean_server(typed: &str) -> Result<String, String> {
    let wrong = || tr("Write the server's address, like cloud.example.org");
    if typed.trim().is_empty() {
        return Err(wrong());
    }
    let mut u = url::Url::parse(&calsync::server_url(typed)).map_err(|_| wrong())?;
    let local = matches!(u.host_str(), Some("localhost" | "127.0.0.1"));
    match u.scheme() {
        "https" => {}
        "http" if local => {}
        "http" => return Err(tr("This server needs https://")),
        _ => return Err(wrong()),
    }
    u.set_query(None);
    u.set_fragment(None);
    Ok(u.to_string())
}

/// Is there an account for this server and user already? An email is the
/// same however it is written; a plain user name may not be, nor a path
fn is_known(have: &[Account], server: &str, user: &str) -> bool {
    let site = |s: &str| calsync::server_url(s).trim_end_matches('/').to_string();
    let same = |a: &str| if a.contains('@') { a.eq_ignore_ascii_case(user) } else { a == user };
    have.iter().any(|a| site(&a.server) == site(server) && same(&a.user))
}

/// What was typed, ready for the check, or what is wrong with it. An email
/// of a known provider needs no server
fn read_form(have: &[Account], user: &str, server: &str, pass: &str) -> Result<Form, String> {
    let user = user.trim();
    if user.is_empty() {
        return Err(tr("Write your email or username"));
    }
    let server = match accounts::preset(user) {
        Some((server, _)) => server.to_string(),
        None => clean_server(server)?,
    };
    if pass.is_empty() {
        return Err(tr("Write the password"));
    }
    if is_known(have, &server, user) {
        return Err(known());
    }
    Ok(Form { user: user.into(), server })
}

fn known() -> String {
    tr("This account is already here")
}

/// What an account is called: its provider, or its server
fn label(user: &str, server: &str) -> String {
    match accounts::preset(user) {
        Some((s, _)) if s.contains("icloud") => "iCloud".into(),
        Some((s, _)) if s.contains("fastmail") => "Fastmail".into(),
        _ => url::Url::parse(server).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_else(|| user.into()),
    }
}

/// Puts an account the server took into the store. `set_pass` keeps its
/// password under the id it is given; if it cannot, nothing is kept. Gives
/// the id, and the calendars whose old files must go before the first sync.
/// The caller saves
fn keep(s: &mut Store, f: &Form, found: &Found, set_pass: impl FnOnce(&str) -> bool) -> Result<(String, Vec<String>), Refused> {
    // the server's own name for the user tells it too, typed another way
    let place = |p: &str| p.trim_end_matches('/').to_string();
    let same = |a: &Account| !a.principal.is_empty() && place(&a.principal) == place(&found.principal);
    if is_known(&s.data.accounts, &f.server, &f.user) || s.data.accounts.iter().any(same) {
        return Err(Refused::Known);
    }
    let id = s.add_account(Account {
        kind: "caldav".into(),
        label: label(&f.user, &f.server),
        user: f.user.clone(),
        server: f.server.clone(),
        principal: found.principal.clone(),
        home: found.home.clone(),
        cal: true,
        ..Default::default()
    });
    if !set_pass(&id) {
        // it has no calendars yet: nothing to clean up after it
        let _ = s.remove_account(&id);
        return Err(Refused::Password);
    }
    let new = s.set_account_cals(&id, &found.calendars);
    Ok((id, new))
}

/// A new password for an account that is here. None: it was removed
/// meanwhile. False: the vault did not take it, the old one stays. Its
/// calendars and what waits to be sent are not touched. The caller saves
fn renew(s: &mut Store, id: &str, set_pass: impl FnOnce(&str) -> bool) -> Option<bool> {
    let a = s.data.accounts.iter_mut().find(|a| a.id == id)?;
    let kept = set_pass(id);
    if kept {
        a.error.clear();
    }
    Some(kept)
}

/// `status`, or why nothing syncs at all
pub fn shown_status(a: &Account, now: DateTime<Local>) -> (String, bool) {
    if controller::removed("calendar") {
        return (tr("Calendar is not installed"), false);
    }
    status(a, now)
}

/// "Last sync: 10:42", "Last sync: Dec 3", what went wrong (true), or "Not
/// synced yet"
fn status(a: &Account, now: DateTime<Local>) -> (String, bool) {
    if !a.error.is_empty() {
        return (a.error.clone(), true);
    }
    let at = DateTime::from_timestamp(a.last_sync, 0).filter(|_| a.last_sync != 0).map(|t| t.with_timezone(&Local));
    let Some(at) = at else { return (tr("Not synced yet"), false) };
    let when = if at.date_naive() == now.date_naive() { at.format("%H:%M").to_string() } else { crate::calendar::short_label(at.date_naive()) };
    (trf("Last sync: %1", &[&when]), false)
}

/// Changes that go with the account. An event on its way into it from the
/// phone, or from another account, comes back and is not lost
fn unsent(d: &Data, id: &str) -> usize {
    let ours = |cal: &str| d.account_cals.iter().any(|c| c.id == cal && c.account == id);
    let returns = |p: &crate::store::Pending| (p.own && p.is_new) || d.pending.iter().filter_map(|h| h.moved.as_ref()).any(|m| m.cal == p.cal && m.href == p.href);
    d.pending.iter().filter(|p| ours(&p.cal) && !returns(p)).count()
}

/// The question before an account goes: title and text
fn question(d: &Data, id: &str) -> Option<(String, String)> {
    let a = d.accounts.iter().find(|a| a.id == id)?;
    let mut text = format!("{}\n{}", a.user, tr("Its events leave this phone. Nothing is deleted on the server."));
    let lost = match unsent(d, id) {
        0 => String::new(),
        1 => tr("1 change made on this phone was not sent yet. It will be lost."),
        n => trf("%1 changes made on this phone were not sent yet. They will be lost.", &[&n.to_string()]),
    };
    if !lost.is_empty() {
        text = format!("{text}\n\n{lost}");
    }
    Some((trf("Remove %1?", &[&a.label]), text))
}

/// The words for the events that came back from a removed account
fn back_text(d: &Data, back: &[Event]) -> Vec<String> {
    if back.len() > 3 {
        return vec![trf("%1 events were not on the server yet. They are back where they were.", &[&back.len().to_string()])];
    }
    let name = |cal: &str| d.account_cals.iter().find(|c| c.id == cal).map(|c| c.name.clone());
    back.iter()
        .map(|e| match name(&e.cal) {
            Some(cal) => trf("“%1” was not moved yet. It is back in %2.", &[&e.title, &cal]),
            None => trf("“%1” was not on the server yet. It is kept on this phone.", &[&e.title]),
        })
        .collect()
}

// ---- on the screen ----

/// Closes the sheet and the question. A check still running is not wanted
/// any more: its answer adds nothing. Touches no state, so it can be called
/// from anywhere
fn close(ui: &AppWindow) {
    CHECKS.with(|c| c.borrow_mut().cancel());
    let g = ui.global::<Settings>();
    g.set_acc_open(false);
    g.set_acc_checking(false);
    g.set_acc_error("".into());
    g.set_acc_found(slint::ModelRc::default());
    g.set_acc_ask_id("".into());
    g.set_acc_change_id("".into());
}

/// Settings shows `page` now: a sheet that belongs to another one closes
pub fn page_shown(ui: &AppWindow, page: &str) {
    let g = ui.global::<Settings>();
    let of = |id: slint::SharedString| page.strip_prefix("account:") == Some(id.as_str());
    let (change, ask) = (g.get_acc_change_id(), g.get_acc_ask_id());
    let sheet = !g.get_acc_open() || if change.is_empty() { page == "accounts" } else { of(change) };
    if !sheet || !(ask.is_empty() || of(ask)) {
        close(ui);
    }
}

/// The "Add account" row
pub fn open_add(ui: &AppWindow) {
    close(ui);
    ui.global::<Settings>().set_acc_open(true);
}

/// The "Change password" row
pub fn open_change(ui: &AppWindow, st: &State, id: &str) {
    let Some(a) = st.store.data.accounts.iter().find(|a| a.id == id) else { return };
    close(ui);
    let g = ui.global::<Settings>();
    g.set_acc_user(a.user.as_str().into());
    g.set_acc_server(a.server.as_str().into());
    g.set_acc_change_id(id.into());
    g.set_acc_open(true);
}

/// The "Remove account" row
pub fn ask_remove(ui: &AppWindow, st: &State, id: &str) {
    let Some((title, text)) = question(&st.store.data, id) else { return };
    let g = ui.global::<Settings>();
    g.set_acc_ask_title(title.into());
    g.set_acc_ask_text(text.into());
    g.set_acc_ask_id(id.into());
}

/// The "Sync now" row. Call it with the state free
pub fn sync(ui: &AppWindow, st: &Shared, id: &str) {
    if ctl_caldav::syncing(id) {
        // one that waits quietly says now what goes wrong
        ctl_caldav::louder(id);
        return synced(ui);
    }
    // says so by itself when it cannot (no permission, vault locked).
    // While another account syncs, this one is next
    ctl_caldav::sync_account(st, id, true);
    synced(ui);
}

/// A sync began, wrote something, or ended: the page shows it
pub fn synced(ui: &AppWindow) {
    if on_screen(ui) {
        crate::ctl_settings::refresh_accounts(ui);
    }
}

fn on_screen(ui: &AppWindow) -> bool {
    let sh = ui.global::<Shell>();
    sh.get_app_open() && sh.get_app_id() == "settings"
}

/// The sheet's Add: looks at what was typed, then asks the server
fn add(ui: &AppWindow, st: &Shared, user: &str, server: &str, pass: String) {
    let g = ui.global::<Settings>();
    if CHECKS.with(|c| c.borrow().running.is_some()) {
        return;
    }
    let form = match st.try_borrow() {
        Ok(s) => read_form(&s.store.data.accounts, user, server, &pass),
        Err(_) => return,
    };
    let form = match form {
        Ok(f) => f,
        Err(e) => return g.set_acc_error(e.into()),
    };
    let Some(n) = CHECKS.with(|c| c.borrow_mut().start()) else { return };
    g.set_acc_error("".into());
    g.set_acc_checking(true);
    // without Calendar's Network permission the answer is that, at once
    ctl_caldav::check(form.server.clone(), form.user.clone(), pass.clone(), move |r| answered(n, form, pass, r));
}

/// The server's answer, on the interface thread
fn answered(n: u64, form: Form, pass: String, r: Result<Found, String>) {
    if !CHECKS.with(|c| c.borrow_mut().finish(n)) {
        return;
    }
    let (Some(ui), Some(st)) = (controller::ui_handle(), controller::shared()) else { return };
    // Settings was left meanwhile: as if cancelled
    if !on_screen(&ui) {
        return close(&ui);
    }
    let g = ui.global::<Settings>();
    g.set_acc_checking(false);
    let fail = |e: String| g.set_acc_error(e.into());
    let found = match r {
        Ok(f) if f.calendars.is_empty() => return fail(tr("No calendars found at this address")),
        Ok(f) => f,
        Err(e) => return fail(e),
    };
    let Ok(mut s) = st.try_borrow_mut() else { return fail(tr("The account could not be added. Try again")) };
    let (id, new) = match keep(&mut s.store, &form, &found, |id| accounts::set_pass(id, Some(&pass))) {
        Ok(x) => x,
        Err(Refused::Known) => return fail(known()),
        Err(Refused::Password) => return fail(no_vault()),
    };
    s.store.save();
    // a file left under one of the new ids must not be taken for theirs: no
    // sync before they are gone, whoever asks. Goes on if the page is left
    ctl_caldav::hold(&id);
    drop(s);
    g.set_acc_found(controller::model(found.calendars.iter().map(|c| c.name.clone().into()).collect()));
    crate::ctl_settings::refresh(&ui);
    crate::bg(move || {
        crate::calcache::forget(&new);
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(st) = controller::shared() {
                ctl_caldav::release(&st, &id);
            }
        });
    });
}

/// The sheet's Save: asks the account's server about the new password
fn change(ui: &AppWindow, st: &Shared, id: &str, pass: String) {
    let g = ui.global::<Settings>();
    if CHECKS.with(|c| c.borrow().running.is_some()) {
        return;
    }
    let a = match st.try_borrow() {
        Ok(s) => s.store.data.accounts.iter().find(|a| a.id == id).cloned(),
        Err(_) => return,
    };
    let Some(a) = a else { return close(ui) };
    if pass.is_empty() {
        return g.set_acc_error(tr("Write the password").into());
    }
    let Some(n) = CHECKS.with(|c| c.borrow_mut().start()) else { return };
    g.set_acc_error("".into());
    g.set_acc_checking(true);
    ctl_caldav::check(a.server, a.user, pass.clone(), move |r| change_answered(n, a.id, pass, r));
}

/// The server's answer, on the interface thread. Until the vault has the
/// new password the old one stays
fn change_answered(n: u64, id: String, pass: String, r: Result<Found, String>) {
    if !CHECKS.with(|c| c.borrow_mut().finish(n)) {
        return;
    }
    let (Some(ui), Some(st)) = (controller::ui_handle(), controller::shared()) else { return };
    if !on_screen(&ui) {
        return close(&ui);
    }
    let g = ui.global::<Settings>();
    g.set_acc_checking(false);
    let fail = |e: String| g.set_acc_error(e.into());
    if let Err(e) = r {
        return fail(e);
    }
    let not_saved = || tr("The password could not be saved. The old one is still in use");
    let Ok(mut s) = st.try_borrow_mut() else { return fail(not_saved()) };
    let kept = renew(&mut s.store, &id, |id| accounts::set_pass(id, Some(&pass)));
    if kept == Some(true) {
        s.store.save();
    }
    drop(s);
    match kept {
        None => close(&ui),
        Some(false) => fail(locked().unwrap_or_else(not_saved)),
        Some(true) => {
            close(&ui);
            tell(tr("Password changed"));
            ctl_caldav::new_pass(&id);
            // one that runs still has the old password: once more after it
            ctl_caldav::sync_account(&st, &id, false);
            synced(&ui);
        }
    }
}

/// Why the vault did not take a new account's password
fn no_vault() -> String {
    locked().unwrap_or_else(|| tr("The password could not be saved, so the account was not added"))
}

/// What to do when the vault is locked. None: it is not
fn locked() -> Option<String> {
    #[cfg(feature = "native")]
    if !crate::vault::unlocked() {
        return Some(tr("Saved passwords are locked. Lock the phone, unlock it and try again"));
    }
    None
}

/// The question's Remove
fn remove(ui: &AppWindow, st: &Shared, id: &str) {
    close(ui);
    let Ok(mut s) = st.try_borrow_mut() else { return };
    if !s.store.data.accounts.iter().any(|a| a.id == id) {
        return;
    }
    let gone = s.store.remove_account(id);
    s.store.save();
    let forgotten = accounts::set_pass(id, None);
    let back = back_text(&s.store.data, &gone.back);
    controller::push_calendar(ui, &s);
    crate::ctl_settings::account_gone(ui, &s, id);
    drop(s);
    crate::bg(move || crate::calcache::forget(&gone.cals));
    tell(tr("Account removed"));
    if !forgotten {
        tell(tr("Its password could not be erased from this phone"));
    }
    back.into_iter().for_each(tell);
    ctl_caldav::changed(st);
}

pub fn wire(ui: &AppWindow, st: &Shared) {
    let g = ui.global::<Settings>();
    g.on_acc_hint(|user| {
        // `preset`'s own words, written here for the translations
        if accounts::preset(&user).is_some() { tr("Use an app password").into() } else { "".into() }
    });
    let (w, s) = (ui.as_weak(), st.clone());
    g.on_add_account(move |user, server, pass| {
        if let Some(ui) = w.upgrade() {
            add(&ui, &s, &user, &server, pass.to_string());
        }
    });
    let (w, s) = (ui.as_weak(), st.clone());
    g.on_change_password(move |id, pass| {
        if let Some(ui) = w.upgrade() {
            change(&ui, &s, &id, pass.to_string());
        }
    });
    let (w, s) = (ui.as_weak(), st.clone());
    g.on_remove_account(move |id| {
        if let Some(ui) = w.upgrade() {
            remove(&ui, &s, &id);
        }
    });
    let w = ui.as_weak();
    g.on_acc_close(move || {
        if let Some(ui) = w.upgrade() {
            close(&ui);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caldav::RemoteCal;
    use crate::store::Data;

    fn account(server: &str, user: &str) -> Account {
        Account { kind: "caldav".into(), server: server.into(), user: user.into(), cal: true, ..Default::default() }
    }
    fn found(names: &[&str]) -> Found {
        let calendars = names.iter().map(|n| RemoteCal { href: format!("https://dav.example.org/ada/{n}/"), name: n.to_string(), writable: true, ..Default::default() }).collect();
        Found { principal: "https://dav.example.org/p/ada/".into(), home: "https://dav.example.org/ada/".into(), calendars }
    }
    fn form(server: &str) -> Form {
        Form { user: "ada".into(), server: server.into() }
    }

    #[test]
    fn a_servers_address_is_cleaned() {
        for (typed, clean) in [
            ("cloud.example.org", "https://cloud.example.org/"),
            ("  https://Cloud.Example.org/dav  ", "https://cloud.example.org/dav"),
            ("https://ada:secret@cloud.example.org/dav/", "https://cloud.example.org/dav/"),
            ("ada:secret@cloud.example.org", "https://cloud.example.org/"),
            ("ada@cloud.example.org:8443", "https://cloud.example.org:8443/"),
            ("https://cloud.example.org:443/", "https://cloud.example.org/"),
            ("https://cloud.example.org/dav/?token=secret#secret", "https://cloud.example.org/dav/"),
            ("HTTPS://cloud.example.org", "https://cloud.example.org/"),
            ("http://localhost:5232/", "http://localhost:5232/"),
            ("http://127.0.0.1:5232", "http://127.0.0.1:5232/"),
        ] {
            assert_eq!(clean_server(typed).as_deref(), Ok(clean), "{typed}");
        }
        for typed in ["http://cloud.example.org/", "http://ada:secret@cloud.example.org", "http://localhost.example.org"] {
            assert_eq!(clean_server(typed), Err("This server needs https://".into()), "{typed}");
        }
        // not an address: refused, and the words never repeat what was typed
        for typed in ["", "   ", "ftp://cloud.example.org", "https://", "my server", "https://ada:se/cret@cloud.example.org"] {
            assert_eq!(clean_server(typed), Err("Write the server's address, like cloud.example.org".into()), "{typed}");
        }
    }

    #[test]
    fn the_same_account_twice() {
        let have = [account("https://cloud.example.org/dav", "ada"), account("https://caldav.icloud.com/", "ada@icloud.com")];
        for (server, user) in [
            ("https://cloud.example.org/dav", "ada"),
            ("https://cloud.example.org/dav/", "ada"),
            ("https://CLOUD.example.org:443/dav/", "ada"),
            ("https://caldav.icloud.com", "Ada@iCloud.com"),
        ] {
            assert!(is_known(&have, server, user), "{server} {user}");
        }
        for (server, user) in [
            ("https://cloud.example.org/dav", "bob"),
            ("https://cloud.example.org/dav", "Ada"),
            ("https://cloud.example.org:8443/dav", "ada"),
            ("https://cloud.example.org/other", "ada"),
            // a path is another one in capitals
            ("https://cloud.example.org/DAV", "ada"),
            ("https://caldav.icloud.com/", "ada"),
        ] {
            assert!(!is_known(&have, server, user), "{server} {user}");
        }
    }

    #[test]
    fn what_was_typed_is_looked_at_first() {
        let have = [account("https://cloud.example.org/", "ada")];
        assert_eq!(read_form(&have, " bob ", "ada:x@cloud.example.org", "pw"), Ok(Form { user: "bob".into(), server: "https://cloud.example.org/".into() }));
        // a known provider: its server, whatever is in the hidden field
        assert_eq!(read_form(&have, "ada@icloud.com", "left.example.org", "pw").unwrap().server, "https://caldav.icloud.com/");
        let no = |u, s, p| read_form(&have, u, s, p).unwrap_err();
        assert_eq!(no(" ", "cloud.example.org", "pw"), "Write your email or username");
        assert_eq!(no("bob", "", "pw"), "Write the server's address, like cloud.example.org");
        assert_eq!(no("bob", "cloud.example.org", ""), "Write the password");
        assert_eq!(no("ada", "Cloud.Example.org", "pw"), "This account is already here");
    }

    #[test]
    fn an_account_is_kept_only_with_its_password() {
        let mut s = Store::memory(Data::default());
        let r = keep(&mut s, &form("https://dav.example.org/"), &found(&["Home"]), |_| false);
        assert_eq!(r, Err(Refused::Password));
        assert!(s.data.accounts.is_empty() && s.data.account_cals.is_empty());

        let mut under = String::new();
        let (id, new) = keep(&mut s, &form("https://dav.example.org/"), &found(&["Home", "Work"]), |id| {
            under = id.into();
            true
        })
        .unwrap();
        assert_eq!(under, id, "the password is under the account's own id");
        assert_eq!(new.len(), 2, "files that may be left under these ids");
        let a = &s.data.accounts[0];
        assert_eq!((a.id.as_str(), a.kind.as_str(), a.label.as_str(), a.user.as_str(), a.cal, a.contacts, a.last_sync), (id.as_str(), "caldav", "dav.example.org", "ada", true, false, 0));
        assert_eq!((a.server.as_str(), a.home.as_str()), ("https://dav.example.org/", "https://dav.example.org/ada/"));
        assert_eq!(s.data.account_cals.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Home", "Work"]);

        // added in the meantime
        assert_eq!(keep(&mut s, &form("https://dav.example.org"), &found(&["Home"]), |_| true), Err(Refused::Known));
        assert_eq!(s.data.accounts.len(), 1);
        // the same one, typed another way: the server gives the same principal
        let other = Form { user: "ada@example.org".into(), server: "https://example.org/".into() };
        assert_eq!(keep(&mut s, &other, &found(&["Home"]), |_| true), Err(Refused::Known));
        assert_eq!(s.data.accounts.len(), 1);
        // a principal nobody gave says nothing
        s.data.accounts[0].principal.clear();
        assert!(keep(&mut s, &other, &Found { principal: String::new(), ..found(&["Home"]) }, |_| true).is_ok());
    }

    #[test]
    fn a_new_password_changes_nothing_else() {
        let mut s = Store::memory(Data::default());
        let (id, _) = keep(&mut s, &form("https://dav.example.org/"), &found(&["Home"]), |_| true).unwrap();
        let cal = s.data.account_cals[0].id.clone();
        s.data.account_cals[0].sync_token = "t1".into();
        s.queue(pending(&cal, "1"));
        s.data.accounts[0].error = "Wrong username or password".into();
        let before = serde_json::to_string(&s.data).unwrap();

        assert_eq!(renew(&mut s, &id, |_| false), Some(false));
        assert_eq!(serde_json::to_string(&s.data).unwrap(), before, "the vault said no: all as it was");

        let mut under = String::new();
        assert_eq!(renew(&mut s, &id, |id| { under = id.into(); true }), Some(true));
        assert_eq!(under, id);
        assert_eq!(s.data.accounts[0].error, "");
        s.data.accounts[0].error = "Wrong username or password".into();
        assert_eq!(serde_json::to_string(&s.data).unwrap(), before, "calendars and queue stay");

        assert_eq!(renew(&mut s, "a9", |_| panic!("no password for an account that is gone")), None);
    }

    #[test]
    fn names_of_accounts() {
        assert_eq!(label("ada@icloud.com", "https://caldav.icloud.com/"), "iCloud");
        assert_eq!(label("ada@fastmail.com", "https://caldav.fastmail.com/"), "Fastmail");
        assert_eq!(label("ada", "https://cloud.example.org:8443/dav/"), "cloud.example.org");
    }

    #[test]
    fn account_status_lines() {
        let a = account("https://dav.example.org/", "ada");
        let now = Local::now();
        assert_eq!(status(&a, now), ("Not synced yet".into(), false));
        let a = Account { last_sync: now.timestamp(), ..a };
        assert_eq!(status(&a, now), (format!("Last sync: {}", now.format("%H:%M")), false));
        let old = now - chrono::Duration::days(3);
        assert_eq!(status(&Account { last_sync: old.timestamp(), ..a.clone() }, now), (format!("Last sync: {}", crate::calendar::short_label(old.date_naive())), false));
        let bad = Account { error: "Wrong username or password".into(), ..a };
        assert_eq!(status(&bad, now), ("Wrong username or password".into(), true));
    }

    #[test]
    fn one_check_at_a_time_and_no_late_answers() {
        let mut c = Checks::default();
        let a = c.start().unwrap();
        assert_eq!(c.start(), None, "Add pressed twice");
        assert!(c.finish(a));
        assert!(!c.finish(a), "only once");
        let b = c.start().unwrap();
        c.cancel();
        assert!(!c.finish(b), "cancelled");
        let d = c.start().unwrap();
        assert!(!c.finish(b), "the answer of the cancelled one, while another runs");
        assert_eq!(c.start(), None);
        assert!(c.finish(d));
    }

    fn pending(cal: &str, n: &str) -> crate::store::Pending {
        crate::store::Pending { cal: cal.into(), href: format!("https://dav.example.org/ada/{n}.ics"), op: "put".into(), ..Default::default() }
    }

    #[test]
    fn the_question_names_what_is_lost() {
        let mut s = Store::memory(Data::default());
        let (a, _) = keep(&mut s, &form("https://dav.example.org/"), &found(&["Home"]), |_| true).unwrap();
        let (b, _) = keep(&mut s, &Form { user: "bob".into(), ..form("https://dav.example.org/") }, &Found { principal: "https://dav.example.org/p/bob/".into(), ..found(&["Home"]) }, |_| true).unwrap();
        let cal = |s: &Store, id: &str| s.data.account_cals.iter().find(|c| c.account == id).unwrap().id.clone();
        let (ca, cb) = (cal(&s, &a), cal(&s, &b));
        let plain = "ada\nIts events leave this phone. Nothing is deleted on the server.";
        assert_eq!(question(&s.data, &a), Some(("Remove dav.example.org?".into(), plain.into())));
        // the other account's changes are not at stake
        s.queue(pending(&cb, "1"));
        assert_eq!(question(&s.data, &a).unwrap().1, plain);
        // an event of the phone's own on its way there comes back: not lost
        s.queue(crate::store::Pending { own: true, is_new: true, ..pending(&ca, "2") });
        assert_eq!(question(&s.data, &a).unwrap().1, plain);
        s.queue(pending(&ca, "3"));
        assert_eq!(question(&s.data, &a).unwrap().1, format!("{plain}\n\n1 change made on this phone was not sent yet. It will be lost."));
        s.queue(crate::store::Pending { op: "delete".into(), ..pending(&ca, "4") });
        assert_eq!(question(&s.data, &a).unwrap().1, format!("{plain}\n\n2 changes made on this phone were not sent yet. They will be lost."));
        assert_eq!(question(&s.data, "a9"), None);
    }

    #[test]
    fn events_that_came_back_are_named() {
        let mut s = Store::memory(Data::default());
        let _ = keep(&mut s, &form("https://dav.example.org/"), &found(&["Home"]), |_| true).unwrap();
        let cal = s.data.account_cals[0].id.clone();
        let e = |title: &str, cal: &str| crate::store::Event { title: title.into(), cal: cal.into(), ..blank() };
        assert!(back_text(&s.data, &[]).is_empty());
        assert_eq!(back_text(&s.data, &[e("Tea", ""), e("Dentist", &cal)]), ["“Tea” was not on the server yet. It is kept on this phone.", "“Dentist” was not moved yet. It is back in Home."]);
        let many: Vec<_> = (0..4).map(|n| e(&n.to_string(), "")).collect();
        assert_eq!(back_text(&s.data, &many), ["4 events were not on the server yet. They are back where they were."]);
    }
    fn blank() -> crate::store::Event {
        let mut s = Store::memory(Data::default());
        s.add_event_full("2026-12-28", "09:00", "x", 0);
        s.data.events.remove(0)
    }
}
