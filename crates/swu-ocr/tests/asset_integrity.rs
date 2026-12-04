use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::json;
use sha2::{Digest, Sha256};
use swu_ocr::assets::{find_ocr_dir_with, verify_config_manifest, verify_sha256};
use swu_ocr::{OcrConfig, OcrError, resolve_ocr_config};

const MILLION_A: &str = "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0";
const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn write_prepare_assets_fixture(dir: &Path, model_bytes: &[u8], charset_bytes: &[u8]) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("common_old.onnx"), model_bytes).unwrap();
    fs::write(dir.join("charset.json"), charset_bytes).unwrap();
    let manifest = json!({
        "schema_version": 1,
        "source_package": "ddddocr",
        "source_version": "1.6.1",
        "files": {
            "common_old.onnx": {
                "bytes": model_bytes.len(),
                "sha256": sha256_hex(model_bytes),
            },
            "charset.json": {
                "bytes": charset_bytes.len(),
                "sha256": sha256_hex(charset_bytes),
            }
        }
    });
    fs::write(
        dir.join("ocr-manifest.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
}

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

#[test]
fn exe_dir_parent_ocr_is_discovered_when_env_unset_and_sibling_absent() {
    if env::var_os("SWU_OCR_PARENT_DISCOVERY_CHILD").is_some() {
        let config = resolve_ocr_config().expect("resolve_ocr_config should find ../ocr");
        let exe_dir = env::current_exe().unwrap().parent().unwrap().to_path_buf();
        assert_eq!(
            fs::canonicalize(config.model_path.parent().unwrap()).unwrap(),
            fs::canonicalize(exe_dir.join("..").join("ocr")).unwrap(),
        );
        return;
    }

    let root = tempfile::tempdir().unwrap();
    let bin_dir = root.path().join("bin");
    let parent_ocr_dir = root.path().join("ocr");
    let sibling_ocr_dir = bin_dir.join("ocr");
    let env_ocr_dir = root.path().join("override-ocr");
    fs::create_dir_all(&bin_dir).unwrap();

    let model = b"parent-model-bytes";
    let charset = b"[\"\",\"A\"]\n";
    write_prepare_assets_fixture(&parent_ocr_dir, model, charset);

    let resolved = find_ocr_dir_with(None, Some(&bin_dir)).unwrap();
    assert_eq!(
        fs::canonicalize(&resolved).unwrap(),
        fs::canonicalize(&parent_ocr_dir).unwrap()
    );

    let resolved_blank_env =
        find_ocr_dir_with(Some(OsString::from("   ")), Some(&bin_dir)).unwrap();
    assert_eq!(
        fs::canonicalize(&resolved_blank_env).unwrap(),
        fs::canonicalize(&parent_ocr_dir).unwrap()
    );

    // End-to-end resolve_ocr_config() from <prefix>/bin/<exe> without SWU_OCR_DIR.
    let current_exe = env::current_exe().unwrap();
    let copied_exe = bin_dir.join(current_exe.file_name().unwrap());
    fs::copy(&current_exe, &copied_exe).unwrap();
    let status = Command::new(&copied_exe)
        .args([
            "--exact",
            "exe_dir_parent_ocr_is_discovered_when_env_unset_and_sibling_absent",
        ])
        .env("SWU_OCR_PARENT_DISCOVERY_CHILD", "1")
        .env_remove("SWU_OCR_DIR")
        .env_remove("SWU_OCR_MANIFEST")
        .env_remove("ORT_DYLIB_PATH")
        .status()
        .unwrap();
    assert!(status.success(), "child exe ../ocr discovery failed");

    // <exe_dir>/ocr/ takes precedence over <exe_dir>/../ocr/.
    write_prepare_assets_fixture(&sibling_ocr_dir, model, charset);
    let resolved_sibling = find_ocr_dir_with(None, Some(&bin_dir)).unwrap();
    assert_eq!(
        fs::canonicalize(&resolved_sibling).unwrap(),
        fs::canonicalize(&sibling_ocr_dir).unwrap()
    );

    // Explicit env_dir overrides all exe-relative directories.
    write_prepare_assets_fixture(&env_ocr_dir, model, charset);
    let resolved_env =
        find_ocr_dir_with(Some(env_ocr_dir.as_os_str().to_owned()), Some(&bin_dir)).unwrap();
    assert_eq!(
        fs::canonicalize(&resolved_env).unwrap(),
        fs::canonicalize(&env_ocr_dir).unwrap()
    );
}

#[test]
fn prepare_ocr_assets_manifest_verifies_assets_and_detects_tampering() {
    if let Ok(mode) = env::var("SWU_OCR_MANIFEST_CHILD") {
        let dir = PathBuf::from(env::var_os("SWU_OCR_DIR").unwrap());
        let config = OcrConfig {
            ort_dylib_path: Some(dir.join("codesigned-or-missing-ort.dylib")),
            model_path: dir.join("common_old.onnx"),
            charset_path: dir.join("charset.json"),
        };
        match mode.as_str() {
            "valid" => {
                let resolved = resolve_ocr_config().expect("valid manifest should resolve");
                assert_eq!(resolved.model_path, dir.join("common_old.onnx"));
                assert_eq!(resolved.charset_path, dir.join("charset.json"));
                verify_config_manifest(&config)
                    .expect("verify_config_manifest must accept manifest without libraries key");
            }
            "tampered" => {
                assert_eq!(resolve_ocr_config(), Err(OcrError::AssetIntegrity));
                assert_eq!(
                    verify_config_manifest(&config),
                    Err(OcrError::AssetIntegrity)
                );
            }
            other => panic!("unknown child mode: {other}"),
        }
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let model = b"synthetic-model-bytes";
    let charset = b"[\"\",\"A\",\"7\"]\n";
    write_prepare_assets_fixture(dir.path(), model, charset);

    let exe = env::current_exe().unwrap();
    let run_child = |mode: &str| {
        Command::new(&exe)
            .args([
                "--exact",
                "prepare_ocr_assets_manifest_verifies_assets_and_detects_tampering",
            ])
            .env("SWU_OCR_MANIFEST_CHILD", mode)
            .env("SWU_OCR_DIR", dir.path())
            .env_remove("SWU_OCR_MANIFEST")
            .env_remove("ORT_DYLIB_PATH")
            .status()
            .unwrap()
    };

    assert!(run_child("valid").success(), "valid manifest child failed");

    // Tampered common_old.onnx -> AssetIntegrity.
    fs::write(dir.path().join("common_old.onnx"), b"tampered-model-bytes").unwrap();
    assert!(
        run_child("tampered").success(),
        "tampered model child failed"
    );

    // Restore common_old.onnx, tamper charset.json -> AssetIntegrity.
    fs::write(dir.path().join("common_old.onnx"), model).unwrap();
    fs::write(dir.path().join("charset.json"), b"[\"\",\"Z\"]\n").unwrap();
    assert!(
        run_child("tampered").success(),
        "tampered charset child failed"
    );
}
