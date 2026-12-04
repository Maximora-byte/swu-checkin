//! Authenticated SWU business API transport.
use std::sync::Arc;
use std::{fmt, io::Read, time::Duration};

use reqwest::blocking::{Client, ClientBuilder, RequestBuilder};
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::Value;

use crate::api_models::{
    DormitoryInfo, DormitorySchemaError, JsonId, LeaveRecords, StudentProfile, Transition,
};
use crate::coordinate_history::{CoordinateHistoryStore, CoordinateSource};
use crate::geocoding::{Coordinates, resolve_dormitory_coordinates};
use crate::status::VacationStatus;
use crate::time_utils::now_shanghai;

const SCHOOL: &str = "https://of.swu.edu.cn";
const PROFILE: &str = "/gateway/fighter-middle/api/auth/user";
const DORMITORY: &str = "/gateway/fighter-baida/api/cqlc/getDormitory";
const TRANSITION: &str = "/gateway/fighter-baida/api/cqtj/getTransitionByToday";
const LEAVE: &str = "/gateway/fighter-baida/api/xsqjxj/listSelfLeaveData";
const CHECKIN_FORM: &str = "/gateway/fighter-baida/api/form-instance/save";
const PAGE_SIZE: usize = 100;
const MAX_PAGES: usize = 20;
const MAX_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClientError {
    Configuration,
    SessionExpired,
    Timeout,
    Connection,
    Transport,
    HttpStatus(u16),
    ResponseTooLarge,
    Json,
    DormitorySchema,
    Schema,
}

impl ClientError {
    /// Whether this failure represents a transient pre-submit transport/server condition.
    pub const fn is_transient(self) -> bool {
        match self {
            Self::Timeout | Self::Connection => true,
            Self::HttpStatus(code) => matches!(code, 408 | 425 | 429 | 500..=599),
            _ => false,
        }
    }

    /// Whether this failure came from the HTTP transport layer (vs schema/data parsing).
    pub const fn is_request_error(self) -> bool {
        matches!(
            self,
            Self::SessionExpired
                | Self::Timeout
                | Self::Connection
                | Self::Transport
                | Self::HttpStatus(_)
                | Self::ResponseTooLarge
        )
    }

    /// Return a fixed, non-sensitive diagnostic category matching Python's service diagnostics.
    pub fn diagnostic_category(self) -> String {
        match self {
            Self::SessionExpired => "认证会话失效".to_owned(),
            Self::HttpStatus(code) => format!("HTTP {code}"),
            Self::Timeout => "请求超时".to_owned(),
            Self::Connection => "连接异常".to_owned(),
            Self::Transport | Self::ResponseTooLarge => "请求异常".to_owned(),
            Self::DormitorySchema => "宿舍数据结构异常".to_owned(),
            Self::Json => "JSON 解析异常".to_owned(),
            Self::Schema => "数据结构异常".to_owned(),
            Self::Configuration => "数据解析异常".to_owned(),
        }
    }
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration => f.write_str("客户端配置无效。"),
            Self::SessionExpired => f.write_str("授权会话已失效。"),
            Self::Timeout => f.write_str("请求业务接口超时。"),
            Self::Connection => f.write_str("连接业务接口失败。"),
            Self::Transport => f.write_str("请求业务接口失败。"),
            Self::HttpStatus(code) => write!(f, "业务接口返回异常状态 (HTTP {code})。"),
            Self::ResponseTooLarge => f.write_str("业务接口响应超过大小限制。"),
            Self::Json => f.write_str("业务接口 JSON 解析失败。"),
            Self::DormitorySchema => f.write_str("宿舍数据结构无效。"),
            Self::Schema => f.write_str("业务接口数据不完整或格式有误。"),
        }
    }
}
impl std::error::Error for ClientError {}

pub trait SwuApiClient: Send + Sync {
    fn get_student_profile(&self) -> Result<StudentProfile, ClientError>;
    fn get_dormitory_info(&self) -> Result<DormitoryInfo, ClientError>;
    fn get_transition(&self) -> Result<Option<Transition>, ClientError>;
    fn get_leave_record_set(&self) -> Result<LeaveRecords, ClientError>;
    fn submit_checkin_form(&self, form_id: &JsonId, payload: &Value) -> Result<Value, ClientError>;
}

type CoordinateResolver =
    Arc<dyn Fn(&str, Duration) -> Result<Coordinates, DormitorySchemaError> + Send + Sync>;

pub struct HttpSwuClient {
    http: Client,
    origin: String,
    timeout: Duration,
    coordinate_resolver: CoordinateResolver,
    coordinate_history: Option<Arc<dyn CoordinateHistoryStore>>,
}

impl fmt::Debug for HttpSwuClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpSwuClient").finish_non_exhaustive()
    }
}

fn classify_reqwest_error(err: &reqwest::Error) -> ClientError {
    if err.is_timeout() {
        ClientError::Timeout
    } else if err.is_connect() {
        ClientError::Connection
    } else {
        ClientError::Transport
    }
}

fn json_id_param(id: &JsonId) -> String {
    match id {
        JsonId::Str(s) => s.clone(),
        JsonId::Int(n) => n.to_string(),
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

    pub fn with_coordinate_history(mut self, store: Arc<dyn CoordinateHistoryStore>) -> Self {
        self.coordinate_history = Some(store);
        self
    }

    pub fn with_coordinate_resolver(
        mut self,
        resolver: impl Fn(&str, Duration) -> Result<Coordinates, DormitorySchemaError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.coordinate_resolver = Arc::new(resolver);
        self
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
            .user_agent(concat!("swu-checkin/", env!("CARGO_PKG_VERSION")))
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| ClientError::Configuration)?;
        let coordinate_resolver: CoordinateResolver =
            Arc::new(|building, timeout| resolve_dormitory_coordinates(building, timeout, None));
        Ok(Self {
            http,
            origin,
            timeout,
            coordinate_resolver,
            coordinate_history: None,
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.origin)
    }

    fn send_and_read_json(
        &self,
        request: RequestBuilder,
        require_object: bool,
    ) -> Result<Value, ClientError> {
        let response = request.send().map_err(|err| classify_reqwest_error(&err))?;
        let status = response.status().as_u16();
        match status {
            401 | 403 => return Err(ClientError::SessionExpired),
            200..=299 => {}
            _ => return Err(ClientError::HttpStatus(status)),
        }
        if response.content_length().is_some_and(|n| n > MAX_BYTES) {
            return Err(ClientError::ResponseTooLarge);
        }
        let mut bytes = Vec::new();
        response
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|err| {
                if err.kind() == std::io::ErrorKind::TimedOut {
                    ClientError::Timeout
                } else {
                    ClientError::Transport
                }
            })?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(ClientError::ResponseTooLarge);
        }
        let body: Value = serde_json::from_slice(&bytes).map_err(|_| ClientError::Json)?;
        if require_object {
            if !body.is_object() {
                return Err(ClientError::Schema);
            }
            let code = &body["code"];
            if matches!(code.as_i64(), Some(401 | 403))
                || matches!(code.as_str().map(str::trim), Some("401" | "403"))
            {
                return Err(ClientError::SessionExpired);
            }
        }
        Ok(body)
    }

    fn read(&self, request: RequestBuilder) -> Result<Value, ClientError> {
        self.send_and_read_json(request, true)
    }

    fn record_history(&self, building: &str, coords: Coordinates, source: CoordinateSource) {
        if let Some(store) = &self.coordinate_history {
            let _ = store.record(building, coords, source);
        }
    }

    fn load_history(&self, building: &str) -> Option<Coordinates> {
        self.coordinate_history
            .as_ref()
            .and_then(|store| store.load_latest(building))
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
        let payload = self.read(request)?;
        if let Ok(info) = DormitoryInfo::from_response(&payload) {
            self.record_history(
                &info.building,
                Coordinates {
                    latitude: info.latitude,
                    longitude: info.longitude,
                },
                CoordinateSource::School,
            );
            return Ok(info);
        }

        let Some(address) = DormitoryInfo::extract_address_for_map_fallback(&payload) else {
            return Err(ClientError::DormitorySchema);
        };
        if let Ok(coords) = (self.coordinate_resolver)(&address.building, self.timeout) {
            self.record_history(&address.building, coords, CoordinateSource::Map);
            return Ok(DormitoryInfo {
                latitude: coords.latitude,
                longitude: coords.longitude,
                building: address.building,
                room: address.room,
            });
        }
        if let Some(hist) = self.load_history(&address.building) {
            return Ok(DormitoryInfo {
                latitude: hist.latitude,
                longitude: hist.longitude,
                building: address.building,
                room: address.room,
            });
        }
        Err(ClientError::DormitorySchema)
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
        let now = now_shanghai();
        for page in 1..=MAX_PAGES {
            let request = self
                .http
                .get(self.url(LEAVE))
                .query(&[("pageNum", page), ("pageSize", PAGE_SIZE)]);
            let response = self.read(request)?;
            let items = response["data"]["records"]
                .as_array()
                .ok_or(ClientError::Schema)?;
            if items.len() > PAGE_SIZE {
                return Err(ClientError::Schema);
            }
            records.extend(LeaveRecords::from_items(items));
            if records.evaluate(now) == VacationStatus::ActiveLeave {
                return Ok(records);
            }
            if items.is_empty() {
                return Ok(records);
            }
        }
        Err(ClientError::Schema)
    }

    fn submit_checkin_form(&self, form_id: &JsonId, payload: &Value) -> Result<Value, ClientError> {
        let body = serde_json::to_string(payload).map_err(|_| ClientError::Schema)?;
        let form_id_str = json_id_param(form_id);
        let request = self
            .http
            .post(self.url(CHECKIN_FORM))
            .header(CONTENT_TYPE, "application/json;charset=UTF-8")
            .query(&[
                ("formId", form_id_str.as_str()),
                ("isSubmitProcess", "false"),
            ])
            .body(body);
        self.send_and_read_json(request, false)
    }
}
