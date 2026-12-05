//! Slint desktop UI controller, capabilities, and asynchronous worker dispatch.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use slint::{CloseRequestResponse, ComponentHandle, SharedString};
use swu_core::models::{CheckinResult, RunMode};

use crate::errors::{DesktopError, DesktopErrorCode};
use crate::macos::MacOSBackend;
use crate::operations::OperationError;
use crate::windows::WindowsBackend;

slint::include_modules!();

pub const LOCATION_WARNING: &str =
    "本工具不测量真实 GPS；提交使用学校记录的固定寝室坐标，不代表您当前的位置。";
pub const MANUAL_CONFIRMATION: &str = "本人当前在寝且符合学校规则，了解本工具不测量真实GPS";
pub const SCHEDULE_CONFIRMATION: &str = "启用后，计划任务会使用已保存账号自动提交签到，不会每次询问。\n\
仅在您能确保每次运行时本人在寝且符合学校规则的情况下启用；不满足时须提前关闭。\n\n\
本工具不测量真实 GPS；提交使用学校记录的固定寝室坐标，不代表您当前的位置。\n\n\
确认授权自动签到？";
pub const SAFE_ERROR: &str =
    "操作未完成。请检查网络、账号、系统权限或本地配置后重试；未显示敏感诊断信息。";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlatformCapabilities {
    pub scheduling: bool,
    pub explicit_credentials: bool,
    pub font_family: &'static str,
    pub credential_notice: &'static str,
    pub saved_notice: &'static str,
    pub imported_notice: &'static str,
}

impl PlatformCapabilities {
    pub const fn windows() -> Self {
        Self {
            scheduling: true,
            explicit_credentials: false,
            font_family: "Microsoft YaHei UI",
            credential_notice: "只有点击“保存账号”才会保存；使用 Windows 当前用户加密保护。",
            saved_notice: "账号已由 Windows 当前用户加密保存；尚未验证登录。",
            imported_notice: "令牌已验证，并已保存至 Windows 当前用户的受保护缓存。",
        }
    }

    pub const fn macos() -> Self {
        Self {
            scheduling: false,
            explicit_credentials: true,
            font_family: "PingFang SC",
            credential_notice: "账号默认仅在内存中；只有点击“保存账号”才存入 macOS 钥匙串。令牌仅保存在本次窗口内存。",
            saved_notice: "账号已保存到 macOS 钥匙串；尚未验证登录。",
            imported_notice: "令牌已验证，可在本次窗口内使用。",
        }
    }

    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::macos()
        } else {
            Self::windows()
        }
    }
}

pub trait DesktopBackendApi: Send + Sync {
    fn load_credentials(&self) -> Result<Option<(String, String)>, DesktopError>;
    fn save_credentials(&self, username: &str, password: &str) -> Result<(), DesktopError>;
    fn delete_credentials(&self) -> Result<(), DesktopError>;
    fn import_auth_token(&self, username: &str, token: &str) -> Result<(), DesktopError>;
    fn has_cached_token(&self, username: &str) -> bool;
    fn diagnose(&self, username: &str, password: &str) -> bool;
    fn probe(&self, username: &str, password: &str) -> CheckinResult;
    fn check_in(&self, username: &str, password: &str) -> Result<CheckinResult, OperationError>;
    fn status_text(&self) -> String;
    fn take_last_warning(&self) -> String;
    fn schedule_mode(&self) -> Result<Option<String>, DesktopError>;
    fn set_schedule(&self, enabled: bool, mode: &str) -> Result<(), DesktopError>;
}

impl DesktopBackendApi for WindowsBackend {
    fn import_auth_token(&self, username: &str, token: &str) -> Result<(), DesktopError> {
        self.import_auth_token(username, token)
    }

    fn has_cached_token(&self, username: &str) -> bool {
        self.has_cached_token(username)
    }

    fn load_credentials(&self) -> Result<Option<(String, String)>, DesktopError> {
        self.load_credentials()
    }

    fn save_credentials(&self, username: &str, password: &str) -> Result<(), DesktopError> {
        self.save_credentials(username, password)
    }

    fn delete_credentials(&self) -> Result<(), DesktopError> {
        Err(DesktopError::new(DesktopErrorCode::MacosRequired))
    }

    fn diagnose(&self, username: &str, password: &str) -> bool {
        self.diagnose(username, password)
    }

    fn probe(&self, username: &str, password: &str) -> CheckinResult {
        self.probe(username, password)
    }

    fn check_in(&self, username: &str, password: &str) -> Result<CheckinResult, OperationError> {
        self.check_in(username, password)
    }

    fn status_text(&self) -> String {
        self.status_text()
    }

    fn take_last_warning(&self) -> String {
        self.operations().take_last_warning()
    }

    fn schedule_mode(&self) -> Result<Option<String>, DesktopError> {
        self.schedule_mode()
    }

    fn set_schedule(&self, enabled: bool, mode: &str) -> Result<(), DesktopError> {
        self.set_schedule(enabled, mode)
    }
}

impl DesktopBackendApi for MacOSBackend {
    fn import_auth_token(&self, username: &str, token: &str) -> Result<(), DesktopError> {
        self.import_auth_token(username, token)
    }

    fn has_cached_token(&self, username: &str) -> bool {
        self.has_cached_token(username)
    }

    fn load_credentials(&self) -> Result<Option<(String, String)>, DesktopError> {
        self.load_credentials()
    }

    fn save_credentials(&self, username: &str, password: &str) -> Result<(), DesktopError> {
        self.save_credentials(username, password)
    }

    fn delete_credentials(&self) -> Result<(), DesktopError> {
        self.delete_credentials()
    }

    fn diagnose(&self, username: &str, password: &str) -> bool {
        self.diagnose(username, password)
    }

    fn probe(&self, username: &str, password: &str) -> CheckinResult {
        self.probe(username, password)
    }

    fn check_in(&self, username: &str, password: &str) -> Result<CheckinResult, OperationError> {
        self.check_in(username, password)
    }

    fn status_text(&self) -> String {
        self.status_text()
    }

    fn take_last_warning(&self) -> String {
        self.operations().take_last_warning()
    }

    fn schedule_mode(&self) -> Result<Option<String>, DesktopError> {
        Ok(None)
    }

    fn set_schedule(&self, _enabled: bool, _mode: &str) -> Result<(), DesktopError> {
        Err(DesktopError::new(DesktopErrorCode::TaskWindowsRequired))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OperationPayload {
    Message(String),
    Checkin(CheckinResult),
    LoadedCredentials(Option<(String, String)>),
    DeletedCredentials,
    RestoredLocalState {
        credentials: Option<(String, String)>,
        schedule_mode: Option<String>,
    },
    ScheduleChanged {
        confirmed_mode: Option<String>,
        message: String,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OperationFailure {
    DesktopCode(DesktopErrorCode),
    FixedMessage(&'static str),
}

impl OperationFailure {
    pub const fn message(self) -> &'static str {
        match self {
            Self::DesktopCode(code) => code.message(),
            Self::FixedMessage(msg) => msg,
        }
    }
}

impl From<DesktopError> for OperationFailure {
    fn from(err: DesktopError) -> Self {
        Self::DesktopCode(err.code)
    }
}

impl From<OperationError> for OperationFailure {
    fn from(err: OperationError) -> Self {
        match err {
            OperationError::Desktop(d) => Self::DesktopCode(d.code),
            OperationError::LockBusy => {
                Self::FixedMessage("已有签到任务正在运行，本次未重复提交。")
            }
            OperationError::LockUnavailable => {
                Self::FixedMessage("无法安全获取签到运行锁，本次未执行。")
            }
        }
    }
}

pub fn describe_checkin_result(result: &CheckinResult) -> String {
    let operation = match result.mode {
        RunMode::Probe => "只读检测",
        RunMode::Checkin => "签到",
    };
    format!(
        "{operation}结果：{}（尝试 {} 次，用时 {} 毫秒）",
        result.message, result.attempts, result.duration_ms
    )
}

pub fn describe_outcome(outcome: &Result<OperationPayload, OperationFailure>) -> String {
    match outcome {
        Ok(OperationPayload::Message(msg)) => msg.clone(),
        Ok(OperationPayload::Checkin(result)) => describe_checkin_result(result),
        Ok(OperationPayload::LoadedCredentials(Some(_))) => {
            "已读取钥匙串账号（未联网）。".to_owned()
        }
        Ok(OperationPayload::LoadedCredentials(None)) => "钥匙串中尚无已存账号。".to_owned(),
        Ok(OperationPayload::DeletedCredentials) => {
            "已清除本应用的已存账号、当前输入与内存令牌。".to_owned()
        }
        Ok(OperationPayload::RestoredLocalState { .. }) => {
            "已读取本地配置；尚未连接学校服务。".to_owned()
        }
        Ok(OperationPayload::ScheduleChanged { message, .. }) => message.clone(),
        Err(err) => err.message().to_owned(),
    }
}

/// Runs one background operation at a time and delivers results back via a dispatcher.
#[derive(Debug, Default)]
pub struct DesktopController {
    busy: Arc<AtomicBool>,
}

impl DesktopController {
    pub fn new() -> Self {
        Self {
            busy: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }

    pub fn set_busy_for_test(&self, busy: bool) {
        self.busy.store(busy, Ordering::Release);
    }

    pub fn start_with_dispatcher<F, D>(&self, operation: F, dispatch: D) -> bool
    where
        F: FnOnce() -> Result<OperationPayload, OperationFailure> + Send + 'static,
        D: FnOnce(Result<OperationPayload, OperationFailure>, Arc<AtomicBool>) -> Result<(), ()>
            + Send
            + 'static,
    {
        if self
            .busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return false;
        }
        let busy_flag = Arc::clone(&self.busy);
        let spawn = std::thread::Builder::new()
            .name("desktop-operation".to_owned())
            .spawn(move || {
                let outcome = match catch_unwind(AssertUnwindSafe(operation)) {
                    Ok(res) => res,
                    Err(_) => Err(OperationFailure::FixedMessage(SAFE_ERROR)),
                };
                if dispatch(outcome, Arc::clone(&busy_flag)).is_err() {
                    busy_flag.store(false, Ordering::Release);
                }
            });
        if spawn.is_err() {
            self.busy.store(false, Ordering::Release);
            return false;
        }
        true
    }
}

#[derive(Clone, Debug, Default)]
pub struct ScheduleUiState {
    pub known: bool,
    pub current_mode: Option<String>,
}

impl ScheduleUiState {
    pub fn status_text(&self) -> &'static str {
        if !self.known {
            "计划任务状态未知：无法确认计划任务状态"
        } else if self.current_mode.is_some() {
            "计划任务已启用"
        } else {
            "计划任务已关闭"
        }
    }
}

#[derive(Clone)]
struct UiContext {
    window: slint::Weak<AppWindow>,
    backend: Arc<dyn DesktopBackendApi>,
    capabilities: PlatformCapabilities,
    controller: Arc<DesktopController>,
    schedule_state: Arc<Mutex<ScheduleUiState>>,
}

impl UiContext {
    fn append_log(&self, line: &str) {
        let Some(win) = self.window.upgrade() else {
            return;
        };
        let mut current = win.get_log_text().to_string();
        if !current.is_empty() && !current.ends_with('\n') {
            current.push('\n');
        }
        current.push_str(line);
        current.push('\n');
        win.set_log_text(SharedString::from(current));
    }

    fn sync_schedule(&self) {
        if !self.capabilities.scheduling {
            return;
        }
        let Some(win) = self.window.upgrade() else {
            return;
        };
        let state = self.schedule_state.lock().unwrap();
        win.set_schedule_state_known(state.known);
        win.set_schedule_status_text(SharedString::from(state.status_text()));
        if state.known {
            let active = state.current_mode.is_some();
            win.set_schedule_active(active);
            win.set_schedule_checked(active);
            if let Some(mode) = &state.current_mode {
                win.set_schedule_selected_mode(SharedString::from(mode.as_str()));
            }
        } else {
            win.set_schedule_active(false);
        }
    }

    fn validated_username(&self) -> Option<String> {
        let win = self.window.upgrade()?;
        let username = win.get_username().trim().to_owned();
        if username.is_empty() {
            win.invoke_open_notice("请填写学号".into(), "请先在账号栏填写本人的学号。".into());
            return None;
        }
        Some(username)
    }

    fn readonly_inputs(&self) -> Option<(String, String)> {
        Some((
            self.validated_username()?,
            self.window.upgrade()?.get_password().to_string(),
        ))
    }

    fn validated_credentials(&self) -> Option<(String, String)> {
        let win = self.window.upgrade()?;
        let username = win.get_username().trim().to_owned();
        let password = win.get_password().to_string();
        if username.is_empty() || password.is_empty() {
            win.invoke_open_notice("请填写账号".into(), "请输入账号和密码。".into());
            return None;
        }
        Some((username, password))
    }

    fn run_task<F, C>(&self, label: &str, operation: F, finish: C)
    where
        F: FnOnce(&dyn DesktopBackendApi) -> Result<OperationPayload, OperationFailure>
            + Send
            + 'static,
        C: FnOnce(&UiContext, &Result<OperationPayload, OperationFailure>) + Send + 'static,
    {
        if self.controller.is_busy() {
            return;
        }
        let Some(win) = self.window.upgrade() else {
            return;
        };
        let backend = Arc::clone(&self.backend);
        let ctx_for_cb = self.clone();
        let mut finish_opt = Some(finish);
        let started = self.controller.start_with_dispatcher(
            move || operation(backend.as_ref()),
            move |outcome, busy_flag| {
                let finish_fn = finish_opt.take();
                slint::invoke_from_event_loop(move || {
                    busy_flag.store(false, Ordering::Release);
                    if let Some(w) = ctx_for_cb.window.upgrade() {
                        w.set_busy(false);
                        let (pill_text, pill_kind) = if outcome.is_ok() {
                            ("操作完成", PillKind::Done)
                        } else {
                            ("操作失败", PillKind::Error)
                        };
                        w.set_status_pill_text(pill_text.into());
                        w.set_status_pill_kind(pill_kind);
                    }
                    if let Some(cb) = finish_fn {
                        cb(&ctx_for_cb, &outcome);
                    }
                    ctx_for_cb.sync_schedule();
                })
                .map_err(|_| ())
            },
        );
        if started {
            win.set_busy(true);
            win.set_status_pill_text(SharedString::from(format!("{label}，请稍候…")));
            win.set_status_pill_kind(PillKind::Busy);
            self.append_log(&format!("{label}…"));
        }
    }

    fn restore_local_state(&self) {
        if self.capabilities.explicit_credentials {
            self.append_log("未读取钥匙串；如需使用已存账号，请点击“读取已存账号”。");
            return;
        }
        self.run_task(
            "读取本地配置（不联网）",
            |backend| {
                let credentials = backend.load_credentials()?;
                let schedule_mode = backend.schedule_mode()?;
                Ok(OperationPayload::RestoredLocalState {
                    credentials,
                    schedule_mode,
                })
            },
            |ctx, outcome| match outcome {
                Ok(OperationPayload::RestoredLocalState {
                    credentials,
                    schedule_mode,
                }) => {
                    {
                        let mut st = ctx.schedule_state.lock().unwrap();
                        st.known = true;
                        st.current_mode = schedule_mode.clone();
                    }
                    if let Some((u, p)) = credentials
                        && let Some(win) = ctx.window.upgrade()
                    {
                        win.set_username(SharedString::from(u.as_str()));
                        win.set_password(SharedString::from(p.as_str()));
                    }
                    ctx.append_log(&describe_outcome(outcome));
                }
                _ => {
                    ctx.schedule_state.lock().unwrap().known = false;
                    ctx.append_log(&describe_outcome(outcome));
                }
            },
        );
    }

    fn apply_schedule(&self, enabled: bool, mode: String) {
        if !self.capabilities.scheduling || self.controller.is_busy() {
            return;
        }
        let (previous_known, previous_mode) = {
            let st = self.schedule_state.lock().unwrap();
            if !st.known {
                drop(st);
                self.sync_schedule();
                return;
            }
            (st.known, st.current_mode.clone())
        };
        let mode_for_worker = mode.clone();
        self.run_task(
            "更新计划任务",
            move |backend| {
                backend.set_schedule(enabled, &mode_for_worker)?;
                let confirmed_mode = match backend.schedule_mode() {
                    Ok(confirmed) => confirmed,
                    Err(err) if err.code == DesktopErrorCode::TaskQueryFailed => {
                        return Err(OperationFailure::DesktopCode(err.code));
                    }
                    Err(_) => {
                        return Err(OperationFailure::DesktopCode(
                            DesktopErrorCode::TaskStateUncertain,
                        ));
                    }
                };
                if (enabled && confirmed_mode.as_deref() != Some(mode_for_worker.as_str()))
                    || (!enabled && confirmed_mode.is_some())
                {
                    return Err(OperationFailure::DesktopCode(
                        DesktopErrorCode::TaskStateUncertain,
                    ));
                }
                let message = if enabled {
                    let mode_label = if mode_for_worker == "probe" {
                        "只读检测"
                    } else {
                        "自动签到（会提交）"
                    };
                    format!("每日计划任务已启用：{mode_label}")
                } else {
                    "每日计划任务已关闭。".to_owned()
                };
                Ok(OperationPayload::ScheduleChanged {
                    confirmed_mode,
                    message,
                })
            },
            move |ctx, outcome| {
                match outcome {
                    Ok(OperationPayload::ScheduleChanged { confirmed_mode, .. }) => {
                        let mut st = ctx.schedule_state.lock().unwrap();
                        st.known = true;
                        st.current_mode = confirmed_mode.clone();
                    }
                    Err(OperationFailure::DesktopCode(
                        DesktopErrorCode::TaskQueryFailed | DesktopErrorCode::TaskStateUncertain,
                    )) => {
                        let mut st = ctx.schedule_state.lock().unwrap();
                        st.known = false;
                        st.current_mode = previous_mode;
                    }
                    Err(_) => {
                        let mut st = ctx.schedule_state.lock().unwrap();
                        st.known = previous_known;
                        st.current_mode = previous_mode;
                    }
                    Ok(_) => {}
                }
                ctx.append_log(&describe_outcome(outcome));
            },
        );
    }
}

fn require_readonly_session(
    backend: &dyn DesktopBackendApi,
    username: &str,
    password: &str,
) -> Result<(), OperationFailure> {
    if !password.is_empty() || backend.has_cached_token(username) {
        Ok(())
    } else {
        Err(OperationFailure::FixedMessage(
            "请输入密码，或先为当前学号导入已授权的令牌。",
        ))
    }
}

pub fn bind_app_window(
    window: &AppWindow,
    backend: Arc<dyn DesktopBackendApi>,
    capabilities: PlatformCapabilities,
) -> Arc<DesktopController> {
    let version = env!("CARGO_PKG_VERSION");
    window.set_window_title(SharedString::from(format!("SWU 查寝 {version} · MatchAll")));
    window.set_app_version(SharedString::from(version));
    window.set_font_family(SharedString::from(capabilities.font_family));
    window.set_scheduling_enabled(capabilities.scheduling);
    window.set_explicit_credentials(capabilities.explicit_credentials);
    window.set_credential_notice(SharedString::from(capabilities.credential_notice));
    window.set_location_warning(SharedString::from(LOCATION_WARNING));

    let controller = Arc::new(DesktopController::new());
    let ctx = UiContext {
        window: window.as_weak(),
        backend,
        capabilities,
        controller: Arc::clone(&controller),
        schedule_state: Arc::new(Mutex::new(ScheduleUiState::default())),
    };

    // Close guard while busy
    let ctrl_close = Arc::clone(&controller);
    let weak_close = window.as_weak();
    window.window().on_close_requested(move || {
        if ctrl_close.is_busy() {
            if let Some(win) = weak_close.upgrade() {
                win.invoke_open_notice(
                    "操作进行中".into(),
                    "请等待当前操作结束后再关闭，以免无法确认操作结果。".into(),
                );
            }
            CloseRequestResponse::KeepWindowShown
        } else {
            if let Some(win) = weak_close.upgrade()
                && win.get_active_dialog() == DialogKind::ImportToken
            {
                win.invoke_close_dialog();
            }
            CloseRequestResponse::HideWindow
        }
    });

    let c = ctx.clone();
    window.on_import_token_requested(move || {
        let Some(win) = c.window.upgrade() else {
            return;
        };
        if !c.controller.is_busy()
            && win.get_active_dialog() == DialogKind::None
            && c.validated_username().is_some()
        {
            win.invoke_open_import_token();
        }
    });
    let c = ctx.clone();
    window.on_import_token_confirmed(move || {
        let Some(win) = c.window.upgrade() else {
            return;
        };
        if win.get_active_dialog() != DialogKind::ImportToken {
            return;
        }
        let token = win.get_token_input().to_string();
        win.set_token_input("".into());
        win.invoke_close_dialog();
        if c.controller.is_busy() {
            return;
        }
        let Some(username) = c.validated_username() else {
            return;
        };
        if token.is_empty() {
            win.invoke_open_notice("未导入令牌".into(), "请输入本人已授权的令牌。".into());
            return;
        }
        let notice = c.capabilities.imported_notice;
        c.run_task(
            "验证授权令牌",
            move |backend| {
                backend.import_auth_token(&username, &token)?;
                Ok(OperationPayload::Message(notice.to_owned()))
            },
            |ctx, outcome| ctx.append_log(&describe_outcome(outcome)),
        );
    });

    // Save credentials
    let c = ctx.clone();
    window.on_save_credentials_clicked(move || {
        if c.controller.is_busy() {
            return;
        }
        let Some((username, password)) = c.validated_credentials() else {
            return;
        };
        let saved_notice = c.capabilities.saved_notice;
        c.run_task(
            "保存账号",
            move |backend| {
                backend.save_credentials(&username, &password)?;
                Ok(OperationPayload::Message(saved_notice.to_owned()))
            },
            |ctx, outcome| {
                ctx.append_log(&describe_outcome(outcome));
            },
        );
    });

    // Explicit load credentials (macOS)
    let c = ctx.clone();
    window.on_load_credentials_clicked(move || {
        if c.controller.is_busy() || !c.capabilities.explicit_credentials {
            return;
        }
        c.run_task(
            "读取钥匙串账号（不联网）",
            |backend| {
                let creds = backend.load_credentials()?;
                Ok(OperationPayload::LoadedCredentials(creds))
            },
            |ctx, outcome| {
                if let Ok(OperationPayload::LoadedCredentials(Some((u, p)))) = outcome
                    && let Some(win) = ctx.window.upgrade()
                {
                    win.set_username(SharedString::from(u.as_str()));
                    win.set_password(SharedString::from(p.as_str()));
                }
                ctx.append_log(&describe_outcome(outcome));
            },
        );
    });

    // Explicit delete credentials confirmation & execution (macOS)
    let c = ctx.clone();
    window.on_delete_credentials_requested(move || {
        if c.controller.is_busy() || !c.capabilities.explicit_credentials {
            return;
        }
        if let Some(win) = c.window.upgrade() {
            win.invoke_open_confirm_delete_credentials(
                "清除已存账号".into(),
                "从 macOS 钥匙串清除此应用保存的账号，并清空当前窗口账号与内存令牌？".into(),
            );
        }
    });

    let c = ctx.clone();
    window.on_delete_credentials_confirmed(move || {
        if c.controller.is_busy() || !c.capabilities.explicit_credentials {
            return;
        }
        c.run_task(
            "清除已存账号",
            |backend| {
                backend.delete_credentials()?;
                Ok(OperationPayload::DeletedCredentials)
            },
            |ctx, outcome| {
                if outcome.is_ok()
                    && let Some(win) = ctx.window.upgrade()
                {
                    win.set_username("".into());
                    win.set_password("".into());
                }
                ctx.append_log(&describe_outcome(outcome));
            },
        );
    });

    // Diagnose
    let c = ctx.clone();
    window.on_diagnose_clicked(move || {
        if c.controller.is_busy() {
            return;
        }
        let Some((username, password)) = c.readonly_inputs() else {
            return;
        };
        c.run_task(
            "检测登录（只读）",
            move |backend| {
                require_readonly_session(backend, &username, &password)?;
                let msg = if backend.diagnose(&username, &password) {
                    "登录检测通过（未提交签到）"
                } else {
                    "登录检测未通过，请检查学号、授权状态和网络。"
                };
                Ok(OperationPayload::Message(msg.to_owned()))
            },
            |ctx, outcome| {
                ctx.append_log(&describe_outcome(outcome));
            },
        );
    });

    // Probe
    let c = ctx.clone();
    window.on_probe_clicked(move || {
        if c.controller.is_busy() {
            return;
        }
        let Some((username, password)) = c.readonly_inputs() else {
            return;
        };
        c.run_task(
            "检测签到状态（只读）",
            move |backend| {
                require_readonly_session(backend, &username, &password)?;
                Ok(OperationPayload::Checkin(
                    backend.probe(&username, &password),
                ))
            },
            |ctx, outcome| {
                ctx.append_log(&describe_outcome(outcome));
            },
        );
    });

    // Local status
    let c = ctx.clone();
    window.on_status_clicked(move || {
        if c.controller.is_busy() {
            return;
        }
        c.run_task(
            "读取本地状态",
            |backend| Ok(OperationPayload::Message(backend.status_text())),
            |ctx, outcome| {
                ctx.append_log(&describe_outcome(outcome));
            },
        );
    });

    // Manual check-in confirmation & execution
    let c = ctx.clone();
    window.on_checkin_requested(move || {
        if c.controller.is_busy() {
            return;
        }
        if c.validated_credentials().is_none() {
            return;
        }
        if let Some(win) = c.window.upgrade() {
            let body =
                format!("{LOCATION_WARNING}\n\n{MANUAL_CONFIRMATION}\n\n是否确认并提交签到？");
            win.invoke_open_confirm_checkin("确认手动签到".into(), SharedString::from(body));
        }
    });

    let c = ctx.clone();
    window.on_checkin_confirmed(move || {
        if c.controller.is_busy() {
            return;
        }
        let Some((username, password)) = c.validated_credentials() else {
            return;
        };
        c.run_task(
            "提交签到，请勿关闭窗口",
            move |backend| {
                let res = backend.check_in(&username, &password)?;
                Ok(OperationPayload::Checkin(res))
            },
            |ctx, outcome| {
                ctx.append_log(&describe_outcome(outcome));
                if outcome.is_ok() {
                    let warning = ctx.backend.take_last_warning();
                    if !warning.is_empty() {
                        ctx.append_log(&warning);
                    }
                }
            },
        );
    });

    // Windows task schedule toggle & confirmation
    let c = ctx.clone();
    window.on_schedule_toggle_requested(move |target_enabled| {
        if !c.capabilities.scheduling {
            return;
        }
        if c.controller.is_busy() || !c.schedule_state.lock().unwrap().known {
            c.sync_schedule();
            return;
        }
        let Some(win) = c.window.upgrade() else {
            return;
        };
        let mode = win.get_schedule_selected_mode().to_string();
        if target_enabled && mode == "checkin" {
            win.invoke_open_confirm_schedule(
                "确认自动签到授权".into(),
                SharedString::from(SCHEDULE_CONFIRMATION),
            );
            return;
        }
        c.apply_schedule(target_enabled, mode);
    });

    let c = ctx.clone();
    window.on_schedule_checkin_confirmed(move || {
        c.apply_schedule(true, "checkin".to_owned());
    });

    let c = ctx.clone();
    window.on_schedule_dialog_cancelled(move || {
        c.sync_schedule();
    });

    ctx.restore_local_state();
    controller
}

pub fn run_gui(
    backend: Arc<dyn DesktopBackendApi>,
    capabilities: PlatformCapabilities,
) -> Result<(), slint::PlatformError> {
    let window = AppWindow::new()?;
    let _controller = bind_app_window(&window, backend, capabilities);
    window.run()
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{Platform, WindowAdapter};
    use std::sync::Once;

    struct HeadlessPlatform;

    impl Platform for HeadlessPlatform {
        fn create_window_adapter(
            &self,
        ) -> Result<std::rc::Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
        }
    }

    static INIT: Once = Once::new();

    fn ensure_headless_platform() {
        INIT.call_once(|| {
            let _ = slint::platform::set_platform(Box::new(HeadlessPlatform));
        });
    }

    #[test]
    fn slint_ui_renders_confirms_and_guards_busy_close() {
        ensure_headless_platform();
        let dir = tempfile::tempdir().unwrap();
        let (import_tx, import_rx) = std::sync::mpsc::channel();
        let backend: Arc<dyn DesktopBackendApi> = Arc::new(
            MacOSBackend::with_root_and_keychain(
                dir.path(),
                Arc::new(crate::macos::SystemKeychain::new()),
            )
            .with_operations_transform(|ops, tokens| {
                use swu_core::service::TokenStore;
                tokens
                    .save("synthetic-user", "cached-fixture", "synthetic-user")
                    .unwrap();
                ops.with_service_customizer(move |svc| {
                    let tx = import_tx.clone();
                    svc.with_client_factory(move |token, _| {
                        tx.send((std::thread::current().id(), token == "synthetic-secret"))
                            .unwrap();
                        Err(swu_core::client::ClientError::Schema)
                    })
                })
            }),
        );
        assert!(require_readonly_session(backend.as_ref(), "synthetic-user", "").is_ok());
        assert!(require_readonly_session(backend.as_ref(), "different-user", "").is_err());
        assert!(
            require_readonly_session(backend.as_ref(), "different-user", "fixture-password")
                .is_ok()
        );
        let window = AppWindow::new().unwrap();
        let controller = bind_app_window(&window, backend, PlatformCapabilities::macos());
        window.window().set_size(slint::PhysicalSize::new(960, 740));
        window.show().unwrap();
        let snapshot = window.window().take_snapshot().unwrap();
        assert!(snapshot.width() > 0 && snapshot.height() > 0);
        assert_eq!(
            window.get_window_title(),
            format!("SWU 查寝 {} · MatchAll", env!("CARGO_PKG_VERSION"))
        );
        assert!(!window.get_scheduling_enabled());
        assert!(window.get_explicit_credentials());

        window.invoke_import_token_requested();
        assert_eq!(window.get_active_dialog(), DialogKind::Notice);
        assert!(window.get_dialog_body().contains("学号"));
        window.invoke_close_dialog();
        window.set_username("synthetic-user".into());
        window.invoke_import_token_requested();
        assert_eq!(window.get_active_dialog(), DialogKind::ImportToken);
        window.set_token_input("synthetic-secret".into());
        window.invoke_close_dialog();
        assert!(window.get_token_input().is_empty());
        window.invoke_import_token_requested();
        window.invoke_import_token_confirmed();
        assert_eq!(window.get_active_dialog(), DialogKind::Notice);
        assert!(!controller.is_busy());
        window.invoke_close_dialog();
        window.invoke_save_credentials_clicked();
        assert_eq!(window.get_active_dialog(), DialogKind::Notice);
        window.invoke_close_dialog();
        window.invoke_checkin_requested();
        assert_eq!(window.get_active_dialog(), DialogKind::Notice);
        window.invoke_close_dialog();
        assert!(!window.get_log_text().contains("synthetic-secret"));

        // Confirmation dialog opens cleanly and defaults to cancel
        window.set_username("synthetic-user".into());
        window.set_password("synthetic-pass".into());
        window.invoke_checkin_requested();
        assert_eq!(window.get_active_dialog(), DialogKind::ConfirmCheckin);
        window.invoke_close_dialog();
        assert_eq!(window.get_active_dialog(), DialogKind::None);

        // AboutSlint dialog renders cleanly
        window.invoke_open_about();
        assert_eq!(window.get_active_dialog(), DialogKind::About);
        let about_snapshot = window.window().take_snapshot().unwrap();
        assert!(about_snapshot.width() > 0 && about_snapshot.height() > 0);
        window.invoke_close_dialog();

        // Busy guard blocks closing and shows notice
        controller.set_busy_for_test(true);
        assert!(
            window
                .window()
                .try_dispatch_event(slint::platform::WindowEvent::CloseRequested)
                .is_ok()
        );
        assert_eq!(window.get_active_dialog(), DialogKind::Notice);
        assert_eq!(window.get_dialog_title(), "操作进行中");
        controller.set_busy_for_test(false);
        window.invoke_close_dialog();
        window.invoke_import_token_requested();
        window.set_token_input("synthetic-secret".into());
        controller.set_busy_for_test(true);
        window.invoke_import_token_confirmed();
        assert!(window.get_token_input().is_empty());
        assert!(import_rx.try_recv().is_err());
        controller.set_busy_for_test(false);
        window.invoke_import_token_requested();
        window.set_token_input("synthetic-secret".into());
        window.invoke_import_token_confirmed();
        assert!(window.get_token_input().is_empty());
        assert_eq!(window.get_active_dialog(), DialogKind::None);
        let (worker, received_fixture) = import_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        assert_ne!(worker, std::thread::current().id());
        assert!(received_fixture);
        assert!(!window.get_log_text().contains("synthetic-secret"));
        window.hide().unwrap();
    }
}
