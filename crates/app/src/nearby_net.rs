//! Nearby sharing networking for the app: mDNS browsing/announcing on a
//! background UDP multicast socket, and a TCP receiver with a user
//! accept prompt. Protocol packets/framing come from
//! `unify_core::nearby`; this module owns sockets, threads and channels.
//! Everything degrades gracefully with no network: errors are reported
//! as status text, never panics.

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use unify_core::nearby::{
    decode_chunk, decode_header, decode_packet, encode_announcement, encode_discovery_query,
    generate_pin, verify_pin, DeviceIdentity, DnsPacket, RecordData, TransferHeader,
};
use unify_core::Sha256;

pub(crate) const MDNS_ADDR: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
pub(crate) const MDNS_PORT: u16 = 5353;

#[derive(Clone, Debug)]
pub(crate) struct DiscoveredDevice {
    pub name: String,
    pub platform: String,
    pub id_hex: String,
    pub addr: SocketAddr,
    pub last_seen: Instant,
}

pub(crate) enum DiscoveryEvent {
    Device(DiscoveredDevice),
    Error(String),
}

/// What the receiver thread is currently announcing (set while receiver
/// mode is on, cleared when it stops).
#[derive(Clone)]
struct Announce {
    identity: DeviceIdentity,
    host: String,
    port: u16,
    addr: Option<Ipv4Addr>,
}

pub(crate) struct NearbyNet {
    pub identity: DeviceIdentity,
    pub devices: Vec<DiscoveredDevice>,
    pub discovery_error: Option<String>,
    discovery_rx: Option<Receiver<DiscoveryEvent>>,
    announce: Arc<Mutex<Option<Announce>>>,
    pub receiver: Option<ReceiverState>,
    pub incoming: Option<IncomingPrompt>,
}

pub(crate) struct ReceiverState {
    pub pin: String,
    pub port: u16,
    stop: Arc<AtomicBool>,
    events: Receiver<ReceiverEvent>,
}

pub(crate) enum ReceiverEvent {
    Incoming(IncomingPrompt),
    Finished(String),
}

pub(crate) struct IncomingPrompt {
    pub sender_name: String,
    pub sender_platform: String,
    pub files: Vec<(String, u64)>,
    pub total_bytes: u64,
    pub pin_ok: bool,
    reply: Sender<Option<PathBuf>>,
}

impl IncomingPrompt {
    pub fn answer(self, dest: Option<PathBuf>) {
        let _ = self.reply.send(dest);
    }
}

fn host_name() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "unify-explorer".to_string())
}

impl NearbyNet {
    pub fn new() -> Self {
        let identity = DeviceIdentity::generate(&format!("Unify Explorer ({})", host_name()));
        let announce = Arc::new(Mutex::new(None));
        let (rx, error) = if std::env::var_os("UNIFY_NEARBY_DISABLE").is_some() {
            (None, Some("discovery disabled".to_string()))
        } else {
            match spawn_discovery(identity.id_hex(), announce.clone()) {
                Ok(rx) => (Some(rx), None),
                Err(e) => (None, Some(e)),
            }
        };
        Self {
            identity,
            devices: Vec::new(),
            discovery_error: error,
            discovery_rx: rx,
            announce,
            receiver: None,
            incoming: None,
        }
    }

    /// Drain discovery + receiver channels. Returns true if UI state
    /// changed (redraw). `on_finished` receives receiver result text.
    pub fn poll(&mut self, mut on_finished: impl FnMut(String)) -> bool {
        let mut changed = false;
        if let Some(rx) = &self.discovery_rx {
            while let Ok(event) = rx.try_recv() {
                changed = true;
                match event {
                    DiscoveryEvent::Device(dev) => {
                        if let Some(existing) =
                            self.devices.iter_mut().find(|d| d.id_hex == dev.id_hex)
                        {
                            *existing = dev;
                        } else {
                            self.devices.push(dev);
                        }
                        self.discovery_error = None;
                    }
                    DiscoveryEvent::Error(e) => self.discovery_error = Some(e),
                }
            }
        }
        // Prune stale devices (announcements repeat every few seconds).
        let before = self.devices.len();
        self.devices
            .retain(|d| d.last_seen.elapsed() < Duration::from_secs(45));
        changed |= self.devices.len() != before;

        if let Some(receiver) = &self.receiver {
            while let Ok(event) = receiver.events.try_recv() {
                changed = true;
                match event {
                    ReceiverEvent::Incoming(prompt) => self.incoming = Some(prompt),
                    ReceiverEvent::Finished(msg) => on_finished(msg),
                }
            }
        }
        changed
    }

    /// Toggle receiver mode. Returns a status line for the UI.
    pub fn toggle_receiver(&mut self) -> String {
        if let Some(receiver) = self.receiver.take() {
            receiver.stop.store(true, Ordering::Relaxed);
            *self.announce.lock().unwrap() = None;
            self.incoming = None;
            return "Nearby receiver off".to_string();
        }
        let pin = std::env::var("UNIFY_NEARBY_PIN").unwrap_or_else(|_| generate_pin());
        let bind_port: u16 = std::env::var("UNIFY_NEARBY_PORT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let listener = match TcpListener::bind(("0.0.0.0", bind_port)) {
            Ok(l) => l,
            Err(e) => return format!("Nearby receiver failed to listen: {e}"),
        };
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        if listener.set_nonblocking(true).is_err() {
            return "Nearby receiver failed to listen".to_string();
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel::<ReceiverEvent>();
        let thread_stop = stop.clone();
        let thread_pin = pin.clone();
        std::thread::spawn(move || receiver_loop(listener, thread_pin, thread_stop, tx));
        *self.announce.lock().unwrap() = Some(Announce {
            identity: self.identity.clone(),
            host: host_name(),
            port,
            addr: local_ipv4(),
        });
        self.receiver = Some(ReceiverState {
            pin: pin.clone(),
            port,
            stop,
            events: rx,
        });
        format!("Nearby receiver on (port {port}) — PIN {pin}")
    }
}

fn local_ipv4() -> Option<Ipv4Addr> {
    // Connecting a UDP socket picks the outbound interface without sending.
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect((MDNS_ADDR, MDNS_PORT)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

fn spawn_discovery(
    own_id_hex: String,
    announce: Arc<Mutex<Option<Announce>>>,
) -> Result<Receiver<DiscoveryEvent>, String> {
    // Prefer the mDNS port so we hear queries/responses addressed to the
    // group; fall back to an ephemeral port (multicast responses still
    // reach us through group membership) if another responder owns it.
    let socket = UdpSocket::bind(("0.0.0.0", MDNS_PORT))
        .or_else(|_| UdpSocket::bind("0.0.0.0:0"))
        .map_err(|e| format!("discovery socket: {e}"))?;
    let mut notes = Vec::new();
    if let Err(e) = socket.join_multicast_v4(&MDNS_ADDR, &Ipv4Addr::UNSPECIFIED) {
        notes.push(format!("multicast join failed ({e}); unicast only"));
    }
    let _ = socket.set_multicast_loop_v4(true);
    let _ = socket.set_multicast_ttl_v4(1);
    socket
        .set_read_timeout(Some(Duration::from_millis(250)))
        .map_err(|e| format!("discovery socket: {e}"))?;
    let (tx, rx) = channel::<DiscoveryEvent>();
    for note in notes {
        let _ = tx.send(DiscoveryEvent::Error(note));
    }
    std::thread::spawn(move || discovery_loop(socket, own_id_hex, announce, tx));
    Ok(rx)
}

fn discovery_loop(
    socket: UdpSocket,
    own_id_hex: String,
    announce: Arc<Mutex<Option<Announce>>>,
    tx: Sender<DiscoveryEvent>,
) {
    let query = encode_discovery_query();
    let mut last_query = Instant::now() - Duration::from_secs(10);
    let mut last_announce = Instant::now() - Duration::from_secs(10);
    let mut buf = [0u8; 65536];
    loop {
        if last_query.elapsed() >= Duration::from_secs(3) {
            last_query = Instant::now();
            if let Err(e) = socket.send_to(&query, (MDNS_ADDR, MDNS_PORT)) {
                let _ = tx.send(DiscoveryEvent::Error(format!(
                    "discovery query failed: {e}"
                )));
                // No network route etc: back off but keep trying; the
                // dialog shows the error and manual entry still works.
                std::thread::sleep(Duration::from_secs(5));
                continue;
            }
        }
        let current_announce = announce.lock().unwrap().clone();
        if let Some(a) = &current_announce {
            if last_announce.elapsed() >= Duration::from_secs(3) {
                last_announce = Instant::now();
                let packet = encode_announcement(&a.identity, &a.host, a.port, a.addr);
                let _ = socket.send_to(&packet, (MDNS_ADDR, MDNS_PORT));
            }
        }
        match socket.recv_from(&mut buf) {
            Ok((n, from)) => {
                let Ok(packet) = decode_packet(&buf[..n]) else {
                    continue;
                };
                // Answer discovery queries while receiving.
                if !packet.questions.is_empty() {
                    if let Some(a) = &current_announce {
                        let reply = encode_announcement(&a.identity, &a.host, a.port, a.addr);
                        let _ = socket.send_to(&reply, (MDNS_ADDR, MDNS_PORT));
                        let _ = socket.send_to(&reply, from);
                    }
                }
                for dev in devices_from_packet(&packet, from) {
                    if dev.id_hex != own_id_hex {
                        if tx.send(DiscoveryEvent::Device(dev)).is_err() {
                            return;
                        }
                    }
                }
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(e) => {
                let _ = tx.send(DiscoveryEvent::Error(format!("discovery listen: {e}")));
                std::thread::sleep(Duration::from_secs(2));
            }
        }
    }
}

/// Correlate PTR/SRV/TXT/A records in one packet into devices. The
/// sender's source IP is the fallback address when no A record is present.
pub(crate) fn devices_from_packet(packet: &DnsPacket, from: SocketAddr) -> Vec<DiscoveredDevice> {
    let records: Vec<_> = packet
        .answers
        .iter()
        .chain(packet.additionals.iter())
        .collect();
    let mut srv: HashMap<&str, (u16, &str)> = HashMap::new();
    let mut txt: HashMap<&str, &std::collections::BTreeMap<String, String>> = HashMap::new();
    let mut addrs: HashMap<&str, Ipv4Addr> = HashMap::new();
    let mut instances: Vec<&str> = Vec::new();
    for rec in &records {
        match &rec.data {
            RecordData::Ptr(instance) => instances.push(instance.as_str()),
            RecordData::Srv { port, target, .. } => {
                srv.insert(rec.name.as_str(), (*port, target.as_str()));
            }
            RecordData::Txt(map) => {
                txt.insert(rec.name.as_str(), map);
            }
            RecordData::A(ip) => {
                addrs.insert(rec.name.as_str(), *ip);
            }
            RecordData::Other(_) => {}
        }
    }
    // Also accept bare SRV+TXT announcements without a PTR.
    for name in srv.keys() {
        if !instances.contains(name) {
            instances.push(name);
        }
    }
    let mut out = Vec::new();
    for instance in instances {
        let Some(&(port, target)) = srv.get(instance) else {
            continue;
        };
        let fields = txt.get(instance);
        let get = |k: &str| fields.and_then(|m| m.get(k)).cloned();
        let ip = addrs.get(target).copied().or(match from.ip() {
            IpAddr::V4(ip) => Some(ip),
            IpAddr::V6(_) => None,
        });
        let Some(ip) = ip else { continue };
        let fallback_name = instance
            .split('.')
            .next()
            .unwrap_or("Nearby device")
            .to_string();
        out.push(DiscoveredDevice {
            name: get("name").unwrap_or(fallback_name),
            platform: get("platform").unwrap_or_default(),
            id_hex: get("id").unwrap_or_else(|| instance.to_string()),
            addr: SocketAddr::new(IpAddr::V4(ip), port),
            last_seen: Instant::now(),
        });
    }
    out
}

// ---- receiver -------------------------------------------------------------
// Frame kinds mirror unify_core::nearby's wire format (kind byte +
// big-endian length + payload); header/chunk payloads use its codecs.
const FRAME_HEADER: u8 = 1;
const FRAME_CHUNK: u8 = 2;
const FRAME_DONE: u8 = 3;
const FRAME_ACCEPT: u8 = 4;
const FRAME_REJECT: u8 = 5;
const FRAME_ACK: u8 = 6;

fn write_frame(stream: &mut TcpStream, kind: u8, payload: &[u8]) -> std::io::Result<()> {
    stream.write_all(&[kind])?;
    stream.write_all(&(payload.len() as u32).to_be_bytes())?;
    stream.write_all(payload)
}

fn read_frame(stream: &mut TcpStream) -> std::io::Result<(u8, Vec<u8>)> {
    let mut head = [0u8; 5];
    stream.read_exact(&mut head)?;
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > 64 * 1024 * 1024 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "frame too large",
        ));
    }
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload)?;
    Ok((head[0], payload))
}

fn receiver_loop(
    listener: TcpListener,
    pin: String,
    stop: Arc<AtomicBool>,
    tx: Sender<ReceiverEvent>,
) {
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _peer)) => {
                let msg = handle_incoming(stream, &pin, &tx);
                if tx.send(ReceiverEvent::Finished(msg)).is_err() {
                    return;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(120));
            }
            Err(e) => {
                let _ = tx.send(ReceiverEvent::Finished(format!(
                    "Nearby receiver error: {e}"
                )));
                return;
            }
        }
    }
}

/// One incoming transfer: read header, ask the UI to accept (showing
/// sender/files and whether the PIN matched), then receive + verify.
fn handle_incoming(mut stream: TcpStream, pin: &str, tx: &Sender<ReceiverEvent>) -> String {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(120)));
    let (kind, payload) = match read_frame(&mut stream) {
        Ok(v) => v,
        Err(e) => return format!("Nearby receive failed: {e}"),
    };
    if kind != FRAME_HEADER {
        return "Nearby receive failed: expected header".to_string();
    }
    let header: TransferHeader = match decode_header(&payload) {
        Ok(h) => h,
        Err(e) => return format!("Nearby receive failed: {e}"),
    };
    // PIN check without exposing the hash comparison: recompute via a
    // constant-time compare against the expected hash is core-private,
    // so verify by hashing the presented PIN the same way senders do.
    let pin_ok = {
        let mut h = Sha256::new();
        h.update(b"unify-pin:");
        h.update(pin.as_bytes());
        verify_pin(
            &h.finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
            &header
                .pin_hash
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
        )
    };
    let (reply_tx, reply_rx) = channel::<Option<PathBuf>>();
    let prompt = IncomingPrompt {
        sender_name: header.sender.name.clone(),
        sender_platform: header.sender.platform.clone(),
        files: header
            .files
            .iter()
            .map(|f| (f.name.clone(), f.size))
            .collect(),
        total_bytes: header.files.iter().map(|f| f.size).sum(),
        pin_ok,
        reply: reply_tx,
    };
    if tx.send(ReceiverEvent::Incoming(prompt)).is_err() {
        let _ = write_frame(&mut stream, FRAME_REJECT, &[]);
        return "Nearby receive cancelled".to_string();
    }
    let dest = match reply_rx.recv_timeout(Duration::from_secs(120)) {
        Ok(Some(dest)) if pin_ok => dest,
        _ => {
            let _ = write_frame(&mut stream, FRAME_REJECT, &[]);
            return if pin_ok {
                "Nearby transfer declined".to_string()
            } else {
                "Nearby transfer rejected: wrong PIN".to_string()
            };
        }
    };
    match receive_files(&mut stream, &header, &dest) {
        Ok(paths) => format!(
            "Nearby: received {} file(s) into {}",
            paths.len(),
            dest.display()
        ),
        Err(e) => format!("Nearby receive failed: {e}"),
    }
}

fn receive_files(
    stream: &mut TcpStream,
    header: &TransferHeader,
    dest: &std::path::Path,
) -> Result<Vec<PathBuf>, String> {
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let mut outputs: Vec<(PathBuf, fs::File, Sha256, u64)> = Vec::new();
    for meta in &header.files {
        let base = meta.name.replace('\\', "/");
        let name = base.rsplit('/').next().unwrap_or("");
        if name.is_empty() || name == "." || name == ".." {
            return Err(format!("unsafe file name {}", meta.name));
        }
        let mut path = dest.join(name);
        let mut n = 1;
        while path.exists() {
            path = dest.join(format!("{name} ({n})"));
            n += 1;
        }
        let file = fs::File::create(&path).map_err(|e| e.to_string())?;
        outputs.push((path, file, Sha256::new(), 0));
    }
    write_frame(stream, FRAME_ACCEPT, &[]).map_err(|e| e.to_string())?;
    loop {
        let (kind, payload) = read_frame(stream).map_err(|e| e.to_string())?;
        match kind {
            FRAME_CHUNK => {
                let (idx, _offset, data) = decode_chunk(&payload).map_err(|e| e.to_string())?;
                let slot = outputs
                    .get_mut(idx as usize)
                    .ok_or("chunk for unknown file")?;
                slot.1.write_all(data).map_err(|e| e.to_string())?;
                slot.2.update(data);
                slot.3 += data.len() as u64;
            }
            FRAME_DONE => break,
            _ => return Err("unexpected frame".to_string()),
        }
    }
    let mut written = Vec::new();
    for (i, (path, file, hasher, received)) in outputs.into_iter().enumerate() {
        drop(file);
        let meta = &header.files[i];
        if received != meta.size || hasher.finalize() != meta.sha256 {
            let _ = fs::remove_file(&path);
            return Err(format!("sha-256 mismatch for {}", meta.name));
        }
        written.push(path);
    }
    write_frame(stream, FRAME_ACK, &[]).map_err(|e| e.to_string())?;
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use unify_core::nearby::{encode_announcement, send_files};

    #[test]
    fn devices_extracted_from_announcement() {
        let identity = DeviceIdentity::generate("Roshan-PC");
        let packet = encode_announcement(
            &identity,
            "roshan-pc",
            48123,
            Some(Ipv4Addr::new(192, 168, 1, 42)),
        );
        let decoded = decode_packet(&packet).unwrap();
        let from: SocketAddr = "10.0.0.9:5353".parse().unwrap();
        let devices = devices_from_packet(&decoded, from);
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].name, "Roshan-PC");
        assert_eq!(devices[0].addr.to_string(), "192.168.1.42:48123");
        assert_eq!(devices[0].id_hex, identity.id_hex());
        assert_eq!(devices[0].platform, std::env::consts::OS);
    }

    #[test]
    fn receiver_accept_prompt_roundtrip() {
        let dir = std::env::temp_dir().join(format!("unify-app-nearby-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("hello.txt");
        fs::write(&src, b"hello nearby").unwrap();
        let dest = dir.join("inbox");

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = channel::<ReceiverEvent>();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let handle = std::thread::spawn(move || {
            receiver_loop(listener, "123456".to_string(), thread_stop, tx)
        });

        let identity = DeviceIdentity::generate("Sender");
        let send = std::thread::spawn(move || send_files(addr, &identity, "123456", &[src]));
        // Prompt arrives before any file bytes are accepted.
        let prompt = match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
            ReceiverEvent::Incoming(p) => p,
            ReceiverEvent::Finished(m) => panic!("finished early: {m}"),
        };
        assert_eq!(prompt.sender_name, "Sender");
        assert!(prompt.pin_ok);
        assert_eq!(prompt.files, vec![("hello.txt".to_string(), 12)]);
        prompt.answer(Some(dest.clone()));
        send.join().unwrap().unwrap();
        match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
            ReceiverEvent::Finished(m) => assert!(m.contains("received 1 file"), "{m}"),
            ReceiverEvent::Incoming(_) => panic!("unexpected second prompt"),
        }
        assert_eq!(
            fs::read(dest.join("hello.txt")).unwrap(),
            b"hello nearby".to_vec()
        );
        stop.store(true, Ordering::Relaxed);
        // Wake the accept loop so the thread can observe the stop flag.
        let _ = TcpStream::connect(addr);
        let _ = handle.join();
        let _ = fs::remove_dir_all(&dir);
    }
}
