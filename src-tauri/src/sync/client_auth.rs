//! Loopback + PKCE desktop login (RFC 8252 / RFC 7636).
//! Opens the system browser to `{dashboard}/connect`, listens on 127.0.0.1 only,
//! then exchanges the one-time code at `{api}/api/v1/client_auth/exchange`.

use crate::config;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;
use url::Url;

const LOGIN_TIMEOUT: Duration = Duration::from_secs(180);
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginSuccess {
    pub api_key: String,
    pub username: String,
}

#[derive(Debug)]
pub enum LoginError {
    Cancelled,
    Timeout,
    InvalidCode,
    InvalidVerifier,
    RedirectMismatch,
    InvalidRequest,
    ApiKeyUnavailable,
    Network,
    Server(String),
    Internal(String),
}

impl LoginError {
    pub fn user_message(&self) -> String {
        match self {
            Self::Cancelled => "已取消登录".into(),
            Self::Timeout => "登录超时，请重试".into(),
            Self::InvalidCode | Self::InvalidVerifier | Self::RedirectMismatch => {
                "授权已失效，请重新点击「通过网页登录」".into()
            }
            Self::InvalidRequest | Self::Internal(_) => "登录失败，请重试".into(),
            Self::ApiKeyUnavailable => {
                "账号尚无可用的 API Key。请到网页「账号设置」重新生成一次，或改用手动粘贴。".into()
            }
            Self::Network => "无法连接服务器".into(),
            Self::Server(message) => {
                if message.is_empty() {
                    "登录失败，请重试".into()
                } else {
                    message.clone()
                }
            }
        }
    }
}

/// One in-flight browser login. A newer `start` supersedes the previous attempt.
pub struct ClientAuthLogin {
    generation: AtomicU64,
    /// Set to the generation that should abort while still waiting for the callback.
    cancel_flag: AtomicU64,
    /// Generation currently exchanging a code. Cancel must not drop that attempt.
    exchanging: AtomicU64,
}

impl ClientAuthLogin {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            generation: AtomicU64::new(0),
            cancel_flag: AtomicU64::new(0),
            exchanging: AtomicU64::new(0),
        })
    }

    pub fn start(self: &Arc<Self>, app: &AppHandle) -> Result<LoginSuccess, LoginError> {
        let gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let verifier = make_code_verifier().map_err(|e| {
            eprintln!("Tappy client-auth: random failed: {e}");
            LoginError::Internal("random".into())
        })?;
        let state = make_state().map_err(|e| {
            eprintln!("Tappy client-auth: random failed: {e}");
            LoginError::Internal("random".into())
        })?;
        let challenge = code_challenge(&verifier);

        let listener = match TcpListener::bind("127.0.0.1:0") {
            Ok(listener) => listener,
            Err(e) => {
                eprintln!("Tappy client-auth: failed to bind loopback: {e}");
                return Err(LoginError::Internal("loopback".into()));
            }
        };
        if let Err(e) = listener.set_nonblocking(true) {
            eprintln!("Tappy client-auth: failed to set nonblocking: {e}");
            return Err(LoginError::Internal("loopback".into()));
        }
        let port = match listener.local_addr() {
            Ok(addr) => addr.port(),
            Err(e) => {
                eprintln!("Tappy client-auth: no local port: {e}");
                return Err(LoginError::Internal("no port".into()));
            }
        };
        let redirect_uri = format!("http://127.0.0.1:{port}/callback");
        let connect_url = build_connect_url(
            config::dashboard_url(),
            &redirect_uri,
            &state,
            &challenge,
        )?;

        if self.is_aborted(gen) {
            return Err(LoginError::Cancelled);
        }

        if let Err(e) = app.opener().open_url(connect_url, None::<&str>) {
            eprintln!("Tappy client-auth: failed to open browser: {e}");
            return Err(LoginError::Internal("browser".into()));
        }

        let deadline = Instant::now() + LOGIN_TIMEOUT;
        let mut outcome: Option<CallbackOutcome> = None;
        while outcome.is_none() {
            if self.is_aborted(gen) {
                return Err(LoginError::Cancelled);
            }
            if Instant::now() >= deadline {
                return Err(LoginError::Timeout);
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    if let Some(next) = handle_connection(&mut stream, &state) {
                        outcome = Some(next);
                    }
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut
                        || e.kind() == std::io::ErrorKind::Interrupted =>
                {
                    thread::sleep(Duration::from_millis(40));
                }
                Err(e) => {
                    eprintln!("Tappy client-auth: listener failed: {e}");
                    return Err(LoginError::Internal("listener failed".into()));
                }
            }
        }
        drop(listener);

        match outcome.unwrap_or(CallbackOutcome::Cancelled) {
            CallbackOutcome::Cancelled => Err(LoginError::Cancelled),
            CallbackOutcome::Code(code) => {
                if !self.begin_exchange(gen) {
                    return Err(LoginError::Cancelled);
                }
                let result = exchange_code(&code, &verifier, &redirect_uri);
                if self.exchanging.load(Ordering::SeqCst) == gen {
                    self.exchanging.store(0, Ordering::SeqCst);
                }
                if self.generation.load(Ordering::SeqCst) != gen {
                    return Err(LoginError::Cancelled);
                }
                result
            }
        }
    }

    pub fn cancel(&self) {
        let gen = self.generation.load(Ordering::SeqCst);
        if gen == 0 {
            return;
        }
        // Authorization code already received — let the exchange finish.
        if self.exchanging.load(Ordering::SeqCst) == gen {
            return;
        }
        self.cancel_flag.store(gen, Ordering::SeqCst);
    }

    fn is_aborted(&self, gen: u64) -> bool {
        self.generation.load(Ordering::SeqCst) != gen
            || self.cancel_flag.load(Ordering::SeqCst) == gen
    }

    /// Returns false when this attempt was cancelled or replaced before the exchange began.
    fn begin_exchange(&self, gen: u64) -> bool {
        if self.is_aborted(gen) {
            return false;
        }
        self.exchanging.store(gen, Ordering::SeqCst);
        if self.is_aborted(gen) {
            if self.exchanging.load(Ordering::SeqCst) == gen {
                self.exchanging.store(0, Ordering::SeqCst);
            }
            return false;
        }
        true
    }
}

fn exchange_code(code: &str, verifier: &str, redirect_uri: &str) -> Result<LoginSuccess, LoginError> {
    let base = config::api_base_url().trim_end_matches('/');
    let url = format!("{base}/api/v1/client_auth/exchange");
    let body = serde_json::json!({
        "code": code,
        "code_verifier": verifier,
        "redirect_uri": redirect_uri,
    });

    let client = reqwest::blocking::Client::builder()
        .timeout(EXCHANGE_TIMEOUT)
        .build()
        .map_err(|e| {
            eprintln!("Tappy client-auth: http client: {e}");
            LoginError::Internal("client".into())
        })?;

    let response = match client
        .post(&url)
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
    {
        Ok(response) => response,
        Err(e) => {
            eprintln!("Tappy client-auth: exchange network error: {e}");
            return Err(LoginError::Network);
        }
    };

    let status = response.status().as_u16();
    let bytes = match response.bytes() {
        Ok(bytes) => bytes,
        Err(e) => {
            eprintln!("Tappy client-auth: exchange read error: {e}");
            return Err(LoginError::Network);
        }
    };
    let payload: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);

    if status == 200 {
        let api_key = payload
            .get("api_key")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let username = payload
            .get("username")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if api_key.is_empty() {
            eprintln!("Tappy client-auth: exchange 200 but missing api_key");
            return Err(LoginError::InvalidRequest);
        }
        return Ok(LoginSuccess { api_key, username });
    }

    let error_code = payload
        .get("error")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let message = payload
        .get("message")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    match (status, error_code.as_str()) {
        (400, "invalid_request") => {
            eprintln!("Tappy client-auth: invalid_request");
            Err(LoginError::InvalidRequest)
        }
        (400, "invalid_code") => Err(LoginError::InvalidCode),
        (400, "invalid_verifier") => Err(LoginError::InvalidVerifier),
        (400, "redirect_uri_mismatch") => Err(LoginError::RedirectMismatch),
        (409, "api_key_unavailable") => Err(LoginError::ApiKeyUnavailable),
        _ => {
            if status == 0 || !(200..600).contains(&status) {
                Err(LoginError::Network)
            } else if !message.is_empty() {
                Err(LoginError::Server(message))
            } else {
                eprintln!("Tappy client-auth: unexpected exchange status {status}");
                Err(LoginError::Server("登录失败，请重试".into()))
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum CallbackOutcome {
    Cancelled,
    Code(String),
}

struct CallbackDecision {
    status: u16,
    content_type: &'static str,
    body: String,
    outcome: Option<CallbackOutcome>,
}

fn handle_connection(stream: &mut TcpStream, expected_state: &str) -> Option<CallbackOutcome> {
    let head = read_http_head(stream).unwrap_or_default();
    let decision = classify_request(&head, expected_state);
    write_http(stream, decision.status, decision.content_type, &decision.body);
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Write);
    decision.outcome
}

fn read_http_head(stream: &mut TcpStream) -> std::io::Result<String> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut buf = Vec::with_capacity(512);
    let mut byte = [0u8; 1];
    while buf.len() < 64 * 1024 {
        match stream.read(&mut byte) {
            Ok(0) => break,
            Ok(_) => {
                buf.push(byte[0]);
                if buf.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                break;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(String::from_utf8(buf).unwrap_or_default())
}

fn classify_request(request: &str, expected_state: &str) -> CallbackDecision {
    let request_line = request.split("\r\n").next().unwrap_or("");
    let mut parts = request_line.split(' ');
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("");
    if method.is_empty() || raw_target.is_empty() {
        return plain(400, "Bad Request", None);
    }
    if method != "GET" {
        return plain(405, "Method Not Allowed", None);
    }

    let parsed = if raw_target.starts_with("http://") || raw_target.starts_with("https://") {
        Url::parse(raw_target).ok()
    } else {
        Url::parse(&format!("http://127.0.0.1{raw_target}")).ok()
    };
    let Some(parsed) = parsed else {
        return plain(400, "Bad Request", None);
    };
    if parsed.path() != "/callback" {
        return plain(404, "Not Found", None);
    }

    let mut query: HashMap<String, String> = HashMap::new();
    for (key, value) in parsed.query_pairs() {
        query.insert(key.into_owned(), value.into_owned());
    }

    let returned_state = query.get("state").map(String::as_str).unwrap_or("");
    if !secure_equals(returned_state, expected_state) {
        return html(
            400,
            "无效请求",
            "校验失败，请回到 Tappy 重试。",
            None,
        );
    }

    if query.get("error").is_some_and(|value| !value.is_empty()) {
        return html(
            200,
            "已取消",
            "已取消授权，可以关闭此页面，回到 Tappy。",
            Some(CallbackOutcome::Cancelled),
        );
    }

    match query.get("code").map(String::as_str).filter(|code| !code.is_empty()) {
        Some(code) => html(
            200,
            "登录成功",
            "登录成功，可以回到 Tappy 了。",
            Some(CallbackOutcome::Code(code.to_string())),
        ),
        None => html(
            400,
            "登录失败",
            "缺少授权码，请回到 Tappy 重试。",
            Some(CallbackOutcome::Cancelled),
        ),
    }
}

fn plain(status: u16, body: &str, outcome: Option<CallbackOutcome>) -> CallbackDecision {
    CallbackDecision {
        status,
        content_type: "text/plain; charset=utf-8",
        body: body.to_string(),
        outcome,
    }
}

fn html(
    status: u16,
    title: &str,
    message: &str,
    outcome: Option<CallbackOutcome>,
) -> CallbackDecision {
    let body = format!(
        r#"<!DOCTYPE html>
<html lang="zh-Hans">
<head><meta charset="utf-8"><title>{title}</title>
<style>
  body{{font-family:"Segoe UI","PingFang SC","Microsoft YaHei",sans-serif;background:#F5F5F7;color:#1D1D1F;
  display:flex;min-height:100vh;align-items:center;justify-content:center;margin:0}}
  main{{max-width:420px;text-align:center;padding:40px}}
  h1{{font-weight:600;font-size:22px;margin:0 0 12px}}
  p{{color:#86868B;line-height:1.5;margin:0}}
</style></head>
<body><main>
  <h1>{title}</h1>
  <p>{message}</p>
</main></body></html>"#
    );
    CallbackDecision {
        status,
        content_type: "text/html; charset=utf-8",
        body,
        outcome,
    }
}

fn write_http(stream: &mut TcpStream, status: u16, content_type: &str, body: &str) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Error",
    };
    let bytes = body.as_bytes();
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        bytes.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(bytes);
}

fn build_connect_url(
    dashboard: &str,
    redirect_uri: &str,
    state: &str,
    challenge: &str,
) -> Result<String, LoginError> {
    let base = dashboard.trim_end_matches('/');
    let mut url = Url::parse(&format!("{base}/connect")).map_err(|_| {
        LoginError::Internal("bad connect url".into())
    })?;
    url.query_pairs_mut()
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("state", state)
        .append_pair("code_challenge", challenge)
        .append_pair("code_challenge_method", "S256");
    Ok(url.into())
}

fn make_code_verifier() -> Result<String, getrandom::Error> {
    Ok(base64url(&random_bytes(32)?))
}

fn make_state() -> Result<String, getrandom::Error> {
    Ok(base64url(&random_bytes(16)?))
}

fn code_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    base64url(digest.as_slice())
}

fn secure_equals(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

fn base64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn random_bytes(count: usize) -> Result<Vec<u8>, getrandom::Error> {
    let mut buf = vec![0u8; count];
    getrandom::getrandom(&mut buf)?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::thread;

    #[test]
    fn pkce_vectors_match_rfc7636() {
        let verifier = make_code_verifier().unwrap();
        assert_eq!(verifier.len(), 43);
        assert!(verifier
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));

        let challenge = code_challenge(&verifier);
        assert_eq!(challenge.len(), 43);
        assert!(!challenge.contains('='));
        assert!(!challenge.contains('+'));
        assert!(!challenge.contains('/'));

        // SHA-256("test") as unpadded base64url.
        assert_eq!(
            code_challenge("test"),
            "n4bQgYhMfWWaL-qgxVrQFaO_TxsrC4Is0V1sFbDwCgg"
        );

        let state = make_state().unwrap();
        assert!((8..=256).contains(&state.len()));
        assert!(secure_equals(&state, &state));
        assert!(!secure_equals(&state, &format!("{state}x")));
        assert!(!secure_equals("abc", "abd"));
        assert!(!secure_equals("", "a"));
    }

    #[test]
    fn callback_requires_matching_state() {
        let request = "GET /callback?code=one-time&state=good HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n";
        let ok = classify_request(request, "good");
        assert_eq!(ok.status, 200);
        assert_eq!(ok.outcome, Some(CallbackOutcome::Code("one-time".into())));

        let bad = classify_request(request, "evil");
        assert_eq!(bad.status, 400);
        assert!(bad.outcome.is_none());
        assert!(bad.body.contains("校验失败"));
    }

    #[test]
    fn callback_cancel_and_ignore_other_paths() {
        let denied = "GET /callback?error=access_denied&state=good HTTP/1.1\r\n\r\n";
        let decision = classify_request(denied, "good");
        assert_eq!(decision.outcome, Some(CallbackOutcome::Cancelled));

        let favicon = "GET /favicon.ico HTTP/1.1\r\n\r\n";
        let missing = classify_request(favicon, "good");
        assert_eq!(missing.status, 404);
        assert!(missing.outcome.is_none());

        let post = "POST /callback?code=x&state=good HTTP/1.1\r\n\r\n";
        assert_eq!(classify_request(post, "good").status, 405);
    }

    #[test]
    fn connect_url_carries_pkce_params() {
        let url = build_connect_url(
            "http://127.0.0.1:5173/",
            "http://127.0.0.1:51234/callback",
            "state-value",
            &"a".repeat(43),
        )
        .unwrap();
        let parsed = Url::parse(&url).unwrap();
        assert_eq!(parsed.path(), "/connect");
        let pairs: HashMap<_, _> = parsed.query_pairs().into_owned().collect();
        assert_eq!(
            pairs.get("redirect_uri").map(String::as_str),
            Some("http://127.0.0.1:51234/callback")
        );
        assert_eq!(pairs.get("state").map(String::as_str), Some("state-value"));
        assert_eq!(pairs.get("code_challenge_method").map(String::as_str), Some("S256"));
        assert_eq!(pairs.get("code_challenge").map(String::len), Some(43));
    }

    #[test]
    fn loopback_callback_decodes_code_and_returns_html() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let client = thread::spawn(move || {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let request =
                "GET /callback?code=abc%2B1&state=good HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n";
            stream.write_all(request.as_bytes()).unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            response
        });

        let (mut stream, _) = listener.accept().unwrap();
        let outcome = handle_connection(&mut stream, "good");
        assert_eq!(outcome, Some(CallbackOutcome::Code("abc+1".into())));

        let response = client.join().unwrap();
        assert!(response.starts_with("HTTP/1.1 200"));
        assert!(response.contains("登录成功"));
        assert!(response.contains("可以回到 Tappy 了"));
    }
}
