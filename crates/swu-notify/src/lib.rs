//! Notification delivery with a private, per-day attempt guard.
mod email;
mod state;
mod telegram;
mod worker;

use state::NotifyState;
use std::{
    env,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotifyChannel {
    Telegram,
    Email,
}

pub fn run_notify_send_child(channel: NotifyChannel) -> i32 {
    match channel {
        NotifyChannel::Telegram => telegram::run_send_child(),
        NotifyChannel::Email => email::run_send_child(),
    }
}

fn configured_path(name: &str, default: &str) -> PathBuf {
    env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| default.into())
}

pub fn run_notify_parent(self_exe: &Path) -> i32 {
    match notify(self_exe) {
        Ok(code) => code,
        Err((code, message)) => {
            eprintln!("{message}");
            code
        }
    }
}

fn notify(self_exe: &Path) -> Result<i32, (i32, &'static str)> {
    let timeout = match env::var_os("SWUDK_NOTIFY_SEND_TIMEOUT") {
        None => 120,
        Some(raw) => raw
            .to_str()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .filter(|n| (30..=180).contains(n))
            .ok_or((
                2,
                "notify stage=config reason=invalid_timeout outcome=not_sent",
            ))?,
    };
    let channel = match env::var_os("SWUDK_NOTIFY_CHANNEL")
        .as_deref()
        .map(|s| s.to_str())
    {
        None | Some(Some("telegram")) => NotifyChannel::Telegram,
        Some(Some("email")) => NotifyChannel::Email,
        _ => {
            return Err((
                2,
                "notify stage=config reason=invalid_channel outcome=not_sent",
            ));
        }
    };
    let dry = env::var("SWUDK_NOTIFY_DRY_RUN").as_deref() == Ok("1");
    let shared = configured_path("SWUDK_STATE_DIR", "/var/lib/swu-checkin");
    let private = configured_path("SWUDK_NOTIFY_STATE_DIR", "/var/lib/swu-checkin-notify");
    let today = swu_core::time_utils::today_shanghai();
    let state_error = (1, "notify stage=guard reason=state_error outcome=not_sent");
    let guard = if dry {
        None
    } else {
        let guard =
            NotifyState::prepare(&private, &shared, &today, channel == NotifyChannel::Email)
                .map_err(|_| state_error)?;
        if guard.already_notified().map_err(|_| state_error)? {
            println!("{today} CLI 完成标记已存在，跳过；平台送达未核验");
            return Ok(0);
        }
        Some(guard)
    };
    let body = state::status_message(&shared.join("status.json"), &today);
    if env::var("SWUDK_NOTIFY_TARGET")
        .unwrap_or_default()
        .trim()
        .is_empty()
    {
        return Err((2, "通知未配置：缺少 SWUDK_NOTIFY_TARGET"));
    }
    if channel == NotifyChannel::Telegram
        && !telegram::valid_bot_token(&env::var("SWUDK_TELEGRAM_BOT_TOKEN").unwrap_or_default())
    {
        return Err((
            2,
            "notify stage=config reason=invalid_telegram_token outcome=not_sent",
        ));
    }
    if let Some(ref guard) = guard
        && !guard.claim().map_err(|_| state_error)?
    {
        return Err((
            1,
            "notify stage=guard reason=attempt_exists outcome=delivery_unverified",
        ));
    }
    if let Err(error) = worker::run(self_exe, channel, &body, Duration::from_secs(timeout)) {
        eprintln!("{error}");
        return Ok(1);
    }
    if let Some(guard) = guard {
        guard.mark_notified().map_err(|_| {
            (
                1,
                "notify stage=state reason=marker_error outcome=delivery_unverified",
            )
        })?;
        println!("{today} CLI 已退出 0；平台送达未核验");
    } else {
        println!("notify stage=dry_run outcome=not_sent");
    }
    Ok(0)
}
