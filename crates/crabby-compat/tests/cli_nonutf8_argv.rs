//! A non-UTF8 argument is a usage error (rc2), never the
//! `std::env::args()` panic (rc101).

#[cfg(unix)]
#[test]
fn non_utf8_arg_is_usage_error_not_panic() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    use std::process::Command;

    let out = Command::new(env!("CARGO_BIN_EXE_crabby-compat"))
        .arg(OsString::from_vec(vec![0xff, 0xfe]))
        .output()
        .expect("spawn crabby-compat");
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("not valid UTF-8"), "stderr: {stderr}");
    assert!(!stderr.contains("panicked"), "stderr: {stderr}");
}
