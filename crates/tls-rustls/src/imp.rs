//! The actual prototype wiring, compiled only with
//! `--features prototype`. See the crate docs for why this is
//! quarantined and must not carry real traffic yet.

use foundation::tls_client::{pem_blocks, RootStore};
use rustls::client::ClientConnection;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::{
    ClientConfig, RootCertStore, ServerConfig, StreamOwned, SupportedCipherSuite,
    SupportedProtocolVersion,
};
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Rustls(rustls::Error),
    Invalid(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "tls prototype io error: {e}"),
            Error::Rustls(e) => write!(f, "tls prototype rustls error: {e}"),
            Error::Invalid(m) => write!(f, "tls prototype invalid input: {m}"),
        }
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}
impl From<rustls::Error> for Error {
    fn from(e: rustls::Error) -> Self {
        Error::Rustls(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// The pure-Rust CryptoProvider under evaluation:
/// `rustls-rustcrypto` over RustCrypto/dalek primitives, with one
/// deliberate change from its defaults — TLS 1.3 suites are offered
/// before TLS 1.2 suites (upstream lists TLS 1.2 first). Only
/// ECDHE + AEAD suites exist in the provider at all; there is no
/// RSA key exchange, no CBC, no static DH to accidentally enable.
/// Key-exchange groups are X25519, secp256r1, secp384r1 (no
/// post-quantum hybrid — see docs/RUSTLS_PROTOTYPE.md).
pub fn provider() -> CryptoProvider {
    let mut provider = rustls_rustcrypto::provider();
    provider.cipher_suites.sort_by_key(|suite| match suite {
        SupportedCipherSuite::Tls13(_) => 0,
        SupportedCipherSuite::Tls12(_) => 1,
    });
    provider
}

/// Build a rustls root store from a PEM bundle. Returns the store
/// plus (added, skipped) counts; unparseable blocks are skipped,
/// mirroring `foundation::tls_client::RootStore::add_pem_bundle`.
pub fn roots_from_pem_bundle(pem: &[u8]) -> (RootCertStore, usize, usize) {
    let mut roots = RootCertStore::empty();
    let (mut added, mut skipped) = (0, 0);
    for der in pem_blocks(pem, "CERTIFICATE") {
        match roots.add(CertificateDer::from(der)) {
            Ok(()) => added += 1,
            Err(_) => skipped += 1,
        }
    }
    (roots, added, skipped)
}

/// Convert our own TLS client's root store, so the prototype trusts
/// exactly the same anchors as the shipped path (parity is the
/// point of the evaluation).
pub fn roots_from_foundation(store: &RootStore) -> (RootCertStore, usize, usize) {
    let mut roots = RootCertStore::empty();
    let (mut added, mut skipped) = (0, 0);
    for cert in store.certificates() {
        match roots.add(CertificateDer::from(cert.raw.clone())) {
            Ok(()) => added += 1,
            Err(_) => skipped += 1,
        }
    }
    (roots, added, skipped)
}

/// System roots via the same bundle discovery as the shipped TLS
/// client (`$SSL_CERT_FILE`, then well-known Unix paths). Known
/// gap, inherited from the shipped path and recorded as a step-2
/// blocker: no Windows/macOS native root-store loading yet.
pub fn system_roots() -> Result<RootCertStore> {
    let store =
        RootStore::from_system().map_err(|e| Error::Invalid(format!("system root bundle: {e}")))?;
    let (roots, added, _skipped) = roots_from_foundation(&store);
    if added == 0 {
        return Err(Error::Invalid(
            "system root bundle contained no usable certificates".into(),
        ));
    }
    Ok(roots)
}

/// Client config: TLS 1.3 + TLS 1.2 (in that preference order),
/// certificate verification by rustls-webpki against `roots`, no
/// client authentication, optional ALPN protocol list.
pub fn client_config(roots: RootCertStore, alpn: &[&[u8]]) -> Result<Arc<ClientConfig>> {
    client_config_with_versions(
        roots,
        alpn,
        &[&rustls::version::TLS13, &rustls::version::TLS12],
    )
}

/// [`client_config`] with an explicit protocol-version list, for
/// interop tests that pin TLS 1.2 or TLS 1.3.
pub fn client_config_with_versions(
    roots: RootCertStore,
    alpn: &[&[u8]],
    versions: &[&'static SupportedProtocolVersion],
) -> Result<Arc<ClientConfig>> {
    let mut config = ClientConfig::builder_with_provider(Arc::new(provider()))
        .with_protocol_versions(versions)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    Ok(Arc::new(config))
}

/// Server config from PEM cert chain + PKCS#8/SEC1/PKCS#1 key.
/// Exists for loopback interop tests and the probe example;
/// CrabbyFiles is not a TLS server and this is not a product API.
pub fn server_config_from_pem(
    cert_chain_pem: &[u8],
    key_pem: &[u8],
    versions: &[&'static SupportedProtocolVersion],
) -> Result<Arc<ServerConfig>> {
    let certs: Vec<CertificateDer<'static>> = pem_blocks(cert_chain_pem, "CERTIFICATE")
        .into_iter()
        .map(CertificateDer::from)
        .collect();
    if certs.is_empty() {
        return Err(Error::Invalid("no CERTIFICATE blocks in cert PEM".into()));
    }
    let key = ["PRIVATE KEY", "EC PRIVATE KEY", "RSA PRIVATE KEY"]
        .iter()
        .find_map(|label| pem_blocks(key_pem, label).into_iter().next())
        .ok_or_else(|| Error::Invalid("no private key block in key PEM".into()))?;
    let config = ServerConfig::builder_with_provider(Arc::new(provider()))
        .with_protocol_versions(versions)?
        .with_no_client_auth()
        .with_single_cert(
            certs,
            PrivateKeyDer::try_from(key).map_err(|e| Error::Invalid(e.to_string()))?,
        )?;
    Ok(Arc::new(config))
}

/// A connected prototype TLS stream. Read/Write like the shipped
/// `foundation::tls_client::TlsStream`, plus negotiated-parameter
/// accessors for evaluation reporting.
pub struct PrototypeTlsStream {
    inner: StreamOwned<ClientConnection, TcpStream>,
}

impl PrototypeTlsStream {
    /// Negotiated protocol version name ("TLSv1.3" / "TLSv1.2").
    pub fn protocol_version(&self) -> Option<String> {
        self.inner.conn.protocol_version().map(|v| format!("{v:?}"))
    }

    /// Negotiated cipher suite name, e.g. `TLS13_AES_256_GCM_SHA384`.
    pub fn cipher_suite(&self) -> Option<String> {
        self.inner
            .conn
            .negotiated_cipher_suite()
            .map(|s| format!("{:?}", s.suite()))
    }

    /// Negotiated ALPN protocol, if any.
    pub fn alpn_protocol(&self) -> Option<Vec<u8>> {
        self.inner.conn.alpn_protocol().map(|p| p.to_vec())
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.inner.sock.set_read_timeout(timeout)
    }

    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.inner.sock.set_write_timeout(timeout)
    }
}

impl Read for PrototypeTlsStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl Write for PrototypeTlsStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// TCP-connect to `host:port` and complete the TLS handshake
/// (SNI + hostname verification against `host`). The handshake is
/// driven to completion before returning, so certificate and
/// protocol failures surface here, not on first read.
pub fn connect(host: &str, port: u16, config: Arc<ClientConfig>) -> Result<PrototypeTlsStream> {
    // Try every resolved address (localhost may resolve to ::1
    // first while the server listens on 127.0.0.1 only).
    let mut last_err: Option<io::Error> = None;
    let mut sock = None;
    for addr in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, Duration::from_secs(15)) {
            Ok(s) => {
                sock = Some(s);
                break;
            }
            Err(e) => last_err = Some(e),
        }
    }
    let sock = sock.ok_or_else(|| {
        Error::Io(last_err.unwrap_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, format!("cannot resolve {host}"))
        }))
    })?;
    sock.set_read_timeout(Some(Duration::from_secs(15)))?;
    sock.set_write_timeout(Some(Duration::from_secs(15)))?;
    let server_name = ServerName::try_from(host.to_string())
        .map_err(|_| Error::Invalid(format!("invalid server name: {host}")))?;
    let conn = ClientConnection::new(config, server_name)?;
    let mut stream = PrototypeTlsStream {
        inner: StreamOwned::new(conn, sock),
    };
    // Drive the handshake to completion (including peer
    // verification) before handing the stream to the caller, so
    // failures surface here. Timeouts surface as io errors.
    while stream.inner.conn.is_handshaking() {
        stream
            .inner
            .conn
            .complete_io(&mut stream.inner.sock)
            .map_err(Error::Io)?;
    }
    Ok(stream)
}
