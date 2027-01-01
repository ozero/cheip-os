use crate::crypto::{parse_aka_answer, AkaAnswer};
use crate::log_info;
use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::net::Ipv6Addr;
use std::os::unix::io::{FromRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

pub const QMI_DEV: &str = "/dev/wwan0qmi0";
pub const IMS_NETDEV: &str = "wwan1";
pub const DATA_CHANNEL: &str = "DATA6_CNTL";
const IMS_PROFILE_NAME: &str = "cheip-ims";

const SVC_CTL: u8 = 0x00;
const SVC_WDS: u8 = 0x01;
const SVC_DMS: u8 = 0x02;
const SVC_NAS: u8 = 0x03;
const SVC_UIM: u8 = 0x0B;
const SVC_WDA: u8 = 0x1A;

// Linux rpmsg_char ioctl numbers (arm/x86_64)
const RPMSG_CREATE_EPT_IOCTL: libc::c_ulong = 0x4028_B501;
const RPMSG_DESTROY_EPT_IOCTL: libc::c_ulong = 0x0000_B502;

pub fn tlv(tag: u8, val: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(3 + val.len());
    out.push(tag);
    out.extend_from_slice(&(val.len() as u16).to_le_bytes());
    out.extend_from_slice(val);
    out
}

pub fn parse_tlvs(b: &[u8]) -> HashMap<u8, Vec<u8>> {
    let mut out = HashMap::new();
    let mut i = 0;
    while i + 3 <= b.len() {
        let tag = b[i];
        let len = u16::from_le_bytes([b[i + 1], b[i + 2]]) as usize;
        if i + 3 + len > b.len() {
            break;
        }
        out.insert(tag, b[i + 3..i + 3 + len].to_vec());
        i += 3 + len;
    }
    out
}

pub fn qmi_ok<'a>(tlvs: &'a HashMap<u8, Vec<u8>>, what: &str) -> Result<&'a HashMap<u8, Vec<u8>>, String> {
    let res = tlvs
        .get(&0x02)
        .ok_or_else(|| format!("modem: {what}: missing result TLV"))?;
    if res.len() < 4 {
        return Err(format!("modem: {what}: short result TLV"));
    }
    let r = u16::from_le_bytes([res[0], res[1]]);
    let e = u16::from_le_bytes([res[2], res[3]]);
    if r != 0 {
        return Err(format!("modem: {what} refused, error {e:#x}"));
    }
    Ok(tlvs)
}

enum Transport {
    Rpmsg(fs::File, Vec<u8>),
    Proxy(fs::File),
}

pub struct QmiClient {
    tr: Transport,
    tx: u16,
}

impl QmiClient {
    pub fn open_proxy(dev_path: &str) -> Result<Self, String> {
        let fd = connect_abstract_unix("qmi-proxy")
            .map_err(|e| format!("qmi-proxy connect failed: {e}"))?;
        let file = unsafe { fs::File::from_raw_fd(fd) };
        let mut q = Self { tr: Transport::Proxy(file), tx: 0 };
        let resp = q.req(SVC_CTL, 0, 0xFF00, &tlv(1, dev_path.as_bytes()))?;
        qmi_ok(&resp, "internal proxy open")?;
        Ok(q)
    }

    pub fn open_rpmsg(channel: &str) -> Result<Self, String> {
        let fd = open_rpmsg_endpoint(channel)?;
        let file = unsafe { fs::File::from_raw_fd(fd) };
        Ok(Self { tr: Transport::Rpmsg(file, Vec::new()), tx: 0 })
    }

    pub fn allocate_cid(&mut self, svc: u8) -> Result<u8, String> {
        let resp = self.req(SVC_CTL, 0, 0x0022, &tlv(1, &[svc]))?;
        qmi_ok(&resp, "allocate cid")?;
        let info = resp.get(&1).ok_or("allocate cid: missing allocation info")?;
        if info.len() < 2 {
            return Err("allocate cid: short allocation info".into());
        }
        Ok(info[1])
    }

    pub fn release_cid(&mut self, svc: u8, cid: u8) {
        let _ = self.req(SVC_CTL, 0, 0x0023, &tlv(1, &[svc, cid]));
    }

    pub fn req(&mut self, svc: u8, cid: u8, msg: u16, tl: &[u8]) -> Result<HashMap<u8, Vec<u8>>, String> {
        self.tx = (self.tx % 250) + 1;
        let tx = self.tx;
        let mut sdu = Vec::with_capacity(7 + tl.len());
        if svc == SVC_CTL {
            sdu.push(0); // flags
            sdu.push(tx as u8);
            sdu.extend_from_slice(&msg.to_le_bytes());
            sdu.extend_from_slice(&(tl.len() as u16).to_le_bytes());
        } else {
            sdu.push(0); // flags
            sdu.extend_from_slice(&tx.to_le_bytes());
            sdu.extend_from_slice(&msg.to_le_bytes());
            sdu.extend_from_slice(&(tl.len() as u16).to_le_bytes());
        }
        sdu.extend_from_slice(tl);

        let mut pkt = Vec::with_capacity(6 + sdu.len());
        pkt.push(0x01);
        pkt.extend_from_slice(&((sdu.len() + 5) as u16).to_le_bytes());
        pkt.push(0x00);
        pkt.push(svc);
        pkt.push(cid);
        pkt.extend_from_slice(&sdu);

        self.write_all(&pkt)?;

        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return Err(format!("modem: QMI timeout (svc={svc:#x} msg={msg:#x})"));
            }
            let h = self.read_exact(3, rem)?;
            let frame_len = u16::from_le_bytes([h[1], h[2]]) as usize;
            if frame_len < 5 {
                continue;
            }
            let p = self.read_exact(frame_len - 2, rem)?;
            if p.len() < 9 || p[1] != svc {
                continue;
            }
            if svc == SVC_CTL {
                let flags = p[3];
                let rtx = p[4] as u16;
                if (flags & 1) != 0 && rtx == tx {
                    return Ok(parse_tlvs(&p[9..]));
                }
            } else {
                if p.len() < 10 {
                    continue;
                }
                let flags = p[3];
                let rtx = u16::from_le_bytes([p[4], p[5]]);
                if (flags & 2) != 0 && rtx == tx {
                    return Ok(parse_tlvs(&p[10..]));
                }
            }
        }
    }

    fn write_all(&mut self, data: &[u8]) -> Result<(), String> {
        match &mut self.tr {
            Transport::Rpmsg(f, _) => f.write_all(data).map_err(|e| format!("rpmsg write: {e}")),
            Transport::Proxy(f) => f.write_all(data).map_err(|e| format!("qmi-proxy write: {e}")),
        }
    }

    fn read_exact(&mut self, n: usize, timeout: Duration) -> Result<Vec<u8>, String> {
        match &mut self.tr {
            Transport::Rpmsg(f, buf) => {
                use std::os::unix::io::AsRawFd;
                while buf.len() < n {
                    wait_readable(f.as_raw_fd(), timeout)?;
                    let mut tmp = [0u8; 4096];
                    let k = f.read(&mut tmp).map_err(|e| format!("rpmsg read: {e}"))?;
                    if k == 0 {
                        return Err("rpmsg closed".into());
                    }
                    buf.extend_from_slice(&tmp[..k]);
                }
                let out: Vec<u8> = buf.drain(..n).collect();
                Ok(out)
            }
            Transport::Proxy(f) => {
                use std::os::unix::io::AsRawFd;
                let mut out = vec![0u8; n];
                let mut done = 0;
                while done < n {
                    wait_readable(f.as_raw_fd(), timeout)?;
                    let k = f.read(&mut out[done..]).map_err(|e| format!("qmi-proxy read: {e}"))?;
                    if k == 0 {
                        return Err("qmi-proxy closed".into());
                    }
                    done += k;
                }
                Ok(out)
            }
        }
    }

    pub fn close(self) {
        if let Transport::Rpmsg(f, _) = self.tr {
            use std::os::unix::io::AsRawFd;
            unsafe {
                let _ = libc::ioctl(f.as_raw_fd(), RPMSG_DESTROY_EPT_IOCTL as _);
            }
        }
    }
}

fn wait_readable(fd: RawFd, timeout: Duration) -> Result<(), String> {
    let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    let ms = timeout.as_millis().min(30_000) as libc::c_int;
    let rc = unsafe { libc::poll(&mut pfd, 1, ms) };
    if rc < 0 {
        let e = io::Error::last_os_error();
        if e.kind() == io::ErrorKind::Interrupted {
            return Ok(());
        }
        return Err(format!("poll failed: {e}"));
    }
    if rc == 0 {
        return Err("modem: no answer on control channel".into());
    }
    Ok(())
}

fn connect_abstract_unix(name: &str) -> io::Result<RawFd> {
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    let nb = name.as_bytes();
    if 1 + nb.len() > addr.sun_path.len() {
        unsafe { libc::close(fd) };
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "socket name too long"));
    }
    addr.sun_path[0] = 0;
    for (i, &b) in nb.iter().enumerate() {
        addr.sun_path[1 + i] = b as libc::c_char;
    }
    let addr_len = (std::mem::size_of::<libc::sa_family_t>() + 1 + nb.len()) as libc::socklen_t;
    let rc = unsafe { libc::connect(fd, (&addr as *const libc::sockaddr_un).cast(), addr_len) };
    if rc != 0 {
        let e = io::Error::last_os_error();
        unsafe { libc::close(fd) };
        return Err(e);
    }
    Ok(fd)
}

fn open_rpmsg_endpoint(channel: &str) -> Result<RawFd, String> {
    // Check if an existing rpmsg endpoint already matches (e.g. left over from a crash)
    if let Some(existing) = find_rpmsg_by_name(channel) {
        if let Ok(fd) = open_rw_cloexec(&existing) {
            // Destroy stale endpoint and recreate cleanly so WDA/WDS state is fresh
            unsafe {
                let _ = libc::ioctl(fd, RPMSG_DESTROY_EPT_IOCTL as _);
                libc::close(fd);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    let ctrl_dev = find_rpmsg_ctrl_for(channel)
        .ok_or_else(|| format!("no rpmsg control device for {channel}"))?;
    let before = list_rpmsg_nodes();

    let cfd = open_rw_cloexec(&ctrl_dev).map_err(|e| format!("open {ctrl_dev:?}: {e}"))?;
    #[repr(C)]
    struct EptInfo {
        name: [u8; 32],
        src: u32,
        dst: u32,
    }
    let mut info = EptInfo { name: [0u8; 32], src: 0xFFFF_FFFF, dst: 0xFFFF_FFFF };
    let cb = channel.as_bytes();
    let n = cb.len().min(31);
    info.name[..n].copy_from_slice(&cb[..n]);
    let rc = unsafe { libc::ioctl(cfd, RPMSG_CREATE_EPT_IOCTL as _, &info) };
    unsafe { libc::close(cfd) };
    if rc < 0 {
        return Err(format!("rpmsg create endpoint failed: {}", io::Error::last_os_error()));
    }

    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        for node in list_rpmsg_nodes() {
            if before.contains(&node) {
                continue;
            }
            let name_path = Path::new("/sys/class/rpmsg").join(&node).join("name");
            if fs::read_to_string(&name_path).map(|s| s.trim() == channel).unwrap_or(false) {
                let dev = Path::new("/dev").join(&node);
                return open_rw_cloexec(&dev).map_err(|e| format!("open {dev:?}: {e}"));
            }
        }
    }
    Err(format!("no rpmsg endpoint appeared for {channel}"))
}

fn open_rw_cloexec(path: &Path) -> io::Result<RawFd> {
    use std::ffi::CString;
    let c = CString::new(path.to_string_lossy().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "bad path"))?;
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(fd)
    }
}

fn list_rpmsg_nodes() -> Vec<String> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir("/sys/class/rpmsg") else { return out };
    for ent in rd.flatten() {
        let name = ent.file_name().to_string_lossy().to_string();
        if let Some(rest) = name.strip_prefix("rpmsg") {
            if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
                out.push(name);
            }
        }
    }
    out
}

fn find_rpmsg_by_name(channel: &str) -> Option<PathBuf> {
    for node in list_rpmsg_nodes() {
        let p = Path::new("/sys/class/rpmsg").join(&node).join("name");
        if fs::read_to_string(&p).map(|s| s.trim() == channel).unwrap_or(false) {
            return Some(Path::new("/dev").join(&node));
        }
    }
    None
}

fn find_rpmsg_ctrl_for(channel: &str) -> Option<PathBuf> {
    let rd = fs::read_dir("/sys/class/rpmsg").ok()?;
    let needle = format!(":smd-edge.{channel}.-1.-1");
    for ent in rd.flatten() {
        let name = ent.file_name().to_string_lossy().to_string();
        if !name.starts_with("rpmsg_ctrl") {
            continue;
        }
        let dev_link = ent.path().join("device");
        let Ok(real) = fs::canonicalize(&dev_link) else { continue };
        let Some(parent) = real.parent() else { continue };
        if let Ok(siblings) = fs::read_dir(parent) {
            for s in siblings.flatten() {
                if s.file_name().to_string_lossy().ends_with(&needle) {
                    return Some(Path::new("/dev").join(&name));
                }
            }
        }
    }
    None
}

// --- IMS PDN on DATA6_CNTL + wwan1 ------------------------------------------

pub struct ImsPdn {
    qmi: QmiClient,
    wds_cid: u8,
    wda_cid: u8,
    profile: Option<[u8; 2]>,
    handle: Option<Vec<u8>>,
    pub local_ip: Ipv6Addr,
    pub pcscf: Vec<Ipv6Addr>,
    pub mtu: u32,
    routes: Vec<Ipv6Addr>,
}

impl ImsPdn {
    pub fn up() -> Result<Self, String> {
        let mut qmi = QmiClient::open_rpmsg(DATA_CHANNEL)?;
        let wds_cid = qmi.allocate_cid(SVC_WDS)?;
        let wda_cid = qmi.allocate_cid(SVC_WDA)?;

        // Configure raw IP on DATA6_CNTL before bringing up the PDN
        let mut wda_tl = tlv(0x10, &[0]);
        wda_tl.extend_from_slice(&tlv(0x11, &2u32.to_le_bytes()));
        let r = qmi.req(SVC_WDA, wda_cid, 0x0020, &wda_tl)?;
        qmi_ok(&r, "WDA set raw IP")?;

        // Clean up any stale temporary profile from a previous unclean exit
        cleanup_stale_profiles(&mut qmi, wds_cid);

        // Create temporary 3GPP IPv6 profile for APN "ims" with PCO=1, IMCN=1
        let mut prof_tl = Vec::new();
        prof_tl.extend_from_slice(&tlv(0x01, &[0])); // 3GPP
        prof_tl.extend_from_slice(&tlv(0x10, IMS_PROFILE_NAME.as_bytes()));
        prof_tl.extend_from_slice(&tlv(0x11, &[2])); // IPv6
        prof_tl.extend_from_slice(&tlv(0x14, b"ims"));
        prof_tl.extend_from_slice(&tlv(0x1F, &[1])); // P-CSCF via PCO
        prof_tl.extend_from_slice(&tlv(0x22, &[1])); // IM CN flag
        let pr = qmi.req(SVC_WDS, wds_cid, 0x0027, &prof_tl)?;
        qmi_ok(&pr, "create ims profile")?;
        let pid = pr.get(&1).ok_or("create ims profile: missing profile id")?;
        if pid.len() < 2 {
            return Err("create ims profile: short profile id".into());
        }
        let profile = [pid[0], pid[1]];

        // From here on, clean up profile and any started network if anything fails
        let mut started: Option<Vec<u8>> = None;
        let res = (|| -> Result<(Vec<u8>, Ipv6Addr, Vec<Ipv6Addr>, u32, Vec<Ipv6Addr>), String> {
            let r = qmi.req(SVC_WDS, wds_cid, 0x004D, &tlv(0x01, &[6]))?;
            qmi_ok(&r, "WDS set IPv6 family")?;

            let mut start_tl = tlv(0x31, &[profile[1]]);
            start_tl.extend_from_slice(&tlv(0x19, &[6]));
            let sr = qmi.req(SVC_WDS, wds_cid, 0x0020, &start_tl)?;
            if let Err(e) = qmi_ok(&sr, "WDS start ims network") {
                return Err(with_call_end_reason(e, &sr));
            }
            let handle = sr.get(&1).ok_or("start network: missing handle")?.clone();
            started = Some(handle.clone());

            let gr = qmi.req(SVC_WDS, wds_cid, 0x002D, &tlv(0x10, &0x7FFFFu32.to_le_bytes()))?;
            qmi_ok(&gr, "WDS get current settings")?;

            let local_raw = gr.get(&0x25).ok_or("WDS settings: missing IPv6 address")?;
            if local_raw.len() < 16 {
                return Err("WDS settings: short IPv6 address".into());
            }
            let local_oct: [u8; 16] = local_raw[..16].try_into().unwrap();
            let local_ip = Ipv6Addr::from(local_oct);

            let mut pcscf = Vec::new();
            if let Some(p) = gr.get(&0x2E) {
                if !p.is_empty() {
                    let count = p[0] as usize;
                    for i in 0..count {
                        let start = 1 + i * 16;
                        if start + 16 <= p.len() {
                            let oct: [u8; 16] = p[start..start + 16].try_into().unwrap();
                            pcscf.push(Ipv6Addr::from(oct));
                        }
                    }
                }
            }
            if pcscf.is_empty() {
                return Err("the network gave no P-CSCF address".into());
            }
            let mtu = gr
                .get(&0x29)
                .filter(|v| v.len() >= 4)
                .map(|v| u32::from_le_bytes(v[..4].try_into().unwrap()))
                .unwrap_or(1280);

            // Configure wwan1 interface and P-CSCF routes
            let _ = run_ip(&["-6", "addr", "flush", "dev", IMS_NETDEV], false);
            let _ = run_ip(&["-6", "route", "flush", "dev", IMS_NETDEV], false);
            run_ip(&["link", "set", IMS_NETDEV, "mtu", &mtu.to_string()], true)?;
            run_ip(&["link", "set", IMS_NETDEV, "up"], true)?;
            run_ip(&["-6", "addr", "replace", &format!("{local_ip}/128"), "dev", IMS_NETDEV], true)?;
            let mut routes = Vec::new();
            for &p in &pcscf {
                run_ip(&["-6", "route", "replace", &format!("{p}/128"), "dev", IMS_NETDEV], true)?;
                routes.push(p);
            }
            Ok((handle, local_ip, pcscf, mtu, routes))
        })();

        let (handle, local_ip, pcscf, mtu, routes) = match res {
            Ok(v) => v,
            Err(e) => {
                if let Some(h) = started {
                    if let Err(se) = stop_network(&mut qmi, wds_cid, &h) {
                        log_info!("stop ims network after failed start: {se}");
                    }
                }
                let _ = run_ip(&["-6", "addr", "flush", "dev", IMS_NETDEV], false);
                let _ = run_ip(&["-6", "route", "flush", "dev", IMS_NETDEV], false);
                let _ = run_ip(&["link", "set", IMS_NETDEV, "down"], false);
                let _ = qmi.req(SVC_WDS, wds_cid, 0x0029, &tlv(0x01, &profile));
                qmi.release_cid(SVC_WDS, wds_cid);
                qmi.release_cid(SVC_WDA, wda_cid);
                qmi.close();
                return Err(e);
            }
        };

        Ok(Self {
            qmi,
            wds_cid,
            wda_cid,
            profile: Some(profile),
            handle: Some(handle),
            local_ip,
            pcscf,
            mtu,
            routes,
        })
    }

    pub fn add_host_route(&mut self, addr: Ipv6Addr) {
        if self.routes.contains(&addr) {
            return;
        }
        if run_ip(&["-6", "route", "replace", &format!("{addr}/128"), "dev", IMS_NETDEV], true).is_ok() {
            self.routes.push(addr);
        }
    }

    pub fn remove_host_route(&mut self, addr: Ipv6Addr) {
        if self.pcscf.contains(&addr) {
            return;
        }
        if let Some(pos) = self.routes.iter().position(|&x| x == addr) {
            let _ = run_ip(&["-6", "route", "del", &format!("{addr}/128"), "dev", IMS_NETDEV], false);
            self.routes.remove(pos);
        }
    }

    pub fn down(mut self) {
        for addr in self.routes.drain(..).rev() {
            let _ = run_ip(&["-6", "route", "del", &format!("{addr}/128"), "dev", IMS_NETDEV], false);
        }
        let _ = run_ip(&["-6", "addr", "del", &format!("{}/128", self.local_ip), "dev", IMS_NETDEV], false);
        let _ = run_ip(&["link", "set", IMS_NETDEV, "down"], false);
        if let Some(h) = self.handle.take() {
            if let Err(e) = stop_network(&mut self.qmi, self.wds_cid, &h) {
                log_info!("stop ims network: {e}");
            }
        }
        if let Some(p) = self.profile.take() {
            let _ = self.qmi.req(SVC_WDS, self.wds_cid, 0x0029, &tlv(0x01, &p));
        }
        self.qmi.release_cid(SVC_WDS, self.wds_cid);
        self.qmi.release_cid(SVC_WDA, self.wda_cid);
        self.qmi.close();
    }
}

/// A WDS Start Network refusal with QMI error 0xe (CallFailed): the modem
/// may have a stale IMS PDN or bearer that a PS detach/attach clears.
pub fn is_wds_call_failed(msg: &str) -> bool {
    msg.contains("WDS start ims network refused, error 0xe")
}

fn with_call_end_reason(mut msg: String, sr: &HashMap<u8, Vec<u8>>) -> String {
    if let Some(v) = sr.get(&0x10) {
        if v.len() >= 2 {
            let reason = u16::from_le_bytes([v[0], v[1]]);
            msg.push_str(&format!(" (call end reason {reason})"));
        }
    }
    if let Some(v) = sr.get(&0x11) {
        if v.len() >= 4 {
            let typ = u16::from_le_bytes([v[0], v[1]]);
            let reason = i16::from_le_bytes([v[2], v[3]]);
            msg.push_str(&format!(" (verbose {typ}:{reason})"));
        }
    }
    msg
}

fn stop_network(qmi: &mut QmiClient, wds_cid: u8, handle: &[u8]) -> Result<(), String> {
    let r = qmi.req(SVC_WDS, wds_cid, 0x0021, &tlv(0x01, handle))?;
    qmi_ok(&r, "WDS stop ims network")?;
    Ok(())
}

fn cleanup_stale_profiles(qmi: &mut QmiClient, wds_cid: u8) {
    let Ok(resp) = qmi.req(SVC_WDS, wds_cid, 0x002A, &tlv(0x10, &[0])) else { return };
    let Some(list) = resp.get(&0x01) else { return };
    for (ptype, pidx, name) in parse_wds_profile_list(list) {
        if name == IMS_PROFILE_NAME || name == "imstest" {
            log_info!("removing stale temporary profile #{pidx} ({name})");
            let _ = qmi.req(SVC_WDS, wds_cid, 0x0029, &tlv(0x01, &[ptype, pidx]));
        }
    }
}

pub fn parse_wds_profile_list(b: &[u8]) -> Vec<(u8, u8, String)> {
    let mut out = Vec::new();
    if b.is_empty() {
        return out;
    }
    let count = b[0] as usize;
    let mut i = 1;
    for _ in 0..count {
        if i + 3 > b.len() {
            break;
        }
        let ptype = b[i];
        let pidx = b[i + 1];
        let nlen = b[i + 2] as usize;
        if i + 3 + nlen > b.len() {
            break;
        }
        let name = String::from_utf8_lossy(&b[i + 3..i + 3 + nlen]).to_string();
        out.push((ptype, pidx, name));
        i += 3 + nlen;
    }
    out
}

fn run_ip(args: &[&str], check: bool) -> Result<(), String> {
    let out = Command::new("ip")
        .args(args)
        .output()
        .map_err(|e| format!("run ip failed: {e}"))?;
    if check && !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("ip failed: {}", crate::log::mask(err.trim())));
    }
    Ok(())
}

// --- Modem / SIM via qmi-proxy ----------------------------------------------

#[derive(Clone, Debug)]
pub struct SimIdentity {
    pub impi: String,
    pub domain: String,
    pub impu: String,
    pub app_aid: Vec<u8>,
    pub smsc: Option<String>,
}

pub struct ModemProxy {
    qmi: QmiClient,
    dms_cid: u8,
    nas_cid: u8,
    uim_cid: u8,
}

/// NAS Set Event Report with every report off. The signal strength report
/// needs one threshold even to go off: the 636 refuses an empty list.
pub fn nas_reports_off() -> Vec<u8> {
    let mut b = tlv(0x10, &[0, 1, (-80i8) as u8]);
    for (tag, len) in [(0x11, 1), (0x12, 1), (0x13, 2), (0x14, 2), (0x15, 2), (0x16, 2), (0x17, 1), (0x18, 2), (0x1B, 3), (0x1C, 2)] {
        b.extend(tlv(tag, &vec![0u8; len]));
    }
    b
}

/// NAS Register Indications with every indication the 636 knows off: TLVs
/// 0x10-0x2A (no 0x11, 0x16), 0x21 (network reject) two bytes. Among them
/// 0x2A, SSAC barring (0x008D), which comes on each cell change.
pub fn nas_indications_off() -> Vec<u8> {
    [0x10, 0x12, 0x13, 0x14, 0x15]
        .into_iter()
        .chain(0x17..=0x2A)
        .flat_map(|tag| tlv(tag, if tag == 0x21 { &[0, 0] } else { &[0] }))
        .collect()
}

impl ModemProxy {
    pub fn open() -> Result<Self, String> {
        Self::over(QmiClient::open_proxy(QMI_DEV)?)
    }

    /// The modem keeps a NAS client's reports after the client is released
    /// and passes them on with the same id (Lumia 636, 2026-12-19). This
    /// client only asks, so every report and indication it might have been
    /// handed is turned off: each one would wake a sleeping phone.
    fn over(mut qmi: QmiClient) -> Result<Self, String> {
        let dms_cid = qmi.allocate_cid(SVC_DMS)?;
        let nas_cid = qmi.allocate_cid(SVC_NAS)?;
        let uim_cid = qmi.allocate_cid(SVC_UIM)?;
        for (msg, body, what) in [(0x0002, nas_reports_off(), "NAS reports off"), (0x0003, nas_indications_off(), "NAS indications off")] {
            if let Err(e) = qmi.req(SVC_NAS, nas_cid, msg, &body).and_then(|r| qmi_ok(&r, what).map(|_| ())) {
                log_info!("{e}; the modem may wake the phone more often");
            }
        }
        Ok(Self { qmi, dms_cid, nas_cid, uim_cid })
    }

    pub fn imei(&mut self) -> Option<String> {
        let r = self.qmi.req(SVC_DMS, self.dms_cid, 0x0025, &[]).ok()?;
        qmi_ok(&r, "DMS get IDs").ok()?;
        let raw = r.get(&0x11)?;
        let s = String::from_utf8_lossy(raw).trim_matches('\0').trim().to_string();
        if s.len() >= 14 && s.bytes().all(|b| b.is_ascii_digit()) {
            Some(s)
        } else {
            None
        }
    }

    /// True if the serving system says the packet-switched domain is attached.
    pub fn ps_attached(&mut self) -> bool {
        let Ok(r) = self.qmi.req(SVC_NAS, self.nas_cid, 0x0024, &[]) else { return false };
        if qmi_ok(&r, "NAS get serving system").is_err() {
            return false;
        }
        r.get(&0x01).is_some_and(|v| v.len() >= 3 && v[2] == 1)
    }

    /// Force a fresh PS attach: detach and attach the packet-switched domain.
    /// Used when the modem refuses a new IMS PDN with CallFailed (0xe) and a
    /// stale bearer may be keeping it from activating.
    pub fn reattach_ps(&mut self) -> Result<(), String> {
        let detach = self.qmi.req(SVC_NAS, self.nas_cid, 0x0023, &tlv(0x10, &[2]))?;
        qmi_ok(&detach, "NAS detach PS")?;
        std::thread::sleep(Duration::from_secs(2));
        let attach = self.qmi.req(SVC_NAS, self.nas_cid, 0x0023, &tlv(0x10, &[1]))?;
        qmi_ok(&attach, "NAS attach PS")?;
        let end = Instant::now() + Duration::from_secs(15);
        while Instant::now() < end {
            if self.ps_attached() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Err("PS did not re-attach within 15 s".into())
    }

    /// True if registered on LTE with IMS voice support reported by NAS.
    pub fn lte_ims_ready(&mut self) -> bool {
        let Ok(r) = self.qmi.req(SVC_NAS, self.nas_cid, 0x004D, &[]) else { return false };
        if qmi_ok(&r, "NAS get system info").is_err() {
            return false;
        }
        let lte_avail = r.get(&0x14).is_some_and(|v| !v.is_empty() && v[0] == 2);
        let ims_voice = r.get(&0x29).is_some_and(|v| !v.is_empty() && v[0] != 0);
        lte_avail && ims_voice
    }

    /// `P-Access-Network-Info` value from the serving LTE cell (TS 24.229 7.2A.4).
    pub fn pani(&mut self) -> Option<String> {
        let r = self.qmi.req(SVC_NAS, self.nas_cid, 0x0043, &[]).ok()?;
        qmi_ok(&r, "NAS cell location info").ok()?;
        parse_lte_pani(r.get(&0x13)?)
    }

    /// Reads ISIM (preferred) or USIM identity from the SIM card.
    pub fn read_identity(&mut self) -> Result<SimIdentity, String> {
        let r = self.qmi.req(SVC_UIM, self.uim_cid, 0x002F, &[])?;
        qmi_ok(&r, "UIM get card status")?;
        let apps = parse_card_status_apps(r.get(&0x10).ok_or("UIM: missing card status TLV")?);

        let smsc = apps.usim.as_deref().and_then(|u| self.read_smsc(u));
        if let Some(isim_aid) = apps.isim.clone() {
            match self.try_read_isim(&isim_aid, smsc.clone()) {
                Ok(id) => return Ok(id),
                Err(e) => log_info!("ISIM not usable ({e}), falling back to USIM"),
            }
        }
        let usim_aid = apps.usim.ok_or("SIM has neither usable ISIM nor USIM")?;
        self.read_usim(&usim_aid, smsc)
    }

    fn read_smsc(&mut self, usim_aid: &[u8]) -> Option<String> {
        let ch = self.open_channel(usim_aid).ok()?;
        let found = self
            .read_records(ch, [0x6F, 0x42])
            .into_iter()
            .find_map(|r| crate::sms::parse_smsp_smsc(&r));
        self.close_channel(ch);
        if found.is_some() {
            log_info!("USIM SMSC loaded from EF_SMSP");
        }
        found
    }

    fn try_read_isim(&mut self, aid: &[u8], smsc: Option<String>) -> Result<SimIdentity, String> {
        let ch = self.open_channel(aid)?;
        let res = (|| -> Result<SimIdentity, String> {
            let impi = self
                .read_binary(ch, [0x6F, 0x02])
                .and_then(|b| parse_text80(&b))
                .ok_or("ISIM: no IMPI")?;
            let domain = self
                .read_binary(ch, [0x6F, 0x03])
                .and_then(|b| parse_text80(&b))
                .ok_or("ISIM: no domain")?;
            let impus: Vec<String> = self
                .read_records(ch, [0x6F, 0x04])
                .into_iter()
                .filter_map(|r| parse_text80(&r))
                .collect();
            let impu = impus.into_iter().next().ok_or("ISIM: no IMPU")?;
            log_info!("ISIM ready: domain {domain}");
            Ok(SimIdentity { impi, domain, impu, app_aid: aid.to_vec(), smsc })
        })();
        self.close_channel(ch);
        res
    }

    fn read_usim(&mut self, aid: &[u8], smsc: Option<String>) -> Result<SimIdentity, String> {
        let ch = self.open_channel(aid)?;
        let res = (|| -> Result<SimIdentity, String> {
            let imsi_raw = self.read_binary(ch, [0x6F, 0x07]).ok_or("USIM: cannot read IMSI")?;
            let imsi = decode_imsi(&imsi_raw).ok_or("USIM: invalid IMSI")?;
            let mnc_len = self
                .read_binary(ch, [0x6F, 0xAD])
                .filter(|b| b.len() > 3 && matches!(b[3] & 0x0F, 2 | 3))
                .map(|b| (b[3] & 0x0F) as usize)
                .unwrap_or(2);
            let mcc = &imsi[..3];
            let mnc = format!("{:0>3}", &imsi[3..3 + mnc_len]);
            let domain = format!("ims.mnc{mnc}.mcc{mcc}.3gppnetwork.org");
            log_info!("USIM identity built: domain {domain}");
            Ok(SimIdentity {
                impi: format!("{imsi}@{domain}"),
                impu: format!("sip:{imsi}@{domain}"),
                domain,
                app_aid: aid.to_vec(),
                smsc,
            })
        })();
        self.close_channel(ch);
        res
    }

    /// Runs 3GPP AKA authentication on the SIM for a 401 challenge.
    pub fn aka_authenticate(&mut self, aid: &[u8], rand: &[u8], autn: &[u8]) -> Result<AkaAnswer, String> {
        if rand.len() != 16 || autn.len() != 16 {
            return Err("AKA: invalid RAND/AUTN length".into());
        }
        let ch = self.open_channel(aid)?;
        let mut cmd = Vec::with_capacity(39);
        cmd.extend_from_slice(&[0x88, 0x00, 0x81, 0x22, 0x10]);
        cmd.extend_from_slice(rand);
        cmd.push(0x10);
        cmd.extend_from_slice(autn);
        cmd.push(0x00);
        let res = self.send_apdu(ch, &cmd);
        self.close_channel(ch);
        let (data, sw) = res?;
        if sw != [0x90, 0x00] || data.is_empty() {
            return Err(format!("SIM refused AKA challenge, SW={:02x}{:02x}", sw[0], sw[1]));
        }
        parse_aka_answer(&data).ok_or_else(|| "SIM returned unreadable AKA answer".into())
    }

    fn open_channel(&mut self, aid: &[u8]) -> Result<u8, String> {
        let mut tl = tlv(0x01, &[1]); // slot 1
        let mut aid_v = Vec::with_capacity(1 + aid.len());
        aid_v.push(aid.len() as u8);
        aid_v.extend_from_slice(aid);
        tl.extend_from_slice(&tlv(0x10, &aid_v));
        let r = self.qmi.req(SVC_UIM, self.uim_cid, 0x0042, &tl)?;
        qmi_ok(&r, "UIM open logical channel")?;
        let ch = r.get(&0x10).and_then(|v| v.first().copied()).ok_or("UIM: missing channel id")?;
        Ok(ch)
    }

    fn close_channel(&mut self, ch: u8) {
        let mut tl = tlv(0x01, &[1]);
        tl.extend_from_slice(&tlv(0x11, &[ch]));
        let _ = self.qmi.req(SVC_UIM, self.uim_cid, 0x003F, &tl);
    }

    fn send_apdu(&mut self, ch: u8, body: &[u8]) -> Result<(Vec<u8>, [u8; 2]), String> {
        let mut cmd = Vec::with_capacity(1 + body.len());
        cmd.push(ch);
        cmd.extend_from_slice(body);
        let mut data = Vec::new();

        for _ in 0..8 {
            let mut apdu_v = Vec::with_capacity(2 + cmd.len());
            apdu_v.extend_from_slice(&(cmd.len() as u16).to_le_bytes());
            apdu_v.extend_from_slice(&cmd);
            let mut tl = tlv(0x01, &[1]);
            tl.extend_from_slice(&tlv(0x02, &apdu_v));
            tl.extend_from_slice(&tlv(0x10, &[ch]));
            let r = self.qmi.req(SVC_UIM, self.uim_cid, 0x003B, &tl)?;
            qmi_ok(&r, "UIM send APDU")?;
            let raw = r.get(&0x10).ok_or("UIM: missing APDU response")?;
            if raw.len() < 4 {
                return Err("UIM: short APDU response".into());
            }
            let rlen = u16::from_le_bytes([raw[0], raw[1]]) as usize;
            if 2 + rlen > raw.len() || rlen < 2 {
                return Err("UIM: truncated APDU response".into());
            }
            let resp = &raw[2..2 + rlen];
            let sw = [resp[resp.len() - 2], resp[resp.len() - 1]];
            data.extend_from_slice(&resp[..resp.len() - 2]);
            match sw[0] {
                0x61 => {
                    cmd = vec![ch, 0xC0, 0x00, 0x00, sw[1]];
                }
                0x6C => {
                    if cmd.len() >= 5 {
                        cmd[4] = sw[1];
                    } else {
                        cmd.push(sw[1]);
                    }
                }
                _ => return Ok((data, sw)),
            }
        }
        Err("UIM: too many APDU continuation steps".into())
    }

    fn select_file(&mut self, ch: u8, fid: [u8; 2]) -> Option<Vec<u8>> {
        let (d, sw) = self.send_apdu(ch, &[0xA4, 0x00, 0x04, 0x02, fid[0], fid[1], 0x00]).ok()?;
        if sw == [0x90, 0x00] { Some(d) } else { None }
    }

    fn read_binary(&mut self, ch: u8, fid: [u8; 2]) -> Option<Vec<u8>> {
        let fcp_raw = self.select_file(ch, fid)?;
        let len = parse_fcp(&fcp_raw)
            .get(&0x80)
            .map(|b| be_uint(b).min(255) as u8)
            .unwrap_or(0);
        let (d, sw) = self.send_apdu(ch, &[0xB0, 0x00, 0x00, len]).ok()?;
        if sw == [0x90, 0x00] { Some(d) } else { None }
    }

    fn read_records(&mut self, ch: u8, fid: [u8; 2]) -> Vec<Vec<u8>> {
        let Some(fcp_raw) = self.select_file(ch, fid) else { return vec![] };
        let fcp = parse_fcp(&fcp_raw);
        let Some(desc) = fcp.get(&0x82) else { return vec![] };
        if desc.len() < 5 {
            return vec![];
        }
        let rec_size = u16::from_be_bytes([desc[2], desc[3]]).min(255) as u8;
        let rec_count = desc[4];
        let mut out = Vec::new();
        for i in 1..=rec_count {
            if let Ok((r, [0x90, 0x00])) = self.send_apdu(ch, &[0xB2, i, 0x04, rec_size]) {
                out.push(r);
            }
        }
        out
    }

    pub fn close(mut self) {
        self.qmi.release_cid(SVC_DMS, self.dms_cid);
        self.qmi.release_cid(SVC_NAS, self.nas_cid);
        self.qmi.release_cid(SVC_UIM, self.uim_cid);
        self.qmi.close();
    }
}

/// Checks whether the kernel's `bam-dmux` modem link has entered a permanent error state.
pub fn bam_dmux_failed() -> bool {
    let Ok(rd) = fs::read_dir("/sys/bus/platform/devices") else { return false };
    for ent in rd.flatten() {
        let name = ent.file_name().to_string_lossy().to_string();
        if name.contains("bam-dmux") {
            let p = ent.path().join("power/runtime_status");
            if fs::read_to_string(&p).map(|s| s.trim() == "error").unwrap_or(false) {
                return true;
            }
        }
    }
    false
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct CardApps {
    pub usim: Option<Vec<u8>>,
    pub isim: Option<Vec<u8>>,
}

/// Parses QMI UIM Get Card Status TLV 0x10.
pub fn parse_card_status_apps(b: &[u8]) -> CardApps {
    let mut out = CardApps::default();
    if b.len() < 9 {
        return out;
    }
    let num_slots = b[8] as usize;
    let mut i = 9;
    for _ in 0..num_slots {
        if i + 6 > b.len() {
            break;
        }
        let num_apps = b[i + 5] as usize;
        i += 6;
        for _ in 0..num_apps {
            if i + 7 > b.len() {
                return out;
            }
            let app_type = b[i];
            let aid_len = b[i + 6] as usize;
            let aid_start = i + 7;
            let aid_end = aid_start + aid_len;
            if aid_end + 7 > b.len() {
                return out;
            }
            let aid = b[aid_start..aid_end].to_vec();
            match app_type {
                2 if out.usim.is_none() && !aid.is_empty() => out.usim = Some(aid),
                5 if out.isim.is_none() && !aid.is_empty() => out.isim = Some(aid),
                _ => {}
            }
            i = aid_end + 7; // upin_replaces_pin1(1) + pin1(3) + pin2(3)
        }
    }
    out
}

/// Decodes NAS Intrafrequency LTE Info v2 (TLV 0x13) into `P-Access-Network-Info`.
pub fn parse_lte_pani(b: &[u8]) -> Option<String> {
    if b.len() < 10 {
        return None;
    }
    let plmn = decode_plmn_bcd(&b[1..4])?;
    let tac = u16::from_le_bytes([b[4], b[5]]);
    let cell_id = u32::from_le_bytes([b[6], b[7], b[8], b[9]]);
    Some(format!("3GPP-E-UTRAN-FDD; utran-cell-id-3gpp={plmn}{tac:04x}{cell_id:07x}"))
}

pub fn decode_plmn_bcd(b: &[u8]) -> Option<String> {
    if b.len() < 3 {
        return None;
    }
    let d = |n: u8| -> Option<char> {
        if n <= 9 { Some((b'0' + n) as char) } else { None }
    };
    let mut s = String::with_capacity(6);
    s.push(d(b[0] & 0x0F)?);
    s.push(d(b[0] >> 4)?);
    s.push(d(b[1] & 0x0F)?);
    s.push(d(b[2] & 0x0F)?);
    s.push(d(b[2] >> 4)?);
    let mnc3 = b[1] >> 4;
    if mnc3 != 0x0F {
        s.push(d(mnc3)?);
    }
    Some(s)
}

pub fn parse_fcp(d: &[u8]) -> HashMap<u8, Vec<u8>> {
    let mut out = HashMap::new();
    if d.first() != Some(&0x62) || d.len() < 3 {
        return out;
    }
    let mut i = if d[1] < 0x80 { 2 } else { 3 };
    while i + 2 <= d.len() {
        let tag = d[i];
        let len = d[i + 1] as usize;
        if i + 2 + len > d.len() {
            break;
        }
        out.insert(tag, d[i + 2..i + 2 + len].to_vec());
        i += 2 + len;
    }
    out
}

pub fn parse_text80(d: &[u8]) -> Option<String> {
    if d.len() < 2 || d[0] != 0x80 || d[1] == 0 || d[1] == 0xFF {
        return None;
    }
    let len = d[1] as usize;
    if 2 + len > d.len() {
        return None;
    }
    Some(String::from_utf8_lossy(&d[2..2 + len]).to_string())
}

pub fn decode_imsi(b: &[u8]) -> Option<String> {
    if b.len() < 2 {
        return None;
    }
    let n = b[0] as usize;
    if 1 + n > b.len() {
        return None;
    }
    let mut digits = String::with_capacity(n * 2);
    for &byte in &b[1..1 + n] {
        digits.push(std::char::from_digit((byte & 0x0F) as u32, 16)?);
        digits.push(std::char::from_digit((byte >> 4) as u32, 16)?);
    }
    let trimmed = digits.get(1..)?.trim_end_matches('f').to_string();
    if trimmed.len() >= 14 && trimmed.bytes().all(|x| x.is_ascii_digit()) {
        Some(trimmed)
    } else {
        None
    }
}

fn be_uint(b: &[u8]) -> usize {
    b.iter().fold(0usize, |acc, &x| (acc << 8) | x as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_plmn_and_pani() {
        // 440-11 (Rakuten): b0=0x44, b1=0xF0, b2=0x11
        assert_eq!(decode_plmn_bcd(&[0x44, 0xF0, 0x11]).as_deref(), Some("44011"));
        // 310-410 (3-digit MNC): b0=0x13, b1=0x00, b2=0x14
        assert_eq!(decode_plmn_bcd(&[0x13, 0x00, 0x14]).as_deref(), Some("310410"));

        let mut tlv13 = vec![1u8, 0x44, 0xF0, 0x11];
        tlv13.extend_from_slice(&0x1234u16.to_le_bytes());
        tlv13.extend_from_slice(&0x012D687u32.to_le_bytes());
        assert_eq!(
            parse_lte_pani(&tlv13).as_deref(),
            Some("3GPP-E-UTRAN-FDD; utran-cell-id-3gpp=440111234012d687")
        );
    }

    #[test]
    fn parses_fcp_and_text80() {
        let fcp = parse_fcp(&[0x62, 0x0B, 0x82, 0x05, 0x42, 0x21, 0x00, 0x28, 0x03, 0x80, 0x02, 0x00, 0x10]);
        assert_eq!(fcp.get(&0x82).map(|v| v.as_slice()), Some(&[0x42, 0x21, 0x00, 0x28, 0x03][..]));
        assert_eq!(parse_text80(b"\x80\x03abc\xff").as_deref(), Some("abc"));
        assert!(parse_text80(b"\xff\xff\xff").is_none());
    }

    #[test]
    fn parses_card_status_usim_and_isim() {
        let mut b = vec![0u8; 8]; // indices
        b.push(1); // 1 slot
        b.extend_from_slice(&[1, 0, 3, 10, 0, 2]); // slot header, 2 apps
        // App 1: USIM (2), aid=[0xA0, 0x01]
        b.extend_from_slice(&[2, 7, 0, 0, 0, 0, 2, 0xA0, 0x01, 0, 0, 0, 0, 0, 0, 0]);
        // App 2: ISIM (5), aid=[0xA0, 0x04]
        b.extend_from_slice(&[5, 7, 0, 0, 0, 0, 2, 0xA0, 0x04, 0, 0, 0, 0, 0, 0, 0]);
        let apps = parse_card_status_apps(&b);
        assert_eq!(apps.usim, Some(vec![0xA0, 0x01]));
        assert_eq!(apps.isim, Some(vec![0xA0, 0x04]));
    }

    /// A modem on the other end of a socket pair: hands out client ids,
    /// answers every request (refusing the messages in `refuse`) and
    /// returns what it was asked, as (service, client, message, TLVs).
    fn fake_modem(refuse: &'static [u16]) -> (QmiClient, std::thread::JoinHandle<Vec<(u8, u8, u16, Vec<u8>)>>) {
        use std::os::unix::io::IntoRawFd;
        use std::os::unix::net::UnixStream;
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let file = unsafe { fs::File::from_raw_fd(ours.into_raw_fd()) };
        let client = QmiClient { tr: Transport::Proxy(file), tx: 0 };
        let modem = std::thread::spawn(move || {
            let mut asked = Vec::new();
            let mut next_cid = 2u8;
            loop {
                let mut h = [0u8; 3];
                if theirs.read_exact(&mut h).is_err() {
                    return asked;
                }
                let mut p = vec![0u8; u16::from_le_bytes([h[1], h[2]]) as usize - 2];
                theirs.read_exact(&mut p).unwrap();
                let (svc, cid) = (p[1], p[2]);
                let (tx, msg, tlvs) = if svc == SVC_CTL {
                    (p[4] as u16, u16::from_le_bytes([p[5], p[6]]), p[9..].to_vec())
                } else {
                    (u16::from_le_bytes([p[4], p[5]]), u16::from_le_bytes([p[6], p[7]]), p[10..].to_vec())
                };
                asked.push((svc, cid, msg, tlvs.clone()));
                let mut out = if refuse.contains(&msg) { tlv(2, &[1, 0, 0x08, 0]) } else { tlv(2, &[0, 0, 0, 0]) };
                if svc == SVC_CTL && msg == 0x0022 {
                    out.extend(tlv(1, &[tlvs[3], next_cid]));
                    next_cid += 1;
                }
                if svc == SVC_NAS && msg == 0x0024 {
                    // registered, CS attached, PS attached, 3GPP, no radio interfaces
                    out.extend(tlv(0x01, &[1, 1, 1, 2, 0]));
                }
                let mut sdu = Vec::new();
                if svc == SVC_CTL {
                    sdu.extend([1u8, tx as u8]);
                } else {
                    sdu.push(2);
                    sdu.extend(tx.to_le_bytes());
                }
                sdu.extend(msg.to_le_bytes());
                sdu.extend((out.len() as u16).to_le_bytes());
                sdu.extend(out);
                let mut f = vec![1u8];
                f.extend(((sdu.len() + 5) as u16).to_le_bytes());
                f.extend([0x80, svc, cid]);
                f.extend(sdu);
                theirs.write_all(&f).unwrap();
            }
        });
        (client, modem)
    }

    #[test]
    fn a_new_nas_client_turns_off_the_reports_it_may_inherit() {
        // Lumia 636, 2026-12-19: a released NAS client id keeps its reports,
        // and cheip-phone, handed the same id, woke the phone every 2-17 s
        // with LTE RSRP changes of 1 dB it never asked for
        let (client, modem) = fake_modem(&[]);
        let proxy = ModemProxy::over(client).unwrap();
        let nas = proxy.nas_cid;
        drop(proxy);
        let asked = modem.join().unwrap();
        let sent = |msg: u16| {
            let (_, _, _, t) = asked.iter().find(|(s, c, m, _)| *s == SVC_NAS && *c == nas && *m == msg).unwrap_or_else(|| panic!("no NAS {msg:#06x} on the phone's own client"));
            parse_tlvs(t)
        };
        let reports = sent(0x0002);
        for tag in [0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x1B, 0x1C] {
            assert_eq!(reports.get(&tag).map(|v| v[0]), Some(0), "event report {tag:#04x} not turned off");
        }
        let indications = sent(0x0003);
        for tag in [0x10, 0x12, 0x13, 0x14, 0x15, 0x17, 0x18, 0x19, 0x1A, 0x1D, 0x1E, 0x20] {
            assert_eq!(indications.get(&tag).map(|v| v.as_slice()), Some(&[0u8][..]), "indication {tag:#04x} not turned off");
        }
    }

    #[test]
    fn every_indication_the_636_knows_goes_off() {
        // Lumia 636, 2026-12-19: SSAC barring notices (0x008D, turned on by
        // TLV 0x2A) woke the phone 112 times in 2 h 19 min on the move. The
        // modem accepts TLVs 0x10-0x2A; from 0x2B on it answers error 17
        let t = parse_tlvs(&nas_indications_off());
        let tags: Vec<u8> = [0x10, 0x12, 0x13, 0x14, 0x15].into_iter().chain(0x17..=0x2A).collect();
        for tag in &tags {
            let len = if *tag == 0x21 { 2 } else { 1 };
            assert_eq!(t.get(tag).map(|v| v.as_slice()), Some(&[0u8, 0][..len]), "indication {tag:#04x} not turned off");
        }
        assert_eq!(t.len(), tags.len(), "a TLV the 636 does not know");
    }

    #[test]
    fn the_signal_strength_report_goes_off_with_one_threshold() {
        // The 636 refuses "off" with an empty threshold list (error 8)
        let t = parse_tlvs(&nas_reports_off());
        assert_eq!(t.get(&0x10).map(|v| (v[0], v[1], v.len())), Some((0, 1, 3)));
    }

    #[test]
    fn a_modem_that_refuses_to_go_quiet_still_opens() {
        let (client, modem) = fake_modem(&[0x0002, 0x0003]);
        assert!(ModemProxy::over(client).is_ok());
        modem.join().unwrap();
    }

    #[test]
    fn ps_reattach_detaches_then_attaches() {
        let (client, modem) = fake_modem(&[]);
        let mut proxy = ModemProxy::over(client).unwrap();
        let nas = proxy.nas_cid;
        proxy.reattach_ps().unwrap();
        drop(proxy);
        let asked = modem.join().unwrap();
        let actions: Vec<u8> = asked
            .iter()
            .filter(|(s, c, m, _)| *s == SVC_NAS && *c == nas && *m == 0x0023)
            .map(|(_, _, _, t)| parse_tlvs(t).get(&0x10).unwrap()[0])
            .collect();
        assert_eq!(actions, vec![2, 1]);
    }

    #[test]
    fn stop_network_sends_the_handle() {
        let (mut client, modem) = fake_modem(&[]);
        stop_network(&mut client, 1, &[0x34, 0x12, 0, 0]).unwrap();
        drop(client);
        let asked = modem.join().unwrap();
        let (_, _, _, t) = asked.iter().find(|(s, _, m, _)| *s == SVC_WDS && *m == 0x0021).unwrap();
        assert_eq!(parse_tlvs(t).get(&0x01).unwrap(), &vec![0x34, 0x12, 0, 0]);
    }

    #[test]
    fn start_failure_includes_the_call_end_reason() {
        let mut tlvs = HashMap::new();
        tlvs.insert(0x10, vec![0x2a, 0x00]);
        tlvs.insert(0x11, vec![0x06, 0x00, 0x08, 0x00]);
        let s = with_call_end_reason("modem: WDS start ims network refused, error 0xe".into(), &tlvs);
        assert!(is_wds_call_failed(&s));
        assert!(s.contains("call end reason 42"));
        assert!(s.contains("verbose 6:8"));
    }

    #[test]
    fn parses_wds_profile_list() {
        let mut b = vec![2u8]; // 2 profiles
        b.extend_from_slice(&[0, 1, 7]);
        b.extend_from_slice(b"rakuten");
        b.extend_from_slice(&[0, 5, 9]);
        b.extend_from_slice(b"cheip-ims");
        let list = parse_wds_profile_list(&b);
        assert_eq!(list, vec![(0, 1, "rakuten".into()), (0, 5, "cheip-ims".into())]);
    }
}
