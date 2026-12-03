use std::env;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use sha2::{Digest, Sha256};
use swu_core::login::{CaptchaProvider, CaptchaProviderError};
use swu_ocr::{OcrConfig, OcrEngine, OcrError, resolve_ocr_config};

fn encode_solid_png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    let img = DynamicImage::new_luma8(width, height);
    img.write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .expect("encode png");
    bytes
}

fn encode_rgb_png(width: u32, height: u32, color: [u8; 3]) -> Vec<u8> {
    let img = RgbImage::from_pixel(width, height, Rgb(color));
    let mut bytes = Vec::new();
    DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .expect("encode rgb png");
    bytes
}

fn platform_ort_lib_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "onnxruntime.dll"
    } else if cfg!(target_os = "macos") {
        "libonnxruntime.dylib"
    } else {
        "libonnxruntime.so"
    }
}

fn is_ort_loaded_in_process() -> bool {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        let name: Vec<u16> = "onnxruntime.dll\0".encode_utf16().collect();
        // SAFETY: `name` is NUL-terminated UTF-16.
        unsafe { !GetModuleHandleW(name.as_ptr()).is_null() }
    }
    #[cfg(target_os = "linux")]
    {
        fs::read_to_string("/proc/self/maps")
            .map(|maps| maps.contains("libonnxruntime.so"))
            .unwrap_or(false)
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        false
    }
}

fn dummy_config(dir: &Path, ort_name: Option<&str>) -> OcrConfig {
    let model_path = dir.join("common_old.onnx");
    let charset_path = dir.join("charset.json");
    fs::write(&model_path, b"not-an-onnx-model").unwrap();
    fs::write(&charset_path, br#"["","a"]"#).unwrap();
    let ort_dylib_path = ort_name.map(|name| {
        let p = dir.join(name);
        fs::write(&p, b"not-a-shared-library").unwrap();
        p
    });
    OcrConfig {
        ort_dylib_path,
        model_path,
        charset_path,
    }
}

fn run_lazy_probe_child(mode: &str) {
    let valid_png = encode_rgb_png(32, 16, [255, 255, 255]);
    match mode {
        "corrupt" => {
            assert!(!is_ort_loaded_in_process());
            let dir = tempfile::tempdir().unwrap();
            let config = dummy_config(dir.path(), Some(platform_ort_lib_name()));
            let engine = OcrEngine::new(config).expect("new() must not load ORT");
            assert!(!is_ort_loaded_in_process());

            let engine_from_default =
                OcrEngine::from_default_location().expect("from_default_location must be lazy");
            assert!(!is_ort_loaded_in_process());

            assert_eq!(
                engine.classify(b"invalid-image"),
                Err(OcrError::InvalidImage)
            );
            assert!(!is_ort_loaded_in_process());
            assert_eq!(
                engine_from_default.classify(b"invalid-image"),
                Err(OcrError::InvalidImage)
            );
            assert!(!is_ort_loaded_in_process());

            assert_eq!(engine.classify(&valid_png), Err(OcrError::RuntimeLoad));
            assert_eq!(
                engine_from_default.classify(&valid_png),
                Err(OcrError::RuntimeLoad)
            );
        }
        "real" => {
            assert!(!is_ort_loaded_in_process());
            let engine = OcrEngine::from_default_location().expect("real SWU_OCR_DIR must resolve");
            assert!(
                !is_ort_loaded_in_process(),
                "ORT library loaded prematurely by from_default_location()"
            );
            assert_eq!(engine.classify(b"bad"), Err(OcrError::InvalidImage));
            assert!(
                !is_ort_loaded_in_process(),
                "ORT library loaded prematurely before image validation"
            );

            engine
                .classify(&valid_png)
                .expect("first valid classification should load ORT and succeed");
            assert_eq!(env::var("ORT_DISABLE_TELEMETRY").as_deref(), Ok("1"));
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            assert!(
                is_ort_loaded_in_process(),
                "ORT library should be loaded after first valid classify()"
            );
        }
        _ => panic!("unknown child mode"),
    }
}

#[test]
fn ocr_lazy_init_does_not_load_ort_until_classify() {
    if let Ok(mode) = env::var("SWU_OCR_LAZY_CHILD") {
        run_lazy_probe_child(&mode);
        return;
    }

    // In-process check with an invalid/nonexistent ORT path.
    let dir = tempfile::tempdir().unwrap();
    let missing_ort = dir.path().join("missing_onnxruntime_sentinel");
    let config = OcrConfig {
        ort_dylib_path: Some(missing_ort),
        model_path: dir.path().join("common_old.onnx"),
        charset_path: dir.path().join("charset.json"),
    };
    let engine = OcrEngine::new(config).expect("OcrEngine::new must not load ORT or files");
    assert!(engine.retry_on_implausible());
    assert_eq!(engine.classify(b""), Err(OcrError::InvalidImage));
    assert_eq!(engine.solve(b""), Err(CaptchaProviderError));
    assert_eq!(engine.classify(b"bad"), Err(OcrError::InvalidImage));

    let debug_str = format!("{engine:?}");
    assert!(!debug_str.contains("missing_onnxruntime_sentinel"));

    // Clean-process verification that from_default_location() never loads ORT until classify().
    let corrupt_dir = tempfile::tempdir().unwrap();
    let _ = dummy_config(corrupt_dir.path(), Some(platform_ort_lib_name()));
    let exe = env::current_exe().unwrap();
    let status = Command::new(&exe)
        .args(["--exact", "ocr_lazy_init_does_not_load_ort_until_classify"])
        .env("SWU_OCR_LAZY_CHILD", "corrupt")
        .env("SWU_OCR_DIR", corrupt_dir.path())
        .env_remove("ORT_DYLIB_PATH")
        .env_remove("SWU_OCR_MANIFEST")
        .status()
        .unwrap();
    assert!(status.success(), "corrupt child probe failed");

    if env::var_os("SWU_OCR_DIR").is_some_and(|v| !v.is_empty()) {
        let status = Command::new(&exe)
            .args(["--exact", "ocr_lazy_init_does_not_load_ort_until_classify"])
            .env("SWU_OCR_LAZY_CHILD", "real")
            .status()
            .unwrap();
        assert!(status.success(), "real child probe failed");
    }
}

#[test]
fn preprocess_enforces_size_and_pixel_limits() {
    let dir = tempfile::tempdir().unwrap();
    let config = dummy_config(dir.path(), Some(platform_ort_lib_name()));
    let engine = OcrEngine::new(config).unwrap();

    // 1. Empty and corrupted payloads -> InvalidImage (before touching ORT).
    assert_eq!(engine.classify(b""), Err(OcrError::InvalidImage));
    assert_eq!(
        engine.classify(b"not-an-image"),
        Err(OcrError::InvalidImage)
    );

    // 2. Raw size > 1 MiB -> InvalidImage.
    let mut oversized = encode_rgb_png(32, 32, [200, 200, 200]);
    oversized.resize(1024 * 1024 + 1, 0);
    assert_eq!(engine.classify(&oversized), Err(OcrError::InvalidImage));

    // 3. Pixel count > 2_000_000 (compressed PNG well under 1 MiB) -> InvalidImage.
    let too_many_pixels = encode_solid_png(2001, 1000);
    assert!(too_many_pixels.len() < 1024 * 1024);
    assert_eq!(
        engine.classify(&too_many_pixels),
        Err(OcrError::InvalidImage)
    );

    // 4. Pixel count == 2_000_000 -> passes preprocessing and fails at lazy runtime load.
    let exact_limit_pixels = encode_solid_png(2000, 1000);
    assert!(exact_limit_pixels.len() < 1024 * 1024);
    assert_eq!(
        engine.classify(&exact_limit_pixels),
        Err(OcrError::RuntimeLoad)
    );

    // 5. Minimum target_width clamping on very narrow image -> passes preprocessing.
    let narrow = encode_solid_png(1, 200);
    assert_eq!(engine.classify(&narrow), Err(OcrError::RuntimeLoad));

    // 6. Error Display/Debug must not expose sensitive paths or internal details.
    for err in [
        OcrError::AssetNotFound,
        OcrError::AssetIntegrity,
        OcrError::InvalidImage,
        OcrError::RuntimeLoad,
        OcrError::InferenceFailed,
    ] {
        let rendered = format!("{err} {err:?}");
        assert!(!rendered.contains('\\') && !rendered.contains('/'));
        assert!(!rendered.contains(".onnx"));
    }
}

#[test]
fn manifest_verification_detects_tampering_without_loading_ort() {
    let dir = tempfile::tempdir().unwrap();
    let model = dir.path().join("common_old.onnx");
    let charset = dir.path().join("charset.json");
    fs::write(&model, b"synthetic-model-bytes").unwrap();
    fs::write(&charset, br#"["","A"]"#).unwrap();

    let model_hash = format!("{:x}", Sha256::digest(b"synthetic-model-bytes"));
    let charset_hash = format!("{:x}", Sha256::digest(br#"["","A"]"#));
    let manifest_path = dir.path().join("ocr-manifest.json");
    fs::write(
        &manifest_path,
        format!(r#"{{"common_old.onnx":"{model_hash}","charset.json":"{charset_hash}"}}"#),
    )
    .unwrap();

    let config = OcrConfig {
        ort_dylib_path: None,
        model_path: model.clone(),
        charset_path: charset,
    };
    let engine = OcrEngine::new(config).unwrap();

    // Tamper the model and ensure classify catches AssetIntegrity before ORT runs.
    fs::write(&model, b"tampered-model-bytes").unwrap();
    let valid_png = encode_rgb_png(32, 16, [255, 255, 255]);
    assert_eq!(engine.classify(&valid_png), Err(OcrError::AssetIntegrity));

    // Verify resolve_ocr_config obeys SWU_OCR_DIR via subprocess so process env stays isolated.
    let exe = env::current_exe().unwrap();
    if env::var_os("SWU_OCR_RESOLVE_TEST").is_none() {
        let status = Command::new(&exe)
            .args([
                "--exact",
                "manifest_verification_detects_tampering_without_loading_ort",
            ])
            .env("SWU_OCR_RESOLVE_TEST", "1")
            .env("SWU_OCR_DIR", dir.path())
            .env_remove("SWU_OCR_MANIFEST")
            .status()
            .unwrap();
        assert!(status.success());
    } else {
        assert_eq!(resolve_ocr_config(), Err(OcrError::AssetIntegrity));
    }
}

#[test]
fn ocr_matches_python_on_clean_and_noisy_captchas() {
    let Some(ocr_dir_os) = env::var_os("SWU_OCR_DIR").filter(|v| !v.is_empty()) else {
        eprintln!("SWU_OCR_DIR is not set; skipping Python/Rust OCR parity regression.");
        return;
    };
    let ocr_dir = PathBuf::from(ocr_dir_os);
    let cases_path = ocr_dir.join("cases.json");
    assert!(
        cases_path.is_file(),
        "SWU_OCR_DIR is set but missing cases.json at {}",
        cases_path.display()
    );

    let cases_raw = fs::read_to_string(&cases_path).unwrap();
    let cases: serde_json::Value = serde_json::from_str(&cases_raw).unwrap();
    let clean = cases["clean"].as_array().expect("clean cases array");
    let noisy = cases["noisy"].as_array().expect("noisy cases array");
    assert_eq!(clean.len(), 24, "expected exactly 24 clean cases");
    assert_eq!(noisy.len(), 50, "expected exactly 50 noisy cases");

    let first_start = Instant::now();
    let engine = OcrEngine::from_default_location().expect("resolve OCR config");
    assert!(engine.retry_on_implausible());

    let mut clean_matches = 0usize;
    let mut first_classify_ms = None;
    let mut total_first_ms = None;

    for (idx, case) in clean.iter().enumerate() {
        let rel = case["path"].as_str().unwrap();
        let expected = case["expected"].as_str().unwrap();
        let bytes = fs::read(ocr_dir.join(rel)).unwrap();

        let call_start = Instant::now();
        let actual = engine.classify(&bytes).expect("clean classify");
        if idx == 0 {
            first_classify_ms = Some(call_start.elapsed().as_secs_f64() * 1000.0);
            total_first_ms = Some(first_start.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(
                engine.solve(&bytes).unwrap().as_deref(),
                Some(actual.as_str())
            );
        }
        if actual == expected {
            clean_matches += 1;
        } else {
            eprintln!(
                "CLEAN MISMATCH {}: expected={expected:?} actual={actual:?}",
                case["id"].as_str().unwrap_or("?")
            );
        }
    }

    let mut noisy_matches = 0usize;
    for case in noisy {
        let rel = case["path"].as_str().unwrap();
        let expected = case["expected"].as_str().unwrap();
        let bytes = fs::read(ocr_dir.join(rel)).unwrap();
        let actual = engine.classify(&bytes).expect("noisy classify");
        if actual == expected {
            noisy_matches += 1;
        } else {
            eprintln!(
                "NOISY MISMATCH {} ({}/{} {}x{}): expected={expected:?} actual={actual:?}",
                case["id"].as_str().unwrap_or("?"),
                case["mode"].as_str().unwrap_or("?"),
                case["format"].as_str().unwrap_or("?"),
                case["width"].as_u64().unwrap_or(0),
                case["height"].as_u64().unwrap_or(0),
            );
        }
    }

    let clean_pct = (clean_matches as f64) * 100.0 / (clean.len() as f64);
    let noisy_pct = (noisy_matches as f64) * 100.0 / (noisy.len() as f64);
    println!(
        "OCR parity summary: first_classify_ms={:.2}ms (incl_resolve={:.2}ms), clean={}/{} ({:.1}%), noisy={}/{} ({:.1}%)",
        first_classify_ms.unwrap_or(0.0),
        total_first_ms.unwrap_or(0.0),
        clean_matches,
        clean.len(),
        clean_pct,
        noisy_matches,
        noisy.len(),
        noisy_pct,
    );

    assert_eq!(
        clean_matches,
        clean.len(),
        "clean captcha parity must be 100%"
    );
    assert!(
        noisy_matches * 100 >= 98 * noisy.len(),
        "noisy captcha parity {noisy_matches}/{} ({noisy_pct:.1}%) is below 98%",
        noisy.len()
    );
}
