//! Nearby-sharing protocol core (Android Quick Share-style), std only.
//!
//! Layers: device identity, mDNS/DNS-SD discovery packets (pure encode/decode),
//! PIN pairing, transfer framing, and a TCP sender/receiver. Encryption of the
//! transport is a later layer; integrity is verified per file with SHA-256.

use crate::sha256::Sha256;
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const SERVICE_TYPE: &str = "_unify-share._tcp.local";
const MAGIC: &[u8; 6] = b"UNIFY1";
const CHUNK_SIZE: usize = 64 * 1024;

#[derive(Debug)]
pub enum NearbyError {
    Io(io::Error),
    Invalid(&'static str),
    Rejected,
    HashMismatch(String),
}
impl fmt::Display for NearbyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "io error: {e}"),
            Self::Invalid(m) => write!(f, "invalid packet: {m}"),
            Self::Rejected => write!(f, "transfer rejected by receiver"),
            Self::HashMismatch(n) => write!(f, "sha-256 mismatch for {n}"),
        }
    }
}
impl std::error::Error for NearbyError {}
impl From<io::Error> for NearbyError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
pub type Result<T> = std::result::Result<T, NearbyError>;

fn random_bytes(out: &mut [u8]) {
    if let Ok(mut f) = fs::File::open("/dev/urandom") {
        if f.read_exact(out).is_ok() {
            return;
        }
    }
    // Fallback: time + pid seeded xorshift64*.
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut state = nanos ^ ((std::process::id() as u64) << 32) ^ 0x9E37_79B9_7F4A_7C15;
    for chunk in out.chunks_mut(8) {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        let v = state.wrapping_mul(0x2545_F491_4F6C_DD1D).to_le_bytes();
        chunk.copy_from_slice(&v[..chunk.len()]);
    }
}

// ---------- Device identity ----------
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceIdentity {
    pub id: [u8; 16],
    pub name: String,
    pub platform: String,
}
impl DeviceIdentity {
    pub fn generate(name: &str) -> Self {
        let mut id = [0u8; 16];
        random_bytes(&mut id);
        Self {
            id,
            name: name.to_string(),
            platform: std::env::consts::OS.to_string(),
        }
    }
    pub fn id_hex(&self) -> String {
        self.id.iter().map(|b| format!("{b:02x}")).collect()
    }
    /// Short human-comparable fingerprint, e.g. "3f9a-c41d".
    pub fn fingerprint(&self) -> String {
        format!(
            "{:02x}{:02x}-{:02x}{:02x}",
            self.id[0], self.id[1], self.id[2], self.id[3]
        )
    }
}

// ---------- PIN pairing ----------
pub fn generate_pin() -> String {
    let mut b = [0u8; 4];
    random_bytes(&mut b);
    format!("{:06}", u32::from_le_bytes(b) % 1_000_000)
}

/// Derive the 6-digit PIN both sides display from a shared secret + counter,
/// so a user can visually confirm they are pairing with the right device.
pub fn derive_pin(secret: &[u8], counter: u64) -> String {
    let mut h = Sha256::new();
    h.update(secret);
    h.update(&counter.to_be_bytes());
    let digest = h.finalize();
    let v = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]);
    format!("{:06}", v % 1_000_000)
}

pub fn verify_pin(expected: &str, presented: &str) -> bool {
    if expected.len() != presented.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in expected.bytes().zip(presented.bytes()) {
        diff |= a ^ b;
    }
    diff == 0
}

fn pin_hash(pin: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"unify-pin:");
    h.update(pin.as_bytes());
    h.finalize()
}

// ---------- mDNS / DNS-SD packets ----------
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DnsQuestion {
    pub name: String,
    pub qtype: u16,
    pub qclass: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordData {
    Ptr(String),
    Srv {
        priority: u16,
        weight: u16,
        port: u16,
        target: String,
    },
    Txt(BTreeMap<String, String>),
    A(Ipv4Addr),
    Other(Vec<u8>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DnsRecord {
    pub name: String,
    pub rtype: u16,
    pub class: u16,
    pub ttl: u32,
    pub data: RecordData,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DnsPacket {
    pub id: u16,
    pub flags: u16,
    pub questions: Vec<DnsQuestion>,
    pub answers: Vec<DnsRecord>,
    pub additionals: Vec<DnsRecord>,
}

pub const TYPE_A: u16 = 1;
pub const TYPE_PTR: u16 = 12;
pub const TYPE_TXT: u16 = 16;
pub const TYPE_SRV: u16 = 33;
pub const CLASS_IN: u16 = 1;

fn encode_name(out: &mut Vec<u8>, name: &str) {
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() {
            continue;
        }
        out.push(label.len().min(63) as u8);
        out.extend_from_slice(&label.as_bytes()[..label.len().min(63)]);
    }
    out.push(0);
}

fn decode_name(data: &[u8], mut pos: usize) -> Result<(String, usize)> {
    let mut labels = Vec::new();
    let mut next = None;
    let mut jumps = 0;
    loop {
        let len = *data
            .get(pos)
            .ok_or(NearbyError::Invalid("dns name truncated"))? as usize;
        if len == 0 {
            if next.is_none() {
                next = Some(pos + 1);
            }
            break;
        }
        if len & 0xC0 == 0xC0 {
            let b2 = *data
                .get(pos + 1)
                .ok_or(NearbyError::Invalid("dns pointer truncated"))?
                as usize;
            let target = ((len & 0x3F) << 8) | b2;
            if next.is_none() {
                next = Some(pos + 2);
            }
            pos = target;
            jumps += 1;
            if jumps > 16 {
                return Err(NearbyError::Invalid("dns compression loop"));
            }
            continue;
        }
        if len & 0xC0 != 0 {
            return Err(NearbyError::Invalid("bad dns label"));
        }
        let start = pos + 1;
        let end = start + len;
        let label = data
            .get(start..end)
            .ok_or(NearbyError::Invalid("dns label truncated"))?;
        labels.push(String::from_utf8_lossy(label).into_owned());
        pos = end;
    }
    Ok((labels.join("."), next.unwrap()))
}

fn encode_dns_header(out: &mut Vec<u8>, id: u16, flags: u16, qd: u16, an: u16, ns: u16, ar: u16) {
    for v in [id, flags, qd, an, ns, ar] {
        out.extend_from_slice(&v.to_be_bytes());
    }
}

/// mDNS query: "who offers _unify-share._tcp.local?"
pub fn encode_discovery_query() -> Vec<u8> {
    let mut out = Vec::new();
    encode_dns_header(&mut out, 0, 0, 1, 0, 0, 0);
    encode_name(&mut out, SERVICE_TYPE);
    out.extend_from_slice(&TYPE_PTR.to_be_bytes());
    out.extend_from_slice(&CLASS_IN.to_be_bytes());
    out
}

/// mDNS announcement response: PTR + SRV + TXT (+ A) for this device.
pub fn encode_announcement(
    identity: &DeviceIdentity,
    host: &str,
    port: u16,
    addr: Option<Ipv4Addr>,
) -> Vec<u8> {
    let instance = format!("{}.{}", identity.name.replace('.', "-"), SERVICE_TYPE);
    let host_fqdn = if host.ends_with(".local") {
        host.to_string()
    } else {
        format!("{host}.local")
    };
    let answers = 3 + u16::from(addr.is_some());
    let mut out = Vec::new();
    encode_dns_header(&mut out, 0, 0x8400, 0, answers, 0, 0); // response + authoritative
                                                              // PTR
    encode_name(&mut out, SERVICE_TYPE);
    out.extend_from_slice(&TYPE_PTR.to_be_bytes());
    out.extend_from_slice(&CLASS_IN.to_be_bytes());
    out.extend_from_slice(&120u32.to_be_bytes());
    let mut rdata = Vec::new();
    encode_name(&mut rdata, &instance);
    out.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
    out.extend_from_slice(&rdata);
    // SRV
    encode_name(&mut out, &instance);
    out.extend_from_slice(&TYPE_SRV.to_be_bytes());
    out.extend_from_slice(&(CLASS_IN | 0x8000).to_be_bytes()); // cache-flush
    out.extend_from_slice(&120u32.to_be_bytes());
    let mut rdata = Vec::new();
    rdata.extend_from_slice(&0u16.to_be_bytes());
    rdata.extend_from_slice(&0u16.to_be_bytes());
    rdata.extend_from_slice(&port.to_be_bytes());
    encode_name(&mut rdata, &host_fqdn);
    out.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
    out.extend_from_slice(&rdata);
    // TXT
    encode_name(&mut out, &instance);
    out.extend_from_slice(&TYPE_TXT.to_be_bytes());
    out.extend_from_slice(&(CLASS_IN | 0x8000).to_be_bytes());
    out.extend_from_slice(&120u32.to_be_bytes());
    let mut rdata = Vec::new();
    for pair in [
        format!("id={}", identity.id_hex()),
        format!("name={}", identity.name),
        format!("platform={}", identity.platform),
        "v=1".to_string(),
    ] {
        rdata.push(pair.len().min(255) as u8);
        rdata.extend_from_slice(&pair.as_bytes()[..pair.len().min(255)]);
    }
    out.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
    out.extend_from_slice(&rdata);
    // A
    if let Some(ip) = addr {
        encode_name(&mut out, &host_fqdn);
        out.extend_from_slice(&TYPE_A.to_be_bytes());
        out.extend_from_slice(&(CLASS_IN | 0x8000).to_be_bytes());
        out.extend_from_slice(&120u32.to_be_bytes());
        out.extend_from_slice(&4u16.to_be_bytes());
        out.extend_from_slice(&ip.octets());
    }
    out
}

fn be16(data: &[u8], pos: usize) -> Result<u16> {
    data.get(pos..pos + 2)
        .map(|s| u16::from_be_bytes([s[0], s[1]]))
        .ok_or(NearbyError::Invalid("dns packet truncated"))
}
fn be32(data: &[u8], pos: usize) -> Result<u32> {
    data.get(pos..pos + 4)
        .map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or(NearbyError::Invalid("dns packet truncated"))
}

fn decode_record(data: &[u8], mut pos: usize) -> Result<(DnsRecord, usize)> {
    let (name, next) = decode_name(data, pos)?;
    pos = next;
    let rtype = be16(data, pos)?;
    let class = be16(data, pos + 2)?;
    let ttl = be32(data, pos + 4)?;
    let rdlen = be16(data, pos + 8)? as usize;
    let rstart = pos + 10;
    let rend = rstart + rdlen;
    if rend > data.len() {
        return Err(NearbyError::Invalid("dns rdata truncated"));
    }
    let parsed = match rtype {
        TYPE_PTR => RecordData::Ptr(decode_name(data, rstart)?.0),
        TYPE_SRV => {
            if rdlen < 7 {
                return Err(NearbyError::Invalid("srv rdata too short"));
            }
            RecordData::Srv {
                priority: be16(data, rstart)?,
                weight: be16(data, rstart + 2)?,
                port: be16(data, rstart + 4)?,
                target: decode_name(data, rstart + 6)?.0,
            }
        }
        TYPE_TXT => {
            let mut map = BTreeMap::new();
            let mut p = rstart;
            while p < rend {
                let len = data[p] as usize;
                p += 1;
                if p + len > rend {
                    return Err(NearbyError::Invalid("txt string truncated"));
                }
                let s = String::from_utf8_lossy(&data[p..p + len]).into_owned();
                if let Some((k, v)) = s.split_once('=') {
                    map.insert(k.to_string(), v.to_string());
                } else {
                    map.insert(s, String::new());
                }
                p += len;
            }
            RecordData::Txt(map)
        }
        TYPE_A if rdlen == 4 => RecordData::A(Ipv4Addr::new(
            data[rstart],
            data[rstart + 1],
            data[rstart + 2],
            data[rstart + 3],
        )),
        _ => RecordData::Other(data[rstart..rend].to_vec()),
    };
    Ok((
        DnsRecord {
            name,
            rtype,
            class,
            ttl,
            data: parsed,
        },
        rend,
    ))
}

pub fn decode_packet(data: &[u8]) -> Result<DnsPacket> {
    if data.len() < 12 {
        return Err(NearbyError::Invalid("dns packet too short"));
    }
    let mut packet = DnsPacket {
        id: be16(data, 0)?,
        flags: be16(data, 2)?,
        ..Default::default()
    };
    let qd = be16(data, 4)? as usize;
    let an = be16(data, 6)? as usize;
    let ns = be16(data, 8)? as usize;
    let ar = be16(data, 10)? as usize;
    let mut pos = 12;
    for _ in 0..qd {
        let (name, next) = decode_name(data, pos)?;
        pos = next;
        packet.questions.push(DnsQuestion {
            name,
            qtype: be16(data, pos)?,
            qclass: be16(data, pos + 2)?,
        });
        pos += 4;
    }
    for _ in 0..an {
        let (rec, next) = decode_record(data, pos)?;
        packet.answers.push(rec);
        pos = next;
    }
    for _ in 0..ns {
        let (_, next) = decode_record(data, pos)?;
        pos = next;
    }
    for _ in 0..ar {
        let (rec, next) = decode_record(data, pos)?;
        packet.additionals.push(rec);
        pos = next;
    }
    Ok(packet)
}

// ---------- Transfer framing ----------
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileMeta {
    pub name: String,
    pub size: u64,
    pub sha256: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferHeader {
    pub sender: DeviceIdentity,
    pub pin_hash: [u8; 32],
    pub files: Vec<FileMeta>,
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u16).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}
fn get_str(data: &[u8], pos: &mut usize) -> Result<String> {
    let len = be16(data, *pos)? as usize;
    *pos += 2;
    let end = pos
        .checked_add(len)
        .ok_or(NearbyError::Invalid("string overflow"))?;
    let s = data
        .get(*pos..end)
        .ok_or(NearbyError::Invalid("string truncated"))?;
    *pos = end;
    String::from_utf8(s.to_vec()).map_err(|_| NearbyError::Invalid("string not utf-8"))
}

pub fn encode_header(header: &TransferHeader) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&header.sender.id);
    put_str(&mut out, &header.sender.name);
    put_str(&mut out, &header.sender.platform);
    out.extend_from_slice(&header.pin_hash);
    out.extend_from_slice(&(header.files.len() as u32).to_be_bytes());
    for f in &header.files {
        put_str(&mut out, &f.name);
        out.extend_from_slice(&f.size.to_be_bytes());
        out.extend_from_slice(&f.sha256);
    }
    out
}

pub fn decode_header(data: &[u8]) -> Result<TransferHeader> {
    if data.len() < 6 || &data[..6] != MAGIC {
        return Err(NearbyError::Invalid("bad transfer magic"));
    }
    let mut pos = 6;
    let id_bytes = data
        .get(pos..pos + 16)
        .ok_or(NearbyError::Invalid("header truncated"))?;
    let mut id = [0u8; 16];
    id.copy_from_slice(id_bytes);
    pos += 16;
    let name = get_str(data, &mut pos)?;
    let platform = get_str(data, &mut pos)?;
    let pin_bytes = data
        .get(pos..pos + 32)
        .ok_or(NearbyError::Invalid("header truncated"))?;
    let mut pin = [0u8; 32];
    pin.copy_from_slice(pin_bytes);
    pos += 32;
    let count = be32(data, pos)? as usize;
    pos += 4;
    if count > 100_000 {
        return Err(NearbyError::Invalid("too many files"));
    }
    let mut files = Vec::with_capacity(count);
    for _ in 0..count {
        let name = get_str(data, &mut pos)?;
        let size_bytes = data
            .get(pos..pos + 8)
            .ok_or(NearbyError::Invalid("header truncated"))?;
        let size = u64::from_be_bytes(size_bytes.try_into().unwrap());
        pos += 8;
        let hash_bytes = data
            .get(pos..pos + 32)
            .ok_or(NearbyError::Invalid("header truncated"))?;
        let mut sha256 = [0u8; 32];
        sha256.copy_from_slice(hash_bytes);
        pos += 32;
        files.push(FileMeta { name, size, sha256 });
    }
    Ok(TransferHeader {
        sender: DeviceIdentity { id, name, platform },
        pin_hash: pin,
        files,
    })
}

const FRAME_HEADER: u8 = 1;
const FRAME_CHUNK: u8 = 2;
const FRAME_DONE: u8 = 3;
const FRAME_ACCEPT: u8 = 4;
const FRAME_REJECT: u8 = 5;
const FRAME_ACK: u8 = 6;

fn write_frame(stream: &mut TcpStream, kind: u8, payload: &[u8]) -> Result<()> {
    stream.write_all(&[kind])?;
    stream.write_all(&(payload.len() as u32).to_be_bytes())?;
    stream.write_all(payload)?;
    Ok(())
}

fn read_frame(stream: &mut TcpStream) -> Result<(u8, Vec<u8>)> {
    let mut head = [0u8; 5];
    stream.read_exact(&mut head)?;
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > 64 * 1024 * 1024 {
        return Err(NearbyError::Invalid("frame too large"));
    }
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload)?;
    Ok((head[0], payload))
}

pub fn encode_chunk(file_index: u32, offset: u64, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + data.len());
    out.extend_from_slice(&file_index.to_be_bytes());
    out.extend_from_slice(&offset.to_be_bytes());
    out.extend_from_slice(data);
    out
}

pub fn decode_chunk(payload: &[u8]) -> Result<(u32, u64, &[u8])> {
    if payload.len() < 12 {
        return Err(NearbyError::Invalid("chunk too short"));
    }
    let idx = be32(payload, 0)?;
    let offset = u64::from_be_bytes(payload[4..12].try_into().unwrap());
    Ok((idx, offset, &payload[12..]))
}

fn hash_file(path: &Path) -> Result<([u8; 32], u64)> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        size += n as u64;
    }
    Ok((hasher.finalize(), size))
}

/// Send files to a receiver. Blocks until accepted/rejected and verified.
pub fn send_files(
    addr: SocketAddr,
    identity: &DeviceIdentity,
    pin: &str,
    paths: &[PathBuf],
) -> Result<()> {
    let mut files = Vec::new();
    for path in paths {
        let (sha256, size) = hash_file(path)?;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or(NearbyError::Invalid("path has no file name"))?;
        files.push(FileMeta { name, size, sha256 });
    }
    let header = TransferHeader {
        sender: identity.clone(),
        pin_hash: pin_hash(pin),
        files,
    };
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(10))?;
    stream.set_read_timeout(Some(Duration::from_secs(120)))?;
    write_frame(&mut stream, FRAME_HEADER, &encode_header(&header))?;
    let (kind, _) = read_frame(&mut stream)?;
    if kind == FRAME_REJECT {
        return Err(NearbyError::Rejected);
    }
    if kind != FRAME_ACCEPT {
        return Err(NearbyError::Invalid("expected accept"));
    }
    for (idx, path) in paths.iter().enumerate() {
        let mut file = fs::File::open(path)?;
        let mut offset = 0u64;
        let mut buf = vec![0u8; CHUNK_SIZE];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            write_frame(
                &mut stream,
                FRAME_CHUNK,
                &encode_chunk(idx as u32, offset, &buf[..n]),
            )?;
            offset += n as u64;
        }
    }
    write_frame(&mut stream, FRAME_DONE, &[])?;
    let (kind, _) = read_frame(&mut stream)?;
    if kind != FRAME_ACK {
        return Err(NearbyError::Invalid("expected ack"));
    }
    Ok(())
}

fn safe_file_name(name: &str) -> Result<String> {
    let base = name.replace('\\', "/");
    let base = base.rsplit('/').next().unwrap_or("");
    if base.is_empty() || base == "." || base == ".." {
        return Err(NearbyError::Invalid("unsafe file name"));
    }
    Ok(base.to_string())
}

/// Accept one incoming transfer on `listener`, verify PIN and SHA-256 per
/// file, write into `dest`. Returns written paths.
pub fn receive_once(
    listener: &TcpListener,
    dest: &Path,
    expected_pin: &str,
) -> Result<Vec<PathBuf>> {
    let (mut stream, _peer) = listener.accept()?;
    stream.set_read_timeout(Some(Duration::from_secs(120)))?;
    let (kind, payload) = read_frame(&mut stream)?;
    if kind != FRAME_HEADER {
        return Err(NearbyError::Invalid("expected header"));
    }
    let header = decode_header(&payload)?;
    if header.pin_hash != pin_hash(expected_pin) {
        let _ = write_frame(&mut stream, FRAME_REJECT, &[]);
        return Err(NearbyError::Rejected);
    }
    fs::create_dir_all(dest)?;
    // Prepare output files (sanitized names, unique-ified).
    let mut outputs: Vec<(PathBuf, fs::File, Sha256, u64)> = Vec::new();
    for meta in &header.files {
        let name = safe_file_name(&meta.name)?;
        let mut path = dest.join(&name);
        let mut n = 1;
        while path.exists() {
            path = dest.join(format!("{name} ({n})"));
            n += 1;
        }
        let file = fs::File::create(&path)?;
        outputs.push((path, file, Sha256::new(), 0));
    }
    write_frame(&mut stream, FRAME_ACCEPT, &[])?;
    loop {
        let (kind, payload) = read_frame(&mut stream)?;
        match kind {
            FRAME_CHUNK => {
                let (idx, _offset, data) = decode_chunk(&payload)?;
                let slot = outputs
                    .get_mut(idx as usize)
                    .ok_or(NearbyError::Invalid("chunk for unknown file"))?;
                slot.1.write_all(data)?;
                slot.2.update(data);
                slot.3 += data.len() as u64;
            }
            FRAME_DONE => break,
            _ => return Err(NearbyError::Invalid("unexpected frame")),
        }
    }
    let mut written = Vec::new();
    for (i, (path, file, hasher, received)) in outputs.into_iter().enumerate() {
        drop(file);
        let meta = &header.files[i];
        if received != meta.size || hasher.finalize() != meta.sha256 {
            let _ = fs::remove_file(&path);
            return Err(NearbyError::HashMismatch(meta.name.clone()));
        }
        written.push(path);
    }
    write_frame(&mut stream, FRAME_ACK, &[])?;
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("unify-nearby-test-{}-{}", std::process::id(), tag));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn identity_and_pin() {
        let a = DeviceIdentity::generate("Roshan-PC");
        let b = DeviceIdentity::generate("Roshan-PC");
        assert_ne!(a.id, b.id);
        assert_eq!(a.id_hex().len(), 32);
        let pin = generate_pin();
        assert_eq!(pin.len(), 6);
        assert!(pin.chars().all(|c| c.is_ascii_digit()));
        assert_eq!(derive_pin(b"secret", 7), derive_pin(b"secret", 7));
        assert_ne!(derive_pin(b"secret", 7), derive_pin(b"secret", 8));
        assert!(verify_pin("123456", "123456"));
        assert!(!verify_pin("123456", "123457"));
        assert!(!verify_pin("123456", "12345"));
    }

    #[test]
    fn mdns_query_and_announcement_roundtrip() {
        let query = decode_packet(&encode_discovery_query()).unwrap();
        assert_eq!(query.questions.len(), 1);
        assert_eq!(query.questions[0].name, SERVICE_TYPE);
        assert_eq!(query.questions[0].qtype, TYPE_PTR);

        let identity = DeviceIdentity::generate("Roshan-PC");
        let packet = encode_announcement(
            &identity,
            "roshan-pc",
            53317,
            Some(Ipv4Addr::new(192, 168, 1, 42)),
        );
        let decoded = decode_packet(&packet).unwrap();
        assert_eq!(decoded.answers.len(), 4);
        match &decoded.answers[0].data {
            RecordData::Ptr(target) => assert!(target.contains("Roshan-PC")),
            other => panic!("expected PTR, got {other:?}"),
        }
        match &decoded.answers[1].data {
            RecordData::Srv { port, target, .. } => {
                assert_eq!(*port, 53317);
                assert_eq!(target, "roshan-pc.local");
            }
            other => panic!("expected SRV, got {other:?}"),
        }
        match &decoded.answers[2].data {
            RecordData::Txt(map) => {
                assert_eq!(map.get("id"), Some(&identity.id_hex()));
                assert_eq!(map.get("name").map(String::as_str), Some("Roshan-PC"));
            }
            other => panic!("expected TXT, got {other:?}"),
        }
        match &decoded.answers[3].data {
            RecordData::A(ip) => assert_eq!(*ip, Ipv4Addr::new(192, 168, 1, 42)),
            other => panic!("expected A, got {other:?}"),
        }
        assert!(decode_packet(&[0u8; 5]).is_err());
        assert!(decode_packet(&packet[..packet.len() - 3]).is_err());
    }

    #[test]
    fn header_and_chunk_framing_roundtrip() {
        let header = TransferHeader {
            sender: DeviceIdentity::generate("Laptop"),
            pin_hash: pin_hash("042069"),
            files: vec![FileMeta {
                name: "a.txt".into(),
                size: 3,
                sha256: [9u8; 32],
            }],
        };
        assert_eq!(decode_header(&encode_header(&header)).unwrap(), header);
        let chunk = encode_chunk(2, 4096, b"payload");
        let (idx, offset, data) = decode_chunk(&chunk).unwrap();
        assert_eq!((idx, offset, data), (2, 4096, b"payload".as_slice()));
        assert!(decode_header(b"NOPE").is_err());
    }

    #[test]
    fn tcp_transfer_end_to_end() {
        let src = tempdir("src");
        let dst = tempdir("dst");
        let f1 = src.join("hello.txt");
        let f2 = src.join("big.bin");
        fs::write(&f1, b"hello nearby world").unwrap();
        fs::write(&f2, vec![42u8; 200_000]).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let dst_clone = dst.clone();
        let receiver = std::thread::spawn(move || receive_once(&listener, &dst_clone, "123456"));
        let identity = DeviceIdentity::generate("Sender");
        send_files(addr, &identity, "123456", &[f1, f2]).unwrap();
        let written = receiver.join().unwrap().unwrap();
        assert_eq!(written.len(), 2);
        assert_eq!(
            fs::read(dst.join("hello.txt")).unwrap(),
            b"hello nearby world"
        );
        assert_eq!(fs::read(dst.join("big.bin")).unwrap(), vec![42u8; 200_000]);
        let _ = fs::remove_dir_all(&src);
        let _ = fs::remove_dir_all(&dst);
    }

    #[test]
    fn tcp_transfer_wrong_pin_rejected() {
        let src = tempdir("src2");
        let dst = tempdir("dst2");
        let f1 = src.join("secret.txt");
        fs::write(&f1, b"secret").unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let dst_clone = dst.clone();
        let receiver = std::thread::spawn(move || receive_once(&listener, &dst_clone, "999999"));
        let identity = DeviceIdentity::generate("Sender");
        let result = send_files(addr, &identity, "123456", &[f1]);
        assert!(matches!(result, Err(NearbyError::Rejected)));
        assert!(matches!(
            receiver.join().unwrap(),
            Err(NearbyError::Rejected)
        ));
        assert!(!dst.join("secret.txt").exists());
        let _ = fs::remove_dir_all(&src);
        let _ = fs::remove_dir_all(&dst);
    }
}
