//! Optional lazy-loaded local OCR inference engine backed by ONNX Runtime.

pub mod assets;
pub mod preprocess;

use std::ffi::{CStr, OsStr};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once, OnceLock};

use ort::session::Session;
use ort::value::TensorRef;
use swu_core::login::{CaptchaProvider, CaptchaProviderError};

pub use assets::{OcrConfig, resolve_ocr_config};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OcrError {
    AssetNotFound,
    AssetIntegrity,
    InvalidImage,
    RuntimeLoad,
    InferenceFailed,
}

impl fmt::Display for OcrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::AssetNotFound => "OCR 模型或字符表资源未找到。",
            Self::AssetIntegrity => "OCR 本地资源完整性校验失败。",
            Self::InvalidImage => "验证码图片格式无效或超出大小限制。",
            Self::RuntimeLoad => "OCR 推理运行时加载失败。",
            Self::InferenceFailed => "OCR 推理执行失败。",
        };
        f.write_str(message)
    }
}

impl std::error::Error for OcrError {}

struct LoadedRuntime {
    session: Mutex<Session>,
    charset: Vec<String>,
    input_name: String,
}

/// Thread-safe captcha OCR engine that defers loading ONNX Runtime until first inference.
pub struct OcrEngine {
    config: OcrConfig,
    runtime: OnceLock<Result<LoadedRuntime, OcrError>>,
}

impl fmt::Debug for OcrEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OcrEngine")
            .field("initialized", &self.runtime.get().is_some())
            .finish_non_exhaustive()
    }
}

impl OcrEngine {
    /// Construct an [`OcrEngine`] without loading the ONNX Runtime dynamic library or model.
    pub fn new(config: OcrConfig) -> Result<Self, OcrError> {
        Ok(Self {
            config,
            runtime: OnceLock::new(),
        })
    }

    /// Resolve default OCR asset locations without loading the ONNX Runtime dynamic library.
    pub fn from_default_location() -> Result<Self, OcrError> {
        let config = resolve_ocr_config()?;
        Self::new(config)
    }

    /// Preprocess `image_bytes`, lazily initialize ONNX Runtime on first call, and decode CTC text.
    pub fn classify(&self, image_bytes: &[u8]) -> Result<String, OcrError> {
        let preprocessed = preprocess::preprocess_image(image_bytes)?;
        let runtime = self
            .runtime
            .get_or_init(|| load_runtime(&self.config))
            .as_ref()
            .map_err(|err| *err)?;

        let input_tensor = TensorRef::from_array_view((
            [
                1usize,
                1,
                preprocess::TARGET_HEIGHT as usize,
                preprocessed.width as usize,
            ],
            preprocessed.data.as_slice(),
        ))
        .map_err(|_| OcrError::InferenceFailed)?;

        let mut session = runtime
            .session
            .lock()
            .map_err(|_| OcrError::InferenceFailed)?;
        let outputs = session
            .run(ort::inputs![runtime.input_name.as_str() => input_tensor])
            .map_err(|_| OcrError::InferenceFailed)?;
        if outputs.len() == 0 {
            return Err(OcrError::InferenceFailed);
        }

        let (shape, logits) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|_| OcrError::InferenceFailed)?;
        decode_ctc_greedy(shape, logits, &runtime.charset)
    }
}

impl CaptchaProvider for OcrEngine {
    fn solve(&self, image_bytes: &[u8]) -> Result<Option<String>, CaptchaProviderError> {
        self.classify(image_bytes)
            .map(Some)
            .map_err(|_| CaptchaProviderError)
    }

    fn retry_on_implausible(&self) -> bool {
        true
    }
}

fn disable_ort_telemetry_once() {
    static TELEMETRY_ENV_ONCE: Once = Once::new();
    TELEMETRY_ENV_ONCE.call_once(|| {
        if std::env::var_os("ORT_DISABLE_TELEMETRY").as_deref() != Some(OsStr::new("1")) {
            // SAFETY: Called once inside `Once::call_once` before ONNX Runtime initialization
            // so ORT reads `ORT_DISABLE_TELEMETRY=1` on startup and never persists telemetry.
            unsafe {
                std::env::set_var("ORT_DISABLE_TELEMETRY", "1");
            }
        }
    });
}

fn load_runtime(config: &OcrConfig) -> Result<LoadedRuntime, OcrError> {
    assets::verify_config_manifest(config)?;

    let model_bytes = assets::read_regular_bytes(&config.model_path, assets::MAX_MODEL_BYTES)?;
    let charset_bytes =
        assets::read_regular_bytes(&config.charset_path, assets::MAX_CHARSET_BYTES)?;
    let charset: Vec<String> =
        serde_json::from_slice(&charset_bytes).map_err(|_| OcrError::AssetIntegrity)?;
    if charset.is_empty() {
        return Err(OcrError::AssetIntegrity);
    }

    disable_ort_telemetry_once();

    let dylib_path = config
        .ort_dylib_path
        .clone()
        .or_else(|| assets::trimmed_env_var("ORT_DYLIB_PATH").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(assets::platform_ort_dylib_name()));
    let resolved_dylib = prevalidate_ort_dylib(&dylib_path)?;

    let env_builder = ort::init_from(&resolved_dylib).map_err(|_| OcrError::RuntimeLoad)?;
    let _ = env_builder.with_telemetry(false).commit();

    let builder = Session::builder().map_err(|_| OcrError::RuntimeLoad)?;
    let mut builder = builder
        .with_intra_threads(1)
        .map_err(|_| OcrError::RuntimeLoad)?;
    let session = builder
        .commit_from_memory(&model_bytes)
        .map_err(|_| OcrError::RuntimeLoad)?;

    if session.outputs().is_empty() {
        return Err(OcrError::RuntimeLoad);
    }
    let input_name = session
        .inputs()
        .first()
        .map(|outlet| outlet.name().to_owned())
        .unwrap_or_else(|| "input1".to_owned());

    Ok(LoadedRuntime {
        session: Mutex::new(session),
        charset,
        input_name,
    })
}

fn decode_ctc_greedy(
    shape: &[i64],
    logits: &[f32],
    charset: &[String],
) -> Result<String, OcrError> {
    let (seq_len, num_classes) = match shape {
        [d0, d1, d2] => {
            let d0 = usize::try_from(*d0).map_err(|_| OcrError::InferenceFailed)?;
            let d1 = usize::try_from(*d1).map_err(|_| OcrError::InferenceFailed)?;
            let d2 = usize::try_from(*d2).map_err(|_| OcrError::InferenceFailed)?;
            if d2 == 0 {
                return Err(OcrError::InferenceFailed);
            }
            if d1 == 1 {
                (d0, d2)
            } else if d0 == 1 {
                (d1, d2)
            } else {
                return Err(OcrError::InferenceFailed);
            }
        }
        [d0, d1] => {
            let d0 = usize::try_from(*d0).map_err(|_| OcrError::InferenceFailed)?;
            let d1 = usize::try_from(*d1).map_err(|_| OcrError::InferenceFailed)?;
            if d1 == 0 {
                return Err(OcrError::InferenceFailed);
            }
            (d0, d1)
        }
        _ => return Err(OcrError::InferenceFailed),
    };

    let expected = seq_len
        .checked_mul(num_classes)
        .ok_or(OcrError::InferenceFailed)?;
    if logits.len() != expected {
        return Err(OcrError::InferenceFailed);
    }

    let mut prev_idx: Option<usize> = None;
    let mut text = String::new();
    for step in logits.chunks_exact(num_classes) {
        let idx = argmax_step(step)?;
        if prev_idx != Some(idx)
            && idx != 0
            && let Some(ch) = charset.get(idx)
        {
            text.push_str(ch);
        }
        prev_idx = Some(idx);
    }
    Ok(text)
}

fn argmax_step(scores: &[f32]) -> Result<usize, OcrError> {
    let mut best_idx = 0usize;
    let mut best_val = *scores.first().ok_or(OcrError::InferenceFailed)?;
    if best_val.is_nan() {
        return Err(OcrError::InferenceFailed);
    }
    for (idx, &val) in scores.iter().enumerate().skip(1) {
        if val.is_nan() {
            return Err(OcrError::InferenceFailed);
        }
        if val > best_val {
            best_val = val;
            best_idx = idx;
        }
    }
    Ok(best_idx)
}

/// Validate the ORT dynamic library and `OrtGetApiBase` before calling `ort::init_from`.
///
/// `ort 2.0.0-rc.12` calls `ort::api()` while formatting `Error` on failed dynamic loads,
/// which re-enters `G_ORT_LIB`'s internal `OnceLock` and deadlocks the caller.
fn prevalidate_ort_dylib(dylib_path: &Path) -> Result<PathBuf, OcrError> {
    let resolved = if dylib_path.is_absolute() {
        dylib_path.to_path_buf()
    } else if let Some(rel) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(dylib_path)))
        .filter(|candidate| candidate.exists())
    {
        rel
    } else {
        dylib_path.to_path_buf()
    };

    // SAFETY: Loading a dynamic library executes OS loader initialization for the verified path.
    let lib = unsafe { libloading::Library::new(&resolved) }.map_err(|_| OcrError::RuntimeLoad)?;
    // SAFETY: `OrtGetApiBase` is the standard zero-arg entry point exported by ONNX Runtime.
    let base_getter: libloading::Symbol<'_, unsafe extern "C" fn() -> *const ort::sys::OrtApiBase> =
        unsafe { lib.get(b"OrtGetApiBase") }.map_err(|_| OcrError::RuntimeLoad)?;
    // SAFETY: Calling the exported `OrtGetApiBase` entry point returns a static pointer or null.
    let base = unsafe { base_getter() };
    if base.is_null() {
        return Err(OcrError::RuntimeLoad);
    }
    // SAFETY: `base` is non-null and points to a valid `OrtApiBase` table returned by ORT.
    let version_ptr = unsafe { ((*base).GetVersionString)() };
    if version_ptr.is_null() {
        return Err(OcrError::RuntimeLoad);
    }
    // SAFETY: `GetVersionString` returns a NUL-terminated static C string.
    let version = unsafe { CStr::from_ptr(version_ptr) }.to_string_lossy();
    let minor = version
        .split('.')
        .nth(1)
        .and_then(|part| part.parse::<u32>().ok())
        .unwrap_or(0);
    if minor < ort::MINOR_VERSION {
        return Err(OcrError::RuntimeLoad);
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctc_greedy_decoding_handles_both_batch_layouts_blanks_and_repeats() {
        let charset = vec![
            String::new(),
            "A".to_owned(),
            "B".to_owned(),
            "7".to_owned(),
        ];
        // Sequence indices: [1, 1, 0, 1, 2, 2, 0, 3] => "AABB"? No: [1,1]->A, 0->blank, 1->A, [2,2]->B, 0->blank, 3->7 => "AAB7"
        let steps: &[[f32; 4]] = &[
            [0.1, 0.9, 0.0, 0.0],
            [0.1, 0.8, 0.0, 0.0],
            [0.9, 0.1, 0.0, 0.0],
            [0.1, 0.7, 0.0, 0.0],
            [0.1, 0.0, 0.8, 0.0],
            [0.1, 0.0, 0.9, 0.0],
            [0.9, 0.0, 0.1, 0.0],
            [0.1, 0.0, 0.0, 0.8],
        ];
        let flat: Vec<f32> = steps.iter().flat_map(|row| row.iter().copied()).collect();

        assert_eq!(
            decode_ctc_greedy(&[8, 1, 4], &flat, &charset),
            Ok("AAB7".to_owned())
        );
        assert_eq!(
            decode_ctc_greedy(&[1, 8, 4], &flat, &charset),
            Ok("AAB7".to_owned())
        );
        assert_eq!(
            decode_ctc_greedy(&[8, 4], &flat, &charset),
            Ok("AAB7".to_owned())
        );
        assert_eq!(
            decode_ctc_greedy(&[2, 4, 4], &flat, &charset),
            Err(OcrError::InferenceFailed)
        );
    }
}
