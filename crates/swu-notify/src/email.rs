//! SMTP submission requiring verified implicit TLS or mandatory STARTTLS.

use base64::{Engine, engine::general_purpose::STANDARD};
use lettre::{
    Address, SmtpTransport, Transport, address::Envelope,
    transport::smtp::authentication::Credentials,
};
use std::{
    env,
    time::{Duration, SystemTime},
};

enum Security {
    StartTls,
    ImplicitTls,
}

struct Config {
    host: String,
    security: Security,
    port: u16,
    timeout: Duration,
    credentials: Option<Credentials>,
    envelope: Envelope,
    message: String,
}

fn address(value: &str) -> Result<Address, ()> {
    if value.chars().any(char::is_control) || value.trim() != value {
        return Err(());
    }
    value.parse().map_err(|_| ())
}

fn mime_message(sender: &Address, recipient: &Address, body: &str, now: SystemTime) -> String {
    let utc = httpdate::fmt_http_date(now);
    let date = utc.trim_end_matches(" GMT");
    let subject = STANDARD.encode("SWU 宿舍签到通知");
    let mut message = format!(
        "Date: {date} +0000\r\nFrom: {sender}\r\nTo: {recipient}\r\nSubject: =?UTF-8?B?{subject}?=\r\n\
         MIME-Version: 1.0\r\nContent-Type: text/plain; charset=UTF-8\r\nContent-Transfer-Encoding: base64\r\n\r\n"
    );
    // Canonical MIME text uses CRLF and ends in a line break, as with EmailMessage.set_content.
    let mut text = body.replace("\r\n", "\n").replace('\r', "\n");
    if !text.ends_with('\n') {
        text.push('\n');
    }
    let canonical = text.replace('\n', "\r\n");
    // Each 57 source bytes produce exactly one 76-character Base64 line.
    for chunk in canonical.as_bytes().chunks(57) {
        STANDARD.encode_string(chunk, &mut message);
        message.push_str("\r\n");
    }
    message
}

impl Config {
    fn parse(get: impl Fn(&str) -> Option<String>) -> Result<Self, ()> {
        let host = get("SWUDK_SMTP_HOST").ok_or(())?.trim().to_owned();
        if host.is_empty() || host.chars().any(char::is_whitespace) {
            return Err(());
        }
        let (security, default_port) = match get("SWUDK_SMTP_SECURITY").as_deref() {
            None | Some("starttls") => (Security::StartTls, "587"),
            Some("ssl") => (Security::ImplicitTls, "465"),
            _ => return Err(()),
        };
        let port = get("SWUDK_SMTP_PORT")
            .as_deref()
            .unwrap_or(default_port)
            .trim()
            .parse::<u16>()
            .map_err(|_| ())?;
        let seconds = get("SWUDK_SMTP_TIMEOUT")
            .as_deref()
            .unwrap_or("30")
            .trim()
            .parse::<u64>()
            .map_err(|_| ())?;
        if port == 0 || !(1..=60).contains(&seconds) {
            return Err(());
        }
        let username = get("SWUDK_SMTP_USERNAME").unwrap_or_default();
        let password = get("SWUDK_SMTP_PASSWORD").unwrap_or_default();
        if username.is_empty() != password.is_empty() {
            return Err(());
        }
        let credentials = (!username.is_empty()).then(|| Credentials::new(username, password));
        let sender = address(&get("SWUDK_SMTP_FROM").ok_or(())?)?;
        let recipient = address(&get("SWUDK_NOTIFY_TARGET").ok_or(())?)?;
        let body = get("SWUDK_EMAIL_BODY").ok_or(())?;
        let message = mime_message(&sender, &recipient, &body, SystemTime::now());
        let envelope = Envelope::new(Some(sender), vec![recipient]).map_err(|_| ())?;
        Ok(Self {
            host,
            security,
            port,
            timeout: Duration::from_secs(seconds),
            credentials,
            envelope,
            message,
        })
    }

    fn send(self) -> Result<(), ()> {
        let mut builder = match self.security {
            Security::StartTls => SmtpTransport::starttls_relay(&self.host),
            Security::ImplicitTls => SmtpTransport::relay(&self.host),
        }
        .map_err(|_| ())?
        .port(self.port)
        .timeout(Some(self.timeout));
        if let Some(credentials) = self.credentials {
            builder = builder.credentials(credentials);
        }
        builder
            .build()
            .send_raw(&self.envelope, self.message.as_bytes())
            .map(|_| ())
            .map_err(|_| ())
    }
}

pub fn run_send_child() -> i32 {
    let Ok(config) = Config::parse(|key| env::var(key).ok()) else {
        eprintln!("email stage=config reason=invalid_config outcome=not_sent");
        return 2;
    };
    if env::var("SWUDK_NOTIFY_DRY_RUN").as_deref() == Ok("1") {
        println!("email stage=dry_run outcome=not_sent");
        return 0;
    }
    match config.send() {
        Ok(()) => {
            println!("email stage=send outcome=accepted_by_smtp_delivery_unverified");
            0
        }
        Err(()) => {
            eprintln!("email stage=send reason=smtp_error outcome=unknown_after_send");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::thread;

    fn values() -> HashMap<&'static str, String> {
        [
            ("SWUDK_SMTP_HOST", "smtp.example.invalid"),
            ("SWUDK_SMTP_FROM", "sender@example.invalid"),
            ("SWUDK_NOTIFY_TARGET", "recipient@example.invalid"),
            ("SWUDK_EMAIL_BODY", "offline message"),
        ]
        .into_iter()
        .map(|(k, v)| (k, v.to_owned()))
        .collect()
    }

    #[test]
    fn mime_subject_and_folded_body_decode_to_the_original_notification() {
        let body = "状态更新 ".repeat(25) + "\r下一行\n.\r\nBcc: text, not a header";
        let wire = mime_message(
            &address("test@example.invalid").unwrap(),
            &address("r@example.invalid").unwrap(),
            &body,
            std::time::SystemTime::UNIX_EPOCH,
        );
        let (headers, encoded) = wire.split_once("\r\n\r\n").unwrap();
        assert!(headers.contains("Date: Thu, 01 Jan 1970 00:00:00 +0000\r\n"));
        assert!(headers.contains("Content-Type: text/plain; charset=UTF-8"));
        assert!(headers.contains("Content-Transfer-Encoding: base64"));
        assert!(!headers.contains("Bcc:"));
        let subject = headers
            .lines()
            .find_map(|s| s.strip_prefix("Subject: =?UTF-8?B?"))
            .unwrap()
            .strip_suffix("?=")
            .unwrap();
        assert_eq!(
            STANDARD.decode(subject).unwrap(),
            "SWU 宿舍签到通知".as_bytes()
        );
        let lines: Vec<_> = encoded
            .strip_suffix("\r\n")
            .unwrap()
            .split("\r\n")
            .collect();
        assert!(lines.len() > 1);
        assert!(lines[..lines.len() - 1].iter().all(|l| l.len() == 76));
        assert!(lines.last().unwrap().len() <= 76);
        assert_eq!(
            STANDARD.decode(lines.concat()).unwrap(),
            ("状态更新 ".repeat(25) + "\r\n下一行\r\n.\r\nBcc: text, not a header\r\n").as_bytes()
        );
    }

    #[test]
    fn validates_tls_config_addresses_and_credential_pair() {
        let mut env = values();
        assert_eq!(Config::parse(|k| env.get(k).cloned()).unwrap().port, 587);
        env.insert("SWUDK_SMTP_SECURITY", "ssl".into());
        assert_eq!(Config::parse(|k| env.get(k).cloned()).unwrap().port, 465);
        for (key, val) in [
            ("SWUDK_SMTP_PORT", "0"),
            ("SWUDK_SMTP_TIMEOUT", "61"),
            ("SWUDK_SMTP_SECURITY", "none"),
            ("SWUDK_SMTP_FROM", "Name <sender@example.invalid>"),
            (
                "SWUDK_NOTIFY_TARGET",
                "to@example.invalid\nBcc: other@example.invalid",
            ),
            ("SWUDK_SMTP_USERNAME", "unpaired"),
            ("SWUDK_SMTP_HOST", "two hosts"),
        ] {
            let mut bad = env.clone();
            bad.insert(key, val.to_owned());
            assert!(Config::parse(|k| bad.get(k).cloned()).is_err());
        }
    }

    #[test]
    fn starttls_missing_stops_before_auth_or_mail() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut env = values();
        env.insert("SWUDK_SMTP_HOST", "127.0.0.1".into());
        env.insert(
            "SWUDK_SMTP_PORT",
            listener.local_addr().unwrap().port().to_string(),
        );
        env.insert("SWUDK_SMTP_TIMEOUT", "2".into());
        env.insert("SWUDK_SMTP_USERNAME", "fixture".into());
        env.insert("SWUDK_SMTP_PASSWORD", "fixture-password".into());
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(stream);
            reader
                .get_mut()
                .write_all(b"220 fixture ready\r\n")
                .unwrap();
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert!(line.starts_with("EHLO "));
            reader
                .get_mut()
                .write_all(b"250-fixture\r\n250 AUTH PLAIN\r\n")
                .unwrap();
            line.clear();
            reader.read_line(&mut line).unwrap();
            assert!(line.is_empty() || line == "QUIT\r\n");
        });
        assert!(
            Config::parse(|k| env.get(k).cloned())
                .unwrap()
                .send()
                .is_err()
        );
        server.join().unwrap();
    }

    #[test]
    fn implicit_tls_sends_a_client_hello_before_any_smtp_commands() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut env = values();
        env.insert("SWUDK_SMTP_HOST", "127.0.0.1".into());
        env.insert(
            "SWUDK_SMTP_PORT",
            listener.local_addr().unwrap().port().to_string(),
        );
        env.insert("SWUDK_SMTP_SECURITY", "ssl".into());
        env.insert("SWUDK_SMTP_TIMEOUT", "2".into());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut prefix = [0; 6];
            stream.read_exact(&mut prefix).unwrap();
            assert_eq!((prefix[0], prefix[1], prefix[5]), (22, 3, 1));
        });
        assert!(
            Config::parse(|key| env.get(key).cloned())
                .unwrap()
                .send()
                .is_err()
        );
        server.join().unwrap();
    }
}
