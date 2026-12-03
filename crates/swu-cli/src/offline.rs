use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use swu_core::models::{CheckinResult, RunMode};
use swu_platform::storage::load_run_status;

pub(crate) fn status(path: Option<&Path>) -> i32 {
    let path = path
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .or_else(|| {
            std::env::var_os("SWUDK_STATUS_FILE")
                .filter(|p| !p.is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| PathBuf::from("/var/lib/swu-checkin/status.json"));
    match load_run_status(&path) {
        Ok(None) => println!("尚无本地运行状态：{}", path.display()),
        Ok(Some(record)) => {
            println!("日期：{}", record.date);
            println!(
                "结果：{}",
                if record.successful {
                    "成功"
                } else {
                    "未成功"
                }
            );
            match record.attempts.last() {
                Some(attempt) => println!(
                    "最近一次：[{}] {}（{}）",
                    attempt.code, attempt.message, attempt.at
                ),
                None => println!("最近一次：无运行记录"),
            }
        }
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    }
    0
}

pub(crate) fn actions_result(input: &Path, output: &Path) -> i32 {
    let result = fs::read_to_string(input)
        .ok()
        .and_then(|raw| CheckinResult::from_json_str(&raw).ok())
        .filter(|result| result.mode == RunMode::Checkin);
    let Some(result) = result else {
        eprintln!("结构化签到结果无效：ValueError");
        return 2;
    };
    let newline = if cfg!(windows) { "\r\n" } else { "\n" };
    let body = format!(
        "status_code={}{newline}status_msg={}{newline}status_name={}{newline}full_result={}{newline}",
        result.code,
        result.message,
        result.status,
        result.to_json_compact()
    );
    if OpenOptions::new()
        .create(true)
        .append(true)
        .open(output)
        .and_then(|mut file| file.write_all(body.as_bytes()))
        .is_err()
    {
        eprintln!("无法写入 Actions 输出");
        return 2;
    }
    0
}
