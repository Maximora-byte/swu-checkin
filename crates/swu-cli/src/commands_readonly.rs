//! Read-only checks use an existing user-authorized session or explicit credentials.
//! The authenticated profile must match the requested student before any subsequent reads.

use std::io::{self, BufRead, Read};
use std::{env, sync::Arc};

use swu_core::service::{CheckinService, DoctorReport, ImportTokenError, TokenStore};
use swu_core::status::CheckinStatus;
use swu_platform::token_store::FileTokenStore;

use crate::commands_online;
use crate::interactive;

#[derive(Clone, Copy)]
pub(crate) enum ReadOperation {
    Probe { json: bool },
    Setup,
    Doctor,
}

pub(crate) fn inspect(operation: ReadOperation) -> i32 {
    match operation {
        ReadOperation::Probe { json } => {
            let creds = interactive::read_credentials(json, true);
            let token_store = FileTokenStore::default_location()
                .ok()
                .map(|store| Arc::new(store) as Arc<dyn TokenStore>);
            let service = commands_online::build_online_service(
                json,
                commands_online::default_captcha_provider(),
                commands_online::default_history_path(),
                token_store,
                creds.auth_token,
                false,
            );
            let result = service.run_probe(&creds.username, &creds.password);
            if json {
                println!("{}", result.to_json_compact());
            } else {
                println!("[{}] {}", result.code, result.message);
            }
            i32::from(
                !CheckinStatus::from_code(result.code)
                    .is_some_and(CheckinStatus::is_successful_probe),
            )
        }
        ReadOperation::Doctor => {
            let creds = interactive::read_credentials(false, true);
            let credentials = !creds.username.is_empty()
                && (!creds.password.is_empty()
                    || creds.auth_token.is_some()
                    || creds.cached_token.is_some());
            if !credentials {
                let report = DoctorReport {
                    authentication: false,
                    leave_policy: false,
                    student_profile: false,
                    dormitory_schema: false,
                    checkin_api: false,
                };
                return print_diagnostics(&report, false, false);
            }
            let effective_token = creds.auth_token.or_else(|| {
                creds
                    .password
                    .is_empty()
                    .then_some(creds.cached_token)
                    .flatten()
            });
            let service = commands_online::build_online_service(
                false,
                commands_online::default_captcha_provider(),
                commands_online::default_history_path(),
                None,
                effective_token,
                false,
            );
            let report = service.diagnose(&creds.username, &creds.password, false, false);
            print_diagnostics(&report, true, false)
        }
        ReadOperation::Setup => {
            let creds = interactive::read_credentials(false, false);
            if creds.username.is_empty() || creds.password.is_empty() {
                println!("配置验证失败：账号和密码不能为空");
                return 1;
            }
            let service = commands_online::build_online_service(
                false,
                commands_online::default_captcha_provider(),
                commands_online::default_history_path(),
                None,
                None,
                false,
            );
            let report = service.diagnose(&creds.username, &creds.password, false, false);
            print_diagnostics(&report, true, true)
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn inspect_session(
    operation: ReadOperation,
    service: CheckinService,
    user: &str,
    token: Option<String>,
) -> i32 {
    // Keep the service's token cache in memory for reads: a failed validation
    // must not overwrite or delete the cache loaded above.
    let credentials = token.is_some();
    let json_output = matches!(operation, ReadOperation::Probe { json: true });
    let service = service.with_auth_token(token).with_diagnostic(move |msg| {
        if json_output {
            eprintln!("{msg}");
        } else {
            println!("{msg}");
        }
    });
    let ReadOperation::Probe { json } = operation else {
        let report = service.diagnose(user, "", false, false);
        return print_diagnostics(
            &report,
            credentials,
            matches!(operation, ReadOperation::Setup),
        );
    };
    let result = service.run_probe(user, "");
    if json {
        println!("{}", result.to_json_compact());
    } else {
        println!("[{}] {}", result.code, result.message);
    }
    i32::from(
        !CheckinStatus::from_code(result.code).is_some_and(CheckinStatus::is_successful_probe),
    )
}

fn print_diagnostics(report: &DoctorReport, credentials: bool, setup: bool) -> i32 {
    let checks = [
        ("Runtime", true),
        ("Credentials", credentials),
        ("SWU Authentication", report.authentication),
        ("Leave API", report.leave_policy),
        ("Student Profile", report.student_profile),
        ("Dormitory Schema", report.dormitory_schema),
        ("Check-in API", report.checkin_api),
    ];
    let passed = checks.iter().all(|(_, ok)| *ok);
    if setup {
        if passed {
            println!("配置验证成功；本版本不会保存密码或创建明文凭据文件。");
            println!("自动化运行请使用受限权限的环境文件或 Secret，本地运行可继续交互输入。");
        } else {
            println!("配置验证失败；未保存任何凭据。");
        }
    } else {
        for (label, ok) in checks {
            println!("{label:<20} {}", if ok { "✓" } else { "✗" });
        }
    }
    i32::from(!passed)
}

pub(crate) fn import_token(from_stdin: bool) -> i32 {
    let user = if from_stdin {
        env::var("SWUDK_USERNAME")
            .unwrap_or_default()
            .trim()
            .to_owned()
    } else {
        interactive::read_username(false)
    };
    if user.is_empty() {
        if from_stdin {
            eprintln!("认证令牌导入失败：使用 --stdin 时请先设置 SWUDK_USERNAME");
        } else {
            eprintln!("认证令牌导入失败：账号不能为空");
        }
        return 1;
    }
    let token = if from_stdin {
        let mut line = String::new();
        // The validator accepts at most 512 token bytes, followed here by LF or CRLF.
        match io::stdin().lock().take(515).read_line(&mut line) {
            Ok(n) if n < 515 => Some(line.trim_end_matches(['\r', '\n']).to_owned()),
            _ => {
                eprintln!("认证令牌校验失败，未写入缓存。");
                return 1;
            }
        }
    } else {
        interactive::prompt_hidden("认证令牌（输入不显示）：")
    };
    let Some(token) = token.filter(|s| !s.is_empty()) else {
        eprintln!("认证令牌导入失败：认证令牌不能为空");
        return 1;
    };
    let Ok(store) = FileTokenStore::default_location() else {
        eprintln!("认证令牌缓存写入失败。");
        return 1;
    };
    let service = CheckinService::new().with_token_store(Arc::new(store));
    validate_and_save(&service, &user, &token)
}

fn validate_and_save(service: &CheckinService, user: &str, token: &str) -> i32 {
    match service.import_auth_token(user, token) {
        Ok(_) => {
            println!("认证令牌已验证并保存至受保护缓存。");
            0
        }
        Err(ImportTokenError::Auth(_)) => {
            eprintln!("认证令牌校验失败，未写入缓存。");
            1
        }
        Err(ImportTokenError::Store(_)) => {
            eprintln!("认证令牌缓存写入失败。");
            1
        }
    }
}

pub(crate) fn clear_token() -> i32 {
    let user = interactive::read_username(false);
    if user.is_empty() {
        eprintln!("清除本地认证令牌缓存失败：账号不能为空");
        return 1;
    }
    if FileTokenStore::default_location()
        .and_then(|store| store.delete(&user))
        .is_err()
    {
        eprintln!("清除本地认证令牌缓存失败。");
        return 1;
    }
    println!("已清除本地认证令牌缓存。");
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use swu_core::api_models::{DormitoryInfo, JsonId, LeaveRecords, StudentProfile, Transition};
    use swu_core::client::{ClientError, SwuApiClient};

    struct Fixture(Arc<AtomicUsize>);
    impl SwuApiClient for Fixture {
        fn get_student_profile(&self) -> Result<StudentProfile, ClientError> {
            Ok(StudentProfile {
                student_id: "fixture".into(),
            })
        }
        fn get_leave_record_set(&self) -> Result<LeaveRecords, ClientError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(LeaveRecords::default())
        }
        fn get_transition(&self) -> Result<Option<Transition>, ClientError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(None)
        }
        fn get_dormitory_info(&self) -> Result<DormitoryInfo, ClientError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(DormitoryInfo {
                latitude: 0.,
                longitude: 0.,
                building: "fixture".into(),
                room: "fixture".into(),
            })
        }
        fn submit_checkin_form(
            &self,
            _: &JsonId,
            _: &serde_json::Value,
        ) -> Result<serde_json::Value, ClientError> {
            panic!("read-only command attempted a submission")
        }
    }
    fn service(reads: Arc<AtomicUsize>) -> CheckinService {
        CheckinService::new().with_client_factory(move |_, _| Ok(Box::new(Fixture(reads.clone()))))
    }

    #[test]
    fn every_inspection_requires_a_matching_server_identity_before_business_reads() {
        for op in [
            ReadOperation::Setup,
            ReadOperation::Doctor,
            ReadOperation::Probe { json: true },
        ] {
            let reads = Arc::new(AtomicUsize::new(0));
            assert_eq!(
                inspect_session(
                    op,
                    service(reads.clone()),
                    "other",
                    Some("synthetic".into())
                ),
                1
            );
            assert_eq!(reads.load(Ordering::Relaxed), 0);
            assert_eq!(
                inspect_session(
                    op,
                    service(reads.clone()),
                    "fixture",
                    Some("synthetic".into())
                ),
                0
            );
            assert!(reads.load(Ordering::Relaxed) > 0);
        }
    }

    #[test]
    fn only_an_owner_verified_import_reaches_protected_storage() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(FileTokenStore::new(dir.path().join("cache")));
        let service = service(Arc::new(AtomicUsize::new(0))).with_token_store(store.clone());
        assert_eq!(validate_and_save(&service, "other", "synthetic"), 1);
        assert!(!store.path().exists());
        assert_eq!(validate_and_save(&service, "fixture", "synthetic"), 0);
        assert_eq!(store.get("fixture").unwrap().unwrap().student_id, "fixture");
        assert!(store.get("other").unwrap().is_none());
    }
}
