use clap::builder::{OsStringValueParser, TypedValueParser};
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "swu-checkin", version, about = "西南大学宿舍签到")]
pub struct Cli {
    /// 以 JSON 输出运行结果
    #[arg(long)]
    pub json: bool,
    /// 只读检测
    #[arg(long)]
    pub probe: bool,
    #[cfg(feature = "contract-offline")]
    #[arg(long, hide = true, exclusive = true)]
    pub contract_offline_version: bool,
    #[command(subcommand)]
    pub command: Option<Operation>,
}

// Recognize these flags on either side of a restricted command to emit the
// same error before any command-specific action.
#[derive(Args)]
pub struct RestrictedFlags {
    #[arg(long, hide = true)]
    pub json: bool,
    #[arg(long, hide = true)]
    pub probe: bool,
}

#[derive(Subcommand)]
pub enum Operation {
    /// 检查账号配置
    Setup(RestrictedFlags),
    /// 运行只读诊断
    Doctor(RestrictedFlags),
    /// 读取已有的本地状态
    Status {
        #[arg(long, value_parser = OsStringValueParser::new().map(PathBuf::from))]
        file: Option<PathBuf>,
        #[command(flatten)]
        flags: RestrictedFlags,
    },
    /// 执行正式运行
    Run {
        #[arg(long)]
        json: bool,
        #[arg(long, hide = true)]
        probe: bool,
    },
    /// 只读检测
    Probe {
        #[arg(long)]
        json: bool,
    },
    /// 导入认证令牌
    ImportToken {
        #[arg(long)]
        stdin: bool,
        #[command(flatten)]
        flags: RestrictedFlags,
    },
    /// 使用钉钉扫码获取临时认证令牌（无浏览器可用，仅只读导入缓存）
    QrLogin {
        /// 二维码等待超时秒数（1..=120）
        #[arg(long, default_value_t = 120)]
        timeout: u64,
        /// 反转黑白块以适配浅色背景终端
        #[arg(long)]
        invert: bool,
        #[command(flatten)]
        flags: RestrictedFlags,
    },
    /// 通过浏览器 CAS 会话 Cookie 换取临时令牌并导入缓存
    ImportCookie {
        /// 从标准输入单行读取 Cookie（需配合 SWUDK_USERNAME）
        #[arg(long)]
        stdin: bool,
        #[command(flatten)]
        flags: RestrictedFlags,
    },
    /// 清除本地令牌
    ClearToken(RestrictedFlags),
    /// 处理当日通知
    Notify {
        #[arg(long, value_enum, hide = true)]
        send_child: Option<Channel>,
    },
    /// 校验本地结果并追加 GitHub Actions 输出
    ActionsResult {
        result_json: PathBuf,
        github_output: PathBuf,
    },
    /// 平台管理命令
    Admin {
        #[command(subcommand)]
        command: AdminOperation,
    },
}

#[derive(Subcommand)]
pub enum AdminOperation {
    SetCredentials {
        #[arg(long)]
        sync_notify: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Channel {
    Telegram,
    Email,
}

impl Cli {
    pub fn validate(&self) -> Result<(), &'static str> {
        match &self.command {
            Some(
                Operation::Setup(flags)
                | Operation::Doctor(flags)
                | Operation::Status { flags, .. }
                | Operation::ImportToken { flags, .. }
                | Operation::ClearToken(flags),
            ) if self.json || self.probe || flags.json || flags.probe => Err(
                "setup、doctor、status、import-token 和 clear-token 不支持旧式 --json/--probe 选项",
            ),
            Some(Operation::Run { probe, .. }) if self.probe || *probe => {
                Err("run 不能与旧式 --probe 同时使用")
            }
            Some(Operation::QrLogin { flags, .. } | Operation::ImportCookie { flags, .. })
                if self.json || self.probe || flags.json || flags.probe =>
            {
                Err("此子命令不支持旧式 --json/--probe 选项")
            }
            Some(
                Operation::Notify { .. }
                | Operation::ActionsResult { .. }
                | Operation::Admin { .. },
            ) if self.json || self.probe => Err("此子命令不支持旧式 --json/--probe 选项"),
            _ => Ok(()),
        }
    }
}
