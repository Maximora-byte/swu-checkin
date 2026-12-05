//! Slint desktop UI controller, capabilities, and asynchronous worker dispatch.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use slint::{CloseRequestResponse, ComponentHandle, SharedString};
use swu_core::models::{CheckinResult, RunMode};
use swu_core::qr_login::QrLoginEvent;
use swu_core::qr_render::encode_qr_matrix;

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
            imported_notice: "临时令牌已核验并保存至 Windows 当前用户受保护缓存（约 2 小时有效）。",
        }
    }

    pub const fn macos() -> Self {
        Self {
            scheduling: false,
            explicit_credentials: true,
            font_family: "PingFang SC",
            credential_notice: "账号默认仅在内存中；只有点击“保存账号”才存入 macOS 钥匙串。令牌仅保存在本次窗口内存。",
            saved_notice: "账号已保存到 macOS 钥匙串；尚未验证登录。",
            imported_notice: "临时令牌已核验，仅保存在本次窗口内存（约 2 小时有效，退出后清除）。",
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
    fn diagnose(&self, username: &str, password: &str) -> bool;
    fn probe(&self, username: &str, password: &str) -> CheckinResult;
    fn check_in(&self, username: &str, password: &str) -> Result<CheckinResult, OperationError>;
    fn status_text(&self) -> String;
    fn take_last_warning(&self) -> String;
    fn schedule_mode(&self) -> Result<Option<String>, DesktopError>;
    fn set_schedule(&self, enabled: bool, mode: &str) -> Result<(), DesktopError>;
    fn has_cached_token(&self, username: &str) -> bool;
    fn clear_cached_token(&self, username: &str) -> Result<(), DesktopError>;
    fn import_auth_token(&self, username: &str, token: &str) -> Result<(), DesktopError>;
    fn import_cas_cookie(&self, username: &str, raw_cookie: &str) -> Result<(), DesktopError>;
    fn run_qr_login(
        &self,
        username: &str,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(QrLoginEvent),
    ) -> Result<(), DesktopError>;
}

impl DesktopBackendApi for WindowsBackend {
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

    fn has_cached_token(&self, username: &str) -> bool {
        self.has_cached_token(username)
    }

    fn clear_cached_token(&self, username: &str) -> Result<(), DesktopError> {
        self.clear_cached_token(username)
    }

    fn import_auth_token(&self, username: &str, token: &str) -> Result<(), DesktopError> {
        self.import_auth_token(username, token)
    }

    fn import_cas_cookie(&self, username: &str, raw_cookie: &str) -> Result<(), DesktopError> {
        self.import_cas_cookie(username, raw_cookie)
    }

    fn run_qr_login(
        &self,
        username: &str,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(QrLoginEvent),
    ) -> Result<(), DesktopError> {
        self.run_qr_login(username, cancel, on_event)
    }
}

impl DesktopBackendApi for MacOSBackend {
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

    fn has_cached_token(&self, username: &str) -> bool {
        self.has_cached_token(username)
    }

    fn clear_cached_token(&self, username: &str) -> Result<(), DesktopError> {
        self.clear_cached_token(username)
    }

    fn import_auth_token(&self, username: &str, token: &str) -> Result<(), DesktopError> {
        self.import_auth_token(username, token)
    }

    fn import_cas_cookie(&self, username: &str, raw_cookie: &str) -> Result<(), DesktopError> {
        self.import_cas_cookie(username, raw_cookie)
    }

    fn run_qr_login(
        &self,
        username: &str,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(QrLoginEvent),
    ) -> Result<(), DesktopError> {
        self.run_qr_login(username, cancel, on_event)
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

#[derive(Default)]
struct QrUiState {
    generation: u64,
    cancel: Option<Arc<AtomicBool>>,
}

#[derive(Clone)]
struct UiContext {
    window: slint::Weak<AppWindow>,
    backend: Arc<dyn DesktopBackendApi>,
    capabilities: PlatformCapabilities,
    controller: Arc<DesktopController>,
    schedule_state: Arc<Mutex<ScheduleUiState>>,
    qr_state: Arc<Mutex<QrUiState>>,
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

    fn can_start_main_action(&self) -> bool {
        if self.controller.is_busy() {
            return false;
        }
        if self.qr_state.lock().unwrap().cancel.is_some() {
            return false;
        }
        self.window
            .upgrade()
            .is_some_and(|w| w.get_active_dialog() == DialogKind::None)
    }

    fn sync_cached_token(&self) {
        let Some(win) = self.window.upgrade() else {
            return;
        };
        let username = win.get_username().trim().to_owned();
        let cached = !username.is_empty() && self.backend.has_cached_token(&username);
        win.set_has_cached_token(cached);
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
            win.invoke_open_notice("请填写学号".into(), "请先在账号栏填写本人学号。".into());
            return None;
        }
        Some(username)
    }

    fn validated_credentials_for_save(&self) -> Option<(String, String)> {
        let win = self.window.upgrade()?;
        let username = win.get_username().trim().to_owned();
        let password = win.get_password().to_string();
        if username.is_empty() || password.is_empty() {
            win.invoke_open_notice("请填写账号".into(), "请输入账号和密码。".into());
            return None;
        }
        Some((username, password))
    }

    fn validated_credentials_for_action(&self) -> Option<(String, String)> {
        let win = self.window.upgrade()?;
        let username = self.validated_username()?;
        let password = win.get_password().to_string();
        if password.is_empty() && !self.backend.has_cached_token(&username) {
            win.invoke_open_notice(
                "请填写认证信息".into(),
                "请输入密码，或先通过「钉钉扫码登录」/「导入令牌/Cookie」获取临时授权。".into(),
            );
            return None;
        }
        Some((username, password))
    }

    fn cancel_active_qr(&self) -> bool {
        let mut state = self.qr_state.lock().unwrap();
        state.generation = state.generation.wrapping_add(1);
        if let Some(flag) = state.cancel.take() {
            flag.store(true, Ordering::Release);
            true
        } else {
            false
        }
    }

    fn begin_qr_generation(&self) -> (u64, Arc<AtomicBool>) {
        let mut state = self.qr_state.lock().unwrap();
        if let Some(prev) = state.cancel.take() {
            prev.store(true, Ordering::Release);
        }
        state.generation = state.generation.wrapping_add(1).max(1);
        let cancel = Arc::new(AtomicBool::new(false));
        state.cancel = Some(Arc::clone(&cancel));
        (state.generation, cancel)
    }

    fn is_current_qr_generation(&self, generation: u64) -> bool {
        self.qr_state.lock().unwrap().generation == generation
    }

    fn clear_qr_cancel_if_generation(&self, generation: u64) {
        let mut state = self.qr_state.lock().unwrap();
        if state.generation == generation {
            state.cancel = None;
        }
    }

    fn handle_qr_event(&self, generation: u64, ev: QrLoginEvent) {
        if !self.is_current_qr_generation(generation) {
            return;
        }
        enum PreparedQrUi {
            Ready {
                pixels: Option<(u32, u32, Vec<u8>)>,
                expires_in_secs: u64,
            },
            Scanned,
            Exchanging,
        }
        let prepared = match ev {
            QrLoginEvent::QrReady {
                qr_url,
                expires_in_secs,
            } => {
                let pixels = encode_qr_matrix(&qr_url)
                    .ok()
                    .map(|matrix| matrix.render_rgb8_image(6, 4));
                PreparedQrUi::Ready {
                    pixels,
                    expires_in_secs,
                }
            }
            QrLoginEvent::ScannedAwaitingConfirm => PreparedQrUi::Scanned,
            QrLoginEvent::ExchangingToken => PreparedQrUi::Exchanging,
        };
        let ctx = self.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if !ctx.is_current_qr_generation(generation) {
                return;
            }
            let Some(win) = ctx.window.upgrade() else {
                return;
            };
            match prepared {
                PreparedQrUi::Ready {
                    pixels,
                    expires_in_secs,
                } => {
                    if let Some((w, h, bytes)) = pixels {
                        let buf = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::clone_from_slice(
                            &bytes, w, h,
                        );
                        win.set_qr_image(slint::Image::from_rgb8(buf));
                    }
                    win.set_qr_status_text(SharedString::from(format!(
                        "请使用手机钉钉扫码登录（约 {expires_in_secs} 秒内有效）"
                    )));
                    win.set_qr_can_refresh(true);
                }
                PreparedQrUi::Scanned => {
                    win.set_qr_status_text("已扫码，请在手机钉钉点击「确认登录」…".into());
                }
                PreparedQrUi::Exchanging => {
                    win.set_qr_status_text("已确认登录，正在验证学号…".into());
                    win.set_qr_can_refresh(false);
                }
            }
        });
    }

    fn finish_qr_session(&self, generation: u64, outcome: Result<(), OperationFailure>) {
        if !self.is_current_qr_generation(generation) {
            return;
        }
        self.clear_qr_cancel_if_generation(generation);
        match outcome {
            Ok(()) => {
                if let Some(win) = self.window.upgrade() {
                    if win.get_active_dialog() == DialogKind::QrLogin {
                        win.set_qr_image(slint::Image::default());
                        win.set_qr_can_refresh(false);
                        win.set_active_dialog(DialogKind::None);
                    }
                    win.set_status_pill_text("已导入临时授权".into());
                    win.set_status_pill_kind(PillKind::Done);
                }
                self.sync_cached_token();
                self.append_log(self.capabilities.imported_notice);
            }
            Err(OperationFailure::DesktopCode(DesktopErrorCode::QrLoginCancelled)) => {
                if let Some(win) = self.window.upgrade() {
                    if win.get_active_dialog() == DialogKind::QrLogin {
                        win.set_qr_image(slint::Image::default());
                        win.set_qr_can_refresh(false);
                        win.set_active_dialog(DialogKind::None);
                    }
                    win.set_status_pill_text("已取消扫码".into());
                    win.set_status_pill_kind(PillKind::Idle);
                }
                self.append_log(DesktopErrorCode::QrLoginCancelled.message());
            }
            Err(err) => {
                if let Some(win) = self.window.upgrade() {
                    win.set_qr_status_text(SharedString::from(err.message()));
                    win.set_qr_can_refresh(true);
                    win.set_status_pill_text("扫码登录失败".into());
                    win.set_status_pill_kind(PillKind::Error);
                }
                self.sync_cached_token();
                self.append_log(err.message());
            }
        }
    }

    fn start_qr_session(&self, username: String) {
        let (generation, cancel) = self.begin_qr_generation();
        let backend = Arc::clone(&self.backend);
        let ctx = self.clone();
        let spawn = std::thread::Builder::new()
            .name("desktop-qr-login".to_owned())
            .spawn(move || {
                let ctx_events = ctx.clone();
                let run_res = catch_unwind(AssertUnwindSafe(|| {
                    backend.run_qr_login(&username, &cancel, &mut |ev| {
                        ctx_events.handle_qr_event(generation, ev);
                    })
                }));
                let outcome = match run_res {
                    Ok(Ok(())) => Ok(()),
                    Ok(Err(err)) => Err(OperationFailure::DesktopCode(err.code)),
                    Err(_) => Err(OperationFailure::FixedMessage(SAFE_ERROR)),
                };
                let ctx_done = ctx.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    ctx_done.finish_qr_session(generation, outcome);
                });
            });
        if spawn.is_err() {
            self.clear_qr_cancel_if_generation(generation);
            if let Some(win) = self.window.upgrade() {
                win.set_qr_status_text(SharedString::from(SAFE_ERROR));
                win.set_qr_can_refresh(true);
                win.set_status_pill_text("扫码登录失败".into());
                win.set_status_pill_kind(PillKind::Error);
            }
            self.append_log(SAFE_ERROR);
        }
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
                    ctx_for_cb.sync_cached_token();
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
        qr_state: Arc::new(Mutex::new(QrUiState::default())),
    };

    // Close guard while busy
    let ctrl_close = Arc::clone(&controller);
    let ctx_close = ctx.clone();
    window.window().on_close_requested(move || {
        if ctrl_close.is_busy() {
            if let Some(win) = ctx_close.window.upgrade() {
                win.invoke_open_notice(
                    "操作进行中".into(),
                    "请等待当前操作结束后再关闭，以免无法确认操作结果。".into(),
                );
            }
            CloseRequestResponse::KeepWindowShown
        } else {
            ctx_close.cancel_active_qr();
            if let Some(win) = ctx_close.window.upgrade() {
                win.set_secret_input("".into());
                win.set_qr_image(slint::Image::default());
            }
            CloseRequestResponse::HideWindow
        }
    });

    // Keep cached-token button in sync when editing username
    let c = ctx.clone();
    window.on_username_changed(move || {
        c.sync_cached_token();
    });

    // Save credentials
    let c = ctx.clone();
    window.on_save_credentials_clicked(move || {
        if !c.can_start_main_action() {
            return;
        }
        let Some((username, password)) = c.validated_credentials_for_save() else {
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
        if !c.can_start_main_action() || !c.capabilities.explicit_credentials {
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
        if !c.can_start_main_action() || !c.capabilities.explicit_credentials {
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
        if !c.can_start_main_action() || !c.capabilities.explicit_credentials {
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

    // Emergency DingTalk QR login
    let c = ctx.clone();
    window.on_qr_login_requested(move || {
        if !c.can_start_main_action() {
            return;
        }
        let Some(username) = c.validated_username() else {
            return;
        };
        if let Some(win) = c.window.upgrade() {
            win.set_qr_image(slint::Image::default());
            win.invoke_open_qr_login();
            win.set_status_pill_text("正在扫码登录，请稍候…".into());
            win.set_status_pill_kind(PillKind::Busy);
        }
        c.append_log("开始钉钉扫码登录…");
        c.start_qr_session(username);
    });

    let c = ctx.clone();
    window.on_qr_refresh_requested(move || {
        if c.controller.is_busy() {
            return;
        }
        let Some(win) = c.window.upgrade() else {
            return;
        };
        if win.get_active_dialog() != DialogKind::QrLogin {
            return;
        }
        let Some(username) = c.validated_username() else {
            c.cancel_active_qr();
            return;
        };
        win.set_qr_image(slint::Image::default());
        win.set_qr_status_text("正在向学校认证入口申请二维码…".into());
        win.set_qr_can_refresh(false);
        win.set_status_pill_text("正在刷新二维码，请稍候…".into());
        win.set_status_pill_kind(PillKind::Busy);
        c.append_log("刷新钉钉二维码…");
        c.start_qr_session(username);
    });

    let c = ctx.clone();
    window.on_qr_login_cancelled(move || {
        let was_active = c.cancel_active_qr();
        if let Some(win) = c.window.upgrade() {
            win.set_qr_image(slint::Image::default());
            win.set_qr_can_refresh(false);
            if win.get_active_dialog() == DialogKind::QrLogin {
                win.set_active_dialog(DialogKind::None);
            }
            win.set_status_pill_text("已取消扫码".into());
            win.set_status_pill_kind(PillKind::Idle);
        }
        if was_active {
            c.append_log(DesktopErrorCode::QrLoginCancelled.message());
        }
    });

    // Emergency token / CAS cookie fallback import
    let c = ctx.clone();
    window.on_import_fallback_requested(move || {
        if !c.can_start_main_action() {
            return;
        }
        if c.validated_username().is_none() {
            return;
        }
        if let Some(win) = c.window.upgrade() {
            win.invoke_open_import_fallback();
        }
    });

    let c = ctx.clone();
    window.on_import_fallback_confirmed(move || {
        if c.controller.is_busy() {
            return;
        }
        let Some(win) = c.window.upgrade() else {
            return;
        };
        if win.get_active_dialog() != DialogKind::ImportFallback {
            return;
        }
        let mode = win.get_import_mode().to_string();
        let secret = win.get_secret_input().to_string();
        win.set_secret_input("".into());
        win.invoke_close_dialog();

        let Some(username) = c.validated_username() else {
            return;
        };
        if secret.trim().is_empty() {
            win.invoke_open_notice(
                "请输入认证信息".into(),
                "认证令牌或 Cookie 不能为空。".into(),
            );
            return;
        }
        let label = if mode == "cookie" {
            "校验 Cookie 并导入令牌"
        } else {
            "校验并导入授权令牌"
        };
        let imported_notice = c.capabilities.imported_notice;
        c.run_task(
            label,
            move |backend| {
                if mode == "cookie" {
                    backend.import_cas_cookie(&username, &secret)?;
                } else {
                    backend.import_auth_token(&username, &secret)?;
                }
                Ok(OperationPayload::Message(imported_notice.to_owned()))
            },
            |ctx, outcome| {
                if outcome.is_ok()
                    && let Some(win) = ctx.window.upgrade()
                {
                    win.set_status_pill_text("已导入临时授权".into());
                    win.set_status_pill_kind(PillKind::Done);
                }
                ctx.append_log(&describe_outcome(outcome));
            },
        );
    });

    // Clear cached temporary token
    let c = ctx.clone();
    window.on_clear_token_clicked(move || {
        if !c.can_start_main_action() {
            return;
        }
        let Some(username) = c.validated_username() else {
            return;
        };
        c.run_task(
            "清除临时令牌",
            move |backend| {
                backend.clear_cached_token(&username)?;
                Ok(OperationPayload::Message(
                    "已清除当前学号的临时认证令牌。".to_owned(),
                ))
            },
            |ctx, outcome| {
                ctx.append_log(&describe_outcome(outcome));
            },
        );
    });

    // Diagnose
    let c = ctx.clone();
    window.on_diagnose_clicked(move || {
        if !c.can_start_main_action() {
            return;
        }
        let Some((username, password)) = c.validated_credentials_for_action() else {
            return;
        };
        c.run_task(
            "检测登录（只读）",
            move |backend| {
                let msg = if backend.diagnose(&username, &password) {
                    "登录检测通过（未提交签到）"
                } else {
                    "登录检测未通过，请检查账号、密码、临时令牌和网络。"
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
        if !c.can_start_main_action() {
            return;
        }
        let Some((username, password)) = c.validated_credentials_for_action() else {
            return;
        };
        c.run_task(
            "检测签到状态（只读）",
            move |backend| {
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
        if !c.can_start_main_action() {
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
        if !c.can_start_main_action() {
            return;
        }
        if c.validated_credentials_for_action().is_none() {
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
        if !c.can_start_main_action() {
            return;
        }
        let Some((username, password)) = c.validated_credentials_for_action() else {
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
        if !c.can_start_main_action() || !c.schedule_state.lock().unwrap().known {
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
    use serde_json::Value;
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{EventLoopProxy, Key, Platform, WindowAdapter, WindowEvent};
    use std::collections::VecDeque;
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Condvar, OnceLock, mpsc};
    use std::time::{Duration, Instant};
    use swu_core::api_models::{DormitoryInfo, JsonId, LeaveRecords, StudentProfile, Transition};
    use swu_core::auth::{AuthError, AuthFailureReason};
    use swu_core::client::{ClientError, SwuApiClient};
    use swu_core::qr_login::QrLoginError;
    use swu_core::service::CheckinService;

    #[derive(Default)]
    struct HeadlessQueue {
        tasks: Mutex<VecDeque<Box<dyn FnOnce() + Send>>>,
        cv: Condvar,
    }

    fn headless_queue() -> &'static HeadlessQueue {
        static QUEUE: OnceLock<HeadlessQueue> = OnceLock::new();
        QUEUE.get_or_init(HeadlessQueue::default)
    }

    struct HeadlessProxy;

    impl EventLoopProxy for HeadlessProxy {
        fn quit_event_loop(&self) -> Result<(), slint::EventLoopError> {
            Ok(())
        }

        fn invoke_from_event_loop(
            &self,
            event: Box<dyn FnOnce() + Send>,
        ) -> Result<(), slint::EventLoopError> {
            let q = headless_queue();
            let mut guard = q.tasks.lock().unwrap();
            guard.push_back(event);
            q.cv.notify_all();
            Ok(())
        }
    }

    struct HeadlessPlatform;

    impl Platform for HeadlessPlatform {
        fn create_window_adapter(
            &self,
        ) -> Result<std::rc::Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
        }

        fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
            Some(Box::new(HeadlessProxy))
        }
    }

    fn drain_headless_events() {
        let q = headless_queue();
        loop {
            let next = { q.tasks.lock().unwrap().pop_front() };
            let Some(task) = next else {
                break;
            };
            slint::platform::update_timers_and_animations();
            task();
        }
    }

    fn pump_headless_events_until(timeout: Duration, mut predicate: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        let q = headless_queue();
        loop {
            drain_headless_events();
            if predicate() {
                return true;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let guard = q.tasks.lock().unwrap();
            if guard.is_empty() {
                let _ =
                    q.cv.wait_timeout(guard, remaining.min(Duration::from_millis(20)));
            }
        }
    }

    type UiJob = Box<dyn FnOnce() + Send>;

    fn run_on_headless_ui_thread<F>(job: F)
    where
        F: FnOnce() + Send + 'static,
    {
        static SENDER: OnceLock<mpsc::Sender<(UiJob, mpsc::Sender<std::thread::Result<()>>)>> =
            OnceLock::new();
        let tx = SENDER.get_or_init(|| {
            let (tx, rx) = mpsc::channel::<(UiJob, mpsc::Sender<std::thread::Result<()>>)>();
            let (ready_tx, ready_rx) = mpsc::channel();
            std::thread::Builder::new()
                .name("headless-slint-ui".to_owned())
                .spawn(move || {
                    let _ = slint::platform::set_platform(Box::new(HeadlessPlatform));
                    let _ = ready_tx.send(());
                    while let Ok((work, done_tx)) = rx.recv() {
                        let res = std::panic::catch_unwind(AssertUnwindSafe(|| {
                            work();
                            drain_headless_events();
                        }));
                        let _ = done_tx.send(res);
                    }
                })
                .expect("spawn headless UI thread");
            ready_rx.recv().unwrap();
            tx
        });
        let (done_tx, done_rx) = mpsc::channel();
        tx.send((Box::new(job), done_tx)).unwrap();
        if let Err(payload) = done_rx.recv().unwrap() {
            std::panic::resume_unwind(payload);
        }
    }

    #[derive(Clone)]
    struct UiStubClient {
        student_id: String,
        unauthorized: Arc<AtomicBool>,
        submit_count: Arc<AtomicUsize>,
    }

    impl UiStubClient {
        fn new(student_id: &str) -> Self {
            Self {
                student_id: student_id.to_owned(),
                unauthorized: Arc::new(AtomicBool::new(false)),
                submit_count: Arc::new(AtomicUsize::new(0)),
            }
        }
    }

    impl SwuApiClient for UiStubClient {
        fn get_student_profile(&self) -> Result<StudentProfile, ClientError> {
            if self.unauthorized.load(Ordering::Acquire) {
                return Err(ClientError::HttpStatus(401));
            }
            Ok(StudentProfile {
                student_id: self.student_id.clone(),
            })
        }

        fn get_dormitory_info(&self) -> Result<DormitoryInfo, ClientError> {
            Ok(DormitoryInfo {
                latitude: 29.8,
                longitude: 106.4,
                building: "橘园一舍".to_owned(),
                room: "101".to_owned(),
            })
        }

        fn get_transition(&self) -> Result<Option<Transition>, ClientError> {
            Ok(Some(Transition {
                record_id: Some(JsonId::Str("rec-1".to_owned())),
                form_id: Some(JsonId::Str("form-1".to_owned())),
                checkin_status: if self.submit_count.load(Ordering::Relaxed) > 0 {
                    "已签到".to_owned()
                } else {
                    "未签到".to_owned()
                },
            }))
        }

        fn get_leave_record_set(&self) -> Result<LeaveRecords, ClientError> {
            Ok(LeaveRecords::default())
        }

        fn submit_checkin_form(
            &self,
            _form_id: &JsonId,
            _payload: &Value,
        ) -> Result<Value, ClientError> {
            self.submit_count.fetch_add(1, Ordering::Relaxed);
            Ok(serde_json::json!({ "code": 200 }))
        }
    }

    #[test]
    fn slint_ui_renders_confirms_and_guards_busy_close() {
        run_on_headless_ui_thread(|| {
            let dir = tempfile::tempdir().unwrap();
            let backend: Arc<dyn DesktopBackendApi> =
                Arc::new(MacOSBackend::with_root_and_keychain(
                    dir.path(),
                    Arc::new(crate::macos::SystemKeychain::new()),
                ));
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

            // Minimum size renders cleanly on both macOS and Windows layouts.
            window.window().set_size(slint::PhysicalSize::new(820, 695));
            let min_snapshot = window.window().take_snapshot().unwrap();
            assert_eq!(min_snapshot.width(), 820);
            assert_eq!(min_snapshot.height(), 695);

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
            window.hide().unwrap();

            // Windows layout minimum size smoke check.
            let win_backend: Arc<dyn DesktopBackendApi> =
                Arc::new(WindowsBackend::with_root(dir.path().join("win")));
            let win_window = AppWindow::new().unwrap();
            let _win_ctrl =
                bind_app_window(&win_window, win_backend, PlatformCapabilities::windows());
            win_window
                .window()
                .set_size(slint::PhysicalSize::new(820, 655));
            win_window.show().unwrap();
            assert!(pump_headless_events_until(Duration::from_secs(3), || {
                win_window.get_schedule_state_known() || !win_window.get_busy()
            }));
            let win_snapshot = win_window.window().take_snapshot().unwrap();
            assert_eq!(win_snapshot.width(), 820);
            assert_eq!(win_snapshot.height(), 655);
            win_window.hide().unwrap();
        });
    }

    #[test]
    fn slint_ui_qr_dialog_renders_refreshes_and_cancels() {
        run_on_headless_ui_thread(|| {
            let dir = tempfile::tempdir().unwrap();
            let attempt = Arc::new(AtomicUsize::new(0));
            let attempt_hook = Arc::clone(&attempt);
            let third_cancel_observed = Arc::new(AtomicBool::new(false));
            let third_cancel_hook = Arc::clone(&third_cancel_observed);
            let client = UiStubClient::new("20260001");

            let raw_backend = MacOSBackend::with_root_and_keychain(
                dir.path(),
                Arc::new(crate::macos::SystemKeychain::new()),
            )
            .with_operations_transform(move |ops, _| {
                let c = client.clone();
                let attempts = Arc::clone(&attempt_hook);
                let cancel_flag = Arc::clone(&third_cancel_hook);
                ops.with_qr_authenticator(move |cancel, on_event| {
                    let n = attempts.fetch_add(1, Ordering::AcqRel);
                    on_event(QrLoginEvent::QrReady {
                        qr_url: format!("https://oapi.dingtalk.com/connect/qrcommit?code=qr-{n}"),
                        expires_in_secs: 120,
                    });
                    match n {
                        0 => Err(QrLoginError::Expired),
                        1 => {
                            on_event(QrLoginEvent::ScannedAwaitingConfirm);
                            on_event(QrLoginEvent::ExchangingToken);
                            Ok("SECRET_QR_TOKEN_NEVER_LOG".to_owned())
                        }
                        _ => {
                            let deadline = Instant::now() + Duration::from_secs(3);
                            while !cancel.load(Ordering::Acquire) {
                                if Instant::now() >= deadline {
                                    return Err(QrLoginError::Expired);
                                }
                                std::thread::sleep(Duration::from_millis(10));
                            }
                            cancel_flag.store(true, Ordering::Release);
                            Err(QrLoginError::Cancelled)
                        }
                    }
                })
                .with_service_customizer(move |svc: CheckinService| {
                    let c2 = c.clone();
                    svc.with_client_factory(move |tok, _| {
                        assert_eq!(tok, "SECRET_QR_TOKEN_NEVER_LOG");
                        Ok(Box::new(c2.clone()))
                    })
                })
            });

            let backend: Arc<dyn DesktopBackendApi> = Arc::new(raw_backend);
            let window = AppWindow::new().unwrap();
            let _controller = bind_app_window(&window, backend, PlatformCapabilities::macos());
            window.window().set_size(slint::PhysicalSize::new(960, 740));
            window.show().unwrap();

            // Missing student ID opens notice instead of QR modal.
            window.invoke_qr_login_requested();
            assert_eq!(window.get_active_dialog(), DialogKind::Notice);
            assert_eq!(window.get_dialog_title(), "请填写学号");
            window.invoke_close_dialog();

            // Attempt 1: emits QrReady then expires, keeping QR dialog open with refresh enabled.
            window.set_username("20260001".into());
            window.invoke_qr_login_requested();
            assert_eq!(window.get_active_dialog(), DialogKind::QrLogin);
            assert!(pump_headless_events_until(Duration::from_secs(3), || {
                window.get_qr_can_refresh()
                    && window.get_qr_status_text() == DesktopErrorCode::QrLoginExpired.message()
            }));
            assert_eq!(window.get_active_dialog(), DialogKind::QrLogin);
            assert!(window.get_qr_image().size().width > 0);
            assert!(window.get_qr_image().size().height > 0);
            let qr_snap = window.window().take_snapshot().unwrap();
            assert!(qr_snap.width() > 0 && qr_snap.height() > 0);

            // Attempt 2: refresh succeeds, closes dialog, sets has_cached_token, and never leaks token.
            window.invoke_qr_refresh_requested();
            assert!(pump_headless_events_until(Duration::from_secs(3), || {
                window.get_active_dialog() == DialogKind::None && window.get_has_cached_token()
            }));
            assert!(
                window
                    .get_log_text()
                    .contains(PlatformCapabilities::macos().imported_notice)
            );
            assert!(!window.get_log_text().contains("SECRET_QR_TOKEN_NEVER_LOG"));

            // Clear cached token before testing cancel.
            window.invoke_clear_token_clicked();
            assert!(pump_headless_events_until(Duration::from_secs(3), || {
                !window.get_busy() && !window.get_has_cached_token()
            }));

            // Attempt 3: emits QrReady then user cancels via Escape key event.
            window.invoke_qr_login_requested();
            assert!(pump_headless_events_until(Duration::from_secs(3), || {
                window.get_qr_image().size().width > 0
            }));
            let escape_text: SharedString = Key::Escape.into();
            window
                .window()
                .try_dispatch_event(WindowEvent::KeyPressed {
                    text: escape_text.clone(),
                })
                .unwrap();
            window
                .window()
                .try_dispatch_event(WindowEvent::KeyReleased { text: escape_text })
                .unwrap();
            assert_eq!(window.get_active_dialog(), DialogKind::None);
            assert_eq!(window.get_qr_image().size().width, 0);
            assert!(!window.get_has_cached_token());
            assert!(
                window
                    .get_log_text()
                    .contains(DesktopErrorCode::QrLoginCancelled.message())
            );
            let wait_deadline = Instant::now() + Duration::from_secs(2);
            while !third_cancel_observed.load(Ordering::Acquire) && Instant::now() < wait_deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(third_cancel_observed.load(Ordering::Acquire));

            window.hide().unwrap();
        });
    }

    #[test]
    fn slint_ui_import_fallback_masks_wipes_and_redacts_secrets() {
        run_on_headless_ui_thread(|| {
            let dir = tempfile::tempdir().unwrap();
            let client = UiStubClient::new("20260001");
            let raw_backend = MacOSBackend::with_root_and_keychain(
                dir.path(),
                Arc::new(crate::macos::SystemKeychain::new()),
            )
            .with_operations_transform(move |ops, _| {
                let c = client.clone();
                ops.with_service_customizer(move |svc: CheckinService| {
                    let c2 = c.clone();
                    svc.with_cookie_authenticator(|raw, _| {
                        if raw == "TGC=SECRET_COOKIE_GOOD" {
                            Ok("SECRET_DERIVED_TOKEN".to_owned())
                        } else {
                            Err(AuthError::from(AuthFailureReason::CredentialRejected))
                        }
                    })
                    .with_client_factory(move |tok, _| {
                        if tok == "SECRET_DERIVED_TOKEN" {
                            Ok(Box::new(c2.clone()))
                        } else {
                            Err(ClientError::HttpStatus(401))
                        }
                    })
                })
            });

            let backend: Arc<dyn DesktopBackendApi> = Arc::new(raw_backend);
            let window = AppWindow::new().unwrap();
            let _controller = bind_app_window(&window, backend, PlatformCapabilities::macos());
            window.window().set_size(slint::PhysicalSize::new(960, 740));
            window.show().unwrap();

            window.set_username("20260001".into());
            window.invoke_import_fallback_requested();
            assert_eq!(window.get_active_dialog(), DialogKind::ImportFallback);
            assert_eq!(window.get_import_mode(), "token");
            let import_snap = window.window().take_snapshot().unwrap();
            assert!(import_snap.width() > 0 && import_snap.height() > 0);

            // Switching radio mode wipes secret_input.
            window.set_secret_input("SECRET_SWITCH_MODE".into());
            let radio_pos = slint::LogicalPosition::new(300.0, 360.0);
            window
                .window()
                .try_dispatch_event(WindowEvent::PointerMoved {
                    position: radio_pos,
                })
                .unwrap();
            window
                .window()
                .try_dispatch_event(WindowEvent::PointerPressed {
                    position: radio_pos,
                    button: slint::platform::PointerEventButton::Left,
                })
                .unwrap();
            window
                .window()
                .try_dispatch_event(WindowEvent::PointerReleased {
                    position: radio_pos,
                    button: slint::platform::PointerEventButton::Left,
                })
                .unwrap();
            assert_eq!(window.get_import_mode(), "cookie");
            assert_eq!(window.get_secret_input(), "");

            // Cancel wipes secret_input.
            window.set_secret_input("SECRET_CANCEL_INPUT".into());
            window.invoke_close_dialog();
            assert_eq!(window.get_active_dialog(), DialogKind::None);
            assert_eq!(window.get_secret_input(), "");

            // Confirm rejected cookie -> wipes secret_input immediately, logs closed error without secret.
            window.invoke_import_fallback_requested();
            window.set_import_mode("cookie".into());
            window.set_secret_input("TGC=SECRET_COOKIE_BAD".into());
            window.invoke_import_fallback_confirmed();
            assert_eq!(window.get_secret_input(), "");
            assert_eq!(window.get_active_dialog(), DialogKind::None);
            assert!(pump_headless_events_until(Duration::from_secs(3), || {
                !window.get_busy()
                    && window
                        .get_log_text()
                        .contains(DesktopErrorCode::SessionImportRejected.message())
            }));
            assert!(!window.get_has_cached_token());
            assert!(!window.get_log_text().contains("SECRET_COOKIE_BAD"));

            // Confirm valid cookie -> wipes secret_input, sets has_cached_token, never logs secret.
            window.invoke_import_fallback_requested();
            window.set_import_mode("cookie".into());
            window.set_secret_input("TGC=SECRET_COOKIE_GOOD".into());
            window.invoke_import_fallback_confirmed();
            assert_eq!(window.get_secret_input(), "");
            assert!(pump_headless_events_until(Duration::from_secs(3), || {
                !window.get_busy() && window.get_has_cached_token()
            }));
            let log = window.get_log_text().to_string();
            assert!(log.contains(PlatformCapabilities::macos().imported_notice));
            assert!(!log.contains("SECRET_COOKIE_GOOD"));
            assert!(!log.contains("SECRET_DERIVED_TOKEN"));

            // Window close request also wipes any leftover secret_input.
            window.invoke_import_fallback_requested();
            window.set_secret_input("SECRET_CLOSE_INPUT".into());
            assert!(
                window
                    .window()
                    .try_dispatch_event(slint::platform::WindowEvent::CloseRequested)
                    .is_ok()
            );
            assert_eq!(window.get_secret_input(), "");

            window.hide().unwrap();
        });
    }

    #[test]
    fn slint_ui_passwordless_actions_and_clear_token_sync() {
        run_on_headless_ui_thread(|| {
            let dir = tempfile::tempdir().unwrap();
            let client = UiStubClient::new("20260001");
            let unauthorized = Arc::clone(&client.unauthorized);
            let submits = Arc::clone(&client.submit_count);

            let raw_backend = MacOSBackend::with_root_and_keychain(
                dir.path(),
                Arc::new(crate::macos::SystemKeychain::new()),
            )
            .with_operations_transform(move |ops, _| {
                let c = client.clone();
                ops.with_lock_path(dir.path().join("ui.lock"))
                    .with_probe_only(false)
                    .with_service_customizer(move |svc: CheckinService| {
                        let c2 = c.clone();
                        svc.with_client_factory(move |_, _| Ok(Box::new(c2.clone())))
                            .with_sleep(|_| {})
                    })
            });

            let backend: Arc<dyn DesktopBackendApi> = Arc::new(raw_backend);
            let window = AppWindow::new().unwrap();
            let _controller = bind_app_window(&window, backend, PlatformCapabilities::macos());
            window.window().set_size(slint::PhysicalSize::new(960, 740));
            window.show().unwrap();

            window.set_username("20260001".into());
            window.invoke_username_changed();
            assert!(!window.get_has_cached_token());

            // Passwordless actions without token show notice.
            window.invoke_probe_clicked();
            assert_eq!(window.get_active_dialog(), DialogKind::Notice);
            assert_eq!(window.get_dialog_title(), "请填写认证信息");
            window.invoke_close_dialog();

            // Import valid token via fallback dialog with empty password.
            window.invoke_import_fallback_requested();
            window.set_secret_input("VALID_UI_TOKEN".into());
            window.invoke_import_fallback_confirmed();
            assert!(pump_headless_events_until(Duration::from_secs(3), || {
                !window.get_busy() && window.get_has_cached_token()
            }));

            // Passwordless diagnose succeeds.
            window.invoke_diagnose_clicked();
            assert!(pump_headless_events_until(Duration::from_secs(3), || {
                !window.get_busy() && window.get_log_text().contains("登录检测通过（未提交签到）")
            }));

            // Passwordless probe succeeds.
            window.invoke_probe_clicked();
            assert!(pump_headless_events_until(Duration::from_secs(3), || {
                !window.get_busy() && window.get_log_text().contains("检测到待签到任务（未提交）")
            }));
            assert_eq!(submits.load(Ordering::Relaxed), 0);

            // Passwordless manual check-in requires confirmation dialog and submits once.
            window.invoke_checkin_requested();
            assert_eq!(window.get_active_dialog(), DialogKind::ConfirmCheckin);
            window.set_active_dialog(DialogKind::None);
            window.invoke_checkin_confirmed();
            assert!(pump_headless_events_until(Duration::from_secs(3), || {
                !window.get_busy() && submits.load(Ordering::Relaxed) == 1
            }));
            assert!(window.get_has_cached_token());

            // Expired token evicted on probe automatically syncs has_cached_token back to false.
            unauthorized.store(true, Ordering::Release);
            window.invoke_probe_clicked();
            assert!(pump_headless_events_until(Duration::from_secs(3), || {
                !window.get_busy() && !window.get_has_cached_token()
            }));

            // Username switching syncs has_cached_token cleanly.
            unauthorized.store(false, Ordering::Release);
            window.invoke_import_fallback_requested();
            window.set_secret_input("VALID_UI_TOKEN_2".into());
            window.invoke_import_fallback_confirmed();
            assert!(pump_headless_events_until(Duration::from_secs(3), || {
                !window.get_busy() && window.get_has_cached_token()
            }));
            window.set_username("20269999".into());
            window.invoke_username_changed();
            assert!(!window.get_has_cached_token());
            window.set_username("20260001".into());
            window.invoke_username_changed();
            assert!(window.get_has_cached_token());

            window.hide().unwrap();
        });
    }
}
