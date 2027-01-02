use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DEFAULT_SOCK_DIR: &str = "/run/cheip-phone";
pub const DEFAULT_SOCK_PATH: &str = "/run/cheip-phone/ctl.sock";

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum IpcRequest {
    Status,
    Dial { number: String },
    Answer { id: String },
    Hangup { id: Option<String> },
    Mute { on: bool },
    Speaker { on: bool },
    Dtmf { id: String, tone: String },
    SendSms { number: String, text: String, smsc: Option<String> },
    ListSms,
    DeleteSms { id: String },
    SmsStatus { id: String },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SmsRecord {
    pub id: String,
    pub sender: String,
    pub text: String,
    pub timestamp: String,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CallInfo {
    pub id: String,
    pub number: String,
    pub incoming: bool,
    pub state: String,
    pub muted: bool,
    pub speaker: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct IpcResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call: Option<CallInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sms: Option<Vec<SmsRecord>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl IpcResponse {
    pub fn ok_empty() -> Self {
        Self { ok: true, id: None, state: None, reason: None, call: None, sms: None, error: None }
    }

    pub fn ok_id(id: String) -> Self {
        Self { ok: true, id: Some(id), state: None, reason: None, call: None, sms: None, error: None }
    }

    pub fn ok_sms(sms: Vec<SmsRecord>) -> Self {
        Self { ok: true, id: None, state: None, reason: None, call: None, sms: Some(sms), error: None }
    }

    pub fn status(state: &str, reason: &str, call: Option<CallInfo>) -> Self {
        Self {
            ok: true,
            id: None,
            state: Some(state.to_string()),
            reason: Some(reason.to_string()),
            call,
            sms: None,
            error: None,
        }
    }

    pub fn err(code: &str) -> Self {
        Self { ok: false, id: None, state: None, reason: None, call: None, sms: None, error: Some(code.to_string()) }
    }
}

pub struct IpcServer {
    path: PathBuf,
    listener: UnixListener,
}

impl IpcServer {
    pub fn bind(path: &Path) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
            let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o750));
            chown_group_wheel(dir);
        }
        let _ = fs::remove_file(path);
        let listener = UnixListener::bind(path)?;
        listener.set_nonblocking(true)?;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o660));
        chown_group_wheel(path);
        Ok(Self { path: path.to_path_buf(), listener })
    }

    pub fn listener(&self) -> &UnixListener {
        &self.listener
    }

    /// Accepts and handles all pending connections without blocking.
    pub fn drain<F: FnMut(IpcRequest) -> IpcResponse>(&self, mut handle: F) {
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => handle_client(stream, &mut handle),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn handle_client<F: FnMut(IpcRequest) -> IpcResponse>(mut stream: UnixStream, handle: &mut F) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let mut line = String::new();
    let Ok(mut reader) = stream.try_clone().map(BufReader::new) else { return };
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let resp = match serde_json::from_str::<IpcRequest>(line.trim()) {
        Ok(req) => handle(req),
        Err(_) => IpcResponse::err("bad_request"),
    };
    if let Ok(mut json) = serde_json::to_string(&resp) {
        json.push('\n');
        let _ = stream.write_all(json.as_bytes());
    }
}

fn chown_group_wheel(path: &Path) {
    use std::ffi::CString;
    let Ok(grp) = CString::new("wheel") else { return };
    let g = unsafe { libc::getgrnam(grp.as_ptr()) };
    if g.is_null() {
        return;
    }
    let gid = unsafe { (*g).gr_gid };
    if let Ok(cp) = CString::new(path.to_string_lossy().as_bytes()) {
        unsafe {
            let _ = libc::chown(cp.as_ptr(), u32::MAX, gid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_roundtrip_status_and_emergency_reject() {
        let path = std::env::temp_dir().join(format!("cheip-phone-ipc-{}.sock", std::process::id()));
        let srv = IpcServer::bind(&path).unwrap();

        let p2 = path.clone();
        let client = std::thread::spawn(move || {
            let mut s = UnixStream::connect(&p2).unwrap();
            s.write_all(b"{\"cmd\":\"dial\",\"number\":\"110\"}\n").unwrap();
            let mut r = String::new();
            BufReader::new(s).read_line(&mut r).unwrap();
            serde_json::from_str::<IpcResponse>(&r).unwrap()
        });

        for _ in 0..50 {
            let mut handled = false;
            srv.drain(|req| {
                handled = true;
                match req {
                    IpcRequest::Dial { number } if crate::sip::is_emergency(&number) => {
                        IpcResponse::err("emergency_unsupported")
                    }
                    _ => IpcResponse::ok_empty(),
                }
            });
            if handled {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let resp = client.join().unwrap();
        assert!(!resp.ok);
        assert_eq!(resp.error.as_deref(), Some("emergency_unsupported"));
    }
}
