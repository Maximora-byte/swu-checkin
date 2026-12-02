//! Authenticated, read-only access to the school business API.
use std::{fmt, io::Read, time::Duration};

use reqwest::blocking::{Client, ClientBuilder, RequestBuilder};
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::Value;

use crate::api_models::{DormitoryInfo, LeaveRecords, StudentProfile, Transition};

const SCHOOL: &str = "https://of.swu.edu.cn";
const PROFILE: &str = "/gateway/fighter-middle/api/auth/user";
const DORMITORY: &str = "/gateway/fighter-baida/api/cqlc/getDormitory";
const TRANSITION: &str = "/gateway/fighter-baida/api/cqtj/getTransitionByToday";
const LEAVE: &str = "/gateway/fighter-baida/api/xsqjxj/listSelfLeaveData";
const PAGE_SIZE: usize = 100;
const MAX_PAGES: usize = 20;
const MAX_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClientError {
    Configuration,
    SessionExpired,
    Transport,
    Http,
    ResponseTooLarge,
    Schema,
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Configuration => "只读客户端配置无效。",
            Self::SessionExpired => "授权会话已失效。",
            Self::Transport => "读取业务接口失败。",
            Self::Http => "业务接口返回异常状态。",
            Self::ResponseTooLarge => "业务接口响应超过大小限制。",
            Self::Schema => "业务接口数据不完整或格式有误。",
        })
    }
}
impl std::error::Error for ClientError {}

pub trait SwuApiClient: Send + Sync {
    fn get_student_profile(&self) -> Result<StudentProfile, ClientError>;
    fn get_dormitory_info(&self) -> Result<DormitoryInfo, ClientError>;
    fn get_transition(&self) -> Result<Option<Transition>, ClientError>;
    fn get_leave_record_set(&self) -> Result<LeaveRecords, ClientError>;
}

pub struct HttpSwuClient {
    http: Client,
    origin: String,
}

impl fmt::Debug for HttpSwuClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpSwuClient").finish_non_exhaustive()
    }
}

impl HttpSwuClient {
    pub fn new(token: &str, timeout: Duration) -> Result<Self, ClientError> {
        Self::build(
            token,
            timeout,
            SCHOOL.to_owned(),
            Client::builder().https_only(true),
        )
    }

    #[cfg(feature = "test-hooks")]
    pub fn for_loopback(
        token: &str,
        timeout: Duration,
        address: std::net::SocketAddr,
    ) -> Result<Self, ClientError> {
        if !address.ip().is_loopback() || address.port() == 0 {
            return Err(ClientError::Configuration);
        }
        Self::build(
            token,
            timeout,
            format!("http://{address}"),
            Client::builder().no_proxy(),
        )
    }

    fn build(
        token: &str,
        timeout: Duration,
        origin: String,
        builder: ClientBuilder,
    ) -> Result<Self, ClientError> {
        if token.trim().is_empty() || timeout.is_zero() {
            return Err(ClientError::Configuration);
        }
        let mut token = HeaderValue::from_str(token).map_err(|_| ClientError::Configuration)?;
        token.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert("fighter-auth-token", token);
        let http = builder
            .default_headers(headers)
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| ClientError::Configuration)?;
        Ok(Self { http, origin })
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.origin)
    }

    fn read(&self, request: RequestBuilder) -> Result<Value, ClientError> {
        let response = request.send().map_err(|_| ClientError::Transport)?;
        match response.status().as_u16() {
            401 | 403 => return Err(ClientError::SessionExpired),
            200..=299 => {}
            _ => return Err(ClientError::Http),
        }
        if response.content_length().is_some_and(|n| n > MAX_BYTES) {
            return Err(ClientError::ResponseTooLarge);
        }
        let mut bytes = Vec::new();
        response
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| ClientError::Transport)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(ClientError::ResponseTooLarge);
        }
        let body: Value = serde_json::from_slice(&bytes).map_err(|_| ClientError::Schema)?;
        if !body.is_object() {
            return Err(ClientError::Schema);
        }
        let code = &body["code"];
        if matches!(code.as_i64(), Some(401 | 403))
            || matches!(code.as_str().map(str::trim), Some("401" | "403"))
        {
            return Err(ClientError::SessionExpired);
        }
        Ok(body)
    }
}

impl SwuApiClient for HttpSwuClient {
    fn get_student_profile(&self) -> Result<StudentProfile, ClientError> {
        let response = self.read(
            self.http
                .get(self.url(PROFILE))
                .query(&[("appType", "fighter-portal")]),
        )?;
        StudentProfile::from_response(&response).map_err(|_| ClientError::Schema)
    }

    fn get_dormitory_info(&self) -> Result<DormitoryInfo, ClientError> {
        let request = self
            .http
            .post(self.url(DORMITORY))
            .header(CONTENT_TYPE, "application/json;charset=UTF-8")
            .body("{}");
        DormitoryInfo::from_response(&self.read(request)?).map_err(|_| ClientError::Schema)
    }

    fn get_transition(&self) -> Result<Option<Transition>, ClientError> {
        let request = self
            .http
            .post(self.url(TRANSITION))
            .form(&[("pageNum", 1), ("pageSize", 1)]);
        Transition::from_response(&self.read(request)?).map_err(|_| ClientError::Schema)
    }

    fn get_leave_record_set(&self) -> Result<LeaveRecords, ClientError> {
        let mut records = LeaveRecords::default();
        for page in 1..=MAX_PAGES {
            let request = self
                .http
                .get(self.url(LEAVE))
                .query(&[("pageNum", page), ("pageSize", PAGE_SIZE)]);
            let response = self.read(request)?;
            let items = response["data"]["records"]
                .as_array()
                .ok_or(ClientError::Schema)?;
            if items.is_empty() {
                return Ok(records);
            }
            if items.len() > PAGE_SIZE {
                return Err(ClientError::Schema);
            }
            records.extend(LeaveRecords::from_items(items));
        }
        Err(ClientError::Schema)
    }
}
