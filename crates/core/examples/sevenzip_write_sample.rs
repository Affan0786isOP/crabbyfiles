//! Manual 7z writer interop sample (not part of the test suite).
//!
//! Usage:
//!   sevenzip_write_sample <copy|deflate|lzma> <output.7z>
//!
//! Writes a small deterministic archive (hello.txt, dir/data.bin,
//! empty.txt, and a docs/ directory, with fixed mtimes) through
//! [`SevenZipWriter`] so a third-party reader (py7zr, 7-Zip,
//! libarchive) can be pointed at the result to prove it opens
//! Crabby-written 7z. Verified 2026-12-16 with py7zr 1.1.4 for
//! all three coders; see docs/CORE_SUITE_GAPS.md.

use crabby_core::sevenzip::{SevenZipCoder, SevenZipWriter};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        eprintln!("usage: sevenzip_write_sample <copy|deflate|lzma> <output.7z>");
        return ExitCode::FAILURE;
    }
    let coder = match args[1].as_str() {
        "copy" => SevenZipCoder::Copy,
        "deflate" => SevenZipCoder::Deflate,
        "lzma" => SevenZipCoder::Lzma,
        other => {
            eprintln!("unknown coder {other:?} (expected copy|deflate|lzma)");
            return ExitCode::FAILURE;
        }
    };
    let mut writer = SevenZipWriter::new();
    writer.add_file_with_mtime(
        "hello.txt",
        &b"Crabby-written 7z interop sample for third-party readers.\n".repeat(8),
        Some(1_700_000_000),
    );
    writer.add_file_with_mtime(
        "dir/data.bin",
        &(0..256).map(|i| i as u8).collect::<Vec<_>>().repeat(2),
        Some(1_700_000_000),
    );
    writer.add_file_with_mtime("empty.txt", b"", Some(1_700_000_000));
    writer.add_dir_with_mtime("docs", Some(1_700_000_000));
    let bytes = writer.finish_with_coder(coder);
    if let Err(e) = std::fs::write(&args[2], &bytes) {
        eprintln!("write {}: {e}", args[2]);
        return ExitCode::FAILURE;
    }
    println!("wrote {} ({} bytes)", args[2], bytes.len());
    ExitCode::SUCCESS
}
