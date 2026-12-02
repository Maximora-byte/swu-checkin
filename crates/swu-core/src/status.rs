//! Stable status codes and their public CLI presentation.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VacationStatus {
    NoActiveLeave,
    ActiveLeave,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum CheckinStatus {
    NoTask = 0,
    Success = 1,
    AlreadyCheckedIn = 2,
    LoginFailed = 3,
    DataError = 4,
    OnLeave = 5,
    ProbePending = 6,
}

impl CheckinStatus {
    pub const fn code(self) -> u8 {
        self as u8
    }

    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::NoTask),
            1 => Some(Self::Success),
            2 => Some(Self::AlreadyCheckedIn),
            3 => Some(Self::LoginFailed),
            4 => Some(Self::DataError),
            5 => Some(Self::OnLeave),
            6 => Some(Self::ProbePending),
            _ => None,
        }
    }

    pub const fn status_name(self) -> &'static str {
        match self {
            Self::NoTask => "no_task",
            Self::Success => "success",
            Self::AlreadyCheckedIn => "already_checked_in",
            Self::LoginFailed => "login_failed",
            Self::DataError => "data_error",
            Self::OnLeave => "on_leave",
            Self::ProbePending => "probe_pending",
        }
    }

    pub const fn message(self) -> &'static str {
        match self {
            Self::NoTask => "今日无签到记录",
            Self::Success => "签到成功",
            Self::AlreadyCheckedIn => "已签到",
            Self::LoginFailed => "登录失败",
            Self::DataError => "网络错误或数据异常",
            Self::OnLeave => "请假期间无需签到",
            Self::ProbePending => "检测到待签到任务（未提交）",
        }
    }

    pub const fn is_successful_checkin(self) -> bool {
        matches!(self, Self::Success | Self::AlreadyCheckedIn | Self::OnLeave)
    }

    pub const fn is_successful_probe(self) -> bool {
        matches!(
            self,
            Self::NoTask | Self::AlreadyCheckedIn | Self::OnLeave | Self::ProbePending
        )
    }
}
