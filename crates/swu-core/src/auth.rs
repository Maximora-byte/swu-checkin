use std::fmt;

use crate::status::CheckinStatus;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthFailureReason {
    CredentialRejected,
    CaptchaFailed,
    NetworkError,
    LoginPageChanged,
    OAuthFlowChanged,
    TicketFailed,
    TokenExchangeFailed,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthError {
    pub reason: AuthFailureReason,
}

impl From<AuthFailureReason> for AuthError {
    fn from(reason: AuthFailureReason) -> Self {
        Self { reason }
    }
}

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use AuthFailureReason::*;
        f.write_str(match self.reason {
            CredentialRejected => "校园网账号或密码未通过认证",
            CaptchaFailed => "验证码识别或校验失败",
            NetworkError => "认证服务网络请求失败",
            LoginPageChanged => "登录页面结构与预期不一致",
            OAuthFlowChanged => "OAuth/CAS 认证流程与预期不一致",
            TicketFailed => "认证 ticket 获取或校验失败",
            TokenExchangeFailed => "认证 token 交换或校验失败",
            Unknown => "认证过程发生未知错误",
        })
    }
}

impl std::error::Error for AuthError {}

pub fn auth_failure_status(reason: AuthFailureReason) -> CheckinStatus {
    match reason {
        AuthFailureReason::CredentialRejected | AuthFailureReason::CaptchaFailed => {
            CheckinStatus::LoginFailed
        }
        _ => CheckinStatus::DataError,
    }
}
