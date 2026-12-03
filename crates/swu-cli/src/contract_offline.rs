//! Loopback-only transport for the differential contract test binary.

use std::{
    env,
    io::Read,
    num::NonZeroU16,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use reqwest::{
    blocking::{Client, RequestBuilder},
    redirect,
};
use serde_json::Value;
use swu_core::{
    api_models::{DormitoryInfo, JsonId, LeaveRecords, StudentProfile, Transition},
    client::{ClientError, SwuApiClient},
    service::{CheckinService, DEFAULT_MAX_ATTEMPTS, DEFAULT_RETRY_DELAY_SECS},
    status::CheckinStatus,
};
use swu_platform::storage::record_run_status;

const USER: &str = "contract-fixture";

fn fixture_port(raw: &str) -> Option<NonZeroU16> {
    let raw = raw.strip_prefix("http://127.0.0.1:")?;
    let digits = raw.strip_suffix('/').unwrap_or(raw);
    if !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

struct FixtureClient {
    port: NonZeroU16,
    http: Client,
    probe: bool,
    submitted: AtomicBool,
}

impl FixtureClient {
    fn new(port: NonZeroU16, probe: bool) -> Result<Self, ClientError> {
        let http = Client::builder()
            .no_proxy()
            .redirect(redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(2))
            .build()
            .map_err(|_| ClientError::Configuration)?;
        Ok(Self {
            port,
            http,
            probe,
            submitted: AtomicBool::new(false),
        })
    }
}

fn read_json(request: RequestBuilder) -> Result<Value, ClientError> {
    let response = request.send().map_err(|e| {
        if e.is_timeout() {
            ClientError::Timeout
        } else {
            ClientError::Transport
        }
    })?;
    if !response.status().is_success() {
        return Err(ClientError::HttpStatus(response.status().as_u16()));
    }
    const LIMIT: u64 = 65_536;
    let mut bytes = Vec::new();
    response
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ClientError::Transport)?;
    if bytes.len() as u64 > LIMIT {
        return Err(ClientError::ResponseTooLarge);
    }
    serde_json::from_slice(&bytes).map_err(|_| ClientError::Json)
}

impl SwuApiClient for FixtureClient {
    fn get_student_profile(&self) -> Result<StudentProfile, ClientError> {
        Ok(StudentProfile {
            student_id: USER.to_owned(),
        })
    }
    fn get_leave_record_set(&self) -> Result<LeaveRecords, ClientError> {
        Ok(LeaveRecords::default())
    }
    fn get_dormitory_info(&self) -> Result<DormitoryInfo, ClientError> {
        Ok(DormitoryInfo {
            latitude: 0.0,
            longitude: 0.0,
            building: "fixture".into(),
            room: "fixture".into(),
        })
    }
    fn get_transition(&self) -> Result<Option<Transition>, ClientError> {
        // A formal test starts with a synthetic pending task. Every subsequent
        // confirmation, and every probe read, must actually consult the stub.
        if !self.probe && !self.submitted.load(Ordering::Relaxed) {
            return Ok(Some(Transition {
                record_id: Some(JsonId::Int(1)),
                form_id: Some(JsonId::Int(1)),
                checkin_status: "未签到".to_owned(),
            }));
        }
        let url = format!("http://127.0.0.1:{}/transition", self.port);
        Transition::from_response(&read_json(self.http.get(url))?).map_err(|_| ClientError::Schema)
    }
    fn submit_checkin_form(
        &self,
        _form_id: &JsonId,
        _payload: &Value,
    ) -> Result<Value, ClientError> {
        if self.probe {
            return Err(ClientError::Configuration);
        }
        self.submitted.store(true, Ordering::Relaxed);
        // The fixture protocol counts an empty POST and intentionally withholds its response.
        let url = format!("http://127.0.0.1:{}/submit", self.port);
        read_json(self.http.post(url).timeout(Duration::from_millis(250)))
    }
}

pub(crate) fn execute(probe: bool, json: bool) -> i32 {
    let expected_case = if probe {
        "readonly_default"
    } else {
        "submit_timeout_confirmed"
    };
    let port = env::var("SWU_CONTRACT_URL")
        .ok()
        .and_then(|s| fixture_port(&s));
    let Some(port) = port.filter(|_| env::var("SWU_CONTRACT_CASE").as_deref() == Ok(expected_case))
    else {
        eprintln!("离线契约配置无效。");
        return 2;
    };
    let service = CheckinService::new()
        .with_token_provider(|_, _, _| Ok("contract-local-token".into()))
        .with_client_factory(move |_, _| Ok(Box::new(FixtureClient::new(port, probe)?)))
        .with_diagnostic(|msg| eprintln!("{msg}"));
    let result = if probe {
        service.run_probe(USER, "contract-local-placeholder")
    } else {
        service.run_checkin(
            USER,
            "contract-local-placeholder",
            DEFAULT_MAX_ATTEMPTS,
            DEFAULT_RETRY_DELAY_SECS,
        )
    };
    let status = CheckinStatus::from_code(result.code).expect("validated result code");
    if !probe
        && let Some(path) = env::var_os("SWUDK_STATUS_FILE").filter(|p| !p.is_empty())
        && record_run_status(Path::new(&path), status).is_err()
    {
        eprintln!("状态记录失败：StatusStorageError");
    }
    if json {
        println!("{}", result.to_json_compact());
    } else {
        println!("[{}] {}", result.code, result.message);
    }
    let success = if probe {
        status.is_successful_probe()
    } else {
        status.is_successful_checkin()
    };
    i32::from(!success)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_destination_to_explicit_loopback_root() {
        for valid in ["http://127.0.0.1:1", "http://127.0.0.1:65535/"] {
            assert!(fixture_port(valid).is_some());
        }
        for bad in [
            "http://127.0.0.1",
            "http://127.0.0.1:0",
            "http://127.0.0.1:65536",
            "http://localhost:80",
            "http://example.invalid:80",
            "http://127.0.0.1:80/path",
            "http://127.0.0.1:80?dest=x",
            "http://127.0.0.1:80@external.invalid",
            "http://127.0.0.1:80#fragment",
            "http://127.0.0.1:80//",
            "https://127.0.0.1:80",
        ] {
            assert!(fixture_port(bad).is_none());
        }
    }

    #[test]
    fn fixture_client_rejects_redirects_and_probe_submissions() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            thread,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = NonZeroU16::new(listener.local_addr().unwrap().port()).unwrap();
        let client = FixtureClient::new(port, true).unwrap();
        assert!(
            client
                .submit_checkin_form(&JsonId::Int(1), &Value::Null)
                .is_err()
        );
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            assert_eq!(line, "GET /transition HTTP/1.1\r\n");
            stream.write_all(b"HTTP/1.1 302 Found\r\nLocation: /different\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        assert!(matches!(
            client.get_transition(),
            Err(ClientError::HttpStatus(302))
        ));
        server.join().unwrap();
    }
}
