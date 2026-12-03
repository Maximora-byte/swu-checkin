use std::time::Duration;
use swu_core::client::HttpSwuClient;

#[test]
fn token_and_invalid_header_are_redacted() {
    let client = HttpSwuClient::new("sensitive-fixture", Duration::from_secs(1)).unwrap();
    assert!(!format!("{client:?}").contains("sensitive-fixture"));
    let err = HttpSwuClient::new("sensitive-fixture\r\n", Duration::from_secs(1)).unwrap_err();
    assert!(!format!("{err:?} {err}").contains("sensitive-fixture"));
}

#[cfg(feature = "test-hooks")]
mod loopback {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::thread::{self, JoinHandle};
    use swu_core::client::{ClientError, SwuApiClient};

    struct Request {
        line: String,
        headers: String,
        body: String,
    }
    fn serve(responses: Vec<String>) -> (HttpSwuClient, JoinHandle<Vec<Request>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let client = HttpSwuClient::for_loopback(
            "token-fixture",
            Duration::from_secs(3),
            listener.local_addr().unwrap(),
        )
        .unwrap();
        let server = thread::spawn(move || {
            let mut requests = Vec::new();
            for reply in responses {
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(
                                std::time::Instant::now() < deadline,
                                "fixture request missing"
                            );
                            thread::sleep(Duration::from_millis(2));
                        }
                        Err(err) => panic!("fixture listener failed: {err}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let mut headers = String::new();
                let mut size = 0;
                loop {
                    let mut h = String::new();
                    reader.read_line(&mut h).unwrap();
                    if h.trim().is_empty() {
                        break;
                    }
                    if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                        size = v.trim().parse().unwrap();
                    }
                    headers.push_str(&h.to_ascii_lowercase());
                }
                let mut body = vec![0; size];
                reader.read_exact(&mut body).unwrap();
                requests.push(Request {
                    line,
                    headers,
                    body: String::from_utf8(body).unwrap(),
                });
                let _ = stream.write_all(reply.as_bytes());
            }
            requests
        });
        (client, server)
    }
    fn json(body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }
    #[test]
    fn maps_both_http_and_business_expiration_without_details() {
        for r in [
            "HTTP/1.1 401 Unauthorized\r\nConnection: close\r\n\r\nSENTINEL".into(),
            "HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\nSENTINEL".into(),
            json(r#"{"code":401,"detail":"SENTINEL"}"#),
            json(r#"{"code":" 403 "}"#),
        ] {
            let (client, server) = serve(vec![r]);
            let err = client.get_student_profile().err().unwrap();
            assert_eq!(err, ClientError::SessionExpired);
            assert!(!format!("{err:?} {err}").contains("SENTINEL"));
            let req = server.join().unwrap().pop().unwrap();
            assert!(
                req.line.starts_with(
                    "GET /gateway/fighter-middle/api/auth/user?appType=fighter-portal "
                )
            );
            assert!(req.headers.contains("fighter-auth-token: token-fixture"));
        }
    }
    #[test]
    fn rejects_redirects_large_responses_and_nonlocal_fixtures() {
        let redirect = "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/?SENTINEL\r\nConnection: close\r\n\r\n";
        let oversized = format!(
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{}",
            "x".repeat(2 * 1024 * 1024)
        );
        for (r, expected) in [
            (redirect.into(), ClientError::HttpStatus(302)),
            (oversized, ClientError::ResponseTooLarge),
            (
                "HTTP/1.1 200 OK\r\nContent-Length: 2000000\r\nConnection: close\r\n\r\n".into(),
                ClientError::ResponseTooLarge,
            ),
            (json("[]"), ClientError::Schema),
        ] {
            let (client, server) = serve(vec![r]);
            assert_eq!(client.get_student_profile().err().unwrap(), expected);
            server.join().unwrap();
        }
        assert!(
            HttpSwuClient::for_loopback(
                "test",
                Duration::from_secs(1),
                "192.0.2.1:80".parse().unwrap()
            )
            .is_err()
        );
    }
    #[test]
    fn stalled_request_times_out_without_sensitive_diagnostics() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = HttpSwuClient::for_loopback(
            "sentinel-timeout",
            Duration::from_millis(100),
            listener.local_addr().unwrap(),
        )
        .unwrap();
        let err = client.get_student_profile().err().unwrap();
        assert_eq!(err, ClientError::Timeout);
        assert!(!format!("{err} {err:?}").contains("sentinel-timeout"));
    }
    #[test]
    fn returns_profile_and_server_supplied_dormitory() {
        let (client, server) = serve(vec![
            json(r#"{"data":{"subject":{"username":"fixture-id"}}}"#),
            json(
                r#"{"data":{"columnList":[{"prop":"qddz","latitude":1,"longitude":2},{"prop":"qsqddd","value":"fixture-building"},{"prop":"qdbj","value":"fixture-room"}]}}"#,
            ),
        ]);
        assert_eq!(
            client.get_student_profile().unwrap().student_id,
            "fixture-id"
        );
        let dorm = client.get_dormitory_info().unwrap();
        assert_eq!((dorm.latitude, dorm.longitude), (1.0, 2.0));
        assert_eq!(dorm.room, "fixture-room");
        assert_eq!(server.join().unwrap().len(), 2);
    }

    #[test]
    fn read_only_posts_have_python_wire_shapes() {
        let (client, server) = serve(vec![json("{}"), json(r#"{"data":{"records":[]}}"#)]);
        assert_eq!(
            client.get_dormitory_info().err().unwrap(),
            ClientError::DormitorySchema
        );
        assert!(client.get_transition().unwrap().is_none());
        let reqs = server.join().unwrap();
        assert!(
            reqs[0]
                .line
                .starts_with("POST /gateway/fighter-baida/api/cqlc/getDormitory ")
        );
        assert!(
            reqs[0]
                .headers
                .contains("content-type: application/json;charset=utf-8")
        );
        assert_eq!(reqs[0].body, "{}");
        assert!(
            reqs[1]
                .line
                .starts_with("POST /gateway/fighter-baida/api/cqtj/getTransitionByToday ")
        );
        assert_eq!(reqs[1].body, "pageNum=1&pageSize=1");
    }
    #[test]
    fn only_an_empty_page_proves_completeness() {
        let short = json(r#"{"data":{"records":[{}]}}"#);
        let (client, server) = serve(vec![short.clone(), json(r#"{"data":{"records":[]}}"#)]);
        assert!(client.get_leave_record_set().unwrap().malformed);
        for (index, req) in server.join().unwrap().into_iter().enumerate() {
            assert!(req.line.starts_with(&format!(
                "GET /gateway/fighter-baida/api/xsqjxj/listSelfLeaveData?pageNum={}&pageSize=100 ",
                index + 1
            )));
        }
        let (client, server) = serve(vec![short; 20]);
        assert_eq!(
            client.get_leave_record_set().err().unwrap(),
            ClientError::Schema
        );
        assert_eq!(server.join().unwrap().len(), 20);
        let (client, server) = serve(vec![json(
            &serde_json::json!({"data":{"records":vec![0;101]}}).to_string(),
        )]);
        assert_eq!(
            client.get_leave_record_set().err().unwrap(),
            ClientError::Schema
        );
        server.join().unwrap();
    }
}
