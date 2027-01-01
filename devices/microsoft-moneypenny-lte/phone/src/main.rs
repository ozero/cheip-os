use cheip_phone::audio::{keep_loaded, CallAudio, CALL_LIBS};
use cheip_phone::crypto::{build_udp_v6, Esp};
use cheip_phone::engine::{EngineEvent, ImsConfig, ImsEngine, SimAuth, Wire, PORT_UC, PORT_US, RTP_PORT};
use cheip_phone::ipc::{CallInfo, IpcRequest, IpcResponse, IpcServer, SmsRecord, DEFAULT_SOCK_PATH};
use cheip_phone::lock::{boottime_secs, lock_memory, SleepLock, DEFAULT_LOCK_PATH};
use cheip_phone::log;
use cheip_phone::log_info;
use cheip_phone::qmi::{bam_dmux_failed, is_wds_call_failed, ImsPdn, ModemProxy, SimIdentity};
use cheip_phone::sip::{is_emergency, SecServer};
use std::io;
use std::net::{Ipv6Addr, SocketAddrV6, UdpSocket};
use std::os::unix::io::{AsRawFd, RawFd};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

fn install_signals() {
    unsafe {
        libc::signal(libc::SIGTERM, handle_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, handle_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
}

struct ProxySim<'a> {
    proxy: &'a mut ModemProxy,
    aid: Vec<u8>,
}

impl SimAuth for ProxySim<'_> {
    fn aka(&mut self, rand: &[u8], autn: &[u8]) -> Result<cheip_phone::crypto::AkaAnswer, String> {
        self.proxy.aka_authenticate(&self.aid, rand, autn)
    }
}

struct RealWire {
    local_ip: Ipv6Addr,
    pcscf: Ipv6Addr,
    plain: UdpSocket,
    raw_fd: RawFd,
    esp: Option<Esp>,
    prev_esp: Option<Esp>,
    srv: Option<SecServer>,
}

impl RealWire {
    fn open(local_ip: Ipv6Addr, pcscf: Ipv6Addr) -> Result<Self, String> {
        let plain = UdpSocket::bind(SocketAddrV6::new(local_ip, 5060, 0, 0))
            .map_err(|e| format!("bind plain SIP UDP: {e}"))?;
        plain.set_nonblocking(true).map_err(|e| format!("plain nonblocking: {e}"))?;

        let raw_fd = unsafe { libc::socket(libc::AF_INET6, libc::SOCK_RAW | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC, 50) };
        if raw_fd < 0 {
            return Err(format!("open IPv6 raw ESP socket: {}", io::Error::last_os_error()));
        }
        let mut sa: libc::sockaddr_in6 = unsafe { std::mem::zeroed() };
        sa.sin6_family = libc::AF_INET6 as libc::sa_family_t;
        sa.sin6_addr.s6_addr = local_ip.octets();
        let rc = unsafe {
            libc::bind(
                raw_fd,
                (&sa as *const libc::sockaddr_in6).cast(),
                std::mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t,
            )
        };
        if rc != 0 {
            let e = io::Error::last_os_error();
            unsafe { libc::close(raw_fd) };
            return Err(format!("bind raw ESP socket: {e}"));
        }
        Ok(Self { local_ip, pcscf, plain, raw_fd, esp: None, prev_esp: None, srv: None })
    }

    fn recv_plain(&self, buf: &mut [u8]) -> Option<usize> {
        match self.plain.recv_from(buf) {
            Ok((n, src)) if src.ip() == self.pcscf => Some(n),
            _ => None,
        }
    }

    fn recv_esp(&self, buf: &mut [u8]) -> Option<Vec<u8>> {
        let mut sa: libc::sockaddr_in6 = unsafe { std::mem::zeroed() };
        let mut slen = std::mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t;
        let n = unsafe {
            libc::recvfrom(
                self.raw_fd,
                buf.as_mut_ptr().cast(),
                buf.len(),
                0,
                (&mut sa as *mut libc::sockaddr_in6).cast(),
                &mut slen,
            )
        };
        if n <= 0 {
            return None;
        }
        let from_ip = Ipv6Addr::from(sa.sin6_addr.s6_addr);
        if from_ip != self.pcscf {
            return None;
        }
        let opened = self
            .esp
            .as_ref()
            .and_then(|e| e.open(&buf[..n as usize]))
            .or_else(|| self.prev_esp.as_ref().and_then(|e| e.open(&buf[..n as usize])))?;
        let (_spi, inner, proto) = opened;
        if proto != 17 || inner.len() <= 8 {
            return None;
        }
        Some(inner[8..].to_vec())
    }
}

impl Wire for RealWire {
    fn send_plain(&mut self, msg: &[u8]) {
        let _ = self.plain.send_to(msg, SocketAddrV6::new(self.pcscf, 5060, 0, 0));
    }

    fn send_esp(&mut self, dst_port: u16, msg: &[u8]) {
        let (Some(esp), Some(srv)) = (self.esp.as_mut(), self.srv.as_ref()) else { return };
        let (src_port, spi) = if dst_port == srv.port_c {
            (PORT_US, srv.spi_c)
        } else {
            (PORT_UC, srv.spi_s)
        };
        let udp = build_udp_v6(self.local_ip, self.pcscf, src_port, dst_port, msg);
        let pkt = esp.seal(spi, &udp);
        let mut sa: libc::sockaddr_in6 = unsafe { std::mem::zeroed() };
        sa.sin6_family = libc::AF_INET6 as libc::sa_family_t;
        sa.sin6_addr.s6_addr = self.pcscf.octets();
        unsafe {
            let _ = libc::sendto(
                self.raw_fd,
                pkt.as_ptr().cast(),
                pkt.len(),
                0,
                (&sa as *const libc::sockaddr_in6).cast(),
                std::mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t,
            );
        }
    }

    fn set_esp(&mut self, esp: Esp, srv: SecServer) {
        self.prev_esp = self.esp.take();
        self.esp = Some(esp);
        self.srv = Some(srv);
    }
}

impl Drop for RealWire {
    fn drop(&mut self) {
        unsafe {
            libc::close(self.raw_fd);
        }
    }
}

fn bind_rtp(local_ip: Ipv6Addr) -> Result<UdpSocket, String> {
    let sock = UdpSocket::bind(SocketAddrV6::new(local_ip, RTP_PORT, 0, 0))
        .map_err(|e| format!("bind RTP socket: {e}"))?;
    sock.set_nonblocking(true).map_err(|e| format!("RTP nonblocking: {e}"))?;
    Ok(sock)
}

#[derive(Clone, PartialEq, Eq)]
enum DaemonState {
    WaitingModem,
    Connecting,
    Ready,
    ModemFailed,
}

impl DaemonState {
    fn as_str(&self) -> &'static str {
        match self {
            DaemonState::WaitingModem => "waiting_modem",
            DaemonState::Connecting => "connecting",
            DaemonState::Ready => "ready",
            DaemonState::ModemFailed => "modem_failed",
        }
    }
}

struct LiveSession {
    pdn: ImsPdn,
    proxy: ModemProxy,
    sim_id: SimIdentity,
    wire: RealWire,
    rtp: UdpSocket,
    engine: ImsEngine,
    audio: Option<CallAudio>,
    call_route: Option<Ipv6Addr>,
    muted: bool,
    speaker: bool,
    wake_lock: Option<SleepLock>,
}

fn start_live_session() -> Result<LiveSession, String> {
    let wake_lock = SleepLock::acquire(Path::new(DEFAULT_LOCK_PATH)).ok();
    let mut proxy = ModemProxy::open()?;
    if !proxy.lte_ims_ready() {
        proxy.close();
        return Err("LTE IMS not ready yet".into());
    }
    let imei = proxy.imei();
    let pani = proxy.pani();
    let sim_id = match proxy.read_identity() {
        Ok(id) => id,
        Err(e) => {
            proxy.close();
            return Err(e);
        }
    };
    let pdn = match ImsPdn::up() {
        Ok(p) => p,
        Err(e) if is_wds_call_failed(&e) => {
            log_info!("{e}; re-attaching LTE packet service");
            match proxy.reattach_ps() {
                Ok(()) => match ImsPdn::up() {
                    Ok(p) => p,
                    Err(e2) => {
                        proxy.close();
                        return Err(e2);
                    }
                },
                Err(re) => {
                    log_info!("PS re-attach failed: {re}");
                    proxy.close();
                    return Err(e);
                }
            }
        }
        Err(e) => {
            proxy.close();
            return Err(e);
        }
    };
    log_info!("ims PDN up ({} P-CSCF, MTU {})", pdn.pcscf.len(), pdn.mtu);
    let mut wire = match RealWire::open(pdn.local_ip, pdn.pcscf[0]) {
        Ok(w) => w,
        Err(e) => {
            pdn.down();
            proxy.close();
            return Err(e);
        }
    };
    let rtp = match bind_rtp(pdn.local_ip) {
        Ok(s) => s,
        Err(e) => {
            drop(wire);
            pdn.down();
            proxy.close();
            return Err(e);
        }
    };
    let cfg = ImsConfig {
        local_ip: pdn.local_ip,
        pcscf: pdn.pcscf[0],
        impi: sim_id.impi.clone(),
        domain: sim_id.domain.clone(),
        impu: sim_id.impu.clone(),
        imei,
        pani,
        smsc: sim_id.smsc.clone(),
    };
    let mut engine = ImsEngine::new(cfg);
    let now = boottime_secs();
    engine.start_register(&mut wire, now);
    Ok(LiveSession {
        pdn,
        proxy,
        sim_id,
        wire,
        rtp,
        engine,
        audio: None,
        call_route: None,
        muted: false,
        speaker: false,
        wake_lock,
    })
}

impl LiveSession {
    fn sync_wake_lock(&mut self) {
        if self.engine.needs_wake_lock() {
            if self.wake_lock.is_none() {
                self.wake_lock = SleepLock::acquire(Path::new(DEFAULT_LOCK_PATH)).ok();
            }
        } else {
            self.wake_lock = None;
        }
    }

    fn process_events(
        &mut self,
        daemon_state: &mut DaemonState,
        reason: &mut String,
        inbox: &mut Vec<SmsRecord>,
        next_sms_id: &mut u64,
        sms_pending: &mut std::collections::HashMap<u8, String>,
        sms_states: &mut std::collections::HashMap<String, &'static str>,
    ) -> bool {
        let mut failed = false;
        for ev in self.engine.drain_events() {
            match ev {
                EngineEvent::Registered { .. } => {
                    *daemon_state = DaemonState::Ready;
                    reason.clear();
                }
                EngineEvent::RegistrationFailed { reason: r } => {
                    *reason = r;
                    failed = true;
                }
                EngineEvent::IncomingCall { id, .. } => {
                    log_info!("incoming call {id}");
                }
                EngineEvent::EarlyMedia { codecs } => {
                    if self.audio.is_none() {
                        self.audio = Some(CallAudio::start(
                            codecs,
                            None,
                            None,
                            self.speaker,
                            self.muted,
                            -12.0,
                        ));
                    }
                }
                EngineEvent::CallConnected { id, target, codecs } => {
                    log_info!("call {id} connected");
                    if let Some(t) = &target {
                        self.pdn.add_host_route(t.addr);
                        self.call_route = Some(t.addr);
                    }
                    let tx_sock = self.rtp.try_clone().ok();
                    if let Some(a) = self.audio.as_mut() {
                        if let (Some(t), Some(s)) = (target, tx_sock) {
                            a.attach_tx(t, s);
                        }
                    } else {
                        self.audio = Some(CallAudio::start(
                            codecs,
                            target,
                            tx_sock,
                            self.speaker,
                            self.muted,
                            -12.0,
                        ));
                    }
                }
                EngineEvent::CallEnded { id, reason: r } => {
                    log_info!("call {id} ended ({r})");
                    self.audio = None;
                    if let Some(ip) = self.call_route.take() {
                        self.pdn.remove_host_route(ip);
                    }
                    self.muted = false;
                    self.speaker = false;
                }
                EngineEvent::SmsReceived(m) => {
                    *next_sms_id += 1;
                    inbox.push(SmsRecord {
                        id: format!("ims-sms:{next_sms_id}"),
                        sender: m.sender,
                        text: m.text,
                        timestamp: m.timestamp,
                    });
                    if inbox.len() > 50 {
                        let drop_n = inbox.len() - 50;
                        inbox.drain(..drop_n);
                    }
                }
                EngineEvent::SmsSent { rp_mr, ok, cause } => {
                    log_info!("sms result rp_mr={rp_mr} ok={ok} cause={cause:?}");
                    if let Some(id) = sms_pending.remove(&rp_mr) {
                        sms_states.insert(id, if ok { "sent" } else { "failed" });
                        if sms_states.len() > 64 {
                            sms_states.retain(|_, v| *v == "pending");
                        }
                    }
                }
            }
        }
        self.sync_wake_lock();
        failed
    }

    fn shutdown(mut self) {
        self.audio = None;
        if let Some(ip) = self.call_route.take() {
            self.pdn.remove_host_route(ip);
        }
        if self.engine.call_snapshot().is_some() {
            self.engine.hangup(None, &mut self.wire);
            std::thread::sleep(Duration::from_millis(300));
        }
        if self.engine.is_registered() {
            let now = boottime_secs();
            self.engine.deregister(&mut self.wire, now);
            let mut buf = [0u8; 65535];
            let end = now + 3.0;
            while boottime_secs() < end {
                let mut pfd = libc::pollfd { fd: self.wire.raw_fd, events: libc::POLLIN, revents: 0 };
                let rc = unsafe { libc::poll(&mut pfd, 1, 200) };
                if rc > 0 {
                    if let Some(pkt) = self.wire.recv_esp(&mut buf) {
                        let mut sim = ProxySim { proxy: &mut self.proxy, aid: self.sim_id.app_aid.clone() };
                        self.engine.on_sip_packet(&pkt, true, &mut sim, &mut self.wire, boottime_secs());
                        if !self.engine.is_registered() {
                            break;
                        }
                    }
                }
            }
        }
        drop(self.rtp);
        drop(self.wire);
        self.pdn.down();
        self.proxy.close();
        self.wake_lock = None;
    }
}

fn handle_ipc_request(
    req: IpcRequest,
    session: &mut Option<LiveSession>,
    daemon_state: &DaemonState,
    reason: &str,
    inbox: &mut Vec<SmsRecord>,
    next_tx_sms_id: &mut u64,
    sms_pending: &mut std::collections::HashMap<u8, String>,
    sms_states: &mut std::collections::HashMap<String, &'static str>,
) -> IpcResponse {
    match req {
        IpcRequest::Status => {
            let call = session.as_ref().and_then(|s| {
                s.engine.call_snapshot().map(|c| CallInfo {
                    id: c.id,
                    number: c.number,
                    incoming: c.incoming,
                    state: c.state.as_str().to_string(),
                    muted: s.muted,
                    speaker: s.speaker,
                })
            });
            IpcResponse::status(daemon_state.as_str(), reason, call)
        }
        IpcRequest::Dial { number } => {
            if is_emergency(&number) {
                return IpcResponse::err("emergency_unsupported");
            }
            let Some(s) = session.as_mut() else {
                return IpcResponse::err("not_registered");
            };
            s.engine.set_pani(s.proxy.pani());
            match s.engine.dial(&number, &mut s.wire, boottime_secs()) {
                Ok(id) => {
                    s.sync_wake_lock();
                    IpcResponse::ok_id(id)
                }
                Err(e) => IpcResponse::err(e),
            }
        }
        IpcRequest::Answer { id } => {
            let Some(s) = session.as_mut() else { return IpcResponse::err("no_call") };
            match s.engine.answer(&id, &mut s.wire, boottime_secs()) {
                Ok(()) => IpcResponse::ok_empty(),
                Err(e) => IpcResponse::err(e),
            }
        }
        IpcRequest::Hangup { id } => {
            let Some(s) = session.as_mut() else { return IpcResponse::err("no_call") };
            if s.engine.hangup(id.as_deref(), &mut s.wire) {
                IpcResponse::ok_empty()
            } else {
                IpcResponse::err("no_call")
            }
        }
        IpcRequest::Mute { on } => {
            if let Some(s) = session.as_mut() {
                s.muted = on;
                if let Some(a) = s.audio.as_ref() {
                    a.set_mute(on);
                }
            }
            IpcResponse::ok_empty()
        }
        IpcRequest::Speaker { on } => {
            if let Some(s) = session.as_mut() {
                s.speaker = on;
                if let Some(a) = s.audio.as_ref() {
                    a.set_speaker(on);
                }
            }
            IpcResponse::ok_empty()
        }
        IpcRequest::Dtmf { id: _, tone } => {
            if let Some(s) = session.as_ref() {
                if let Some(a) = s.audio.as_ref() {
                    a.send_dtmf(&tone);
                }
            }
            IpcResponse::ok_empty()
        }
        IpcRequest::SendSms { number, text, smsc } => {
            let Some(s) = session.as_mut() else {
                return IpcResponse::err("not_registered");
            };
            s.engine.set_pani(s.proxy.pani());
            match s.engine.send_sms(&number, &text, smsc.as_deref(), &mut s.wire, boottime_secs()) {
                Ok(mr) => {
                    *next_tx_sms_id += 1;
                    let id = format!("sms:{next_tx_sms_id}");
                    sms_pending.insert(mr, id.clone());
                    sms_states.insert(id.clone(), "pending");
                    s.sync_wake_lock();
                    IpcResponse::ok_id(id)
                }
                Err(e) => IpcResponse::err(e),
            }
        }
        IpcRequest::ListSms => IpcResponse::ok_sms(inbox.to_vec()),
        IpcRequest::DeleteSms { id } => {
            inbox.retain(|m| m.id != id);
            IpcResponse::ok_empty()
        }
        IpcRequest::SmsStatus { id } => {
            let st = sms_states.get(&id).copied().unwrap_or("unknown");
            IpcResponse::status(st, "", None)
        }
    }
}

fn run_once_test(dial_number: Option<&str>, talk_secs: f64) -> i32 {
    if let Some(n) = dial_number {
        if is_emergency(n) {
            log_info!("refused: emergency numbers are not supported");
            return 2;
        }
    }
    let mut sess = match start_live_session() {
        Ok(s) => s,
        Err(e) => {
            log_info!("start failed: {e}");
            return 1;
        }
    };
    let mut state = DaemonState::Connecting;
    let mut reason = String::new();
    let mut buf = [0u8; 65535];
    let mut rtp_buf = [0u8; 2048];
    let mut dial_done = false;
    let mut end_at: Option<f64> = None;
    let mut exit_code = 0;

    while !STOP.load(Ordering::Relaxed) {
        let now = boottime_secs();
        let mut pfds = [
            libc::pollfd { fd: sess.wire.raw_fd, events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: sess.wire.plain.as_raw_fd(), events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: sess.rtp.as_raw_fd(), events: libc::POLLIN, revents: 0 },
        ];
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, 200) };
        if rc > 0 {
            if (pfds[2].revents & libc::POLLIN) != 0 {
                while let Ok((n, _)) = sess.rtp.recv_from(&mut rtp_buf) {
                    if let Some(a) = sess.audio.as_ref() {
                        a.feed_rtp(&rtp_buf[..n]);
                    }
                }
            }
            if (pfds[0].revents & libc::POLLIN) != 0 {
                while let Some(pkt) = sess.wire.recv_esp(&mut buf) {
                    let mut sim = ProxySim { proxy: &mut sess.proxy, aid: sess.sim_id.app_aid.clone() };
                    sess.engine.on_sip_packet(&pkt, true, &mut sim, &mut sess.wire, boottime_secs());
                }
            }
            if (pfds[1].revents & libc::POLLIN) != 0 {
                while let Some(n) = sess.wire.recv_plain(&mut buf) {
                    let mut sim = ProxySim { proxy: &mut sess.proxy, aid: sess.sim_id.app_aid.clone() };
                    sess.engine.on_sip_packet(&buf[..n], false, &mut sim, &mut sess.wire, boottime_secs());
                }
            }
        }
        sess.engine.tick(&mut sess.wire, boottime_secs());
        let mut dummy_inbox = Vec::new();
        let mut dummy_id = 0u64;
        let mut dummy_pending = std::collections::HashMap::new();
        let mut dummy_states = std::collections::HashMap::new();
        if sess.process_events(&mut state, &mut reason, &mut dummy_inbox, &mut dummy_id, &mut dummy_pending, &mut dummy_states) {
            log_info!("test failed: {reason}");
            exit_code = 1;
            break;
        }
        if state == DaemonState::Ready {
            if let Some(num) = dial_number {
                if !dial_done {
                    dial_done = true;
                    if let Err(e) = sess.engine.dial(num, &mut sess.wire, boottime_secs()) {
                        log_info!("dial failed: {e}");
                        exit_code = 1;
                        break;
                    }
                } else if sess.engine.call_snapshot().is_none() {
                    break;
                } else if sess.engine.call_snapshot().is_some_and(|c| c.state == cheip_phone::engine::CallPhase::Active) {
                    let finish = *end_at.get_or_insert(now + talk_secs);
                    if now >= finish {
                        sess.engine.hangup(None, &mut sess.wire);
                        break;
                    }
                }
            } else {
                let finish = *end_at.get_or_insert(now + 2.0);
                if now >= finish {
                    break;
                }
            }
        }
    }
    sess.shutdown();
    exit_code
}

fn run_daemon() -> i32 {
    log::init(Some("/var/log/cheip-phone.log"));
    if !lock_memory() {
        log_info!("warning: mlockall failed");
    }
    // after mlockall, so their pages are locked in RAM too
    let missing = keep_loaded(CALL_LIBS);
    if !missing.is_empty() {
        log_info!("not kept in RAM, read at the call instead: {}", missing.join(", "));
    }
    let ipc = match IpcServer::bind(Path::new(DEFAULT_SOCK_PATH)) {
        Ok(s) => s,
        Err(e) => {
            log_info!("cannot bind control socket: {e}");
            return 1;
        }
    };
    log_info!("cheip-phone started");

    let mut session: Option<LiveSession> = None;
    let mut daemon_state = DaemonState::WaitingModem;
    let mut reason = String::from("starting");
    let mut next_try = 0.0f64;
    let mut backoff_idx = 0usize;
    let backoffs = [15.0, 60.0, 300.0, 900.0];

    let mut sip_buf = [0u8; 65535];
    let mut rtp_buf = [0u8; 2048];
    let mut last_health = 0.0f64;
    let mut inbox: Vec<SmsRecord> = Vec::new();
    let mut next_rx_sms_id = 0u64;
    let mut next_tx_sms_id = 0u64;
    let mut sms_pending: std::collections::HashMap<u8, String> = std::collections::HashMap::new();
    let mut sms_states: std::collections::HashMap<String, &'static str> = std::collections::HashMap::new();

    while !STOP.load(Ordering::Relaxed) {
        let now = boottime_secs();

        // Periodically check for permanent modem link failure
        if now - last_health >= 5.0 {
            last_health = now;
            if bam_dmux_failed() {
                if daemon_state != DaemonState::ModemFailed {
                    log_info!("modem bam-dmux entered error state: reboot needed for calls");
                    daemon_state = DaemonState::ModemFailed;
                    reason = "modem_failed".into();
                    if let Some(s) = session.take() {
                        s.shutdown();
                    }
                }
            }
        }

        // Bring up IMS session when needed
        if session.is_none() && daemon_state != DaemonState::ModemFailed && now >= next_try {
            daemon_state = DaemonState::Connecting;
            match start_live_session() {
                Ok(s) => {
                    session = Some(s);
                    reason.clear();
                }
                Err(e) => {
                    log_info!("not ready: {e}");
                    daemon_state = DaemonState::WaitingModem;
                    reason = e;
                    let delay = backoffs[backoff_idx.min(backoffs.len() - 1)];
                    backoff_idx = (backoff_idx + 1).min(backoffs.len() - 1);
                    next_try = boottime_secs() + delay;
                }
            }
        }

        // Poll sockets (IPC + active session sockets)
        let mut pfds = vec![libc::pollfd {
            fd: ipc.listener().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        if let Some(s) = session.as_ref() {
            pfds.push(libc::pollfd { fd: s.wire.raw_fd, events: libc::POLLIN, revents: 0 });
            pfds.push(libc::pollfd { fd: s.wire.plain.as_raw_fd(), events: libc::POLLIN, revents: 0 });
            pfds.push(libc::pollfd { fd: s.rtp.as_raw_fd(), events: libc::POLLIN, revents: 0 });
        }

        let timeout_ms = if session.as_ref().is_some_and(|s| s.engine.needs_wake_lock()) {
            200
        } else {
            1000
        };
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, timeout_ms) };

        if rc > 0 {
            if (pfds[0].revents & libc::POLLIN) != 0 {
                ipc.drain(|req| {
                    handle_ipc_request(
                        req,
                        &mut session,
                        &daemon_state,
                        &reason,
                        &mut inbox,
                        &mut next_tx_sms_id,
                        &mut sms_pending,
                        &mut sms_states,
                    )
                });
            }
            if let Some(s) = session.as_mut() {
                if pfds.len() >= 4 && (pfds[3].revents & libc::POLLIN) != 0 {
                    while let Ok((n, _)) = s.rtp.recv_from(&mut rtp_buf) {
                        if let Some(a) = s.audio.as_ref() {
                            a.feed_rtp(&rtp_buf[..n]);
                        }
                    }
                }
                if pfds.len() >= 2 && (pfds[1].revents & libc::POLLIN) != 0 {
                    while let Some(pkt) = s.wire.recv_esp(&mut sip_buf) {
                        let mut sim = ProxySim { proxy: &mut s.proxy, aid: s.sim_id.app_aid.clone() };
                        s.engine.on_sip_packet(&pkt, true, &mut sim, &mut s.wire, boottime_secs());
                    }
                }
                if pfds.len() >= 3 && (pfds[2].revents & libc::POLLIN) != 0 {
                    while let Some(n) = s.wire.recv_plain(&mut sip_buf) {
                        let mut sim = ProxySim { proxy: &mut s.proxy, aid: s.sim_id.app_aid.clone() };
                        s.engine.on_sip_packet(&sip_buf[..n], false, &mut sim, &mut s.wire, boottime_secs());
                    }
                }
            }
        }

        let mut drop_session = false;
        if let Some(s) = session.as_mut() {
            s.engine.tick(&mut s.wire, boottime_secs());
            if s.process_events(
                &mut daemon_state,
                &mut reason,
                &mut inbox,
                &mut next_rx_sms_id,
                &mut sms_pending,
                &mut sms_states,
            ) {
                drop_session = true;
            } else if daemon_state == DaemonState::Ready {
                backoff_idx = 0;
            }
        }
        if drop_session {
            if let Some(s) = session.take() {
                s.shutdown();
            }
            if daemon_state != DaemonState::ModemFailed {
                daemon_state = DaemonState::WaitingModem;
                let delay = backoffs[backoff_idx.min(backoffs.len() - 1)];
                backoff_idx = (backoff_idx + 1).min(backoffs.len() - 1);
                next_try = boottime_secs() + delay;
                log_info!("will retry IMS registration in {delay:.0} s");
            }
        }
    }

    log_info!("cheip-phone stopping");
    if let Some(s) = session.take() {
        s.shutdown();
    }
    0
}

fn run_probe_modem() -> i32 {
    let mut proxy = match ModemProxy::open() {
        Ok(p) => p,
        Err(e) => {
            log_info!("probe failed: {e}");
            return 1;
        }
    };
    let imei_ok = proxy.imei().is_some();
    let lte_ims = proxy.lte_ims_ready();
    let pani_ok = proxy.pani().is_some();
    let id_ok = match proxy.read_identity() {
        Ok(id) => {
            log_info!("probe SIM ok: domain={}, aid_len={}", id.domain, id.app_aid.len());
            true
        }
        Err(e) => {
            log_info!("probe SIM error: {e}");
            false
        }
    };
    log_info!(
        "probe summary: imei={imei_ok} lte_ims={lte_ims} pani={pani_ok} sim={id_ok} bam_dmux_failed={}",
        bam_dmux_failed()
    );
    proxy.close();
    if imei_ok && lte_ims && id_ok { 0 } else { 1 }
}

fn main() {
    install_signals();
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--probe-modem") {
        std::process::exit(run_probe_modem());
    }
    if args.iter().any(|a| a == "--check-once") {
        std::process::exit(run_once_test(None, 0.0));
    }
    if let Some(pos) = args.iter().position(|a| a == "--dial") {
        let num = args.get(pos + 1).map(|s| s.as_str()).unwrap_or("");
        let secs = args
            .iter()
            .position(|a| a == "--secs")
            .and_then(|i| args.get(i + 1))
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(10.0);
        std::process::exit(run_once_test(Some(num), secs));
    }
    std::process::exit(run_daemon());
}
