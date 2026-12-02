use swu_core::auth::{AuthError, AuthFailureReason, auth_failure_status};
use swu_core::login::manual_captcha;
use swu_core::status::CheckinStatus;

#[test]
fn challenges_require_an_explicit_answer_and_bounded_image() {
    assert!(manual_captcha(&[], |_| panic!("empty image reached provider")).is_err());
    assert!(
        manual_captcha(&vec![0; 1_048_577], |_| panic!(
            "oversize image reached provider"
        ))
        .is_err()
    );
    for invalid in [None, Some(""), Some("a1"), Some("ABC "), Some("Ａ１Ｂ")] {
        assert!(manual_captcha(&[1], |_| invalid.map(str::to_owned)).is_err());
    }
    assert_eq!(manual_captcha(&[1], |_| Some("a12".into())).unwrap(), "a12");
}

#[test]
fn auth_fails_with_closed_messages() {
    let error = AuthError::from(AuthFailureReason::NetworkError);
    assert_eq!(error.to_string(), "认证服务网络请求失败");
    assert_eq!(auth_failure_status(error.reason), CheckinStatus::DataError);
    assert_eq!(
        auth_failure_status(AuthFailureReason::CaptchaFailed),
        CheckinStatus::LoginFailed
    );
}
