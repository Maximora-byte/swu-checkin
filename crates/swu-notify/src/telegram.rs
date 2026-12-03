//! Single-attempt Telegram transport for the isolated notification child.

use reqwest::{StatusCode, blocking::Client, redirect::Policy};
use serde_json::Value;
use std::{env, io::Read, time::Duration};

pub fn valid_bot_token(token: &str) -> bool {
    token.split_once(':').is_some_and(|(id, secret)| {
        !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_digit())
            && !secret.is_empty()
            && secret
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
}

struct Config {
    token: String,
    target: String,
    body: String,
}

impl Config {
    fn from_env() -> Option<Self> {
        let token = env::var("SWUDK_TELEGRAM_BOT_TOKEN").ok()?;
        let target = env::var("SWUDK_NOTIFY_TARGET").ok()?.trim().to_owned();
        let body = env::var("SWUDK_TELEGRAM_BODY").ok()?;
        (valid_bot_token(&token) && !target.is_empty() && !body.is_empty()).then_some(Self {
            token,
            target,
            body,
        })
    }
}

fn accepted(response: impl Read) -> Result<bool, ()> {
    const LIMIT: usize = 65_536;
    let mut bytes = Vec::new();
    response
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    if bytes.len() > LIMIT {
        return Ok(false);
    }
    let payload: Value = serde_json::from_slice(&bytes).map_err(|_| ())?;
    Ok(payload.get("ok") == Some(&Value::Bool(true)))
}

fn post_message(url: &str, target: &str, body: &str) -> Result<bool, ()> {
    let client = Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| ())?;
    let response = client
        .post(url)
        .json(&serde_json::json!({"chat_id":target, "text":body}))
        .send()
        .map_err(|_| ())?;
    if response.status() != StatusCode::OK {
        return Ok(false);
    }
    accepted(response)
}

pub fn run_send_child() -> i32 {
    let Some(config) = Config::from_env() else {
        return 2;
    };
    if env::var("SWUDK_NOTIFY_DRY_RUN").as_deref() == Ok("1") {
        return 0;
    }
    let url = format!("https://api.telegram.org/bot{}/sendMessage", config.token);
    match post_message(&url, &config.target, &config.body) {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(()) => {
            eprintln!("telegram stage=send outcome=unknown_after_send");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn validates_token_and_response_boundaries() {
        assert!(valid_bot_token("123:aa-_1"));
        for invalid in ["", "１:abc", "12:abc/", "12:abc\n", ":abc", "12:"] {
            assert!(!valid_bot_token(invalid));
        }
        let mut body = br#"{"ok":true}"#.to_vec();
        body.resize(65536, b' ');
        assert_eq!(accepted(&body[..]), Ok(true));
        body.push(b' ');
        assert_eq!(accepted(&body[..]), Ok(false));
        assert_eq!(accepted(&br#"{"ok":1}"#[..]), Ok(false));
        assert_eq!(accepted(&b"wrong"[..]), Err(()));
    }

    #[test]
    fn redirect_is_not_followed_and_body_stays_in_post() {
        let receiver = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = receiver.local_addr().unwrap();
        let redirected = TcpListener::bind("127.0.0.1:0").unwrap();
        let second = redirected.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (stream, _) = receiver.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(stream);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            assert_eq!(first, "POST /fixture HTTP/1.1\r\n");
            let mut length = 0;
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
                serde_json::json!({"chat_id":"sim","text":"test"})
            );
            write!(reader.get_mut(),"HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{second}/blocked\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        assert_eq!(
            post_message(&format!("http://{host}/fixture"), "sim", "test"),
            Ok(false)
        );
        server.join().unwrap();
        redirected.set_nonblocking(true).unwrap();
        assert_eq!(
            redirected.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
