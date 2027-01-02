//! Chiamate e SMS tramite ModemManager (mmcli). Tutto passa da qui, così
//! quando il modem dei Lumia funzionerà in mainline la shell è già pronta.

use std::collections::HashMap;
use std::process::Command;

fn mmcli(args: &[&str]) -> Option<String> {
    let out = Command::new("mmcli").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

/// mmcli -K prints every value through g_strescape: letters outside ASCII come
/// as octal bytes ("caf\303\251" for "café"), and \\ \" \n \r \t \b \f as
/// themselves. Back to the real text (SMS with accents, operator names).
pub fn unescape(s: &str) -> String {
    if !s.contains('\\') {
        return s.to_string();
    }
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' || i + 1 >= b.len() {
            out.push(b[i]);
            i += 1;
            continue;
        }
        let c = b[i + 1];
        if (b'0'..=b'7').contains(&c) {
            // up to three octal digits make one byte
            let mut v: u32 = 0;
            let mut n = 0;
            while n < 3 && i + 1 + n < b.len() && (b'0'..=b'7').contains(&b[i + 1 + n]) {
                v = v * 8 + (b[i + 1 + n] - b'0') as u32;
                n += 1;
            }
            out.push((v & 0xff) as u8);
            i += 1 + n;
            continue;
        }
        out.push(match c {
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'b' => 8,
            b'f' => 12,
            other => other,
        });
        i += 2;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Output "chiave : valore" di mmcli -K
pub fn parse_kv(s: &str) -> HashMap<String, String> {
    s.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once(" : ")?;
            Some((k.trim().to_string(), unescape(v.trim())))
        })
        .collect()
}

/// Percorsi D-Bus in un elenco di mmcli (Call, SMS, Modem)
pub fn parse_paths(s: &str, kind: &str) -> Vec<String> {
    let needle = format!("/org/freedesktop/ModemManager1/{kind}/");
    s.split_whitespace().filter(|w| w.starts_with(&needle)).map(|w| w.to_string()).collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub present: bool,
    pub operator: String,
    pub signal: i32,
    pub state: String,
    pub tech: String,
    /// what the SIM asks before it works: "sim-pin", "sim-puk" or "" (none)
    pub lock: String,
    /// tries left for that code (-1 unknown)
    pub retries: i32,
    /// D-Bus path of the SIM
    pub sim: String,
    /// why the modem is "failed" ("sim-missing" with no SIM in)
    pub failed: String,
}

/// Airplane mode on: the modem is never switched on by keep_up
pub static AIRPLANE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Called every few seconds with the modem status, on the modem thread.
/// ModemManager leaves the modem off ("disabled") after the PIN and never
/// looks again at a modem it found without a SIM: switch it on once the SIM
/// is ready, and look for a SIM put in while the phone is on
pub fn keep_up(st: &Status) {
    use std::sync::atomic::Ordering::Relaxed;
    use std::sync::Mutex;
    static LAST: Mutex<(u64, u64)> = Mutex::new((0, 0));
    if !st.present {
        return;
    }
    let now = crate::keys::mono_secs();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if st.state == "disabled" && st.lock.is_empty() && !AIRPLANE.load(Relaxed) && now.saturating_sub(last.0) >= 20 {
        last.0 = now;
        let _ = mmcli(&["-m", "any", "-e"]);
    }
    // no SIM: ModemManager probes again (a SIM slid in shows its PIN screen
    // or joins the network within a minute), at most once a minute
    if st.state == "failed" && st.failed == "sim-missing" && now.saturating_sub(last.1) >= 60 {
        last.1 = now;
        crate::system::helper(&["modem", "reprobe"]);
    }
}

pub fn status() -> Status {
    let Some(list) = mmcli(&["-L"]) else { return Status::default() };
    if parse_paths(&list, "Modem").is_empty() {
        return Status::default();
    }
    let kv = mmcli(&["-m", "any", "-K"]).map(|s| parse_kv(&s)).unwrap_or_default();
    status_from(&kv)
}

pub fn status_from(kv: &HashMap<String, String>) -> Status {
    let get = |k: &str| kv.get(k).cloned().filter(|v| v != "--").unwrap_or_default();
    Status {
        present: true,
        operator: get("modem.3gpp.operator-name"),
        signal: get("modem.generic.signal-quality.value").parse().unwrap_or(0),
        state: get("modem.generic.state"),
        // all of them: on 5G over a 4G cell (NSA) the first is lte
        tech: (1..=4).filter_map(|i| kv.get(&format!("modem.generic.access-technologies.value[{i}]"))).filter(|v| *v != "--").cloned().collect::<Vec<_>>().join(","),
        lock: {
            let l = get("modem.generic.unlock-required");
            // the second PIN only protects a few settings of the card: with it
            // still closed the SIM works, so it is no lock
            if matches!(l.as_str(), "none" | "sim-pin2" | "sim-puk2") { String::new() } else { l }
        },
        retries: (1..=6)
            .filter_map(|i| kv.get(&format!("modem.generic.unlock-retries.value[{i}]")))
            .find_map(|v| {
                let l = get("modem.generic.unlock-required");
                let (name, n) = v.split_once(" (")?;
                (name.trim() == l).then(|| n.trim_end_matches(')').parse().ok()).flatten()
            })
            .unwrap_or(-1),
        sim: get("modem.generic.sim"),
        failed: get("modem.generic.state-failed-reason"),
    }
}

/// The network's name beside the bars: the best of what the modem uses
pub fn tech_label(tech: &str) -> &'static str {
    let t = tech.to_lowercase();
    let has = |names: &[&str]| names.iter().any(|n| t.contains(n));
    if has(&["5g"]) { "5G" }
    else if has(&["lte"]) { "4G" }
    else if has(&["hspa", "hsdpa", "hsupa", "umts", "evdo"]) { "3G" }
    else if has(&["edge", "gprs", "gsm"]) { "2G" }
    else { "" }
}

/// The SIM PIN: true when the SIM accepted it
pub fn unlock_pin(sim: &str, pin: &str) -> bool {
    if sim.is_empty() || pin.is_empty() || !pin.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    mmcli(&["-i", sim, &format!("--pin={pin}")]).is_some()
}

/// The PUK (after three wrong PINs) and a new PIN
pub fn unlock_puk(sim: &str, puk: &str, new_pin: &str) -> bool {
    if sim.is_empty() || !puk.chars().all(|c| c.is_ascii_digit()) || !new_pin.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    mmcli(&["-i", sim, &format!("--puk={puk}"), &format!("--pin={new_pin}")]).is_some()
}

/// GPS through the modem (QMI location): on or off
pub fn set_location(on: bool) -> bool {
    if on {
        mmcli(&["-m", "any", "--location-enable-gps-nmea", "--location-enable-gps-raw"]).is_some()
    } else {
        mmcli(&["-m", "any", "--location-disable-gps-nmea", "--location-disable-gps-raw"]).is_some()
    }
}

/// The modem quiet while the phone sleeps (`quiet`), or back as before:
/// the GPS (only when its switch is on) and the signal strength reports.
/// Each wakes the phone: the GPS a line a second, the signal at every small
/// change; asleep they are reported only after a change of 30 dB (Lumia 636,
/// 12/15: 12 wake-ups in 100 min instead of 162)
pub fn quiet_args(quiet: bool, gps: bool) -> Vec<Vec<&'static str>> {
    let mut v = vec![];
    if gps {
        v.push(if quiet {
            vec!["-m", "any", "--location-disable-gps-nmea", "--location-disable-gps-raw"]
        } else {
            vec!["-m", "any", "--location-enable-gps-nmea", "--location-enable-gps-raw"]
        });
    }
    v.push(vec!["-m", "any", if quiet { "--signal-setup-thresholds=rssi-threshold=30" } else { "--signal-setup-thresholds=rssi-threshold=0" }]);
    v
}

/// See quiet_args. A command that fails only costs wake-ups
pub fn set_quiet(quiet: bool, gps: bool) {
    for args in quiet_args(quiet, gps) {
        let _ = mmcli(&args);
    }
}

/// Satellite predictions for the GPS (Qualcomm XTRA): only phones whose
/// device ships the helper (the Lumia 636's modem, which ModemManager does
/// not feed). A first position outdoors in about 30 s instead of 1 min 45
const XTRA: &str = "/usr/libexec/cheip/cheip-xtra";

pub fn xtra_available() -> bool {
    std::path::Path::new(XTRA).exists()
}

/// Time to ask the helper: the switch is on and the last try allows it
/// (`next`: when, in seconds of the wall clock: it goes on in sleep)
pub fn xtra_due(on: bool, next: Option<i64>, now: i64) -> bool {
    on && next.is_none_or(|t| now >= t)
}

/// The next try: an hour after it worked (the helper downloads at most once
/// a day itself), 5 minutes after it did not (no network yet at start)
pub fn xtra_next(now: i64, ok: bool) -> i64 {
    now + if ok { 3600 } else { 300 }
}

/// The modem's predictions topped up if they run out within a day, in the
/// background. `on`: the switch in Settings > Location
pub fn xtra_refresh(on: bool) {
    static NEXT: std::sync::Mutex<Option<i64>> = std::sync::Mutex::new(None);
    if !xtra_available() {
        return;
    }
    let now = chrono::Utc::now().timestamp();
    {
        let mut next = NEXT.lock().unwrap_or_else(|e| e.into_inner());
        if !xtra_due(on, *next, now) {
            return;
        }
        // nobody else starts one while this runs
        *next = Some(now + 600);
    }
    std::thread::spawn(move || {
        let ok = crate::system::helper(&["modem", "xtra"]);
        *NEXT.lock().unwrap_or_else(|e| e.into_inner()) = Some(xtra_next(chrono::Utc::now().timestamp(), ok));
    });
}

/// What ModemManager says about the position
#[derive(Debug, PartialEq)]
pub enum Fix {
    At(f64, f64),
    /// it runs the modem, its GPS has no position yet
    NotYet,
    /// it does not run the modem (no SIM: it gives up on it)
    NoModemManager,
}

/// `out`: `mmcli -m any --location-get -K`, None if it failed
pub fn from_mm(out: Option<&str>) -> Fix {
    let Some(out) = out else { return Fix::NoModemManager };
    let kv = parse_kv(out);
    let num = |k: &str| kv.get(k).and_then(|v| v.parse::<f64>().ok());
    match (num("modem.location.gps.latitude"), num("modem.location.gps.longitude")) {
        (Some(a), Some(b)) if a != 0.0 || b != 0.0 => Fix::At(a, b),
        _ => Fix::NotYet,
    }
}
/// The last fix, if the GPS has one: (latitude, longitude). Through
/// ModemManager when it runs the modem; without a SIM it gives up on the
/// modem, and the GPS is asked directly (cheip-helper modem gps-on). Never
/// both: a second LOC session made turning ModemManager's GPS on fail with
/// "LOC service: timeout", and it stayed off (phone, 12/15)
pub fn location() -> Option<(f64, f64)> {
    match from_mm(mmcli(&["-m", "any", "--location-get", "-K"]).as_deref()) {
        Fix::At(a, b) => Some((a, b)),
        Fix::NotYet => None,
        Fix::NoModemManager => gnss(),
    }
}

/// The GPS without ModemManager: asked to run (again) at most once a
/// minute, the last NMEA line read from what the helper writes
fn gnss() -> Option<(f64, f64)> {
    static ASKED: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    {
        let mut a = ASKED.lock().unwrap_or_else(|e| e.into_inner());
        if a.is_none_or(|t| t.elapsed().as_secs() >= 60) {
            *a = Some(std::time::Instant::now());
            std::thread::spawn(|| {
                crate::system::helper(&["modem", "gps-on"]);
            });
        }
    }
    let f = std::path::Path::new("/run/cheip-gnss/nmea");
    // a fix older than half a minute is not where the phone is now
    let fresh = std::fs::metadata(f).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e.as_secs() < 30);
    if !fresh {
        return None;
    }
    nmea_fix(&std::fs::read_to_string(f).ok()?)
}

/// latitude and longitude of a GGA (with a fix) or RMC (valid) sentence
pub fn nmea_fix(line: &str) -> Option<(f64, f64)> {
    let p: Vec<&str> = line.trim().split(',').collect();
    let (lat, ns, lon, ew) = if p.first()?.ends_with("GGA") {
        if p.get(6)?.parse::<u32>().unwrap_or(0) == 0 {
            return None;
        }
        (p.get(2)?, p.get(3)?, p.get(4)?, p.get(5)?)
    } else if p.first()?.ends_with("RMC") {
        if *p.get(2)? != "A" {
            return None;
        }
        (p.get(3)?, p.get(4)?, p.get(5)?, p.get(6)?)
    } else {
        return None;
    };
    let deg = |v: &str, d: usize| -> Option<f64> {
        let whole: f64 = v.get(..d)?.parse().ok()?;
        let min: f64 = v.get(d..)?.parse().ok()?;
        Some(whole + min / 60.0)
    };
    let mut la = deg(lat, 2)?;
    let mut lo = deg(lon, 3)?;
    if *ns == "S" {
        la = -la;
    }
    if *ew == "W" {
        lo = -lo;
    }
    Some((la, lo))
}

#[cfg(test)]
mod gnss_tests {
    #[test]
    fn reads_a_fix() {
        let (la, lo) = super::nmea_fix("$GPGGA,123519,4543.530,N,00837.740,E,1,08,0.9,545.4,M,46.9,M,,*47").unwrap();
        assert!((la - 45.7255).abs() < 1e-3 && (lo - 8.629).abs() < 1e-3);
        assert!(super::nmea_fix("$GPGGA,,,,,,0,,,,,,,,*66").is_none());
        assert!(super::nmea_fix("$GPRMC,,V,,,,,,,,,,N*53").is_none());
    }

    #[test]
    fn modem_manager_answering_without_a_fix_is_no_fix_yet() {
        // the GPS straight over QMI only when ModemManager does not run the
        // modem: a second LOC session made turning its GPS on fail (12/15)
        let none = "modem.location.gps.latitude : --\nmodem.location.gps.longitude : --";
        assert_eq!(super::from_mm(Some(none)), super::Fix::NotYet);
        let zero = "modem.location.gps.latitude : 0\nmodem.location.gps.longitude : 0";
        assert_eq!(super::from_mm(Some(zero)), super::Fix::NotYet);
        let here = "modem.location.gps.latitude : 45.7255\nmodem.location.gps.longitude : 8.629";
        assert_eq!(super::from_mm(Some(here)), super::Fix::At(45.7255, 8.629));
        assert_eq!(super::from_mm(None), super::Fix::NoModemManager);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub path: String,
    pub number: String,
    pub incoming: bool,
    pub state: String,
}

/// Control socket of the userspace VoLTE/IMS daemon (`cheip-phone`).
pub const IMS_SOCK: &str = "/run/cheip-phone/ctl.sock";

/// Emergency numbers that are not supported on this phone.
pub fn is_emergency(number: &str) -> bool {
    let digits: String = number.chars().filter(|c| c.is_ascii_digit()).collect();
    const BLOCKED: &[&str] = &["110", "118", "119", "112", "911"];
    if BLOCKED.contains(&digits.as_str()) {
        return true;
    }
    digits.strip_prefix("81").is_some_and(|rest| BLOCKED.contains(&rest))
}

pub fn is_ims_call(path: &str) -> bool {
    path.starts_with("ims:")
}

pub fn ims_available() -> bool {
    std::path::Path::new(IMS_SOCK).exists()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImsStatus {
    pub present: bool,
    pub ready: bool,
    pub modem_failed: bool,
    pub state: String,
    pub call: Option<Call>,
}

pub fn parse_ims_status(line: &str) -> Option<ImsStatus> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    if !v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) {
        return None;
    }
    let state = v.get("state").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let call = v.get("call").and_then(|c| {
        if c.is_null() {
            return None;
        }
        Some(Call {
            path: c.get("id")?.as_str()?.to_string(),
            number: c.get("number").and_then(|x| x.as_str()).unwrap_or("").to_string(),
            incoming: c.get("incoming").and_then(|x| x.as_bool()).unwrap_or(false),
            state: c.get("state").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        })
    });
    Some(ImsStatus {
        present: true,
        ready: state == "ready",
        modem_failed: state == "modem_failed",
        state,
        call,
    })
}

#[cfg(unix)]
fn ims_rpc(req: &serde_json::Value) -> Option<serde_json::Value> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;
    if !std::path::Path::new(IMS_SOCK).exists() {
        return None;
    }
    let mut s = UnixStream::connect(IMS_SOCK).ok()?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(1)));
    let mut line = serde_json::to_string(req).ok()?;
    line.push('\n');
    s.write_all(line.as_bytes()).ok()?;
    let mut resp = String::new();
    BufReader::new(s).read_line(&mut resp).ok()?;
    serde_json::from_str(resp.trim()).ok()
}

#[cfg(not(unix))]
fn ims_rpc(_req: &serde_json::Value) -> Option<serde_json::Value> {
    None
}

pub fn ims_status() -> ImsStatus {
    let req = serde_json::json!({"cmd": "status"});
    let Some(v) = ims_rpc(&req) else { return ImsStatus::default() };
    parse_ims_status(&v.to_string()).unwrap_or_default()
}

pub fn call_from(path: &str, kv: &HashMap<String, String>) -> Call {
    let get = |k: &str| kv.get(k).cloned().unwrap_or_default();
    Call {
        path: path.to_string(),
        number: get("call.properties.number"),
        incoming: get("call.properties.direction") == "incoming",
        state: get("call.properties.state"),
    }
}

pub fn calls() -> Vec<Call> {
    let ims = ims_status();
    if ims.present {
        return ims.call.into_iter().collect();
    }
    let Some(list) = mmcli(&["-m", "any", "--voice-list-calls"]) else { return vec![] };
    parse_paths(&list, "Call")
        .into_iter()
        .filter_map(|p| mmcli(&["-o", &p, "-K"]).map(|s| call_from(&p, &parse_kv(&s))))
        .collect()
}

/// Starts a call and returns its call path or a short error code.
pub fn dial_checked(number: &str) -> Result<String, &'static str> {
    if is_emergency(number) {
        return Err("emergency_unsupported");
    }
    let clean: String = number.chars().filter(|c| c.is_ascii_digit() || *c == '+' || *c == '*' || *c == '#').collect();
    if clean.is_empty() {
        return Err("invalid_number");
    }
    if let Some(v) = ims_rpc(&serde_json::json!({"cmd": "dial", "number": clean})) {
        if v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) {
            if let Some(id) = v.get("id").and_then(|x| x.as_str()) {
                return Ok(id.to_string());
            }
        }
        return Err(match v.get("error").and_then(|x| x.as_str()).unwrap_or("") {
            "emergency_unsupported" => "emergency_unsupported",
            "not_registered" => "not_registered",
            "busy" => "busy",
            _ => "dial_failed",
        });
    }
    let out = mmcli(&["-m", "any", &format!("--voice-create-call=number={clean}")]).ok_or("dial_failed")?;
    let path = parse_paths(&out, "Call").into_iter().next().ok_or("dial_failed")?;
    mmcli(&["-o", &path, "--start"]).ok_or("dial_failed")?;
    Ok(path)
}

/// Avvia una chiamata, restituisce il percorso D-Bus
pub fn dial(number: &str) -> Option<String> {
    dial_checked(number).ok()
}

pub fn accept(path: &str) -> bool {
    if is_ims_call(path) {
        return ims_rpc(&serde_json::json!({"cmd": "answer", "id": path}))
            .and_then(|v| v.get("ok").and_then(|x| x.as_bool()))
            .unwrap_or(false);
    }
    mmcli(&["-o", path, "--accept"]).is_some()
}

/// A keypad tone during the call (IVR menus)
pub fn dtmf(path: &str, tone: &str) -> bool {
    if is_ims_call(path) {
        return ims_rpc(&serde_json::json!({"cmd": "dtmf", "id": path, "tone": tone}))
            .and_then(|v| v.get("ok").and_then(|x| x.as_bool()))
            .unwrap_or(false);
    }
    mmcli(&["-o", path, &format!("--send-dtmf={tone}")]).is_some()
}

/// Puts the active call on hold, or brings the held one back
/// (ModemManager: hold the active calls, take the held or waiting one)
pub fn hold_swap() {
    if ims_available() {
        return;
    }
    let _ = mmcli(&["-m", "any", "--voice-hold-and-accept"]);
}

/// Microphone off during a call
pub fn set_mic_mute(on: bool) {
    if ims_available() {
        let _ = ims_rpc(&serde_json::json!({"cmd": "mute", "on": on}));
        return;
    }
    crate::voice::mute(on);
}

/// Loudspeaker or earpiece during a call
pub fn set_speaker(on: bool) {
    if ims_available() {
        let _ = ims_rpc(&serde_json::json!({"cmd": "speaker", "on": on}));
        return;
    }
    crate::voice::route(on);
}

pub fn hangup(path: &str) -> bool {
    if is_ims_call(path) {
        return ims_rpc(&serde_json::json!({"cmd": "hangup", "id": path}))
            .and_then(|v| v.get("ok").and_then(|x| x.as_bool()))
            .unwrap_or(false);
    }
    mmcli(&["-o", path, "--hangup"]).is_some()
}

/// ModemManager keeps every ended call until it is deleted, and calls() asks
/// for each of them every second
pub fn forget_call(path: &str) {
    mmcli(&["-m", "any", &format!("--voice-delete-call={path}")]);
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sms {
    pub path: String,
    pub number: String,
    pub text: String,
    /// RFC 3339 dal modem
    pub timestamp: String,
    pub outgoing: bool,
}

pub fn sms_from(path: &str, kv: &HashMap<String, String>) -> Sms {
    let get = |k: &str| kv.get(k).cloned().unwrap_or_default();
    Sms {
        path: path.to_string(),
        number: get("sms.content.number"),
        text: get("sms.content.text"),
        timestamp: get("sms.properties.timestamp"),
        outgoing: get("sms.properties.pdu-type") == "submit",
    }
}

/// When an SMS was sent. ModemManager writes the time zone as short as it can,
/// "+01": RFC 3339 wants "+01:00"
pub fn sms_time(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let short = b.len() == 22 && matches!(b[19], b'+' | b'-');
    let full = if short { format!("{s}:00") } else { s.to_string() };
    chrono::DateTime::parse_from_rfc3339(&full).ok().map(|d| d.timestamp())
}

/// Parses `list_sms` IPC response from `cheip-phone` into shell `Sms` records.
pub fn parse_ims_sms_list(v: &serde_json::Value) -> Vec<Sms> {
    if !v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) {
        return vec![];
    }
    v.get("sms")
        .and_then(|x| x.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let id = item.get("id")?.as_str()?;
                    let number = item.get("sender").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    let text = item.get("text").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    let timestamp = item.get("timestamp").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    Some(Sms { path: id.to_string(), number, text, timestamp, outgoing: false })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn ims_received_sms() -> Vec<Sms> {
    let Some(v) = ims_rpc(&serde_json::json!({"cmd": "list_sms"})) else { return vec![] };
    parse_ims_sms_list(&v)
}

/// SMS ricevuti completi presenti nel modem o in `cheip-phone` (SMS over IMS)
pub fn received_sms() -> Vec<Sms> {
    let mut out: Vec<Sms> = mmcli(&["-m", "any", "--messaging-list-sms"])
        .map(|list| {
            parse_paths(&list, "SMS")
                .into_iter()
                .filter_map(|p| {
                    let kv = parse_kv(&mmcli(&["-s", &p, "-K"])?);
                    (kv.get("sms.properties.state").map(String::as_str) == Some("received")).then(|| sms_from(&p, &kv))
                })
                .collect()
        })
        .unwrap_or_default();
    out.extend(ims_received_sms());
    out
}

pub fn delete_sms(path: &str) {
    if path.starts_with("ims-sms:") {
        let _ = ims_rpc(&serde_json::json!({"cmd": "delete_sms", "id": path}));
        return;
    }
    mmcli(&["-m", "any", &format!("--messaging-delete-sms={path}")]);
}

/// mmcli separa i campi con la virgola e usa gli apici per i valori:
/// gli apici nel testo diventano apostrofi tipografici
pub fn sms_create_arg(number: &str, text: &str) -> String {
    let text = text.replace('\'', "\u{2019}");
    let number: String = number.chars().filter(|c| c.is_ascii_digit() || *c == '+').collect();
    format!("--messaging-create-sms=text='{text}',number='{number}'")
}

fn send_sms_ims(number: &str, text: &str) -> bool {
    let req = serde_json::json!({"cmd": "send_sms", "number": number, "text": text});
    let Some(v) = ims_rpc(&req) else { return false };
    if !v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) {
        return false;
    }
    let Some(id) = v.get("id").and_then(|x| x.as_str()).map(|s| s.to_string()) else {
        return false;
    };
    let status_req = serde_json::json!({"cmd": "sms_status", "id": id});
    for _ in 0..70 {
        std::thread::sleep(std::time::Duration::from_millis(500));
        if let Some(sv) = ims_rpc(&status_req) {
            match sv.get("state").and_then(|x| x.as_str()) {
                Some("sent") => return true,
                Some("failed") | Some("unknown") => return false,
                _ => {}
            }
        }
    }
    false
}

pub fn send_sms(number: &str, text: &str) -> bool {
    send_sms_retry(number, text, 1, std::time::Duration::ZERO)
}

/// Sends an SMS; when that fails (a network that drops the phone every minute
/// or two) the same message goes out again after a pause, up to `tries` times.
/// Uses `cheip-phone` (SMS over IMS) when registered; otherwise ModemManager.
pub fn send_sms_retry(number: &str, text: &str, tries: u32, pause: std::time::Duration) -> bool {
    if ims_status().ready {
        for i in 0..tries.max(1) {
            if i > 0 {
                std::thread::sleep(pause);
            }
            if send_sms_ims(number, text) {
                return true;
            }
        }
        return false;
    }
    let Some(out) = mmcli(&["-m", "any", &sms_create_arg(number, text)]) else { return false };
    let Some(path) = parse_paths(&out, "SMS").into_iter().next() else { return false };
    for i in 0..tries.max(1) {
        if i > 0 {
            std::thread::sleep(pause);
        }
        if mmcli(&["-s", &path, "--send"]).is_some() {
            return true;
        }
    }
    delete_sms(&path);
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODEM: &str = "modem.generic.state                          : registered
modem.generic.signal-quality.value           : 67
modem.generic.access-technologies.value[1]   : lte
modem.3gpp.operator-name                     : TIM";

    #[test]
    fn parses_ims_sms_list() {
        let v = serde_json::json!({
            "ok": true,
            "sms": [
                {"id": "ims-sms:1", "sender": "09012345678", "text": "テスト", "timestamp": "2027-01-01T17:12:33+09:00"}
            ]
        });
        let list = parse_ims_sms_list(&v);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].path, "ims-sms:1");
        assert_eq!(list[0].number, "09012345678");
        assert_eq!(list[0].text, "テスト");
        assert!(!list[0].outgoing);
        assert!(parse_ims_sms_list(&serde_json::json!({"ok": false})).is_empty());
    }

    #[test]
    fn pin2_does_not_lock_the_sim() {
        let lock = |l: &str| status_from(&parse_kv(&format!("modem.generic.unlock-required : {l}"))).lock;
        assert_eq!(lock("sim-pin2"), "");
        assert_eq!(lock("sim-puk2"), "");
        assert_eq!(lock("none"), "");
        assert_eq!(lock("sim-pin"), "sim-pin");
        assert_eq!(lock("sim-puk"), "sim-puk");
        assert_eq!(lock("ph-net-pin"), "ph-net-pin");
    }

    #[test]
    fn modem_status() {
        let lock = |l: &str| status_from(&parse_kv(&format!("modem.generic.unlock-required : {l}"))).lock;
        assert_eq!((lock("none").as_str(), lock("sim-pin").as_str(), lock("sim-pin2").as_str()), ("", "sim-pin", ""));
        let s = status_from(&parse_kv(MODEM));
        assert_eq!(s.operator, "TIM");
        assert_eq!(s.signal, 67);
        assert_eq!(s.state, "registered");
        assert_eq!(s.tech, "lte");
        assert_eq!(tech_label(&s.tech), "4G");
        // 5G beside a 4G cell: both are listed, 4G first
        let nsa = status_from(&parse_kv(&format!("{MODEM}\nmodem.generic.access-technologies.value[2]   : 5gnr")));
        assert_eq!(tech_label(&nsa.tech), "5G");
        assert_eq!((tech_label("umts"), tech_label("edge"), tech_label("")), ("3G", "2G", ""));
    }

    #[test]
    fn quiet_stops_the_gps_and_most_signal_reports() {
        let gps_off: Vec<&str> = vec!["-m", "any", "--location-disable-gps-nmea", "--location-disable-gps-raw"];
        let few: Vec<&str> = vec!["-m", "any", "--signal-setup-thresholds=rssi-threshold=30"];
        assert_eq!(quiet_args(true, true), vec![gps_off, few.clone()]);
        assert_eq!(quiet_args(true, false), vec![few]);
    }

    #[test]
    fn awake_again_the_gps_only_if_its_switch_is_on() {
        let gps_on: Vec<&str> = vec!["-m", "any", "--location-enable-gps-nmea", "--location-enable-gps-raw"];
        let all: Vec<&str> = vec!["-m", "any", "--signal-setup-thresholds=rssi-threshold=0"];
        assert_eq!(quiet_args(false, true), vec![gps_on, all.clone()]);
        assert_eq!(quiet_args(false, false), vec![all]);
    }

    #[test]
    fn satellite_data_at_most_once_an_hour_and_only_with_the_switch_on() {
        let now = 1_797_300_000;
        assert!(xtra_due(true, None, now));
        assert!(!xtra_due(false, None, now));
        assert!(!xtra_due(true, Some(now + 10), now));
        assert!(xtra_due(true, Some(now), now));
        // after it worked an hour, after a failure (no network yet) 5 minutes
        assert_eq!(xtra_next(now, true), now + 3600);
        assert_eq!(xtra_next(now, false), now + 300);
    }

    #[test]
    fn call_and_paths() {
        let list = "    /org/freedesktop/ModemManager1/Call/3 incoming (ringing-in)\n";
        assert_eq!(parse_paths(list, "Call"), vec!["/org/freedesktop/ModemManager1/Call/3"]);
        let kv = parse_kv("call.properties.number    : +393331234567\ncall.properties.direction : incoming\ncall.properties.state     : ringing-in");
        let c = call_from("/x", &kv);
        assert!(c.incoming);
        assert_eq!(c.state, "ringing-in");
        assert_eq!(c.number, "+393331234567");
    }

    #[test]
    fn sms_time_with_short_offset() {
        let t = Some(1797179238);
        assert_eq!(sms_time("2026-12-14T01:27:18+09"), t);
        assert_eq!(sms_time("2026-12-14T01:27:18+09:00"), t);
        assert_eq!(sms_time("2026-12-13T21:57:18+05:30"), t);
        assert_eq!(sms_time("2026-12-13T16:27:18Z"), t);
        assert_eq!(sms_time("--"), None);
    }

    #[test]
    fn sms_parse_and_escape() {
        let kv = parse_kv("sms.content.number : +39333\nsms.content.text : Ci vediamo alle 8 : ok\nsms.properties.pdu-type : deliver\nsms.properties.timestamp : 2026-11-25T22:47:00+01:00");
        let s = sms_from("/s", &kv);
        assert_eq!(s.text, "Ci vediamo alle 8 : ok");
        assert!(!s.outgoing);
        // as mmcli -K printed it on the phone: escaped like a C string
        let kv = parse_kv(r#"sms.content.text : \347\235\200\344\277\241 a\\b \"q\" \303\211\n\350\241\2142\ttab"#);
        assert_eq!(sms_from("/s", &kv).text, "着信 a\\b \"q\" É\n行2\ttab");
        // not escapes: a lone backslash at the end, plain text
        assert_eq!(unescape("a\\"), "a\\");
        assert_eq!(unescape("però"), "però");
        assert_eq!(sms_create_arg("+39 333-1", "l'ora"), "--messaging-create-sms=text='l\u{2019}ora',number='+393331'");
    }

    #[test]
    fn sms_time_zones() {
        let t = Some(1798689706);
        assert_eq!(sms_time("2026-12-31T05:01:46+01"), t);
        assert_eq!(sms_time("2026-12-31T05:01:46+01:00"), t);
        assert_eq!(sms_time("2026-12-31T04:01:46Z"), t);
        assert_eq!(sms_time("2026-12-31T09:31:46+05:30"), t);
        assert_eq!(sms_time("2026-12-30T23:01:46-05"), t);
        assert_eq!(sms_time(""), None);
        assert_eq!(sms_time("--"), None);
    }

    #[test]
    fn sms_accents_come_back() {
        // what mmcli -K prints for "café à ü ñ, 5 € "ok"\n" (the euro sign is three bytes)
        let kv = parse_kv("sms.content.text : caf\\303\\251 \\303\\240 \\303\\274 \\303\\261, 5 \\342\\202\\254 \\\"ok\\\"\\nline2 back\\\\slash");
        assert_eq!(kv["sms.content.text"], "café à ü ñ, 5 € \"ok\"\nline2 back\\slash");
        assert_eq!(unescape("plain text"), "plain text");
        assert_eq!(unescape("end\\"), "end\\");
        // an octal escape followed by a digit: \0401 is a space then "1"
        assert_eq!(unescape("a\\0401"), "a 1");
    }
}

/// The mobile connection's name in NetworkManager
pub const DATA_CONNECTION: &str = "Mobile data";
const PROVIDERS: &str = "/usr/share/mobile-broadband-provider-info/serviceproviders.xml";

/// Is there a mobile connection in `nmcli -t -f TYPE connection show`?
/// None when the command failed, so nobody adds one on a guess
fn gsm_listed(out: Option<(bool, String)>) -> Option<bool> {
    let (ok, text) = out?;
    if !ok {
        return None;
    }
    Some(text.lines().any(|l| l.trim() == "gsm"))
}

/// Mobile data: NetworkManager needs a mobile connection with the operator's
/// APN. Made once, from the operator code of the SIM and the public list of
/// APNs (mobile-broadband-provider-info): nothing to type for the owner
pub fn ensure_data_connection() -> bool {
    let list = Command::new("nmcli").args(["-t", "-f", "TYPE", "connection", "show"]).output();
    match gsm_listed(list.as_ref().ok().map(|o| (o.status.success(), String::from_utf8_lossy(&o.stdout).to_string()))) {
        Some(true) => return true,
        // NetworkManager did not answer (busy at boot or during a radio reset):
        // not knowing is not "there is none". A second connection with the APN
        // of another operator was added this way, and mobile data failed
        None => return false,
        Some(false) => {}
    }
    let kv = mmcli(&["-m", "any", "-K"]).map(|s| parse_kv(&s)).unwrap_or_default();
    let code = kv.get("modem.3gpp.operator-code").cloned().unwrap_or_default();
    let apn = apn_for(&code).unwrap_or_default();
    let mut args = vec!["connection", "add", "type", "gsm", "ifname", "*", "con-name", DATA_CONNECTION, "connection.autoconnect", "yes"];
    if !apn.is_empty() {
        args.push("apn");
        args.push(&apn);
    }
    Command::new("nmcli").args(&args).output().map(|o| o.status.success()).unwrap_or(false)
}

/// The internet APN of an operator (MCC+MNC, "22201") from
/// serviceproviders.xml; the first one marked for internet, or the first one
pub fn apn_for(code: &str) -> Option<String> {
    if code.len() < 5 {
        return None;
    }
    let (mcc, mnc) = code.split_at(3);
    let xml = std::fs::read_to_string(PROVIDERS).ok()?;
    apn_in(&xml, mcc, mnc)
}

pub fn apn_in(xml: &str, mcc: &str, mnc: &str) -> Option<String> {
    apns_in(xml, mcc, mnc).into_iter().next().map(|a| a.apn)
}

/// A way onto an operator's mobile data
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Apn {
    pub operator: String,
    pub apn: String,
    pub user: String,
    pub password: String,
}

/// Every internet APN listed for a network code. Operators share codes (a
/// virtual one has its host's), so there can be several to choose from
pub fn apns_in(xml: &str, mcc: &str, mnc: &str) -> Vec<Apn> {
    fn tag(s: &str, name: &str) -> String {
        let Some(after) = s.split(&format!("<{name}>")).nth(1) else { return String::new() };
        let text = after.split("</").next().unwrap_or("").trim();
        text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
    }
    let attr = |s: &str, k: &str| s.split(&format!("{k}=\"")).nth(1).and_then(|v| v.split('"').next()).unwrap_or("").to_string();
    let bare = |m: &str| m.trim_start_matches('0').to_string();
    let mut out: Vec<Apn> = vec![];
    for prov in xml.split("<provider").skip(1) {
        let prov = prov.split("</provider>").next().unwrap_or("");
        // some operators have no GSM part
        let Some(gsm) = prov.split("<gsm>").nth(1).and_then(|g| g.split("</gsm>").next()) else { continue };
        if !gsm.split("<network-id").skip(1).any(|n| attr(n, "mcc") == mcc && bare(&attr(n, "mnc")) == bare(mnc)) {
            continue;
        }
        let all: Vec<&str> = gsm.split("<apn ").skip(1).map(|a| a.split("</apn>").next().unwrap_or("")).collect();
        let mut pick: Vec<&str> = all.iter().copied().filter(|a| a.contains("<usage type=\"internet\"")).collect();
        if pick.is_empty() {
            pick = all.into_iter().take(1).collect();
        }
        for a in pick {
            let new = Apn { operator: tag(prov, "name"), apn: attr(a, "value"), user: tag(a, "username"), password: tag(a, "password") };
            if !new.apn.is_empty() && !out.contains(&new) {
                out.push(new);
            }
        }
    }
    out
}

/// The APNs listed for the SIM in the phone. The SIM's own code, not the
/// network's: it is there before the phone joins one, and abroad
pub fn apns_for_sim() -> Vec<Apn> {
    let sim = status().sim;
    if sim.is_empty() {
        return vec![];
    }
    let kv = mmcli(&["-i", &sim, "-K"]).map(|s| parse_kv(&s)).unwrap_or_default();
    let code = kv.get("sim.properties.operator-code").cloned().unwrap_or_default();
    if code.len() < 5 || !code.is_ascii() {
        return vec![];
    }
    let xml = std::fs::read_to_string(PROVIDERS).unwrap_or_default();
    apns_in(&xml, &code[..3], &code[3..])
}

/// The APN of the saved mobile connection
pub fn apn_saved() -> Apn {
    Command::new("nmcli")
        .args(["-e", "no", "-s", "-g", "gsm.apn,gsm.username,gsm.password", "connection", "show", DATA_CONNECTION])
        .output()
        .map(|o| saved_apn(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}

/// nmcli's answer: the APN, the user name and the password, a line each
fn saved_apn(out: &str) -> Apn {
    let mut l = out.lines().map(|l| l.trim().to_string());
    let mut next = || l.next().unwrap_or_default();
    Apn { operator: String::new(), apn: next(), user: next(), password: next() }
}

/// Writes the mobile connection's APN (the connection is made if missing)
pub fn apn_save(a: &Apn) -> bool {
    ensure_data_connection()
        && Command::new("nmcli")
            .args(["connection", "modify", DATA_CONNECTION, "gsm.apn", &a.apn, "gsm.username", &a.user, "gsm.password", &a.password])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
}

pub fn apn_valid(t: &str) -> bool {
    (1..=100).contains(&t.len()) && t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
}

/// A user name or password of an APN; most operators have none
pub fn login_valid(t: &str) -> bool {
    t.len() <= 100 && !t.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, ',' | '\'' | '"' | '='))
}

#[cfg(test)]
mod apn_tests {
    #[test]
    fn mobile_connection_listing() {
        use super::gsm_listed;
        assert_eq!(gsm_listed(Some((true, "802-11-wireless\ngsm\n".into()))), Some(true));
        assert_eq!(gsm_listed(Some((true, "802-11-wireless\n".into()))), Some(false));
        assert_eq!(gsm_listed(Some((true, String::new()))), Some(false));
        // nmcli failed or could not start: unknown, never "none"
        assert_eq!(gsm_listed(Some((false, String::new()))), None);
        assert_eq!(gsm_listed(None), None);
    }

    #[test]
    fn finds_internet_apn() {
        let xml = r#"<serviceproviders><country code="it">
            <provider><name>CDMA Only</name><cdma><sid value="1"/></cdma></provider>
            <provider><name>TIM</name><gsm>
            <network-id mcc="222" mnc="01"/>
            <apn value="wap.tim.it"><usage type="wap"/></apn>
            <apn value="ibox.tim.it"><usage type="internet"/></apn></gsm></provider>
            <provider><name>Iliad</name><gsm><network-id mcc="222" mnc="50"/><apn value="iliad"><usage type="internet"/></apn></gsm></provider>
            </country></serviceproviders>"#;
        assert_eq!(super::apn_in(xml, "222", "01").as_deref(), Some("ibox.tim.it"));
        assert_eq!(super::apn_in(xml, "222", "50").as_deref(), Some("iliad"));
        assert_eq!(super::apn_in(xml, "222", "99"), None);
    }

    // two operators share a code (Rakuten's 440-11 is listed for docomo too),
    // after one with no GSM part at all
    const SHARED: &str = r#"<provider><name>Old CDMA</name><cdma><sid value="1"/></cdma></provider>
        <provider primary="true"><name>One &amp; Only</name><gsm><network-id mcc="440" mnc="10"/><network-id mcc="440" mnc="11"/>
            <apn value="mms.one"><usage type="mms"/></apn>
            <apn value="one.jp"><usage type="internet"/><username>me</username><password>pw</password></apn></gsm></provider>
        <provider><name>Two</name><gsm><network-id mcc="440" mnc="11"/><apn value="two.jp"><usage type="internet"/></apn></gsm></provider>"#;

    #[test]
    fn lists_every_operator_of_a_shared_code() {
        let a = |operator: &str, apn: &str, user: &str, password: &str| super::Apn {
            operator: operator.into(),
            apn: apn.into(),
            user: user.into(),
            password: password.into(),
        };
        assert_eq!(super::apns_in(SHARED, "440", "11"), vec![a("One & Only", "one.jp", "me", "pw"), a("Two", "two.jp", "", "")]);
        assert_eq!(super::apns_in(SHARED, "440", "99"), vec![]);
    }

    #[test]
    fn an_operator_without_gsm_does_not_end_the_search() {
        assert_eq!(super::apn_in(SHARED, "440", "10").as_deref(), Some("one.jp"));
    }

    #[test]
    fn reads_the_saved_connection() {
        let a = super::saved_apn("rakuten.jp\n\n\n");
        assert_eq!((a.apn.as_str(), a.user.as_str(), a.password.as_str()), ("rakuten.jp", "", ""));
        let a = super::saved_apn("iijmio.jp\nmio@iij\niij\n");
        assert_eq!((a.apn.as_str(), a.user.as_str(), a.password.as_str()), ("iijmio.jp", "mio@iij", "iij"));
        assert_eq!(super::saved_apn(""), super::Apn::default());
    }

    #[test]
    fn checks_what_is_typed() {
        for ok in ["rakuten.jp", "a-b.mnc011.mcc440.gprs"] {
            assert!(super::apn_valid(ok), "{ok}");
        }
        for bad in ["", "two words", "a,b", "a\"b", "日本", &"x".repeat(101)] {
            assert!(!super::apn_valid(bad), "{bad}");
        }
        assert!(super::login_valid("") && super::login_valid("mio@iij"));
        assert!(!super::login_valid("a b") && !super::login_valid("a,b") && !super::login_valid("it's"));
    }

    #[test]
    fn blocks_emergency_and_parses_ims_status() {
        for n in ["110", "118", "119", "112", "911", "+81-110"] {
            assert!(super::is_emergency(n));
            assert_eq!(super::dial_checked(n), Err("emergency_unsupported"));
        }
        assert!(!super::is_emergency("117"));
        assert!(!super::is_emergency("09012345678"));

        let s = super::parse_ims_status(
            r#"{"ok":true,"state":"ready","reason":"","call":{"id":"ims:1","number":"+8190","incoming":true,"state":"ringing-in","muted":false,"speaker":false}}"#,
        )
        .unwrap();
        assert!(s.present && s.ready && !s.modem_failed);
        let c = s.call.unwrap();
        assert_eq!(c.path, "ims:1");
        assert!(c.incoming && c.state == "ringing-in");

        let f = super::parse_ims_status(r#"{"ok":true,"state":"modem_failed","reason":"modem_failed","call":null}"#).unwrap();
        assert!(f.present && !f.ready && f.modem_failed && f.call.is_none());
    }
}
