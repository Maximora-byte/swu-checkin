//! Windows desktop operations; no network, credential reads or tasks on construction.

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use chrono::{DateTime, FixedOffset, SecondsFormat, TimeZone, Utc};
use serde_json::{Value, json};
use swu_core::client::HttpSwuClient;
use swu_core::login::ReqwestAuthSession;
use swu_core::models::CheckinResult;
use swu_core::qr_login::QrLoginEvent;
use swu_core::status::CheckinStatus;
use swu_core::time_utils::{now_shanghai, today_shanghai};
use swu_platform::lock::RuntimeLock;

use crate::errors::{DesktopError, DesktopErrorCode};
use crate::operations::{DesktopOperations, OperationError};

pub const TASK_NAME: &str = "SWUCheckin-Desktop";
pub const LEGACY_TASK_NAME: &str = "SWUCheckin-Daily";
pub const TASK_NS: &str = "http://schemas.microsoft.com/windows/2004/02/mit/task";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DpapiError;

impl fmt::Display for DpapiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DPAPI operation failed")
    }
}

impl std::error::Error for DpapiError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TaskCommandError;

impl fmt::Display for TaskCommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("task scheduler command failed")
    }
}

impl std::error::Error for TaskCommandError {}

pub trait DpapiProtector: Send + Sync {
    fn protect(&self, plain: &[u8]) -> Result<Vec<u8>, DpapiError>;
    fn unprotect(&self, cipher: &[u8]) -> Result<Vec<u8>, DpapiError>;
}

pub struct SystemDpapiProtector;

impl DpapiProtector for SystemDpapiProtector {
    fn protect(&self, plain: &[u8]) -> Result<Vec<u8>, DpapiError> {
        #[cfg(windows)]
        {
            swu_platform::dpapi::dpapi_protect(plain).map_err(|_| DpapiError)
        }
        #[cfg(not(windows))]
        {
            let _ = plain;
            Err(DpapiError)
        }
    }

    fn unprotect(&self, cipher: &[u8]) -> Result<Vec<u8>, DpapiError> {
        #[cfg(windows)]
        {
            swu_platform::dpapi::dpapi_unprotect(cipher).map_err(|_| DpapiError)
        }
        #[cfg(not(windows))]
        {
            let _ = cipher;
            Err(DpapiError)
        }
    }
}

pub trait TaskScheduler: Send + Sync {
    fn task_exists(&self, name: &str) -> Result<bool, DesktopError>;
    fn create_task(&self, name: &str, xml_path: &Path) -> Result<(), TaskCommandError>;
    fn delete_task(&self, name: &str) -> Result<(), TaskCommandError>;
    fn current_user_sid(&self) -> Result<String, DesktopError>;
}

pub struct Win32TaskScheduler;

#[cfg(windows)]
mod native {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::Instant;

    use windows::Win32::Foundation::{
        CloseHandle, ERROR_FILE_NOT_FOUND, HANDLE, HLOCAL, LocalFree, RPC_E_CHANGED_MODE, S_FALSE,
        S_OK,
    };
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::System::TaskScheduler::{
        ITaskService, TaskScheduler as CLSID_TaskScheduler,
    };
    use windows::Win32::System::Threading::{
        CREATE_NO_WINDOW, GetCurrentProcess, OpenProcessToken,
    };
    use windows::Win32::System::Variant::VARIANT;
    use windows::core::{BSTR, HRESULT, PWSTR};

    struct ComGuard(bool);

    impl ComGuard {
        fn initialize() -> Result<Self, DesktopError> {
            // SAFETY: initializes COM apartment for the current thread when not already set.
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if hr == S_OK || hr == S_FALSE {
                Ok(Self(true))
            } else if hr == RPC_E_CHANGED_MODE {
                Ok(Self(false))
            } else {
                Err(DesktopError::new(DesktopErrorCode::TaskQueryFailed))
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: matches a successful CoInitializeEx call on this thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    struct HandleGuard(HANDLE);

    impl Drop for HandleGuard {
        fn drop(&mut self) {
            // SAFETY: closes the owned process token handle.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    struct LocalStrGuard(PWSTR);

    impl Drop for LocalStrGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: pointer was allocated by ConvertSidToStringSidW via LocalAlloc.
                unsafe {
                    let _ = LocalFree(Some(HLOCAL(self.0.0.cast())));
                }
            }
        }
    }

    pub(super) fn com_task_exists(name: &str) -> Result<bool, DesktopError> {
        let _com = ComGuard::initialize()?;
        // SAFETY: TaskScheduler CLSID and ITaskService are standard Windows Task Scheduler 2.0 COM types.
        let service: ITaskService =
            unsafe { CoCreateInstance(&CLSID_TaskScheduler, None, CLSCTX_INPROC_SERVER) }
                .map_err(|_| DesktopError::new(DesktopErrorCode::TaskQueryFailed))?;
        let empty = VARIANT::default();
        // SAFETY: connects to the local Task Scheduler service with current-user context.
        unsafe { service.Connect(&empty, &empty, &empty, &empty) }
            .map_err(|_| DesktopError::new(DesktopErrorCode::TaskQueryFailed))?;
        // SAFETY: retrieves the root folder `\`.
        let folder = unsafe { service.GetFolder(&BSTR::from("\\")) }
            .map_err(|_| DesktopError::new(DesktopErrorCode::TaskQueryFailed))?;
        let task_bstr = BSTR::from(name);
        // SAFETY: queries the exact task path; only ERROR_FILE_NOT_FOUND indicates definite absence.
        match unsafe { folder.GetTask(&task_bstr) } {
            Ok(_) => Ok(true),
            Err(err) if err.code() == HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0) => Ok(false),
            Err(_) => Err(DesktopError::new(DesktopErrorCode::TaskQueryFailed)),
        }
    }

    pub(super) fn process_user_sid() -> Result<String, DesktopError> {
        let mut token = HANDLE::default();
        // SAFETY: GetCurrentProcess returns a pseudo-handle; token is closed by HandleGuard.
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
            .map_err(|_| DesktopError::new(DesktopErrorCode::UserIdentityFailed))?;
        let _token_guard = HandleGuard(token);

        let mut needed: u32 = 0;
        // SAFETY: query required buffer size for TokenUser.
        let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
        if needed == 0 {
            return Err(DesktopError::new(DesktopErrorCode::UserIdentityFailed));
        }
        let mut buf = vec![0u8; needed as usize];
        // SAFETY: buf has size `needed` bytes aligned sufficiently for reading TOKEN_USER via read_unaligned.
        unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                Some(buf.as_mut_ptr().cast()),
                needed,
                &mut needed,
            )
        }
        .map_err(|_| DesktopError::new(DesktopErrorCode::UserIdentityFailed))?;
        if (buf.len()) < std::mem::size_of::<TOKEN_USER>() {
            return Err(DesktopError::new(DesktopErrorCode::UserIdentityFailed));
        }
        // SAFETY: GetTokenInformation populated a valid TOKEN_USER structure at the start of buf.
        let token_user = unsafe { std::ptr::read_unaligned(buf.as_ptr().cast::<TOKEN_USER>()) };
        let mut raw_sid = PWSTR::null();
        // SAFETY: converts token user's SID into a LocalAlloc wide string freed by LocalStrGuard.
        unsafe { ConvertSidToStringSidW(token_user.User.Sid, &mut raw_sid) }
            .map_err(|_| DesktopError::new(DesktopErrorCode::UserIdentityFailed))?;
        let _sid_guard = LocalStrGuard(raw_sid);
        // SAFETY: ConvertSidToStringSidW succeeded and populated a NUL-terminated UTF-16 string.
        let sid = unsafe { raw_sid.to_string() }
            .map_err(|_| DesktopError::new(DesktopErrorCode::UserIdentityFailed))?;
        if !sid.starts_with("S-1-") {
            return Err(DesktopError::new(DesktopErrorCode::UserIdentityFailed));
        }
        Ok(sid)
    }

    pub(super) fn run_schtasks(args: &[&std::ffi::OsStr]) -> Result<(), TaskCommandError> {
        let sys_root = std::env::var_os("SystemRoot")
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| std::ffi::OsString::from(r"C:\Windows"));
        let exe = PathBuf::from(sys_root)
            .join("System32")
            .join("schtasks.exe");
        let mut child = Command::new(exe)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .map_err(|_| TaskCommandError)?;
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    return if status.success() {
                        Ok(())
                    } else {
                        Err(TaskCommandError)
                    };
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(TaskCommandError);
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(TaskCommandError);
                }
            }
        }
    }
}

impl TaskScheduler for Win32TaskScheduler {
    fn task_exists(&self, name: &str) -> Result<bool, DesktopError> {
        #[cfg(windows)]
        {
            native::com_task_exists(name)
        }
        #[cfg(not(windows))]
        {
            let _ = name;
            Err(DesktopError::new(DesktopErrorCode::TaskWindowsRequired))
        }
    }

    fn create_task(&self, name: &str, xml_path: &Path) -> Result<(), TaskCommandError> {
        #[cfg(windows)]
        {
            use std::ffi::OsStr;
            native::run_schtasks(&[
                OsStr::new("/Create"),
                OsStr::new("/TN"),
                OsStr::new(name),
                OsStr::new("/XML"),
                xml_path.as_os_str(),
                OsStr::new("/F"),
            ])
        }
        #[cfg(not(windows))]
        {
            let _ = (name, xml_path);
            Err(TaskCommandError)
        }
    }

    fn delete_task(&self, name: &str) -> Result<(), TaskCommandError> {
        #[cfg(windows)]
        {
            use std::ffi::OsStr;
            native::run_schtasks(&[
                OsStr::new("/Delete"),
                OsStr::new("/TN"),
                OsStr::new(name),
                OsStr::new("/F"),
            ])
        }
        #[cfg(not(windows))]
        {
            let _ = name;
            Err(TaskCommandError)
        }
    }

    fn current_user_sid(&self) -> Result<String, DesktopError> {
        #[cfg(windows)]
        {
            native::process_user_sid()
        }
        #[cfg(not(windows))]
        {
            Err(DesktopError::new(DesktopErrorCode::TaskWindowsRequired))
        }
    }
}

pub fn app_root() -> Result<PathBuf, DesktopError> {
    #[cfg(windows)]
    {
        let value = std::env::var("LOCALAPPDATA").unwrap_or_default();
        let trimmed = value.trim();
        if trimmed.is_empty() || !Path::new(trimmed).is_absolute() {
            return Err(DesktopError::new(DesktopErrorCode::WindowsRequired));
        }
        Ok(PathBuf::from(trimmed).join("SWUCheckin"))
    }
    #[cfg(not(windows))]
    {
        Err(DesktopError::new(DesktopErrorCode::WindowsRequired))
    }
}

pub fn atomic_write(path: &Path, data: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::Builder::new()
        .prefix(".desktop-")
        .tempfile_in(parent)?;
    temp.write_all(data)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|err| err.error)?;
    Ok(())
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

/// PureWindowsPath-equivalent parent calculation usable on every platform.
pub fn windows_parent_dir(executable: &str) -> String {
    let normalized = executable.replace('/', "\\");
    let bytes = normalized.as_bytes();
    let (root, rest) = if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes[2] == b'\\'
    {
        (&normalized[..3], &normalized[3..])
    } else if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        (&normalized[..2], &normalized[2..])
    } else if normalized.starts_with('\\') {
        ("\\", normalized.trim_start_matches('\\'))
    } else {
        ("", normalized.as_str())
    };
    let trimmed = rest.trim_end_matches('\\');
    match trimmed.rfind('\\') {
        Some(pos) => format!("{root}{}", &trimmed[..pos]),
        None => {
            if !root.is_empty() {
                root.to_owned()
            } else {
                ".".to_owned()
            }
        }
    }
}

/// Build a UTF-16 LE BOM XML task definition matching Python `task_xml`.
pub fn build_task_xml(
    exe_path: &str,
    sid: &str,
    now: Option<DateTime<Utc>>,
) -> Result<Vec<u8>, DesktopError> {
    if exe_path.is_empty() || sid.is_empty() {
        return Err(DesktopError::new(DesktopErrorCode::TaskIdentityMissing));
    }
    let shanghai = FixedOffset::east_opt(8 * 3600).expect("fixed +08:00 offset is valid");
    let current = now.unwrap_or_else(Utc::now).with_timezone(&shanghai);

    let mut triggers = String::new();
    for minute in [10, 29, 45] {
        let naive = current
            .date_naive()
            .and_hms_opt(21, minute, 0)
            .expect("21:MM:00 is always valid");
        let mut boundary = shanghai
            .from_local_datetime(&naive)
            .single()
            .expect("fixed offset local datetime is unambiguous");
        if boundary <= current {
            boundary += chrono::Duration::days(1);
        }
        let iso = boundary.to_rfc3339_opts(SecondsFormat::Secs, false);
        triggers.push_str(&format!(
            "<CalendarTrigger><StartBoundary>{iso}</StartBoundary><Enabled>true</Enabled><ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay></CalendarTrigger>"
        ));
    }

    let escaped_sid = xml_escape(sid);
    let escaped_exe = xml_escape(exe_path);
    let escaped_workdir = xml_escape(&windows_parent_dir(exe_path));

    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"utf-16\"?>\
<Task version=\"1.4\" xmlns=\"{TASK_NS}\">\
<RegistrationInfo><Description>SWU Check-in desktop: user-selected scheduled mode</Description></RegistrationInfo>\
<Triggers>{triggers}</Triggers>\
<Principals><Principal id=\"Author\"><UserId>{escaped_sid}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>\
<Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><StartWhenAvailable>false</StartWhenAvailable><RunOnlyIfNetworkAvailable>true</RunOnlyIfNetworkAvailable><ExecutionTimeLimit>PT15M</ExecutionTimeLimit><Enabled>true</Enabled></Settings>\
<Actions Context=\"Author\"><Exec><Command>{escaped_exe}</Command><Arguments>--scheduled</Arguments><WorkingDirectory>{escaped_workdir}</WorkingDirectory></Exec></Actions>\
</Task>"
    );

    let mut bytes = Vec::with_capacity(2 + xml.len() * 2);
    bytes.extend_from_slice(&[0xFF, 0xFE]);
    for unit in xml.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    Ok(bytes)
}

pub fn is_installed_runtime(exe_path: &Path) -> bool {
    if cfg!(debug_assertions) {
        return false;
    }
    let in_cargo_target = exe_path.ancestors().any(|dir| {
        dir.file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("target"))
            && dir.parent().is_some_and(|p| p.join("Cargo.toml").is_file())
    });
    !in_cargo_target
}

fn unique_hex_token() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = u128::from(std::process::id());
    let mix = nanos ^ (pid << 64) ^ (u128::from(seq) << 32);
    format!("{mix:032x}")
}

type WriteHook = Arc<dyn Fn(&Path, &[u8]) -> io::Result<()> + Send + Sync>;
type DiagnoseOverride = Arc<dyn Fn(&str, &str) -> bool + Send + Sync>;

#[derive(Clone, Debug, Default)]
struct DesktopConfig {
    enabled: Option<bool>,
    mode: Option<Value>,
}

pub struct WindowsBackend {
    operations: DesktopOperations,
    dpapi: Arc<dyn DpapiProtector>,
    scheduler: Arc<dyn TaskScheduler>,
    exe_path: String,
    installed_override: Option<bool>,
    write_hook: Option<WriteHook>,
    diagnose_override: Option<DiagnoseOverride>,
}

impl fmt::Debug for WindowsBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowsBackend")
            .field("root", &self.operations.root())
            .finish_non_exhaustive()
    }
}

impl WindowsBackend {
    pub fn new() -> Result<Self, DesktopError> {
        let root = app_root()?;
        let mut backend = Self::with_root(root);
        backend.operations = backend
            .operations
            .with_captcha_provider(crate::operations::default_desktop_captcha_provider());
        Ok(backend)
    }

    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        let exe_path = std::env::current_exe()
            .ok()
            .and_then(|p| p.into_os_string().into_string().ok())
            .unwrap_or_default();
        Self {
            operations: DesktopOperations::new(root),
            dpapi: Arc::new(SystemDpapiProtector),
            scheduler: Arc::new(Win32TaskScheduler),
            exe_path,
            installed_override: None,
            write_hook: None,
            diagnose_override: None,
        }
    }

    pub fn with_operations(mut self, operations: DesktopOperations) -> Self {
        self.operations = operations;
        self
    }

    pub fn with_dpapi(mut self, dpapi: Arc<dyn DpapiProtector>) -> Self {
        self.dpapi = dpapi;
        self
    }

    pub fn with_scheduler(mut self, scheduler: Arc<dyn TaskScheduler>) -> Self {
        self.scheduler = scheduler;
        self
    }

    pub fn with_exe_path(mut self, exe_path: impl Into<String>) -> Self {
        self.exe_path = exe_path.into();
        self
    }

    pub fn with_installed(mut self, installed: bool) -> Self {
        self.installed_override = Some(installed);
        self
    }

    pub fn with_write_hook(
        mut self,
        hook: impl Fn(&Path, &[u8]) -> io::Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.write_hook = Some(Arc::new(hook));
        self
    }

    pub fn with_diagnose_override(
        mut self,
        hook: impl Fn(&str, &str) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.diagnose_override = Some(Arc::new(hook));
        self
    }

    pub fn operations(&self) -> &DesktopOperations {
        &self.operations
    }

    pub fn credential_path(&self) -> PathBuf {
        self.operations.root().join("desktop-credentials.dpapi")
    }

    pub fn config_path(&self) -> PathBuf {
        self.operations.root().join("desktop-config.json")
    }

    fn write_file_atomic(&self, path: &Path, data: &[u8]) -> io::Result<()> {
        match &self.write_hook {
            Some(hook) => hook(path, data),
            None => atomic_write(path, data),
        }
    }

    fn is_installed(&self) -> bool {
        self.installed_override.unwrap_or_else(|| {
            !self.exe_path.is_empty() && is_installed_runtime(Path::new(&self.exe_path))
        })
    }

    fn read_config(&self) -> Result<DesktopConfig, DesktopError> {
        let raw = match fs::read_to_string(self.config_path()) {
            Ok(text) => text,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Ok(DesktopConfig::default());
            }
            Err(_) => return Err(DesktopError::new(DesktopErrorCode::ConfigDamaged)),
        };
        let value: Value = serde_json::from_str(&raw)
            .map_err(|_| DesktopError::new(DesktopErrorCode::ConfigDamaged))?;
        let obj = value
            .as_object()
            .ok_or_else(|| DesktopError::new(DesktopErrorCode::ConfigInvalid))?;
        if obj.get("schema_version").and_then(Value::as_u64) != Some(1) {
            return Err(DesktopError::new(DesktopErrorCode::ConfigInvalid));
        }
        let enabled = obj.get("enabled").and_then(Value::as_bool);
        let mode = obj.get("mode").cloned();
        Ok(DesktopConfig { enabled, mode })
    }

    fn config_matches_task(&self, exists: bool) -> bool {
        let Ok(raw) = fs::read_to_string(self.config_path()) else {
            return !exists
                && matches!(
                    fs::metadata(self.config_path()),
                    Err(e) if e.kind() == io::ErrorKind::NotFound
                );
        };
        let Ok(value) = serde_json::from_str::<Value>(&raw) else {
            return false;
        };
        let Some(obj) = value.as_object() else {
            return false;
        };
        if obj.get("schema_version").and_then(Value::as_u64) != Some(1) {
            return false;
        }
        if exists {
            obj.get("enabled") == Some(&Value::Bool(true))
                && matches!(
                    obj.get("mode").and_then(Value::as_str),
                    Some("probe" | "checkin")
                )
        } else {
            obj.get("enabled") == Some(&Value::Bool(false))
        }
    }

    pub fn save_credentials(&self, username: &str, password: &str) -> Result<(), DesktopError> {
        let trimmed = username.trim();
        if trimmed.is_empty() || password.is_empty() {
            return Err(DesktopError::new(DesktopErrorCode::CredentialsEmpty));
        }
        if self.read_config()?.enabled == Some(true) {
            return Err(DesktopError::new(DesktopErrorCode::ScheduleActive));
        }
        let data = serde_json::to_vec(&json!({
            "schema_version": 1,
            "username": trimmed,
            "password": password,
        }))
        .map_err(|_| DesktopError::new(DesktopErrorCode::CredentialSaveFailed))?;
        let protected = self
            .dpapi
            .protect(&data)
            .map_err(|_| DesktopError::new(DesktopErrorCode::CredentialSaveFailed))?;
        self.write_file_atomic(&self.credential_path(), &protected)
            .map_err(|_| DesktopError::new(DesktopErrorCode::CredentialSaveFailed))
    }

    pub fn load_credentials(&self) -> Result<Option<(String, String)>, DesktopError> {
        let encrypted = match fs::read(self.credential_path()) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(DesktopError::new(DesktopErrorCode::CredentialLoadFailed)),
        };
        let plain = self
            .dpapi
            .unprotect(&encrypted)
            .map_err(|_| DesktopError::new(DesktopErrorCode::CredentialLoadFailed))?;
        let value: Value = serde_json::from_slice(&plain)
            .map_err(|_| DesktopError::new(DesktopErrorCode::CredentialLoadFailed))?;
        let obj = value
            .as_object()
            .ok_or_else(|| DesktopError::new(DesktopErrorCode::CredentialLoadFailed))?;
        if obj.get("schema_version").and_then(Value::as_u64) != Some(1) {
            return Err(DesktopError::new(DesktopErrorCode::CredentialLoadFailed));
        }
        let username = obj
            .get("username")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| DesktopError::new(DesktopErrorCode::CredentialLoadFailed))?;
        let password = obj
            .get("password")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| DesktopError::new(DesktopErrorCode::CredentialLoadFailed))?;
        Ok(Some((username.to_owned(), password.to_owned())))
    }

    pub fn schedule_mode(&self) -> Result<Option<String>, DesktopError> {
        if !self.scheduler.task_exists(TASK_NAME)? {
            return Ok(None);
        }
        let config = self.read_config()?;
        if config.enabled != Some(true) {
            return Ok(None);
        }
        match config.mode.as_ref().and_then(Value::as_str) {
            Some(mode @ ("probe" | "checkin")) => Ok(Some(mode.to_owned())),
            _ => Err(DesktopError::new(DesktopErrorCode::ScheduleModeInvalid)),
        }
    }

    pub fn schedule_enabled(&self) -> Result<bool, DesktopError> {
        Ok(self.schedule_mode()?.is_some())
    }

    pub fn diagnose(&self, username: &str, password: &str) -> bool {
        match &self.diagnose_override {
            Some(hook) => hook(username, password),
            None => self.operations.diagnose(username, password),
        }
    }

    pub fn probe(&self, username: &str, password: &str) -> CheckinResult {
        self.operations.probe(username, password)
    }

    pub fn check_in(
        &self,
        username: &str,
        password: &str,
    ) -> Result<CheckinResult, OperationError> {
        self.operations.check_in(username, password)
    }

    pub fn status_text(&self) -> String {
        self.operations.status_text()
    }

    pub fn has_cached_token(&self, username: &str) -> bool {
        self.operations.has_cached_token(username)
    }

    pub fn clear_cached_token(&self, username: &str) -> Result<(), DesktopError> {
        self.operations.clear_cached_token(username)
    }

    pub fn import_auth_token(&self, username: &str, token: &str) -> Result<(), DesktopError> {
        self.operations.import_auth_token(username, token)
    }

    pub fn import_cas_cookie(&self, username: &str, raw_cookie: &str) -> Result<(), DesktopError> {
        self.operations.import_cas_cookie(username, raw_cookie)
    }

    pub fn run_qr_login(
        &self,
        username: &str,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(QrLoginEvent),
    ) -> Result<(), DesktopError> {
        self.operations.run_qr_login(username, cancel, on_event)
    }

    pub fn set_schedule(&self, enabled: bool, mode: &str) -> Result<(), DesktopError> {
        if !enabled {
            return self.disable_schedule();
        }
        if !matches!(mode, "probe" | "checkin") {
            return Err(DesktopError::new(DesktopErrorCode::ModeRequired));
        }
        if !self.is_installed() {
            return Err(DesktopError::new(DesktopErrorCode::FrozenRequired));
        }
        let Some((username, password)) = self.load_credentials()? else {
            return Err(DesktopError::new(
                DesktopErrorCode::SavedCredentialsRequired,
            ));
        };
        let previous_exists = self.scheduler.task_exists(TASK_NAME)?;
        let previous_valid = self.config_matches_task(previous_exists);
        if self.scheduler.task_exists(LEGACY_TASK_NAME)? {
            return Err(DesktopError::new(DesktopErrorCode::LegacyTaskExists));
        }
        if !self.diagnose(&username, &password) {
            return Err(DesktopError::new(DesktopErrorCode::DiagnosisFailed));
        }
        let sid = self.scheduler.current_user_sid()?;
        let previous_config = match fs::read(self.config_path()) {
            Ok(bytes) => Some(bytes),
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(_) => return Err(DesktopError::new(DesktopErrorCode::TaskStateUncertain)),
        };
        let payload = serde_json::to_vec(&json!({
            "schema_version": 1,
            "enabled": true,
            "mode": mode,
        }))
        .map_err(|_| DesktopError::new(DesktopErrorCode::TaskCreateFailed))?;
        let xml_bytes = build_task_xml(&self.exe_path, &sid, None)?;

        let root = self.operations.root();
        fs::create_dir_all(root)
            .map_err(|_| DesktopError::new(DesktopErrorCode::TaskCreateFailed))?;
        let mut temp_xml = tempfile::Builder::new()
            .prefix(".task-")
            .suffix(".xml")
            .tempfile_in(root)
            .map_err(|_| DesktopError::new(DesktopErrorCode::TaskCreateFailed))?;
        if temp_xml.write_all(&xml_bytes).is_err() || temp_xml.as_file().sync_all().is_err() {
            return Err(DesktopError::new(DesktopErrorCode::TaskCreateFailed));
        }
        let temp_path = temp_xml.into_temp_path();

        let mut mutation_attempted = false;
        let mut query_attempted = false;
        let mut final_exists: Option<bool> = None;

        let outcome: Result<(), DesktopError> = (|| {
            self.write_file_atomic(&self.config_path(), &payload)
                .map_err(|_| DesktopError::new(DesktopErrorCode::TaskCreateFailed))?;
            mutation_attempted = true;
            let create_ok = self.scheduler.create_task(TASK_NAME, &temp_path).is_ok();
            query_attempted = true;
            final_exists = Some(self.scheduler.task_exists(TASK_NAME)?);
            if !create_ok || final_exists != Some(true) {
                return Err(DesktopError::new(DesktopErrorCode::TaskCreateFailed));
            }
            Ok(())
        })();

        let cleanup_err = temp_path.close();

        if outcome.is_err() {
            let rollback_ok = match &previous_config {
                Some(bytes) => self.write_file_atomic(&self.config_path(), bytes).is_ok(),
                None => match fs::remove_file(self.config_path()) {
                    Ok(()) => true,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => true,
                    Err(_) => false,
                },
            };
            if !rollback_ok {
                return Err(DesktopError::new(DesktopErrorCode::TaskStateUncertain));
            }
            if mutation_attempted {
                if !query_attempted {
                    final_exists = self.scheduler.task_exists(TASK_NAME).ok();
                }
                if final_exists == Some(false) && !previous_exists && previous_valid {
                    return Err(DesktopError::new(DesktopErrorCode::TaskCreateFailed));
                }
                return Err(DesktopError::new(DesktopErrorCode::TaskStateUncertain));
            }
            return outcome;
        }

        if cleanup_err.is_err() && mutation_attempted {
            return Err(DesktopError::new(DesktopErrorCode::TaskStateUncertain));
        }
        Ok(())
    }

    fn disable_schedule(&self) -> Result<(), DesktopError> {
        if self.scheduler.task_exists(TASK_NAME)? {
            let previous_valid = self.config_matches_task(true);
            let command_ok = self.scheduler.delete_task(TASK_NAME).is_ok();
            let remains = self
                .scheduler
                .task_exists(TASK_NAME)
                .map_err(|_| DesktopError::new(DesktopErrorCode::TaskStateUncertain))?;
            if remains {
                let code = if previous_valid {
                    DesktopErrorCode::TaskDisableFailed
                } else {
                    DesktopErrorCode::TaskStateUncertain
                };
                return Err(DesktopError::new(code));
            }
            if !command_ok {
                return Err(DesktopError::new(DesktopErrorCode::TaskStateUncertain));
            }
            self.write_file_atomic(
                &self.config_path(),
                br#"{"schema_version":1,"enabled":false}"#,
            )
            .map_err(|_| DesktopError::new(DesktopErrorCode::TaskStateUncertain))?;
        } else {
            self.write_file_atomic(
                &self.config_path(),
                br#"{"schema_version":1,"enabled":false}"#,
            )
            .map_err(|_| DesktopError::new(DesktopErrorCode::TaskDisableFailed))?;
        }
        Ok(())
    }

    pub fn run_scheduled(&self) -> i32 {
        let Ok(config) = self.read_config() else {
            return 1;
        };
        if config.enabled != Some(true) {
            return 1;
        }
        let Some(mode) = config.mode.as_ref().and_then(Value::as_str) else {
            return 1;
        };
        if !matches!(mode, "probe" | "checkin") {
            return 1;
        }
        let Ok(Some((username, password))) = self.load_credentials() else {
            return 1;
        };
        let result = match mode {
            "probe" => self.probe(&username, &password),
            "checkin" => match self.check_in(&username, &password) {
                Ok(res) => res,
                Err(_) => return 1,
            },
            _ => return 1,
        };
        let record = json!({
            "at": Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true),
            "result": result,
        });
        if let Ok(encoded) = serde_json::to_vec(&record)
            && self
                .write_file_atomic(
                    &self.operations.root().join("desktop-last-run.json"),
                    &encoded,
                )
                .is_err()
        {
            self.operations
                .set_last_warning("定时结果未能保存，请检查本地磁盘。");
        }
        let Some(status) = CheckinStatus::from_code(result.code) else {
            return 1;
        };
        let ok = if mode == "probe" {
            status.is_successful_probe()
        } else {
            status.is_successful_checkin()
        };
        i32::from(!ok)
    }

    pub fn self_test(&self) -> i32 {
        self.self_test_with_ocr_hook(Some(&crate::operations::default_ocr_self_test))
    }

    pub fn self_test_with_ocr_hook(&self, ocr_hook: Option<&dyn Fn() -> Result<(), ()>>) -> i32 {
        if ReqwestAuthSession::new(Duration::from_secs(1)).is_err() {
            return 1;
        }
        if HttpSwuClient::new("synthetic-self-test-token", Duration::from_secs(1)).is_err() {
            return 1;
        }
        if now_shanghai().offset().local_minus_utc() != 8 * 3600 || today_shanghai().is_empty() {
            return 1;
        }
        if let Some(hook) = ocr_hook
            && hook().is_err()
        {
            return 1;
        }
        if cfg!(windows) {
            let synthetic = b"synthetic-self-test";
            let Ok(cipher) = self.dpapi.protect(synthetic) else {
                return 1;
            };
            let Ok(plain) = self.dpapi.unprotect(&cipher) else {
                return 1;
            };
            if plain.as_slice() != synthetic {
                return 1;
            }
            let random_task = format!("SWUCheckin-SelfTest-{}", unique_hex_token());
            match self.scheduler.task_exists(&random_task) {
                Ok(false) => {}
                Ok(true) | Err(_) => return 1,
            }
        }
        let Ok(dir) = tempfile::Builder::new()
            .prefix("swu-offline-test-")
            .tempdir()
        else {
            return 1;
        };
        match RuntimeLock::acquire(dir.path().join("test.lock")) {
            Ok(Some(_guard)) => 0,
            Ok(None) | Err(_) => 1,
        }
    }
}
