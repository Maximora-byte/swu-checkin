use std::fs;
use swu_ocr::assets::verify_sha256;

const MILLION_A: &str = "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0";
const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

#[test]
fn checks_complete_resource_and_strict_hex_encoding() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture-secret-resource");
    fs::write(&path, vec![b'a'; 1_000_000]).unwrap();
    verify_sha256(&path, &MILLION_A.to_ascii_uppercase()).unwrap();
    for invalid in [EMPTY, "broken-fixture-digest", &format!(" {MILLION_A}")] {
        let error = verify_sha256(&path, invalid).unwrap_err();
        let diagnostic = format!("{error} {error:?}");
        assert!(!diagnostic.contains("fixture"));
        assert!(!diagnostic.contains(invalid));
    }
    fs::write(&path, b"").unwrap();
    verify_sha256(&path, EMPTY).unwrap();
    assert!(verify_sha256(dir.path(), EMPTY).is_err());
    assert!(verify_sha256(&dir.path().join("missing"), EMPTY).is_err());
}

#[cfg(unix)]
#[test]
fn rejects_symlinks_and_fifos_without_waiting_for_a_writer() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("empty");
    let link = dir.path().join("link");
    let pipe = dir.path().join("pipe");
    fs::write(&target, b"").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let name = CString::new(pipe.as_os_str().as_bytes()).unwrap();
    // SAFETY: name is a NUL-terminated path inside the test directory.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    assert!(verify_sha256(&link, EMPTY).is_err());
    assert!(verify_sha256(&pipe, EMPTY).is_err());
}
