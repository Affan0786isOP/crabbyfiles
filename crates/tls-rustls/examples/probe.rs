//! Manual interop probe for the rustls prototype (feature
//! `prototype` only; never part of the shipped app).
//!
//! Usage: `cargo run -p crabby-tls-rustls --features prototype
//! --example probe -- <host> <port> [ca-bundle.pem]`
//!
//! Connects, prints the negotiated version/suite/ALPN, sends a
//! minimal HTTP/1.1 GET, and prints the first response bytes.
//! Without a CA bundle argument it uses the system roots (same
//! discovery as the shipped TLS client); pass a PEM file to trust
//! a local test CA, e.g. against `openssl s_server`.

use crabby_tls_rustls::{client_config, connect, roots_from_pem_bundle, system_roots};
use std::io::{Read, Write};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: probe <host> <port> [ca-bundle.pem]");
        std::process::exit(2);
    }
    let host = &args[1];
    let port: u16 = args[2].parse().expect("port must be a number");
    let roots = if let Some(path) = args.get(3) {
        let pem = std::fs::read(path).expect("read CA bundle");
        let (roots, added, skipped) = roots_from_pem_bundle(&pem);
        eprintln!("roots from {path}: {added} added, {skipped} skipped");
        roots
    } else {
        system_roots().expect("system roots")
    };
    let config = client_config(roots, &[b"http/1.1"]).expect("client config");
    let mut stream = connect(host, port, config).expect("TLS connect");
    println!(
        "connected: version={:?} suite={:?} alpn={:?}",
        stream.protocol_version(),
        stream.cipher_suite(),
        stream
            .alpn_protocol()
            .map(|p| String::from_utf8_lossy(&p).into_owned())
    );
    let request = format!(
        "GET / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nUser-Agent: crabbyfiles-rustls-prototype-probe\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).expect("write");
    let mut response = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                response.extend_from_slice(&buf[..n]);
                if response.len() > 8192 {
                    break;
                }
            }
            Err(e) => {
                eprintln!("read ended: {e}");
                break;
            }
        }
    }
    println!("--- first {} response bytes ---", response.len());
    println!("{}", String::from_utf8_lossy(&response));
}
