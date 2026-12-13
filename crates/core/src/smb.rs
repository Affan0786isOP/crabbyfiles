//! SMB2 client basics (MS-SMB2) with NTLMSSP / NTLMv2 authentication
//! (MS-NLMP), std-only.
//!
//! Implemented:
//! - NetBIOS session-service framing (4-byte length prefix) over TCP/445.
//! - SMB2 packet header encode/decode (64 bytes), command/flag constants.
//! - NEGOTIATE for dialects 2.0.2, 2.1, 3.0, 3.0.2 and 3.1.1, including
//!   3.1.1 negotiate contexts (preauth integrity, encryption, signing
//!   capabilities) and signing-mode flags.
//! - SESSION_SETUP with SPNEGO-wrapped NTLMSSP: negotiate, challenge
//!   parse (target info AV pairs), and authenticate with an NTLMv2
//!   response (own MD4 + MD5 + HMAC-MD5; RC4 for the encrypted random
//!   session key when key exchange is negotiated).
//! - TREE_CONNECT, CREATE, READ, WRITE, CLOSE and QUERY_DIRECTORY
//!   request/response codecs, plus a small synchronous [`SmbClient`]
//!   that ties them together (`list`, `read_file`, `write_file`).
//!
//! Honest limits (not implemented):
//! - **Signing and encryption**: we advertise signing *disabled* and
//!   never sign or encrypt. Servers that require signing (many hardened
//!   Windows / Samba configs) will reject session setup or tree connect.
//!   SMB 3.1.1 preauth hashing and AES-CMAC / AES-GCM are future work;
//!   the negotiate contexts are sent so the dialect can be selected,
//!   but no integrity hash is maintained.
//! - No Kerberos/SPNEGO mech other than NTLM, no anonymous/guest
//!   fallback logic beyond empty-password NTLM, no DFS referrals, no
//!   compounding, no credits management beyond echoing requests, no
//!   oplocks/leases, no change notify, no IOCTL, no SMB1 fallback.
//! - READ/WRITE are single-request (bounded by the server's max sizes);
//!   large files are looped by the convenience helpers only.
//! - QUERY_DIRECTORY decodes FileDirectoryInformation,
//!   FileFullDirectoryInformation, FileBothDirectoryInformation,
//!   FileNamesInformation and FileIdBothDirectoryInformation; other
//!   info classes return [`SmbError::Unsupported`].

use std::fmt;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::{SystemTime, UNIX_EPOCH};

// ---------------------------------------------------------------- errors

#[derive(Debug)]
pub enum SmbError {
    Io(io::Error),
    /// Server returned a non-success NTSTATUS (and not the expected
    /// STATUS_MORE_PROCESSING_REQUIRED during session setup).
    Status(u32),
    Malformed(&'static str),
    Unsupported(&'static str),
}

impl fmt::Display for SmbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SmbError::Io(e) => write!(f, "smb io: {e}"),
            SmbError::Status(s) => write!(f, "smb status 0x{s:08x} ({})", status_name(*s)),
            SmbError::Malformed(m) => write!(f, "smb malformed packet: {m}"),
            SmbError::Unsupported(m) => write!(f, "smb unsupported: {m}"),
        }
    }
}
impl std::error::Error for SmbError {}
impl From<io::Error> for SmbError {
    fn from(e: io::Error) -> Self {
        SmbError::Io(e)
    }
}
pub type SmbResult<T> = Result<T, SmbError>;

pub const STATUS_SUCCESS: u32 = 0x0000_0000;
pub const STATUS_MORE_PROCESSING_REQUIRED: u32 = 0xC000_0016;
pub const STATUS_NO_MORE_FILES: u32 = 0x8000_0006;
pub const STATUS_LOGON_FAILURE: u32 = 0xC000_006D;
pub const STATUS_ACCESS_DENIED: u32 = 0xC000_0022;
pub const STATUS_OBJECT_NAME_NOT_FOUND: u32 = 0xC000_0034;
pub const STATUS_BAD_NETWORK_NAME: u32 = 0xC000_00CC;

pub fn status_name(status: u32) -> &'static str {
    match status {
        STATUS_SUCCESS => "STATUS_SUCCESS",
        STATUS_MORE_PROCESSING_REQUIRED => "STATUS_MORE_PROCESSING_REQUIRED",
        STATUS_NO_MORE_FILES => "STATUS_NO_MORE_FILES",
        STATUS_LOGON_FAILURE => "STATUS_LOGON_FAILURE",
        STATUS_ACCESS_DENIED => "STATUS_ACCESS_DENIED",
        STATUS_OBJECT_NAME_NOT_FOUND => "STATUS_OBJECT_NAME_NOT_FOUND",
        STATUS_BAD_NETWORK_NAME => "STATUS_BAD_NETWORK_NAME",
        0xC000_000D => "STATUS_INVALID_PARAMETER",
        0xC000_0023 => "STATUS_BUFFER_TOO_SMALL",
        0xC000_0035 => "STATUS_OBJECT_NAME_COLLISION",
        0xC000_00BB => "STATUS_NOT_SUPPORTED",
        0xC000_0205 => "STATUS_INSUFF_SERVER_RESOURCES",
        _ => "unknown",
    }
}

// ---------------------------------------------------------------- helpers

fn rd_u16(b: &[u8], off: usize) -> SmbResult<u16> {
    b.get(off..off + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or(SmbError::Malformed("truncated u16"))
}
fn rd_u32(b: &[u8], off: usize) -> SmbResult<u32> {
    b.get(off..off + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or(SmbError::Malformed("truncated u32"))
}
fn rd_u64(b: &[u8], off: usize) -> SmbResult<u64> {
    b.get(off..off + 8)
        .map(|s| u64::from_le_bytes(s.try_into().unwrap()))
        .ok_or(SmbError::Malformed("truncated u64"))
}
fn slice(b: &[u8], off: usize, len: usize) -> SmbResult<&[u8]> {
    b.get(off..off + len)
        .ok_or(SmbError::Malformed("buffer out of range"))
}
fn put_u16(b: &mut [u8], off: usize, v: u16) {
    b[off..off + 2].copy_from_slice(&v.to_le_bytes());
}
fn put_u32(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}
fn put_u64(b: &mut [u8], off: usize, v: u64) {
    b[off..off + 8].copy_from_slice(&v.to_le_bytes());
}

pub fn utf16le(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
}
pub fn from_utf16le(b: &[u8]) -> String {
    let units: Vec<u16> = b
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

/// Windows FILETIME (100ns ticks since 1601-01-01) for "now".
pub fn filetime_now() -> u64 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    (secs + 11_644_473_600) * 10_000_000
}
/// FILETIME -> Unix seconds.
pub fn filetime_to_unix(ft: u64) -> i64 {
    (ft / 10_000_000) as i64 - 11_644_473_600
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut buf = [0u8; N];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        if f.read_exact(&mut buf).is_ok() {
            return buf;
        }
    }
    // Fallback: xorshift seeded from time + pid (not cryptographic).
    let mut state = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15)
        ^ ((std::process::id() as u64) << 32)
        | 1;
    for byte in buf.iter_mut() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *byte = (state >> 32) as u8;
    }
    buf
}

// ---------------------------------------------------------------- framing

/// NetBIOS session-service framing: 1 type byte (0 = session message)
/// + 24-bit big-endian length.
pub fn frame_message(payload: &[u8]) -> Vec<u8> {
    let len = payload.len();
    let mut out = Vec::with_capacity(4 + len);
    out.push(0);
    out.push((len >> 16) as u8);
    out.push((len >> 8) as u8);
    out.push(len as u8);
    out.extend_from_slice(payload);
    out
}

pub fn read_framed(stream: &mut TcpStream) -> SmbResult<Vec<u8>> {
    let mut hdr = [0u8; 4];
    stream.read_exact(&mut hdr)?;
    if hdr[0] != 0 {
        return Err(SmbError::Malformed("netbios frame type != 0"));
    }
    let len = ((hdr[1] as usize) << 16) | ((hdr[2] as usize) << 8) | hdr[3] as usize;
    if len > 64 * 1024 * 1024 {
        return Err(SmbError::Malformed("frame too large"));
    }
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf)?;
    Ok(buf)
}

// ---------------------------------------------------------------- header

pub mod cmd {
    pub const NEGOTIATE: u16 = 0;
    pub const SESSION_SETUP: u16 = 1;
    pub const LOGOFF: u16 = 2;
    pub const TREE_CONNECT: u16 = 3;
    pub const TREE_DISCONNECT: u16 = 4;
    pub const CREATE: u16 = 5;
    pub const CLOSE: u16 = 6;
    pub const FLUSH: u16 = 7;
    pub const READ: u16 = 8;
    pub const WRITE: u16 = 9;
    pub const LOCK: u16 = 10;
    pub const IOCTL: u16 = 11;
    pub const CANCEL: u16 = 12;
    pub const ECHO: u16 = 13;
    pub const QUERY_DIRECTORY: u16 = 14;
    pub const CHANGE_NOTIFY: u16 = 15;
    pub const QUERY_INFO: u16 = 16;
    pub const SET_INFO: u16 = 17;
}

pub mod header_flags {
    pub const SERVER_TO_REDIR: u32 = 0x0000_0001;
    pub const ASYNC_COMMAND: u32 = 0x0000_0002;
    pub const RELATED_OPERATIONS: u32 = 0x0000_0004;
    pub const SIGNED: u32 = 0x0000_0008;
    pub const DFS_OPERATIONS: u32 = 0x1000_0000;
    pub const REPLAY_OPERATION: u32 = 0x2000_0000;
}

pub const HEADER_LEN: usize = 64;
pub const PROTOCOL_ID: [u8; 4] = [0xFE, b'S', b'M', b'B'];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub credit_charge: u16,
    pub status: u32,
    pub command: u16,
    pub credit_request_response: u16,
    pub flags: u32,
    pub next_command: u32,
    pub message_id: u64,
    pub process_id: u32,
    pub tree_id: u32,
    pub session_id: u64,
    pub signature: [u8; 16],
}

impl Header {
    pub fn new(command: u16, message_id: u64) -> Self {
        Header {
            credit_charge: 0,
            status: 0,
            command,
            credit_request_response: 1,
            flags: 0,
            next_command: 0,
            message_id,
            process_id: std::process::id(),
            tree_id: 0,
            session_id: 0,
            signature: [0; 16],
        }
    }
    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let mut b = [0u8; HEADER_LEN];
        b[0..4].copy_from_slice(&PROTOCOL_ID);
        put_u16(&mut b, 4, HEADER_LEN as u16);
        put_u16(&mut b, 6, self.credit_charge);
        put_u32(&mut b, 8, self.status);
        put_u16(&mut b, 12, self.command);
        put_u16(&mut b, 14, self.credit_request_response);
        put_u32(&mut b, 16, self.flags);
        put_u32(&mut b, 20, self.next_command);
        put_u64(&mut b, 24, self.message_id);
        put_u32(&mut b, 32, self.process_id);
        put_u32(&mut b, 36, self.tree_id);
        put_u64(&mut b, 40, self.session_id);
        b[48..64].copy_from_slice(&self.signature);
        b
    }
    pub fn decode(b: &[u8]) -> SmbResult<Header> {
        if b.len() < HEADER_LEN {
            return Err(SmbError::Malformed("short header"));
        }
        if b[0..4] != PROTOCOL_ID {
            return Err(SmbError::Malformed("bad protocol id"));
        }
        if rd_u16(b, 4)? != HEADER_LEN as u16 {
            return Err(SmbError::Malformed("bad header structure size"));
        }
        let mut signature = [0u8; 16];
        signature.copy_from_slice(&b[48..64]);
        Ok(Header {
            credit_charge: rd_u16(b, 6)?,
            status: rd_u32(b, 8)?,
            command: rd_u16(b, 12)?,
            credit_request_response: rd_u16(b, 14)?,
            flags: rd_u32(b, 16)?,
            next_command: rd_u32(b, 20)?,
            message_id: rd_u64(b, 24)?,
            process_id: rd_u32(b, 32)?,
            tree_id: rd_u32(b, 36)?,
            session_id: rd_u64(b, 40)?,
            signature,
        })
    }
    pub fn is_response(&self) -> bool {
        self.flags & header_flags::SERVER_TO_REDIR != 0
    }
}

/// A full SMB2 packet: header + body.
#[derive(Debug, Clone)]
pub struct Packet {
    pub header: Header,
    pub body: Vec<u8>,
}
impl Packet {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = self.header.encode().to_vec();
        out.extend_from_slice(&self.body);
        out
    }
    pub fn decode(b: &[u8]) -> SmbResult<Packet> {
        Ok(Packet {
            header: Header::decode(b)?,
            body: b[HEADER_LEN..].to_vec(),
        })
    }
}

// ---------------------------------------------------------------- negotiate

pub mod dialect {
    pub const SMB_2_0_2: u16 = 0x0202;
    pub const SMB_2_1: u16 = 0x0210;
    pub const SMB_3_0: u16 = 0x0300;
    pub const SMB_3_0_2: u16 = 0x0302;
    pub const SMB_3_1_1: u16 = 0x0311;
    pub fn name(d: u16) -> &'static str {
        match d {
            SMB_2_0_2 => "2.0.2",
            SMB_2_1 => "2.1",
            SMB_3_0 => "3.0",
            SMB_3_0_2 => "3.0.2",
            SMB_3_1_1 => "3.1.1",
            _ => "unknown",
        }
    }
}

pub mod security_mode {
    pub const SIGNING_ENABLED: u16 = 0x0001;
    pub const SIGNING_REQUIRED: u16 = 0x0002;
}

pub mod capabilities {
    pub const DFS: u32 = 0x0000_0001;
    pub const LEASING: u32 = 0x0000_0002;
    pub const LARGE_MTU: u32 = 0x0000_0004;
    pub const MULTI_CHANNEL: u32 = 0x0000_0008;
    pub const PERSISTENT_HANDLES: u32 = 0x0000_0010;
    pub const DIRECTORY_LEASING: u32 = 0x0000_0020;
    pub const ENCRYPTION: u32 = 0x0000_0040;
    pub const NOTIFICATIONS: u32 = 0x0000_0080;
}

pub mod negotiate_context {
    pub const PREAUTH_INTEGRITY: u16 = 0x0001;
    pub const ENCRYPTION: u16 = 0x0002;
    pub const COMPRESSION: u16 = 0x0003;
    pub const NETNAME: u16 = 0x0005;
    pub const TRANSPORT: u16 = 0x0006;
    pub const RDMA_TRANSFORM: u16 = 0x0007;
    pub const SIGNING: u16 = 0x0008;
    pub const HASH_SHA512: u16 = 0x0001;
    pub const CIPHER_AES128_CCM: u16 = 0x0001;
    pub const CIPHER_AES128_GCM: u16 = 0x0002;
    pub const SIGNING_AES_CMAC: u16 = 0x0000;
    pub const SIGNING_HMAC_SHA256: u16 = 0x0001;
}

#[derive(Debug, Clone)]
pub struct NegotiateRequest {
    pub dialects: Vec<u16>,
    pub security_mode: u16,
    pub capabilities: u32,
    pub client_guid: [u8; 16],
    /// Preauth-integrity salt (32 bytes recommended); only sent when
    /// dialect 3.1.1 is offered.
    pub salt: Vec<u8>,
}

impl Default for NegotiateRequest {
    fn default() -> Self {
        NegotiateRequest {
            dialects: vec![
                dialect::SMB_2_0_2,
                dialect::SMB_2_1,
                dialect::SMB_3_0,
                dialect::SMB_3_0_2,
                dialect::SMB_3_1_1,
            ],
            // Honest: we do not sign, so we do not claim signing enabled.
            security_mode: 0,
            capabilities: capabilities::LARGE_MTU,
            client_guid: random_bytes(),
            salt: random_bytes::<32>().to_vec(),
        }
    }
}

fn encode_context(out: &mut Vec<u8>, ctx_type: u16, data: &[u8]) {
    out.extend_from_slice(&ctx_type.to_le_bytes());
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(data);
    while out.len() % 8 != 0 {
        out.push(0);
    }
}

impl NegotiateRequest {
    pub fn encode(&self) -> Vec<u8> {
        let offer_311 = self.dialects.contains(&dialect::SMB_3_1_1);
        let mut body = vec![0u8; 36];
        put_u16(&mut body, 0, 36);
        put_u16(&mut body, 2, self.dialects.len() as u16);
        put_u16(&mut body, 4, self.security_mode);
        put_u32(&mut body, 8, self.capabilities);
        body[12..28].copy_from_slice(&self.client_guid);
        for d in &self.dialects {
            body.extend_from_slice(&d.to_le_bytes());
        }
        if offer_311 {
            while (HEADER_LEN + body.len()) % 8 != 0 {
                body.push(0);
            }
            let ctx_offset = (HEADER_LEN + body.len()) as u32;
            let mut contexts = Vec::new();
            // Preauth integrity: SHA-512 + salt.
            let mut preauth = Vec::new();
            preauth.extend_from_slice(&1u16.to_le_bytes());
            preauth.extend_from_slice(&(self.salt.len() as u16).to_le_bytes());
            preauth.extend_from_slice(&negotiate_context::HASH_SHA512.to_le_bytes());
            preauth.extend_from_slice(&self.salt);
            encode_context(
                &mut contexts,
                negotiate_context::PREAUTH_INTEGRITY,
                &preauth,
            );
            // Encryption capabilities: AES-128-GCM + CCM (advertised for
            // dialect selection; encryption itself is not implemented).
            let mut enc = Vec::new();
            enc.extend_from_slice(&2u16.to_le_bytes());
            enc.extend_from_slice(&negotiate_context::CIPHER_AES128_GCM.to_le_bytes());
            enc.extend_from_slice(&negotiate_context::CIPHER_AES128_CCM.to_le_bytes());
            encode_context(&mut contexts, negotiate_context::ENCRYPTION, &enc);
            // Signing capabilities: HMAC-SHA256 + AES-CMAC.
            let mut sign = Vec::new();
            sign.extend_from_slice(&2u16.to_le_bytes());
            sign.extend_from_slice(&negotiate_context::SIGNING_HMAC_SHA256.to_le_bytes());
            sign.extend_from_slice(&negotiate_context::SIGNING_AES_CMAC.to_le_bytes());
            encode_context(&mut contexts, negotiate_context::SIGNING, &sign);
            put_u32(&mut body, 28, ctx_offset);
            put_u16(&mut body, 32, 3);
            body.extend_from_slice(&contexts);
        }
        body
    }

    pub fn decode(body: &[u8]) -> SmbResult<NegotiateRequest> {
        if rd_u16(body, 0)? != 36 {
            return Err(SmbError::Malformed("negotiate request structure size"));
        }
        let count = rd_u16(body, 2)? as usize;
        let mut dialects = Vec::new();
        for i in 0..count {
            dialects.push(rd_u16(body, 36 + i * 2)?);
        }
        let mut guid = [0u8; 16];
        guid.copy_from_slice(slice(body, 12, 16)?);
        Ok(NegotiateRequest {
            dialects,
            security_mode: rd_u16(body, 4)?,
            capabilities: rd_u32(body, 8)?,
            client_guid: guid,
            salt: Vec::new(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct NegotiateResponse {
    pub security_mode: u16,
    pub dialect: u16,
    pub server_guid: [u8; 16],
    pub capabilities: u32,
    pub max_transact_size: u32,
    pub max_read_size: u32,
    pub max_write_size: u32,
    pub system_time: u64,
    pub server_start_time: u64,
    /// SPNEGO security buffer (usually a NegTokenInit listing mechs).
    pub security_buffer: Vec<u8>,
    pub contexts: Vec<(u16, Vec<u8>)>,
}
impl NegotiateResponse {
    pub fn signing_required(&self) -> bool {
        self.security_mode & security_mode::SIGNING_REQUIRED != 0
    }
    pub fn decode(body: &[u8]) -> SmbResult<NegotiateResponse> {
        if rd_u16(body, 0)? != 65 {
            return Err(SmbError::Malformed("negotiate response structure size"));
        }
        let mut guid = [0u8; 16];
        guid.copy_from_slice(slice(body, 8, 16)?);
        let sec_off = rd_u16(body, 56)? as usize;
        let sec_len = rd_u16(body, 58)? as usize;
        let security_buffer = if sec_len > 0 && sec_off >= HEADER_LEN {
            slice(body, sec_off - HEADER_LEN, sec_len)?.to_vec()
        } else {
            Vec::new()
        };
        let ctx_count = rd_u16(body, 6)? as usize;
        let ctx_off = rd_u32(body, 60)? as usize;
        let mut contexts = Vec::new();
        if ctx_count > 0 && ctx_off >= HEADER_LEN {
            let mut pos = ctx_off - HEADER_LEN;
            for _ in 0..ctx_count {
                let ty = rd_u16(body, pos)?;
                let len = rd_u16(body, pos + 2)? as usize;
                let data = slice(body, pos + 8, len)?.to_vec();
                contexts.push((ty, data));
                pos += 8 + len;
                while pos % 8 != 0 {
                    pos += 1;
                }
            }
        }
        Ok(NegotiateResponse {
            security_mode: rd_u16(body, 2)?,
            dialect: rd_u16(body, 4)?,
            server_guid: guid,
            capabilities: rd_u32(body, 24)?,
            max_transact_size: rd_u32(body, 28)?,
            max_read_size: rd_u32(body, 32)?,
            max_write_size: rd_u32(body, 36)?,
            system_time: rd_u64(body, 40)?,
            server_start_time: rd_u64(body, 48)?,
            security_buffer,
            contexts,
        })
    }
    /// Encode (used by mock servers in tests).
    pub fn encode(&self) -> Vec<u8> {
        let mut body = vec![0u8; 64];
        put_u16(&mut body, 0, 65);
        put_u16(&mut body, 2, self.security_mode);
        put_u16(&mut body, 4, self.dialect);
        put_u16(&mut body, 6, self.contexts.len() as u16);
        body[8..24].copy_from_slice(&self.server_guid);
        put_u32(&mut body, 24, self.capabilities);
        put_u32(&mut body, 28, self.max_transact_size);
        put_u32(&mut body, 32, self.max_read_size);
        put_u32(&mut body, 36, self.max_write_size);
        put_u64(&mut body, 40, self.system_time);
        put_u64(&mut body, 48, self.server_start_time);
        put_u16(&mut body, 56, (HEADER_LEN + 64) as u16);
        put_u16(&mut body, 58, self.security_buffer.len() as u16);
        body.extend_from_slice(&self.security_buffer);
        if !self.contexts.is_empty() {
            while (HEADER_LEN + body.len()) % 8 != 0 {
                body.push(0);
            }
            let ctx_at = (HEADER_LEN + body.len()) as u32;
            put_u32(&mut body, 60, ctx_at);
            for (ty, data) in &self.contexts {
                encode_context(&mut body, *ty, data);
            }
        }
        body
    }
}

// ---------------------------------------------------------------- session / tree

pub fn encode_session_setup_request(security_buffer: &[u8], security_mode_byte: u8) -> Vec<u8> {
    let mut body = vec![0u8; 24];
    put_u16(&mut body, 0, 25);
    body[2] = 0; // flags
    body[3] = security_mode_byte;
    put_u32(&mut body, 4, 0); // capabilities (DFS etc.)
    put_u16(&mut body, 12, (HEADER_LEN + 24) as u16);
    put_u16(&mut body, 14, security_buffer.len() as u16);
    body.extend_from_slice(security_buffer);
    body
}

#[derive(Debug, Clone)]
pub struct SessionSetupResponse {
    pub session_flags: u16,
    pub security_buffer: Vec<u8>,
}
pub mod session_flags {
    pub const IS_GUEST: u16 = 0x0001;
    pub const IS_NULL: u16 = 0x0002;
    pub const ENCRYPT_DATA: u16 = 0x0004;
}
impl SessionSetupResponse {
    pub fn decode(body: &[u8]) -> SmbResult<SessionSetupResponse> {
        if rd_u16(body, 0)? != 9 {
            return Err(SmbError::Malformed("session setup response structure size"));
        }
        let off = rd_u16(body, 4)? as usize;
        let len = rd_u16(body, 6)? as usize;
        let buf = if len > 0 && off >= HEADER_LEN {
            slice(body, off - HEADER_LEN, len)?.to_vec()
        } else {
            Vec::new()
        };
        Ok(SessionSetupResponse {
            session_flags: rd_u16(body, 2)?,
            security_buffer: buf,
        })
    }
    pub fn encode(&self) -> Vec<u8> {
        let mut body = vec![0u8; 8];
        put_u16(&mut body, 0, 9);
        put_u16(&mut body, 2, self.session_flags);
        put_u16(&mut body, 4, (HEADER_LEN + 8) as u16);
        put_u16(&mut body, 6, self.security_buffer.len() as u16);
        body.extend_from_slice(&self.security_buffer);
        body
    }
}

/// `share_path` like `\\server\share`.
pub fn encode_tree_connect_request(share_path: &str) -> Vec<u8> {
    let path = utf16le(share_path);
    let mut body = vec![0u8; 8];
    put_u16(&mut body, 0, 9);
    put_u16(&mut body, 4, (HEADER_LEN + 8) as u16);
    put_u16(&mut body, 6, path.len() as u16);
    body.extend_from_slice(&path);
    body
}

#[derive(Debug, Clone)]
pub struct TreeConnectResponse {
    pub share_type: u8,
    pub share_flags: u32,
    pub capabilities: u32,
    pub maximal_access: u32,
}
pub mod share_type {
    pub const DISK: u8 = 0x01;
    pub const PIPE: u8 = 0x02;
    pub const PRINT: u8 = 0x03;
}
impl TreeConnectResponse {
    pub fn decode(body: &[u8]) -> SmbResult<TreeConnectResponse> {
        if rd_u16(body, 0)? != 16 {
            return Err(SmbError::Malformed("tree connect response structure size"));
        }
        Ok(TreeConnectResponse {
            share_type: body[2],
            share_flags: rd_u32(body, 4)?,
            capabilities: rd_u32(body, 8)?,
            maximal_access: rd_u32(body, 12)?,
        })
    }
    pub fn encode(&self) -> Vec<u8> {
        let mut body = vec![0u8; 16];
        put_u16(&mut body, 0, 16);
        body[2] = self.share_type;
        put_u32(&mut body, 4, self.share_flags);
        put_u32(&mut body, 8, self.capabilities);
        put_u32(&mut body, 12, self.maximal_access);
        body
    }
}

// ---------------------------------------------------------------- file ops

pub type FileId = [u8; 16];

pub mod access {
    pub const FILE_READ_DATA: u32 = 0x0000_0001;
    pub const FILE_WRITE_DATA: u32 = 0x0000_0002;
    pub const FILE_APPEND_DATA: u32 = 0x0000_0004;
    pub const FILE_READ_EA: u32 = 0x0000_0008;
    pub const FILE_WRITE_EA: u32 = 0x0000_0010;
    pub const FILE_EXECUTE: u32 = 0x0000_0020;
    pub const FILE_DELETE_CHILD: u32 = 0x0000_0040;
    pub const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;
    pub const FILE_WRITE_ATTRIBUTES: u32 = 0x0000_0100;
    pub const DELETE: u32 = 0x0001_0000;
    pub const READ_CONTROL: u32 = 0x0002_0000;
    pub const SYNCHRONIZE: u32 = 0x0010_0000;
    pub const GENERIC_READ: u32 = 0x8000_0000;
    pub const GENERIC_WRITE: u32 = 0x4000_0000;
    pub const GENERIC_ALL: u32 = 0x1000_0000;
}

pub mod disposition {
    pub const SUPERSEDE: u32 = 0;
    pub const OPEN: u32 = 1;
    pub const CREATE: u32 = 2;
    pub const OPEN_IF: u32 = 3;
    pub const OVERWRITE: u32 = 4;
    pub const OVERWRITE_IF: u32 = 5;
}

pub mod create_options {
    pub const DIRECTORY_FILE: u32 = 0x0000_0001;
    pub const NON_DIRECTORY_FILE: u32 = 0x0000_0040;
    pub const DELETE_ON_CLOSE: u32 = 0x0000_1000;
    pub const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
}

pub mod file_attributes {
    pub const READONLY: u32 = 0x0000_0001;
    pub const HIDDEN: u32 = 0x0000_0002;
    pub const SYSTEM: u32 = 0x0000_0004;
    pub const DIRECTORY: u32 = 0x0000_0010;
    pub const ARCHIVE: u32 = 0x0000_0020;
    pub const NORMAL: u32 = 0x0000_0080;
    pub const TEMPORARY: u32 = 0x0000_0100;
    pub const REPARSE_POINT: u32 = 0x0000_0400;
}

#[derive(Debug, Clone)]
pub struct CreateRequest {
    pub desired_access: u32,
    pub file_attributes: u32,
    pub share_access: u32,
    pub create_disposition: u32,
    pub create_options: u32,
    /// Path relative to the share root, backslash-separated; empty = root.
    pub name: String,
}
impl CreateRequest {
    pub fn open_read(name: &str) -> Self {
        CreateRequest {
            desired_access: access::FILE_READ_DATA
                | access::FILE_READ_ATTRIBUTES
                | access::SYNCHRONIZE,
            file_attributes: 0,
            share_access: 0x7, // read+write+delete sharing
            create_disposition: disposition::OPEN,
            create_options: 0,
            name: name.to_string(),
        }
    }
    pub fn open_dir(name: &str) -> Self {
        let mut r = Self::open_read(name);
        r.desired_access =
            access::FILE_READ_DATA | access::FILE_READ_ATTRIBUTES | access::SYNCHRONIZE;
        r.create_options = create_options::DIRECTORY_FILE;
        r
    }
    pub fn create_write(name: &str) -> Self {
        CreateRequest {
            desired_access: access::FILE_WRITE_DATA
                | access::FILE_READ_ATTRIBUTES
                | access::SYNCHRONIZE,
            file_attributes: file_attributes::NORMAL,
            share_access: 0x7,
            create_disposition: disposition::OVERWRITE_IF,
            create_options: create_options::NON_DIRECTORY_FILE,
            name: name.to_string(),
        }
    }
    pub fn encode(&self) -> Vec<u8> {
        let name = utf16le(&self.name);
        let mut body = vec![0u8; 56];
        put_u16(&mut body, 0, 57);
        // impersonation level: Impersonation = 2
        put_u32(&mut body, 4, 2);
        put_u32(&mut body, 24, self.desired_access);
        put_u32(&mut body, 28, self.file_attributes);
        put_u32(&mut body, 32, self.share_access);
        put_u32(&mut body, 36, self.create_disposition);
        put_u32(&mut body, 40, self.create_options);
        put_u16(&mut body, 44, (HEADER_LEN + 56) as u16);
        put_u16(&mut body, 46, name.len() as u16);
        body.extend_from_slice(&name);
        body
    }
}

#[derive(Debug, Clone)]
pub struct CreateResponse {
    pub oplock_level: u8,
    pub create_action: u32,
    pub creation_time: u64,
    pub last_access_time: u64,
    pub last_write_time: u64,
    pub change_time: u64,
    pub allocation_size: u64,
    pub end_of_file: u64,
    pub file_attributes: u32,
    pub file_id: FileId,
}
impl CreateResponse {
    pub fn is_dir(&self) -> bool {
        self.file_attributes & file_attributes::DIRECTORY != 0
    }
    pub fn decode(body: &[u8]) -> SmbResult<CreateResponse> {
        if rd_u16(body, 0)? != 89 {
            return Err(SmbError::Malformed("create response structure size"));
        }
        let mut file_id = [0u8; 16];
        file_id.copy_from_slice(slice(body, 64, 16)?);
        Ok(CreateResponse {
            oplock_level: body[2],
            create_action: rd_u32(body, 4)?,
            creation_time: rd_u64(body, 8)?,
            last_access_time: rd_u64(body, 16)?,
            last_write_time: rd_u64(body, 24)?,
            change_time: rd_u64(body, 32)?,
            allocation_size: rd_u64(body, 40)?,
            end_of_file: rd_u64(body, 48)?,
            file_attributes: rd_u32(body, 56)?,
            file_id,
        })
    }
    pub fn encode(&self) -> Vec<u8> {
        let mut body = vec![0u8; 88];
        put_u16(&mut body, 0, 89);
        body[2] = self.oplock_level;
        put_u32(&mut body, 4, self.create_action);
        put_u64(&mut body, 8, self.creation_time);
        put_u64(&mut body, 16, self.last_access_time);
        put_u64(&mut body, 24, self.last_write_time);
        put_u64(&mut body, 32, self.change_time);
        put_u64(&mut body, 40, self.allocation_size);
        put_u64(&mut body, 48, self.end_of_file);
        put_u32(&mut body, 56, self.file_attributes);
        body[64..80].copy_from_slice(&self.file_id);
        body
    }
}

pub fn encode_close_request(file_id: &FileId, query_attributes: bool) -> Vec<u8> {
    let mut body = vec![0u8; 24];
    put_u16(&mut body, 0, 24);
    put_u16(&mut body, 2, if query_attributes { 1 } else { 0 });
    body[8..24].copy_from_slice(file_id);
    body
}

#[derive(Debug, Clone)]
pub struct CloseResponse {
    pub flags: u16,
    pub creation_time: u64,
    pub last_access_time: u64,
    pub last_write_time: u64,
    pub change_time: u64,
    pub allocation_size: u64,
    pub end_of_file: u64,
    pub file_attributes: u32,
}
impl CloseResponse {
    pub fn decode(body: &[u8]) -> SmbResult<CloseResponse> {
        if rd_u16(body, 0)? != 60 {
            return Err(SmbError::Malformed("close response structure size"));
        }
        Ok(CloseResponse {
            flags: rd_u16(body, 2)?,
            creation_time: rd_u64(body, 8)?,
            last_access_time: rd_u64(body, 16)?,
            last_write_time: rd_u64(body, 24)?,
            change_time: rd_u64(body, 32)?,
            allocation_size: rd_u64(body, 40)?,
            end_of_file: rd_u64(body, 48)?,
            file_attributes: rd_u32(body, 56)?,
        })
    }
}

pub fn encode_read_request(file_id: &FileId, offset: u64, length: u32) -> Vec<u8> {
    let mut body = vec![0u8; 48];
    put_u16(&mut body, 0, 49);
    put_u32(&mut body, 4, length);
    put_u64(&mut body, 8, offset);
    body[16..32].copy_from_slice(file_id);
    put_u32(&mut body, 32, 0); // minimum count
    body
}

#[derive(Debug, Clone)]
pub struct ReadResponse {
    pub data: Vec<u8>,
    pub data_remaining: u32,
}
impl ReadResponse {
    pub fn decode(body: &[u8]) -> SmbResult<ReadResponse> {
        if rd_u16(body, 0)? != 17 {
            return Err(SmbError::Malformed("read response structure size"));
        }
        let data_offset = body[2] as usize;
        let data_len = rd_u32(body, 4)? as usize;
        let data = if data_len > 0 {
            if data_offset < HEADER_LEN {
                return Err(SmbError::Malformed("read data offset"));
            }
            slice(body, data_offset - HEADER_LEN, data_len)?.to_vec()
        } else {
            Vec::new()
        };
        Ok(ReadResponse {
            data,
            data_remaining: rd_u32(body, 8)?,
        })
    }
    pub fn encode(&self) -> Vec<u8> {
        let mut body = vec![0u8; 16];
        put_u16(&mut body, 0, 17);
        body[2] = (HEADER_LEN + 16) as u8;
        put_u32(&mut body, 4, self.data.len() as u32);
        put_u32(&mut body, 8, self.data_remaining);
        body.extend_from_slice(&self.data);
        body
    }
}

pub fn encode_write_request(file_id: &FileId, offset: u64, data: &[u8]) -> Vec<u8> {
    let mut body = vec![0u8; 48];
    put_u16(&mut body, 0, 49);
    put_u16(&mut body, 2, (HEADER_LEN + 48) as u16);
    put_u32(&mut body, 4, data.len() as u32);
    put_u64(&mut body, 8, offset);
    body[16..32].copy_from_slice(file_id);
    body.extend_from_slice(data);
    body
}

#[derive(Debug, Clone)]
pub struct WriteResponse {
    pub count: u32,
    pub remaining: u32,
}
impl WriteResponse {
    pub fn decode(body: &[u8]) -> SmbResult<WriteResponse> {
        if rd_u16(body, 0)? != 17 {
            return Err(SmbError::Malformed("write response structure size"));
        }
        Ok(WriteResponse {
            count: rd_u32(body, 4)?,
            remaining: rd_u32(body, 8)?,
        })
    }
    pub fn encode(&self) -> Vec<u8> {
        let mut body = vec![0u8; 16];
        put_u16(&mut body, 0, 17);
        put_u32(&mut body, 4, self.count);
        put_u32(&mut body, 8, self.remaining);
        body
    }
}

// ---------------------------------------------------------------- query directory

pub mod info_class {
    pub const FILE_DIRECTORY_INFORMATION: u8 = 1;
    pub const FILE_FULL_DIRECTORY_INFORMATION: u8 = 2;
    pub const FILE_BOTH_DIRECTORY_INFORMATION: u8 = 3;
    pub const FILE_NAMES_INFORMATION: u8 = 12;
    pub const FILE_ID_BOTH_DIRECTORY_INFORMATION: u8 = 37;
    pub const FILE_ID_FULL_DIRECTORY_INFORMATION: u8 = 38;
}

pub mod query_flags {
    pub const RESTART_SCANS: u8 = 0x01;
    pub const RETURN_SINGLE_ENTRY: u8 = 0x02;
    pub const INDEX_SPECIFIED: u8 = 0x04;
    pub const REOPEN: u8 = 0x10;
}

pub fn encode_query_directory_request(
    file_id: &FileId,
    class: u8,
    flags: u8,
    pattern: &str,
    output_len: u32,
) -> Vec<u8> {
    let name = utf16le(pattern);
    let mut body = vec![0u8; 32];
    put_u16(&mut body, 0, 33);
    body[2] = class;
    body[3] = flags;
    body[8..24].copy_from_slice(file_id);
    put_u16(&mut body, 24, (HEADER_LEN + 32) as u16);
    put_u16(&mut body, 26, name.len() as u16);
    put_u32(&mut body, 28, output_len);
    body.extend_from_slice(&name);
    body
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub allocation_size: u64,
    pub file_attributes: u32,
    pub creation_time: u64,
    pub last_access_time: u64,
    pub last_write_time: u64,
    pub change_time: u64,
    pub file_index: u32,
    pub file_id: Option<u64>,
}
impl DirEntry {
    pub fn modified_unix(&self) -> i64 {
        filetime_to_unix(self.last_write_time)
    }
}

/// Decode a QUERY_DIRECTORY response body for a supported info class.
/// STATUS_NO_MORE_FILES handling is the caller's job (empty vec here
/// only when the buffer is genuinely empty).
pub fn decode_query_directory_response(body: &[u8], class: u8) -> SmbResult<Vec<DirEntry>> {
    if rd_u16(body, 0)? != 9 {
        return Err(SmbError::Malformed(
            "query directory response structure size",
        ));
    }
    let out_off = rd_u16(body, 2)? as usize;
    let out_len = rd_u32(body, 4)? as usize;
    if out_len == 0 {
        return Ok(Vec::new());
    }
    if out_off < HEADER_LEN {
        return Err(SmbError::Malformed("query directory output offset"));
    }
    let buf = slice(body, out_off - HEADER_LEN, out_len)?;
    decode_dir_entries(buf, class)
}

pub fn decode_dir_entries(buf: &[u8], class: u8) -> SmbResult<Vec<DirEntry>> {
    // (name_len_offset, name_offset, has_times_and_sizes, file_id_offset)
    let layout = match class {
        info_class::FILE_DIRECTORY_INFORMATION => (60usize, 64usize, true, None),
        info_class::FILE_FULL_DIRECTORY_INFORMATION => (60, 68, true, None),
        info_class::FILE_BOTH_DIRECTORY_INFORMATION => (60, 94, true, None),
        info_class::FILE_ID_BOTH_DIRECTORY_INFORMATION => (60, 104, true, Some(96usize)),
        info_class::FILE_ID_FULL_DIRECTORY_INFORMATION => (60, 80, true, Some(72usize)),
        info_class::FILE_NAMES_INFORMATION => (8, 12, false, None),
        _ => return Err(SmbError::Unsupported("directory info class")),
    };
    let (name_len_off, name_off, full, id_off) = layout;
    let mut entries = Vec::new();
    let mut pos = 0usize;
    loop {
        let rest = &buf[pos..];
        if rest.len() < name_off {
            return Err(SmbError::Malformed("short directory entry"));
        }
        let next = rd_u32(rest, 0)? as usize;
        let name_len = rd_u32(rest, name_len_off)? as usize;
        let name_bytes = slice(rest, name_off, name_len)?;
        let (attrs, size, alloc, times) = if full {
            (
                rd_u32(rest, 56)?,
                rd_u64(rest, 40)?,
                rd_u64(rest, 48)?,
                (
                    rd_u64(rest, 8)?,
                    rd_u64(rest, 16)?,
                    rd_u64(rest, 24)?,
                    rd_u64(rest, 32)?,
                ),
            )
        } else {
            (0, 0, 0, (0, 0, 0, 0))
        };
        entries.push(DirEntry {
            name: from_utf16le(name_bytes),
            is_dir: attrs & file_attributes::DIRECTORY != 0,
            size,
            allocation_size: alloc,
            file_attributes: attrs,
            creation_time: times.0,
            last_access_time: times.1,
            last_write_time: times.2,
            change_time: times.3,
            file_index: rd_u32(rest, 4)?,
            file_id: match id_off {
                Some(o) => Some(rd_u64(rest, o)?),
                None => None,
            },
        });
        if next == 0 {
            break;
        }
        pos += next;
        if pos >= buf.len() {
            return Err(SmbError::Malformed("directory entry offset past buffer"));
        }
    }
    Ok(entries)
}

/// Encode FileIdBothDirectoryInformation entries (mock servers / tests).
pub fn encode_dir_entries_id_both(entries: &[DirEntry]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        let name = utf16le(&e.name);
        let entry_len = 104 + name.len();
        let padded = entry_len.div_ceil(8) * 8;
        let start = out.len();
        out.resize(start + padded, 0);
        let b = &mut out[start..];
        let next = if i + 1 == entries.len() {
            0
        } else {
            padded as u32
        };
        put_u32(b, 0, next);
        put_u32(b, 4, e.file_index);
        put_u64(b, 8, e.creation_time);
        put_u64(b, 16, e.last_access_time);
        put_u64(b, 24, e.last_write_time);
        put_u64(b, 32, e.change_time);
        put_u64(b, 40, e.size);
        put_u64(b, 48, e.allocation_size);
        put_u32(b, 56, e.file_attributes);
        put_u32(b, 60, name.len() as u32);
        put_u64(b, 96, e.file_id.unwrap_or(0));
        b[104..104 + name.len()].copy_from_slice(&name);
    }
    out
}

pub fn encode_query_directory_response(entries_buf: &[u8]) -> Vec<u8> {
    let mut body = vec![0u8; 8];
    put_u16(&mut body, 0, 9);
    put_u16(&mut body, 2, (HEADER_LEN + 8) as u16);
    put_u32(&mut body, 4, entries_buf.len() as u32);
    body.extend_from_slice(entries_buf);
    body
}

// ---------------------------------------------------------------- MD4 / MD5 / RC4

fn md_pad(data: &[u8]) -> Vec<u8> {
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64) * 8;
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());
    msg
}

/// MD4 (RFC 1320). Needed for the NT password hash; not for new designs.
pub fn md4(data: &[u8]) -> [u8; 16] {
    fn f(x: u32, y: u32, z: u32) -> u32 {
        (x & y) | (!x & z)
    }
    fn g(x: u32, y: u32, z: u32) -> u32 {
        (x & y) | (x & z) | (y & z)
    }
    fn h(x: u32, y: u32, z: u32) -> u32 {
        x ^ y ^ z
    }
    let msg = md_pad(data);
    let (mut a, mut b, mut c, mut d) = (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    for chunk in msg.chunks_exact(64) {
        let mut x = [0u32; 16];
        for i in 0..16 {
            x[i] = u32::from_le_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        let (aa, bb, cc, dd) = (a, b, c, d);
        // Round 1
        let s1 = [3u32, 7, 11, 19];
        for i in 0..16 {
            let k = i;
            let s = s1[i % 4];
            match i % 4 {
                0 => a = a.wrapping_add(f(b, c, d)).wrapping_add(x[k]).rotate_left(s),
                1 => d = d.wrapping_add(f(a, b, c)).wrapping_add(x[k]).rotate_left(s),
                2 => c = c.wrapping_add(f(d, a, b)).wrapping_add(x[k]).rotate_left(s),
                _ => b = b.wrapping_add(f(c, d, a)).wrapping_add(x[k]).rotate_left(s),
            }
        }
        // Round 2
        let s2 = [3u32, 5, 9, 13];
        for i in 0..16 {
            let k = (i % 4) * 4 + i / 4;
            let s = s2[i % 4];
            match i % 4 {
                0 => {
                    a = a
                        .wrapping_add(g(b, c, d))
                        .wrapping_add(x[k])
                        .wrapping_add(0x5a827999)
                        .rotate_left(s)
                }
                1 => {
                    d = d
                        .wrapping_add(g(a, b, c))
                        .wrapping_add(x[k])
                        .wrapping_add(0x5a827999)
                        .rotate_left(s)
                }
                2 => {
                    c = c
                        .wrapping_add(g(d, a, b))
                        .wrapping_add(x[k])
                        .wrapping_add(0x5a827999)
                        .rotate_left(s)
                }
                _ => {
                    b = b
                        .wrapping_add(g(c, d, a))
                        .wrapping_add(x[k])
                        .wrapping_add(0x5a827999)
                        .rotate_left(s)
                }
            }
        }
        // Round 3
        let s3 = [3u32, 9, 11, 15];
        let order = [0usize, 8, 4, 12, 2, 10, 6, 14, 1, 9, 5, 13, 3, 11, 7, 15];
        for (i, &k) in order.iter().enumerate() {
            let s = s3[i % 4];
            match i % 4 {
                0 => {
                    a = a
                        .wrapping_add(h(b, c, d))
                        .wrapping_add(x[k])
                        .wrapping_add(0x6ed9eba1)
                        .rotate_left(s)
                }
                1 => {
                    d = d
                        .wrapping_add(h(a, b, c))
                        .wrapping_add(x[k])
                        .wrapping_add(0x6ed9eba1)
                        .rotate_left(s)
                }
                2 => {
                    c = c
                        .wrapping_add(h(d, a, b))
                        .wrapping_add(x[k])
                        .wrapping_add(0x6ed9eba1)
                        .rotate_left(s)
                }
                _ => {
                    b = b
                        .wrapping_add(h(c, d, a))
                        .wrapping_add(x[k])
                        .wrapping_add(0x6ed9eba1)
                        .rotate_left(s)
                }
            }
        }
        a = a.wrapping_add(aa);
        b = b.wrapping_add(bb);
        c = c.wrapping_add(cc);
        d = d.wrapping_add(dd);
    }
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a.to_le_bytes());
    out[4..8].copy_from_slice(&b.to_le_bytes());
    out[8..12].copy_from_slice(&c.to_le_bytes());
    out[12..16].copy_from_slice(&d.to_le_bytes());
    out
}

/// MD5 (RFC 1321). Needed for HMAC-MD5 in NTLMv2.
pub fn md5(data: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let msg = md_pad(data);
    let (mut a0, mut b0, mut c0, mut d0) =
        (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for i in 0..16 {
            m[i] = u32::from_le_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let tmp = d;
            d = c;
            c = b;
            b = b.wrapping_add(
                a.wrapping_add(f)
                    .wrapping_add(K[i])
                    .wrapping_add(m[g])
                    .rotate_left(S[i]),
            );
            a = tmp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a0.to_le_bytes());
    out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes());
    out[12..16].copy_from_slice(&d0.to_le_bytes());
    out
}

pub fn hmac_md5(key: &[u8], data: &[u8]) -> [u8; 16] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..16].copy_from_slice(&md5(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner: Vec<u8> = k.iter().map(|b| b ^ 0x36).collect();
    inner.extend_from_slice(data);
    let inner_hash = md5(&inner);
    let mut outer: Vec<u8> = k.iter().map(|b| b ^ 0x5c).collect();
    outer.extend_from_slice(&inner_hash);
    md5(&outer)
}

/// RC4 stream cipher (for EncryptedRandomSessionKey only).
pub fn rc4(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut s: [u8; 256] = core::array::from_fn(|i| i as u8);
    let mut j = 0usize;
    for i in 0..256 {
        j = (j + s[i] as usize + key[i % key.len()] as usize) % 256;
        s.swap(i, j);
    }
    let (mut i, mut j) = (0usize, 0usize);
    data.iter()
        .map(|&byte| {
            i = (i + 1) % 256;
            j = (j + s[i] as usize) % 256;
            s.swap(i, j);
            byte ^ s[(s[i] as usize + s[j] as usize) % 256]
        })
        .collect()
}

// ---------------------------------------------------------------- NTLMSSP

pub mod ntlm_flags {
    pub const UNICODE: u32 = 0x0000_0001;
    pub const OEM: u32 = 0x0000_0002;
    pub const REQUEST_TARGET: u32 = 0x0000_0004;
    pub const SIGN: u32 = 0x0000_0010;
    pub const SEAL: u32 = 0x0000_0020;
    pub const LM_KEY: u32 = 0x0000_0080;
    pub const NTLM: u32 = 0x0000_0200;
    pub const ANONYMOUS: u32 = 0x0000_0800;
    pub const OEM_DOMAIN_SUPPLIED: u32 = 0x0000_1000;
    pub const OEM_WORKSTATION_SUPPLIED: u32 = 0x0000_2000;
    pub const ALWAYS_SIGN: u32 = 0x0000_8000;
    pub const TARGET_TYPE_DOMAIN: u32 = 0x0001_0000;
    pub const TARGET_TYPE_SERVER: u32 = 0x0002_0000;
    pub const EXTENDED_SESSION_SECURITY: u32 = 0x0008_0000;
    pub const IDENTIFY: u32 = 0x0010_0000;
    pub const TARGET_INFO: u32 = 0x0080_0000;
    pub const VERSION: u32 = 0x0200_0000;
    pub const B128: u32 = 0x2000_0000;
    pub const KEY_EXCH: u32 = 0x4000_0000;
    pub const B56: u32 = 0x8000_0000;
    /// What we offer in NEGOTIATE_MESSAGE.
    pub const CLIENT_OFFER: u32 = UNICODE
        | REQUEST_TARGET
        | SIGN
        | SEAL
        | NTLM
        | ALWAYS_SIGN
        | EXTENDED_SESSION_SECURITY
        | TARGET_INFO
        | VERSION
        | B128
        | KEY_EXCH
        | B56;
}

pub const NTLMSSP_SIGNATURE: &[u8; 8] = b"NTLMSSP\0";

fn sec_buffer(payload: &mut Vec<u8>, header_len: usize, data: &[u8]) -> [u8; 8] {
    let offset = (header_len + payload.len()) as u32;
    payload.extend_from_slice(data);
    let mut fields = [0u8; 8];
    put_u16(&mut fields, 0, data.len() as u16);
    put_u16(&mut fields, 2, data.len() as u16);
    put_u32(&mut fields, 4, offset);
    fields
}
fn read_sec_buffer(msg: &[u8], off: usize) -> SmbResult<Vec<u8>> {
    let len = rd_u16(msg, off)? as usize;
    let offset = rd_u32(msg, off + 4)? as usize;
    if len == 0 {
        return Ok(Vec::new());
    }
    Ok(slice(msg, offset, len)?.to_vec())
}

const NTLM_VERSION: [u8; 8] = [10, 0, 0, 0x63, 0, 0, 0, 0x0f]; // 10.0.17763, NTLMSSP revision 15

/// NTLMSSP NEGOTIATE_MESSAGE (type 1).
pub fn ntlm_negotiate_message(domain: &str, workstation: &str) -> Vec<u8> {
    let header_len = 40;
    let mut payload = Vec::new();
    let domain_b = utf16le(domain);
    let ws_b = utf16le(workstation);
    let domain_fields = sec_buffer(&mut payload, header_len, &domain_b);
    let ws_fields = sec_buffer(&mut payload, header_len, &ws_b);
    let mut flags = ntlm_flags::CLIENT_OFFER;
    if !domain.is_empty() {
        flags |= ntlm_flags::OEM_DOMAIN_SUPPLIED;
    }
    if !workstation.is_empty() {
        flags |= ntlm_flags::OEM_WORKSTATION_SUPPLIED;
    }
    let mut msg = vec![0u8; header_len];
    msg[0..8].copy_from_slice(NTLMSSP_SIGNATURE);
    put_u32(&mut msg, 8, 1);
    put_u32(&mut msg, 12, flags);
    msg[16..24].copy_from_slice(&domain_fields);
    msg[24..32].copy_from_slice(&ws_fields);
    msg[32..40].copy_from_slice(&NTLM_VERSION);
    msg.extend_from_slice(&payload);
    msg
}

#[derive(Debug, Clone)]
pub struct AvPair {
    pub id: u16,
    pub value: Vec<u8>,
}
pub mod av_id {
    pub const EOL: u16 = 0;
    pub const NB_COMPUTER_NAME: u16 = 1;
    pub const NB_DOMAIN_NAME: u16 = 2;
    pub const DNS_COMPUTER_NAME: u16 = 3;
    pub const DNS_DOMAIN_NAME: u16 = 4;
    pub const DNS_TREE_NAME: u16 = 5;
    pub const FLAGS: u16 = 6;
    pub const TIMESTAMP: u16 = 7;
    pub const SINGLE_HOST: u16 = 8;
    pub const TARGET_NAME: u16 = 9;
    pub const CHANNEL_BINDINGS: u16 = 10;
}

pub fn parse_av_pairs(b: &[u8]) -> SmbResult<Vec<AvPair>> {
    let mut pairs = Vec::new();
    let mut pos = 0;
    loop {
        if pos + 4 > b.len() {
            return Err(SmbError::Malformed("truncated AV pair"));
        }
        let id = rd_u16(b, pos)?;
        let len = rd_u16(b, pos + 2)? as usize;
        let value = slice(b, pos + 4, len)?.to_vec();
        pos += 4 + len;
        if id == av_id::EOL {
            break;
        }
        pairs.push(AvPair { id, value });
    }
    Ok(pairs)
}
pub fn encode_av_pairs(pairs: &[AvPair]) -> Vec<u8> {
    let mut out = Vec::new();
    for p in pairs {
        out.extend_from_slice(&p.id.to_le_bytes());
        out.extend_from_slice(&(p.value.len() as u16).to_le_bytes());
        out.extend_from_slice(&p.value);
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[derive(Debug, Clone)]
pub struct NtlmChallenge {
    pub flags: u32,
    pub server_challenge: [u8; 8],
    pub target_name: String,
    pub target_info: Vec<AvPair>,
    /// Raw TargetInfo bytes exactly as received (echoed in the blob).
    pub target_info_raw: Vec<u8>,
}
impl NtlmChallenge {
    pub fn timestamp(&self) -> Option<u64> {
        self.target_info
            .iter()
            .find(|p| p.id == av_id::TIMESTAMP && p.value.len() == 8)
            .map(|p| u64::from_le_bytes(p.value[..8].try_into().unwrap()))
    }
    pub fn parse(msg: &[u8]) -> SmbResult<NtlmChallenge> {
        if msg.len() < 48 || &msg[0..8] != NTLMSSP_SIGNATURE {
            return Err(SmbError::Malformed("not an NTLMSSP message"));
        }
        if rd_u32(msg, 8)? != 2 {
            return Err(SmbError::Malformed("NTLM message type != challenge"));
        }
        let target_name = from_utf16le(&read_sec_buffer(msg, 12)?);
        let flags = rd_u32(msg, 20)?;
        let mut server_challenge = [0u8; 8];
        server_challenge.copy_from_slice(slice(msg, 24, 8)?);
        let target_info_raw = read_sec_buffer(msg, 40)?;
        let target_info = if target_info_raw.is_empty() {
            Vec::new()
        } else {
            parse_av_pairs(&target_info_raw)?
        };
        Ok(NtlmChallenge {
            flags,
            server_challenge,
            target_name,
            target_info,
            target_info_raw,
        })
    }
    /// Encode a challenge (mock servers / tests).
    pub fn encode(&self) -> Vec<u8> {
        let header_len = 56;
        let mut payload = Vec::new();
        let name_fields = sec_buffer(&mut payload, header_len, &utf16le(&self.target_name));
        let info = if self.target_info_raw.is_empty() {
            encode_av_pairs(&self.target_info)
        } else {
            self.target_info_raw.clone()
        };
        let info_fields = sec_buffer(&mut payload, header_len, &info);
        let mut msg = vec![0u8; header_len];
        msg[0..8].copy_from_slice(NTLMSSP_SIGNATURE);
        put_u32(&mut msg, 8, 2);
        msg[12..20].copy_from_slice(&name_fields);
        put_u32(&mut msg, 20, self.flags);
        msg[24..32].copy_from_slice(&self.server_challenge);
        msg[40..48].copy_from_slice(&info_fields);
        msg[48..56].copy_from_slice(&NTLM_VERSION);
        msg.extend_from_slice(&payload);
        msg
    }
}

/// NTOWFv2 = HMAC-MD5(MD4(UTF16LE(password)),
///                    UTF16LE(UPPERCASE(user) + domain))
pub fn ntowfv2(user: &str, domain: &str, password: &str) -> [u8; 16] {
    let nt_hash = md4(&utf16le(password));
    let identity = format!("{}{}", user.to_uppercase(), domain);
    hmac_md5(&nt_hash, &utf16le(&identity))
}

#[derive(Debug, Clone)]
pub struct Ntlmv2Response {
    pub lm_response: Vec<u8>,
    pub nt_response: Vec<u8>,
    pub session_base_key: [u8; 16],
}

/// Compute LMv2 + NTLMv2 responses for a challenge. `timestamp` is a
/// FILETIME; pass the server's MsvAvTimestamp when present.
pub fn ntlmv2_response(
    user: &str,
    domain: &str,
    password: &str,
    server_challenge: &[u8; 8],
    client_challenge: &[u8; 8],
    timestamp: u64,
    target_info_raw: &[u8],
) -> Ntlmv2Response {
    let key = ntowfv2(user, domain, password);
    // LMv2
    let mut lm_data = Vec::new();
    lm_data.extend_from_slice(server_challenge);
    lm_data.extend_from_slice(client_challenge);
    let lm_proof = hmac_md5(&key, &lm_data);
    let mut lm_response = lm_proof.to_vec();
    lm_response.extend_from_slice(client_challenge);
    // NTLMv2 blob
    let mut blob = Vec::new();
    blob.push(1); // RespType
    blob.push(1); // HiRespType
    blob.extend_from_slice(&[0u8; 6]);
    blob.extend_from_slice(&timestamp.to_le_bytes());
    blob.extend_from_slice(client_challenge);
    blob.extend_from_slice(&[0u8; 4]);
    blob.extend_from_slice(target_info_raw);
    blob.extend_from_slice(&[0u8; 4]);
    let mut nt_data = Vec::new();
    nt_data.extend_from_slice(server_challenge);
    nt_data.extend_from_slice(&blob);
    let nt_proof = hmac_md5(&key, &nt_data);
    let mut nt_response = nt_proof.to_vec();
    nt_response.extend_from_slice(&blob);
    let session_base_key = hmac_md5(&key, &nt_proof);
    Ntlmv2Response {
        lm_response,
        nt_response,
        session_base_key,
    }
}

#[derive(Debug, Clone)]
pub struct NtlmCredentials {
    pub user: String,
    pub domain: String,
    pub password: String,
    pub workstation: String,
}

/// Build the AUTHENTICATE_MESSAGE (type 3) for a parsed challenge.
/// Returns (message, exported_session_key).
pub fn ntlm_authenticate_message(
    creds: &NtlmCredentials,
    challenge: &NtlmChallenge,
) -> (Vec<u8>, [u8; 16]) {
    let client_challenge: [u8; 8] = random_bytes();
    let timestamp = challenge.timestamp().unwrap_or_else(filetime_now);
    let resp = ntlmv2_response(
        &creds.user,
        &creds.domain,
        &creds.password,
        &challenge.server_challenge,
        &client_challenge,
        timestamp,
        &challenge.target_info_raw,
    );
    let flags = challenge.flags & ntlm_flags::CLIENT_OFFER
        | ntlm_flags::UNICODE
        | ntlm_flags::NTLM
        | ntlm_flags::EXTENDED_SESSION_SECURITY
        | ntlm_flags::TARGET_INFO
        | ntlm_flags::VERSION;
    // Key exchange: random session key RC4-encrypted under the
    // key-exchange key (= session base key for NTLMv2).
    let (exported_key, encrypted_key) = if flags & ntlm_flags::KEY_EXCH != 0 {
        let random_key: [u8; 16] = random_bytes();
        let enc = rc4(&resp.session_base_key, &random_key);
        (random_key, enc)
    } else {
        (resp.session_base_key, Vec::new())
    };
    let header_len = 88; // includes version + MIC slot (zeroed; MIC not computed)
    let mut payload = Vec::new();
    let lm_fields = sec_buffer(&mut payload, header_len, &resp.lm_response);
    let nt_fields = sec_buffer(&mut payload, header_len, &resp.nt_response);
    let domain_fields = sec_buffer(&mut payload, header_len, &utf16le(&creds.domain));
    let user_fields = sec_buffer(&mut payload, header_len, &utf16le(&creds.user));
    let ws_fields = sec_buffer(&mut payload, header_len, &utf16le(&creds.workstation));
    let key_fields = sec_buffer(&mut payload, header_len, &encrypted_key);
    let mut msg = vec![0u8; header_len];
    msg[0..8].copy_from_slice(NTLMSSP_SIGNATURE);
    put_u32(&mut msg, 8, 3);
    msg[12..20].copy_from_slice(&lm_fields);
    msg[20..28].copy_from_slice(&nt_fields);
    msg[28..36].copy_from_slice(&domain_fields);
    msg[36..44].copy_from_slice(&user_fields);
    msg[44..52].copy_from_slice(&ws_fields);
    msg[52..60].copy_from_slice(&key_fields);
    put_u32(&mut msg, 60, flags);
    msg[64..72].copy_from_slice(&NTLM_VERSION);
    // MIC at 72..88 left zero: computing it needs the negotiate and
    // challenge messages retained; servers accept a zero MIC when the
    // MsvAvFlags MIC bit is not set. Documented limitation.
    msg.extend_from_slice(&payload);
    (msg, exported_key)
}

// ---------------------------------------------------------------- SPNEGO (minimal DER)

fn der_len(out: &mut Vec<u8>, len: usize) {
    if len < 0x80 {
        out.push(len as u8);
    } else if len < 0x100 {
        out.push(0x81);
        out.push(len as u8);
    } else {
        out.push(0x82);
        out.push((len >> 8) as u8);
        out.push(len as u8);
    }
}
fn der_wrap(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    der_len(&mut out, content.len());
    out.extend_from_slice(content);
    out
}
const OID_SPNEGO: &[u8] = &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x02]; // 1.3.6.1.5.5.2
const OID_NTLM: &[u8] = &[0x2b, 0x06, 0x01, 0x04, 0x01, 0x82, 0x37, 0x02, 0x02, 0x0a]; // 1.3.6.1.4.1.311.2.2.10

/// SPNEGO NegTokenInit carrying an NTLMSSP negotiate token.
pub fn spnego_neg_token_init(ntlm_token: &[u8]) -> Vec<u8> {
    let mech_types = der_wrap(0xa0, &der_wrap(0x30, &der_wrap(0x06, OID_NTLM)));
    let mech_token = der_wrap(0xa2, &der_wrap(0x04, ntlm_token));
    let mut seq_content = mech_types;
    seq_content.extend_from_slice(&mech_token);
    let seq = der_wrap(0x30, &seq_content);
    let mut app_content = der_wrap(0x06, OID_SPNEGO);
    app_content.extend_from_slice(&der_wrap(0xa0, &seq));
    der_wrap(0x60, &app_content)
}

/// SPNEGO NegTokenResp carrying the authenticate token.
pub fn spnego_neg_token_resp(ntlm_token: &[u8]) -> Vec<u8> {
    let mech_token = der_wrap(0xa2, &der_wrap(0x04, ntlm_token));
    let seq = der_wrap(0x30, &mech_token);
    der_wrap(0xa1, &seq)
}

/// Extract the embedded NTLMSSP token from a SPNEGO blob, or return the
/// blob itself when it already is a raw NTLMSSP message.
pub fn spnego_extract_ntlm(blob: &[u8]) -> Option<Vec<u8>> {
    if blob.starts_with(NTLMSSP_SIGNATURE) {
        return Some(blob.to_vec());
    }
    // The token is an OCTET STRING wrapping the NTLMSSP message; find
    // the signature and take the remainder (trailing DER, if any, is
    // ignored by the NTLMSSP parsers, which use explicit offsets).
    blob.windows(8)
        .position(|w| w == NTLMSSP_SIGNATURE)
        .map(|pos| blob[pos..].to_vec())
}

// ---------------------------------------------------------------- client

#[derive(Debug, Clone)]
pub struct ServerInfo {
    pub dialect: u16,
    pub security_mode: u16,
    pub capabilities: u32,
    pub max_transact_size: u32,
    pub max_read_size: u32,
    pub max_write_size: u32,
}

/// Synchronous SMB2 client. One session, one tree at a time.
pub struct SmbClient {
    stream: TcpStream,
    message_id: u64,
    session_id: u64,
    tree_id: u32,
    pub server: Option<ServerInfo>,
    pub session_flags: u16,
    /// Exported session key from NTLM key exchange (unused until
    /// signing/encryption land).
    pub session_key: Option<[u8; 16]>,
}

impl SmbClient {
    pub fn connect(host: &str, port: u16) -> SmbResult<SmbClient> {
        let stream = TcpStream::connect((host, port))?;
        stream.set_nodelay(true).ok();
        Ok(SmbClient {
            stream,
            message_id: 0,
            session_id: 0,
            tree_id: 0,
            server: None,
            session_flags: 0,
            session_key: None,
        })
    }

    fn transact(&mut self, command: u16, body: Vec<u8>) -> SmbResult<Packet> {
        let mut header = Header::new(command, self.message_id);
        self.message_id += 1;
        header.session_id = self.session_id;
        header.tree_id = self.tree_id;
        let packet = Packet { header, body };
        self.stream.write_all(&frame_message(&packet.encode()))?;
        let raw = read_framed(&mut self.stream)?;
        let response = Packet::decode(&raw)?;
        if response.header.command != command {
            return Err(SmbError::Malformed("response command mismatch"));
        }
        Ok(response)
    }

    fn transact_ok(&mut self, command: u16, body: Vec<u8>) -> SmbResult<Packet> {
        let response = self.transact(command, body)?;
        if response.header.status != STATUS_SUCCESS {
            return Err(SmbError::Status(response.header.status));
        }
        Ok(response)
    }

    pub fn negotiate(&mut self) -> SmbResult<ServerInfo> {
        let request = NegotiateRequest::default();
        let response = self.transact_ok(cmd::NEGOTIATE, request.encode())?;
        let neg = NegotiateResponse::decode(&response.body)?;
        if neg.signing_required() {
            // We continue anyway: some servers only enforce signing
            // after session setup, and the caller deserves the chance.
            // Session setup will surface STATUS_ACCESS_DENIED if not.
        }
        let info = ServerInfo {
            dialect: neg.dialect,
            security_mode: neg.security_mode,
            capabilities: neg.capabilities,
            max_transact_size: neg.max_transact_size,
            max_read_size: neg.max_read_size,
            max_write_size: neg.max_write_size,
        };
        self.server = Some(info.clone());
        Ok(info)
    }

    pub fn session_setup(&mut self, creds: &NtlmCredentials) -> SmbResult<()> {
        let negotiate = ntlm_negotiate_message(&creds.domain, &creds.workstation);
        let token = spnego_neg_token_init(&negotiate);
        let response =
            self.transact(cmd::SESSION_SETUP, encode_session_setup_request(&token, 0))?;
        if response.header.status != STATUS_MORE_PROCESSING_REQUIRED {
            return Err(SmbError::Status(response.header.status));
        }
        self.session_id = response.header.session_id;
        let setup = SessionSetupResponse::decode(&response.body)?;
        let challenge_token = spnego_extract_ntlm(&setup.security_buffer).ok_or(
            SmbError::Malformed("no NTLMSSP challenge in security buffer"),
        )?;
        let challenge = NtlmChallenge::parse(&challenge_token)?;
        let (authenticate, session_key) = ntlm_authenticate_message(creds, &challenge);
        self.session_key = Some(session_key);
        let token = spnego_neg_token_resp(&authenticate);
        let response =
            self.transact(cmd::SESSION_SETUP, encode_session_setup_request(&token, 0))?;
        if response.header.status != STATUS_SUCCESS {
            return Err(SmbError::Status(response.header.status));
        }
        if response.header.session_id != 0 {
            self.session_id = response.header.session_id;
        }
        if let Ok(setup) = SessionSetupResponse::decode(&response.body) {
            self.session_flags = setup.session_flags;
        }
        Ok(())
    }

    /// `share_path` like `\\server\share`.
    pub fn tree_connect(&mut self, share_path: &str) -> SmbResult<TreeConnectResponse> {
        let response =
            self.transact_ok(cmd::TREE_CONNECT, encode_tree_connect_request(share_path))?;
        self.tree_id = response.header.tree_id;
        TreeConnectResponse::decode(&response.body)
    }

    pub fn create(&mut self, request: &CreateRequest) -> SmbResult<CreateResponse> {
        let response = self.transact_ok(cmd::CREATE, request.encode())?;
        CreateResponse::decode(&response.body)
    }

    pub fn close(&mut self, file_id: &FileId) -> SmbResult<()> {
        self.transact_ok(cmd::CLOSE, encode_close_request(file_id, false))?;
        Ok(())
    }

    pub fn read(&mut self, file_id: &FileId, offset: u64, length: u32) -> SmbResult<Vec<u8>> {
        let response = self.transact_ok(cmd::READ, encode_read_request(file_id, offset, length))?;
        Ok(ReadResponse::decode(&response.body)?.data)
    }

    pub fn write(&mut self, file_id: &FileId, offset: u64, data: &[u8]) -> SmbResult<u32> {
        let response = self.transact_ok(cmd::WRITE, encode_write_request(file_id, offset, data))?;
        Ok(WriteResponse::decode(&response.body)?.count)
    }

    /// One QUERY_DIRECTORY round; returns entries and whether the
    /// server signalled STATUS_NO_MORE_FILES.
    pub fn query_directory(
        &mut self,
        file_id: &FileId,
        pattern: &str,
        restart: bool,
    ) -> SmbResult<(Vec<DirEntry>, bool)> {
        let class = info_class::FILE_ID_BOTH_DIRECTORY_INFORMATION;
        let flags = if restart {
            query_flags::RESTART_SCANS
        } else {
            0
        };
        let body = encode_query_directory_request(file_id, class, flags, pattern, 64 * 1024);
        let response = self.transact(cmd::QUERY_DIRECTORY, body)?;
        match response.header.status {
            STATUS_SUCCESS => Ok((
                decode_query_directory_response(&response.body, class)?,
                false,
            )),
            STATUS_NO_MORE_FILES => {
                // Buffer may still carry the final entries.
                let entries =
                    decode_query_directory_response(&response.body, class).unwrap_or_default();
                Ok((entries, true))
            }
            status => Err(SmbError::Status(status)),
        }
    }

    /// List a directory (path relative to share root, `\`-separated;
    /// empty = share root). Dot entries are filtered out.
    pub fn list(&mut self, path: &str) -> SmbResult<Vec<DirEntry>> {
        let created = self.create(&CreateRequest::open_dir(path))?;
        let mut all = Vec::new();
        let mut restart = true;
        loop {
            match self.query_directory(&created.file_id, "*", restart) {
                Ok((entries, done)) => {
                    all.extend(entries);
                    restart = false;
                    if done {
                        break;
                    }
                }
                Err(e) => {
                    let _ = self.close(&created.file_id);
                    return Err(e);
                }
            }
        }
        let _ = self.close(&created.file_id);
        all.retain(|e| e.name != "." && e.name != "..");
        Ok(all)
    }

    pub fn read_file(&mut self, path: &str) -> SmbResult<Vec<u8>> {
        let created = self.create(&CreateRequest::open_read(path))?;
        let chunk = self
            .server
            .as_ref()
            .map(|s| s.max_read_size)
            .unwrap_or(64 * 1024)
            .clamp(4096, 1024 * 1024);
        let mut data = Vec::new();
        loop {
            let part = self.read(&created.file_id, data.len() as u64, chunk)?;
            if part.is_empty() {
                break;
            }
            data.extend_from_slice(&part);
            if created.end_of_file > 0 && data.len() as u64 >= created.end_of_file {
                break;
            }
        }
        let _ = self.close(&created.file_id);
        Ok(data)
    }

    pub fn write_file(&mut self, path: &str, data: &[u8]) -> SmbResult<()> {
        let created = self.create(&CreateRequest::create_write(path))?;
        let chunk = self
            .server
            .as_ref()
            .map(|s| s.max_write_size)
            .unwrap_or(64 * 1024)
            .clamp(4096, 1024 * 1024) as usize;
        let mut offset = 0usize;
        while offset < data.len() {
            let end = (offset + chunk).min(data.len());
            let written = self.write(&created.file_id, offset as u64, &data[offset..end])? as usize;
            if written == 0 {
                let _ = self.close(&created.file_id);
                return Err(SmbError::Malformed("zero-length write"));
            }
            offset += written;
        }
        self.close(&created.file_id)
    }
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn md4_md5_vectors() {
        assert_eq!(hex(&md4(b"")), "31d6cfe0d16ae931b73c59d7e0c089c0");
        assert_eq!(hex(&md4(b"abc")), "a448017aaf21d8525fc10ae87aa6729d");
        assert_eq!(
            hex(&md4(b"abcdefghijklmnopqrstuvwxyz")),
            "d79e1c308aa5bbcdeea8ed63df412da9"
        );
        assert_eq!(hex(&md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex(&md5(b"abc")), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            hex(&md5(b"The quick brown fox jumps over the lazy dog")),
            "9e107d9d372bb6826bd81d3542a419d6"
        );
        // RFC 2202 HMAC-MD5 case 1
        assert_eq!(
            hex(&hmac_md5(&[0x0b; 16], b"Hi There")),
            "9294727a3638bb1c13f48ef8158bfc9d"
        );
        // RC4 classic vector
        assert_eq!(hex(&rc4(b"Key", b"Plaintext")), "bbf316e8d940af0ad3");
        assert_eq!(hex(&rc4(b"Wiki", b"pedia")), "1021bf0420");
    }

    #[test]
    fn ntlmv2_ms_nlmp_vector() {
        // MS-NLMP 4.2 worked example.
        let key = ntowfv2("User", "Domain", "Password");
        assert_eq!(hex(&key), "0c868a403bfd7a93a3001ef22ef02e3f");
        let target_info = encode_av_pairs(&[
            AvPair {
                id: av_id::NB_DOMAIN_NAME,
                value: utf16le("Domain"),
            },
            AvPair {
                id: av_id::NB_COMPUTER_NAME,
                value: utf16le("Server"),
            },
        ]);
        let resp = ntlmv2_response(
            "User",
            "Domain",
            "Password",
            &[0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef],
            &[0xaa; 8],
            0,
            &target_info,
        );
        assert_eq!(
            hex(&resp.lm_response),
            "86c35097ac9cec102554764a57cccc19aaaaaaaaaaaaaaaa"
        );
        assert_eq!(
            hex(&resp.nt_response[..16]),
            "68cd0ab851e51c96aabc927bebef6a1c"
        );
    }

    #[test]
    fn header_and_framing_round_trip() {
        let mut h = Header::new(cmd::CREATE, 42);
        h.session_id = 0x1122_3344_5566_7788;
        h.tree_id = 7;
        let decoded = Header::decode(&h.encode()).unwrap();
        assert_eq!(decoded, h);
        assert!(!decoded.is_response());
        let framed = frame_message(&[1, 2, 3]);
        assert_eq!(framed, vec![0, 0, 0, 3, 1, 2, 3]);
        assert!(Header::decode(&[0u8; 64]).is_err());
    }

    #[test]
    fn negotiate_codec() {
        let req = NegotiateRequest::default();
        let body = req.encode();
        let decoded = NegotiateRequest::decode(&body).unwrap();
        assert_eq!(decoded.dialects.len(), 5);
        assert!(decoded.dialects.contains(&dialect::SMB_3_1_1));
        // Context offset points at the preauth context.
        let ctx_off = rd_u32(&body, 28).unwrap() as usize;
        assert_eq!(
            rd_u16(&body, ctx_off - HEADER_LEN).unwrap(),
            negotiate_context::PREAUTH_INTEGRITY
        );

        let resp = NegotiateResponse {
            security_mode: security_mode::SIGNING_ENABLED,
            dialect: dialect::SMB_3_1_1,
            server_guid: [9; 16],
            capabilities: capabilities::LARGE_MTU | capabilities::ENCRYPTION,
            max_transact_size: 1 << 20,
            max_read_size: 1 << 20,
            max_write_size: 1 << 20,
            system_time: filetime_now(),
            server_start_time: 0,
            security_buffer: vec![0x60, 0x00],
            contexts: vec![(negotiate_context::PREAUTH_INTEGRITY, vec![1, 0, 0, 0, 1, 0])],
        };
        let decoded = NegotiateResponse::decode(&resp.encode()).unwrap();
        assert_eq!(decoded.dialect, dialect::SMB_3_1_1);
        assert_eq!(decoded.max_read_size, 1 << 20);
        assert_eq!(decoded.security_buffer, vec![0x60, 0x00]);
        assert_eq!(decoded.contexts.len(), 1);
        assert!(!decoded.signing_required());
    }

    #[test]
    fn ntlm_messages_round_trip() {
        let negotiate = ntlm_negotiate_message("DOMAIN", "WS1");
        assert!(negotiate.starts_with(NTLMSSP_SIGNATURE));
        assert_eq!(rd_u32(&negotiate, 8).unwrap(), 1);
        let spnego = spnego_neg_token_init(&negotiate);
        assert_eq!(spnego[0], 0x60);
        assert_eq!(spnego_extract_ntlm(&spnego).unwrap(), negotiate);

        let challenge = NtlmChallenge {
            flags: ntlm_flags::CLIENT_OFFER | ntlm_flags::TARGET_TYPE_DOMAIN,
            server_challenge: [1, 2, 3, 4, 5, 6, 7, 8],
            target_name: "DOMAIN".into(),
            target_info: vec![
                AvPair {
                    id: av_id::NB_DOMAIN_NAME,
                    value: utf16le("DOMAIN"),
                },
                AvPair {
                    id: av_id::TIMESTAMP,
                    value: filetime_now().to_le_bytes().to_vec(),
                },
            ],
            target_info_raw: Vec::new(),
        };
        let parsed = NtlmChallenge::parse(&challenge.encode()).unwrap();
        assert_eq!(parsed.server_challenge, challenge.server_challenge);
        assert_eq!(parsed.target_name, "DOMAIN");
        assert!(parsed.timestamp().is_some());

        let creds = NtlmCredentials {
            user: "alice".into(),
            domain: "DOMAIN".into(),
            password: "secret".into(),
            workstation: "WS1".into(),
        };
        let (auth, _key) = ntlm_authenticate_message(&creds, &parsed);
        assert_eq!(rd_u32(&auth, 8).unwrap(), 3);
        assert_eq!(from_utf16le(&read_sec_buffer(&auth, 36).unwrap()), "alice");
        assert_eq!(
            read_sec_buffer(&auth, 20).unwrap().len(),
            16 + 28 + parsed.target_info_raw.len() + 4
        );
        let wrapped = spnego_neg_token_resp(&auth);
        assert_eq!(spnego_extract_ntlm(&wrapped).unwrap(), auth);
    }

    #[test]
    fn dir_entry_codec() {
        let entries = vec![
            DirEntry {
                name: "Documents".into(),
                is_dir: true,
                size: 0,
                allocation_size: 0,
                file_attributes: file_attributes::DIRECTORY,
                creation_time: 132_000_000_000_000_000,
                last_access_time: 0,
                last_write_time: 132_500_000_000_000_000,
                change_time: 0,
                file_index: 0,
                file_id: Some(42),
            },
            DirEntry {
                name: "résumé.txt".into(),
                is_dir: false,
                size: 1234,
                allocation_size: 4096,
                file_attributes: file_attributes::ARCHIVE,
                creation_time: 0,
                last_access_time: 0,
                last_write_time: 132_500_000_000_000_000,
                change_time: 0,
                file_index: 1,
                file_id: Some(43),
            },
        ];
        let buf = encode_dir_entries_id_both(&entries);
        let decoded =
            decode_dir_entries(&buf, info_class::FILE_ID_BOTH_DIRECTORY_INFORMATION).unwrap();
        assert_eq!(decoded, entries);
        assert!(decoded[0].is_dir);
        assert_eq!(
            decoded[1].modified_unix(),
            filetime_to_unix(132_500_000_000_000_000)
        );
        // Names-only class
        let mut names = Vec::new();
        let name = utf16le("a.txt");
        let mut entry = vec![0u8; 12 + name.len()];
        put_u32(&mut entry, 8, name.len() as u32);
        entry[12..].copy_from_slice(&name);
        names.extend_from_slice(&entry);
        let decoded = decode_dir_entries(&names, info_class::FILE_NAMES_INFORMATION).unwrap();
        assert_eq!(decoded[0].name, "a.txt");
        assert!(decode_dir_entries(&buf, 99).is_err());
    }

    /// Mock SMB2 server: negotiate, NTLM challenge/auth, tree connect,
    /// create dir, query directory, close. Verifies the client's
    /// authenticate message carries a valid NTLMv2 proof for the
    /// password it was given.
    #[test]
    fn mock_server_end_to_end() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let server_challenge = [0x11u8; 8];
            let target_info = encode_av_pairs(&[
                AvPair {
                    id: av_id::NB_DOMAIN_NAME,
                    value: utf16le("DOMAIN"),
                },
                AvPair {
                    id: av_id::NB_COMPUTER_NAME,
                    value: utf16le("SERVER"),
                },
                AvPair {
                    id: av_id::TIMESTAMP,
                    value: filetime_now().to_le_bytes().to_vec(),
                },
            ]);
            loop {
                let raw = match read_framed(&mut stream) {
                    Ok(r) => r,
                    Err(_) => break,
                };
                let packet = Packet::decode(&raw).unwrap();
                let mut header = Header::new(packet.header.command, packet.header.message_id);
                header.flags = header_flags::SERVER_TO_REDIR;
                header.session_id = packet.header.session_id;
                header.tree_id = packet.header.tree_id;
                let body = match packet.header.command {
                    cmd::NEGOTIATE => {
                        let req = NegotiateRequest::decode(&packet.body).unwrap();
                        assert!(req.dialects.contains(&dialect::SMB_3_1_1));
                        NegotiateResponse {
                            security_mode: security_mode::SIGNING_ENABLED,
                            dialect: dialect::SMB_3_0_2,
                            server_guid: [3; 16],
                            capabilities: capabilities::LARGE_MTU,
                            max_transact_size: 65536,
                            max_read_size: 65536,
                            max_write_size: 65536,
                            system_time: filetime_now(),
                            server_start_time: 0,
                            security_buffer: spnego_neg_token_init(b""),
                            contexts: Vec::new(),
                        }
                        .encode()
                    }
                    cmd::SESSION_SETUP => {
                        let sec_off = rd_u16(&packet.body, 12).unwrap() as usize;
                        let sec_len = rd_u16(&packet.body, 14).unwrap() as usize;
                        let token =
                            &packet.body[sec_off - HEADER_LEN..sec_off - HEADER_LEN + sec_len];
                        let ntlm = spnego_extract_ntlm(token).unwrap();
                        match rd_u32(&ntlm, 8).unwrap() {
                            1 => {
                                header.status = STATUS_MORE_PROCESSING_REQUIRED;
                                header.session_id = 0xABCD;
                                let challenge = NtlmChallenge {
                                    flags: ntlm_flags::CLIENT_OFFER,
                                    server_challenge,
                                    target_name: "DOMAIN".into(),
                                    target_info: Vec::new(),
                                    target_info_raw: target_info.clone(),
                                };
                                SessionSetupResponse {
                                    session_flags: 0,
                                    security_buffer: spnego_neg_token_resp(&challenge.encode()),
                                }
                                .encode()
                            }
                            3 => {
                                // Verify NTProofStr against known password.
                                let nt = read_sec_buffer(&ntlm, 20).unwrap();
                                let blob = &nt[16..];
                                let client_challenge: [u8; 8] = blob[16..24].try_into().unwrap();
                                let timestamp = u64::from_le_bytes(blob[8..16].try_into().unwrap());
                                let expected = ntlmv2_response(
                                    "alice",
                                    "DOMAIN",
                                    "secret",
                                    &server_challenge,
                                    &client_challenge,
                                    timestamp,
                                    &target_info,
                                );
                                assert_eq!(&nt[..16], &expected.nt_response[..16]);
                                header.session_id = 0xABCD;
                                SessionSetupResponse {
                                    session_flags: 0,
                                    security_buffer: Vec::new(),
                                }
                                .encode()
                            }
                            _ => panic!("unexpected NTLM type"),
                        }
                    }
                    cmd::TREE_CONNECT => {
                        header.tree_id = 5;
                        TreeConnectResponse {
                            share_type: share_type::DISK,
                            share_flags: 0,
                            capabilities: 0,
                            maximal_access: 0x001F_01FF,
                        }
                        .encode()
                    }
                    cmd::CREATE => CreateResponse {
                        oplock_level: 0,
                        create_action: 1,
                        creation_time: 0,
                        last_access_time: 0,
                        last_write_time: 0,
                        change_time: 0,
                        allocation_size: 0,
                        end_of_file: 0,
                        file_attributes: file_attributes::DIRECTORY,
                        file_id: [7; 16],
                    }
                    .encode(),
                    cmd::QUERY_DIRECTORY => {
                        let entries = vec![
                            DirEntry {
                                name: ".".into(),
                                is_dir: true,
                                size: 0,
                                allocation_size: 0,
                                file_attributes: file_attributes::DIRECTORY,
                                creation_time: 0,
                                last_access_time: 0,
                                last_write_time: 0,
                                change_time: 0,
                                file_index: 0,
                                file_id: Some(1),
                            },
                            DirEntry {
                                name: "hello.txt".into(),
                                is_dir: false,
                                size: 5,
                                allocation_size: 4096,
                                file_attributes: file_attributes::ARCHIVE,
                                creation_time: 0,
                                last_access_time: 0,
                                last_write_time: filetime_now(),
                                change_time: 0,
                                file_index: 1,
                                file_id: Some(2),
                            },
                        ];
                        header.status = STATUS_NO_MORE_FILES;
                        encode_query_directory_response(&encode_dir_entries_id_both(&entries))
                    }
                    cmd::CLOSE => {
                        let mut body = vec![0u8; 60];
                        put_u16(&mut body, 0, 60);
                        body
                    }
                    other => panic!("unexpected command {other}"),
                };
                let response = Packet { header, body };
                stream
                    .write_all(&frame_message(&response.encode()))
                    .unwrap();
            }
        });

        let mut client = SmbClient::connect("127.0.0.1", port).unwrap();
        let info = client.negotiate().unwrap();
        assert_eq!(info.dialect, dialect::SMB_3_0_2);
        client
            .session_setup(&NtlmCredentials {
                user: "alice".into(),
                domain: "DOMAIN".into(),
                password: "secret".into(),
                workstation: "WS1".into(),
            })
            .unwrap();
        assert_eq!(client.session_id, 0xABCD);
        let tree = client.tree_connect("\\\\SERVER\\share").unwrap();
        assert_eq!(tree.share_type, share_type::DISK);
        assert_eq!(client.tree_id, 5);
        let entries = client.list("").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "hello.txt");
        assert_eq!(entries[0].size, 5);
        drop(client);
        server.join().unwrap();
    }
}
