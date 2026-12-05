//! Closed desktop error vocabulary; never accept unreviewed error text.

use std::fmt;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DesktopErrorCode {
    MacosRequired,
    KeychainUnavailable,
    KeychainCancelled,
    KeychainLocked,
    KeychainAccessDenied,
    KeychainInvalidData,
    KeychainOperationFailed,
    WindowsRequired,
    TaskIdentityMissing,
    CredentialsEmpty,
    ScheduleActive,
    CredentialSaveFailed,
    CredentialLoadFailed,
    ReadonlyEnabled,
    TaskWindowsRequired,
    ConfigDamaged,
    ConfigInvalid,
    ScheduleModeInvalid,
    TaskDisableFailed,
    ModeRequired,
    FrozenRequired,
    SavedCredentialsRequired,
    DiagnosisFailed,
    LegacyTaskExists,
    UserIdentityFailed,
    TaskStateUncertain,
    TaskQueryFailed,
    TaskCreateFailed,
    SessionImportRejected,
    SessionStoreFailed,
    SessionClearFailed,
    QrLoginExpired,
    QrLoginCancelled,
    QrLoginFailed,
}

impl DesktopErrorCode {
    pub const ALL: [Self; 34] = [
        Self::MacosRequired,
        Self::KeychainUnavailable,
        Self::KeychainCancelled,
        Self::KeychainLocked,
        Self::KeychainAccessDenied,
        Self::KeychainInvalidData,
        Self::KeychainOperationFailed,
        Self::WindowsRequired,
        Self::TaskIdentityMissing,
        Self::CredentialsEmpty,
        Self::ScheduleActive,
        Self::CredentialSaveFailed,
        Self::CredentialLoadFailed,
        Self::ReadonlyEnabled,
        Self::TaskWindowsRequired,
        Self::ConfigDamaged,
        Self::ConfigInvalid,
        Self::ScheduleModeInvalid,
        Self::TaskDisableFailed,
        Self::ModeRequired,
        Self::FrozenRequired,
        Self::SavedCredentialsRequired,
        Self::DiagnosisFailed,
        Self::LegacyTaskExists,
        Self::UserIdentityFailed,
        Self::TaskStateUncertain,
        Self::TaskQueryFailed,
        Self::TaskCreateFailed,
        Self::SessionImportRejected,
        Self::SessionStoreFailed,
        Self::SessionClearFailed,
        Self::QrLoginExpired,
        Self::QrLoginCancelled,
        Self::QrLoginFailed,
    ];

    pub const fn code(self) -> &'static str {
        match self {
            Self::MacosRequired => "macos_required",
            Self::KeychainUnavailable => "keychain_unavailable",
            Self::KeychainCancelled => "keychain_cancelled",
            Self::KeychainLocked => "keychain_locked",
            Self::KeychainAccessDenied => "keychain_access_denied",
            Self::KeychainInvalidData => "keychain_invalid_data",
            Self::KeychainOperationFailed => "keychain_operation_failed",
            Self::WindowsRequired => "windows_required",
            Self::TaskIdentityMissing => "task_identity_missing",
            Self::CredentialsEmpty => "credentials_empty",
            Self::ScheduleActive => "schedule_active",
            Self::CredentialSaveFailed => "credential_save_failed",
            Self::CredentialLoadFailed => "credential_load_failed",
            Self::ReadonlyEnabled => "readonly_enabled",
            Self::TaskWindowsRequired => "task_windows_required",
            Self::ConfigDamaged => "config_damaged",
            Self::ConfigInvalid => "config_invalid",
            Self::ScheduleModeInvalid => "schedule_mode_invalid",
            Self::TaskDisableFailed => "task_disable_failed",
            Self::ModeRequired => "mode_required",
            Self::FrozenRequired => "frozen_required",
            Self::SavedCredentialsRequired => "saved_credentials_required",
            Self::DiagnosisFailed => "diagnosis_failed",
            Self::LegacyTaskExists => "legacy_task_exists",
            Self::UserIdentityFailed => "user_identity_failed",
            Self::TaskStateUncertain => "task_state_uncertain",
            Self::TaskQueryFailed => "task_query_failed",
            Self::TaskCreateFailed => "task_create_failed",
            Self::SessionImportRejected => "session_import_rejected",
            Self::SessionStoreFailed => "session_store_failed",
            Self::SessionClearFailed => "session_clear_failed",
            Self::QrLoginExpired => "qr_login_expired",
            Self::QrLoginCancelled => "qr_login_cancelled",
            Self::QrLoginFailed => "qr_login_failed",
        }
    }

    pub const fn message(self) -> &'static str {
        match self {
            Self::MacosRequired => "此预览版需要 macOS 和有效的本地用户目录。",
            Self::KeychainUnavailable => {
                "钥匙串不可用；账号未改存为明文。您仍可仅在本次窗口输入账号使用。"
            }
            Self::KeychainCancelled => "已取消钥匙串操作；未执行签到。",
            Self::KeychainLocked => "钥匙串已锁定；请在 macOS 解锁后按需重试。",
            Self::KeychainAccessDenied => "钥匙串访问未获允许；未读取或以明文保存账号。",
            Self::KeychainInvalidData => "钥匙串中本应用的账号数据无效，请清除后重新保存。",
            Self::KeychainOperationFailed => "钥匙串操作未能确认成功，请检查 macOS 钥匙串后重试。",
            Self::WindowsRequired => "桌面版需要 Windows 10/11 和有效的本地用户目录。",
            Self::TaskIdentityMissing => "计划任务缺少程序路径或用户身份。",
            Self::CredentialsEmpty => "账号和密码不能为空。",
            Self::ScheduleActive => "请先关闭定时任务，再修改已保存账号，修改后重新检测并启用。",
            Self::CredentialSaveFailed => "无法安全保存凭据；请检查本地用户目录与 Windows DPAPI。",
            Self::CredentialLoadFailed => {
                "保存的凭据无法解密或已损坏，请在此 Windows 用户下重新保存。"
            }
            Self::ReadonlyEnabled => "只读安全开关已启用，不能正式签到。",
            Self::TaskWindowsRequired => "计划任务仅支持 Windows。",
            Self::ConfigDamaged => "定时配置已损坏，请重新设置。",
            Self::ConfigInvalid => "定时配置格式无效，请重新设置。",
            Self::ScheduleModeInvalid => "定时模式无效，请关闭后重新设置。",
            Self::TaskDisableFailed => "无法停用计划任务，请在 Windows 任务计划程序检查。",
            Self::ModeRequired => "请选择有效的定时模式。",
            Self::FrozenRequired => "请使用安装版启用定时任务，开发目录可能移动。",
            Self::SavedCredentialsRequired => "启用定时前请先保存并检测账号。",
            Self::DiagnosisFailed => "保存账号的只读检测未通过，未启用计划任务。",
            Self::LegacyTaskExists => {
                "发现旧版 SWUCheckin-Daily 任务，请先在任务计划程序删除旧任务登记（保留账号配置），避免两套定时同时运行。"
            }
            Self::UserIdentityFailed => "无法确认 Windows 用户身份。",
            Self::TaskStateUncertain => {
                "计划任务最终状态无法确认，请检查任务计划程序后重新打开应用。"
            }
            Self::TaskQueryFailed => "无法确认计划任务状态",
            Self::TaskCreateFailed => "计划任务创建失败，请检查当前用户的任务计划权限。",
            Self::SessionImportRejected => "认证令牌或 Cookie 验证失败，请确认有效且属于所填学号。",
            Self::SessionStoreFailed => "已验证学号，但无法安全保存认证令牌。",
            Self::SessionClearFailed => "无法清除当前保存的临时认证令牌。",
            Self::QrLoginExpired => "二维码或会话状态已过期，请刷新后重新扫码。",
            Self::QrLoginCancelled => "已取消钉钉扫码登录。",
            Self::QrLoginFailed => "钉钉扫码登录失败，请检查网络或改用其他方式。",
        }
    }
}

impl fmt::Display for DesktopErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DesktopError {
    pub code: DesktopErrorCode,
}

impl DesktopError {
    pub const fn new(code: DesktopErrorCode) -> Self {
        Self { code }
    }

    pub const fn code(self) -> DesktopErrorCode {
        self.code
    }

    pub const fn message(self) -> &'static str {
        self.code.message()
    }
}

impl From<DesktopErrorCode> for DesktopError {
    fn from(code: DesktopErrorCode) -> Self {
        Self::new(code)
    }
}

impl fmt::Display for DesktopError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code.message())
    }
}

impl std::error::Error for DesktopError {}
