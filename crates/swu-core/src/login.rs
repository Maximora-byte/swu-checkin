use crate::auth::{AuthError, AuthFailureReason};

pub fn is_plausible_captcha(value: &str) -> bool {
    value.len() >= 3 && value.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Ask the caller's user interface once. Cancellation ends this challenge.
pub fn manual_captcha(
    image: &[u8],
    prompt: impl FnOnce(&[u8]) -> Option<String>,
) -> Result<String, AuthError> {
    if image.is_empty() || image.len() > 1024 * 1024 {
        return Err(AuthFailureReason::CaptchaFailed.into());
    }
    prompt(image)
        .filter(|value| is_plausible_captcha(value))
        .ok_or_else(|| AuthFailureReason::CaptchaFailed.into())
}
