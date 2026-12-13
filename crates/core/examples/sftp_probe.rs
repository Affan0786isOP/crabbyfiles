//! Manual SFTP interop probe (not part of the test suite).
//!
//! Usage:
//!   sftp_probe <host> <port> <user> <password|key:/path/to/id_ed25519> <remote-dir> [expected-fingerprint]
//!
//! Exercises list/read/write/stat/mkdir/rename/remove/rmdir against
//! a real server (e.g. OpenSSH sshd) and prints PASS lines. The
//! host key is accepted but its fingerprint is printed (and checked
//! against the optional expected value), so a test script can
//! compare it with `ssh-keygen -lf` output.

use crabby_core::sftp::{parse_ed25519_private_key, SftpAuth, SftpClient, SftpOptions};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 6 {
        eprintln!(
            "usage: sftp_probe <host> <port> <user> <password|key:PATH> <remote-dir> [expected-fingerprint]"
        );
        return ExitCode::FAILURE;
    }
    let (host, user, secret, dir) = (&args[1], &args[3], &args[4], &args[5]);
    let port: u16 = args[2].parse().expect("port must be a number");
    let auth = if let Some(path) = secret.strip_prefix("key:") {
        let text = std::fs::read_to_string(path).expect("read private key");
        SftpAuth::PublicKeyEd25519(parse_ed25519_private_key(&text).expect("parse private key"))
    } else {
        SftpAuth::Password(secret.clone())
    };
    let expected = args.get(6).cloned();
    let mut seen_fingerprint = String::new();
    let mut client = match SftpClient::connect(
        host,
        port,
        user,
        &auth,
        &SftpOptions::default(),
        &mut |info| {
            seen_fingerprint = format!("{} {}", info.algorithm, info.fingerprint);
            println!("host key: {} {}", info.algorithm, info.fingerprint);
            true
        },
    ) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("FAIL connect: {e}");
            return ExitCode::FAILURE;
        }
    };
    if let Some(expected) = &expected {
        if !seen_fingerprint.contains(expected.as_str()) {
            eprintln!("FAIL fingerprint mismatch: got {seen_fingerprint}, want {expected}");
            return ExitCode::FAILURE;
        }
        println!("PASS fingerprint matches {expected}");
    }
    println!(
        "connected: sftp v{}, extensions: {:?}",
        client.server_version(),
        client
            .extensions()
            .iter()
            .map(|(n, _)| n.as_str())
            .collect::<Vec<_>>()
    );

    let run = |client: &mut SftpClient| -> Result<(), Box<dyn std::error::Error>> {
        let home = client.canonicalize(".")?;
        println!("PASS canonicalize . -> {home}");
        let entries = client.list(dir)?;
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        println!("PASS list {dir}: {names:?}");

        // Write/read round-trip with a multi-chunk payload.
        let data: Vec<u8> = (0..300_000u32).map(|i| (i % 253) as u8).collect();
        let file = format!("{dir}/crabby-probe.bin");
        client.write_file(&file, &data)?;
        let attrs = client.stat(&file)?;
        assert_eq!(attrs.size, Some(data.len() as u64));
        let back = client.read_file(&file)?;
        assert_eq!(back, data);
        println!("PASS write/stat/read {} bytes", data.len());

        // mkdir + rename (overwrite) + remove + rmdir.
        let sub = format!("{dir}/crabby-probe-dir");
        client.mkdir(&sub)?;
        let moved = format!("{sub}/moved.bin");
        client.write_file(&moved, b"old")?;
        client.rename(&file, &moved)?;
        assert_eq!(client.read_file(&moved)?, data);
        println!("PASS mkdir + rename-overwrite");
        client.remove(&moved)?;
        client.rmdir(&sub)?;
        println!("PASS remove + rmdir");

        // Missing file is a clean status error.
        match client.stat(&format!("{dir}/crabby-probe-missing")) {
            Err(e) => println!("PASS missing file error: {e}"),
            Ok(_) => return Err("stat of missing file succeeded".into()),
        }
        Ok(())
    };
    match run(&mut client) {
        Ok(()) => {
            client.disconnect();
            println!("PASS all probe steps");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("FAIL {e}");
            ExitCode::FAILURE
        }
    }
}
