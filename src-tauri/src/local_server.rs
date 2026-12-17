use crate::config;
use crate::device;
use crate::key_names;
use crate::monitor::InputMonitor;
use crate::store::KeyCountStore;
use serde_json::{json, Value};
use std::io::Cursor;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::thread;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

pub struct LocalServer {
    store: Arc<KeyCountStore>,
    monitor: Arc<InputMonitor>,
    port: AtomicU16,
    stop_flag: Arc<std::sync::atomic::AtomicBool>,
}

impl LocalServer {
    pub fn new(store: Arc<KeyCountStore>, monitor: Arc<InputMonitor>) -> Arc<Self> {
        Arc::new(Self {
            store,
            monitor,
            port: AtomicU16::new(config::local_api_port()),
            stop_flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        })
    }

    pub fn port(&self) -> u16 {
        self.port.load(Ordering::Relaxed)
    }

    pub fn start(self: &Arc<Self>) {
        let server = Arc::clone(self);
        thread::spawn(move || {
            let preferred_port = config::local_api_port();
            let preferred = format!("127.0.0.1:{preferred_port}");
            let http = match Server::http(&preferred) {
                Ok(s) => {
                    server.port.store(preferred_port, Ordering::Relaxed);
                    eprintln!("Tappy: local API at http://127.0.0.1:{preferred_port}/");
                    s
                }
                Err(_) => match Server::http("127.0.0.1:0") {
                    Ok(s) => {
                        let port = s.server_addr().to_ip().map(|a| a.port()).unwrap_or(0);
                        server.port.store(port, Ordering::Relaxed);
                        eprintln!("Tappy: local API at http://127.0.0.1:{port}/");
                        s
                    }
                    Err(e) => {
                        eprintln!("Tappy: failed to start local server: {e}");
                        return;
                    }
                },
            };

            for request in http.incoming_requests() {
                if server.stop_flag.load(Ordering::SeqCst) {
                    break;
                }
                server.handle_request(request);
            }
        });
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        // Nudge the listener by opening a connection.
        let port = self.port();
        let _ = std::net::TcpStream::connect(format!("127.0.0.1:{port}"));
    }

    fn handle_request(&self, request: Request) {
        if *request.method() != Method::Get {
            let _ = request.respond(text_response(405, "Method Not Allowed"));
            return;
        }

        let url = request.url().to_string();
        let (path, query) = split_url(&url);

        if path.starts_with("/api/") {
            let body = self.api_response(&path, &query);
            let _ = request.respond(json_response(200, &body));
            return;
        }

        let html = format!(
            r#"<!DOCTYPE html>
<html lang="zh-Hans">
<head><meta charset="utf-8"><title>Tappy</title>
<style>
  body{{font-family:Segoe UI,sans-serif;background:#F5F5F7;color:#1D1D1F;
  display:flex;min-height:100vh;align-items:center;justify-content:center;margin:0}}
  main{{max-width:420px;text-align:center;padding:40px}}
  h1{{font-weight:600;font-size:28px;margin:0 0 12px}}
  p{{color:#86868B;line-height:1.5}}
  code{{background:#fff;padding:2px 6px;border-radius:6px}}
</style></head>
<body><main>
  <h1>Tappy</h1>
  <p>本地 API 已运行。请打开独立 Web 仪表盘：<br><code>{}</code></p>
  <p>云同步后端：<code>{}</code></p>
</main></body></html>"#,
            config::dashboard_url(),
            config::api_base_url()
        );
        let _ = request.respond(html_response(200, &html));
    }

    fn api_response(&self, path: &str, query: &[(String, String)]) -> Value {
        let today = KeyCountStore::today_string();
        let q = |key: &str| {
            query
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
        };

        if path == "/api/summary" {
            let day = q("day").unwrap_or(today);
            let top_n: usize = q("top").and_then(|v| v.parse().ok()).unwrap_or(10);
            let (total, top) = self.store.summary(&day, top_n);
            return json!({
                "day": day,
                "total": total,
                "top": top.iter().map(|(c, n, cnt)| json!({
                    "keyCode": c, "keyName": n, "count": cnt
                })).collect::<Vec<_>>()
            });
        }

        if path == "/api/counts" {
            let day = q("day").unwrap_or(today);
            let counts = self.store.counts(&day);
            return json!({
                "day": day,
                "keys": counts.iter().map(|(c, n, cnt)| json!({
                    "keyCode": c, "keyName": n, "count": cnt
                })).collect::<Vec<_>>()
            });
        }

        if path == "/api/history" {
            let to = q("to").unwrap_or_else(|| today.clone());
            let from = q("from").unwrap_or_else(|| KeyCountStore::date_offset(&to, -29));
            let rows = self.store.history(&from, &to);
            return json!({
                "from": from,
                "to": to,
                "days": rows.iter().map(|(d, t)| json!({"day": d, "total": t})).collect::<Vec<_>>()
            });
        }

        if path == "/api/mouse" {
            let day = q("day").unwrap_or(today);
            let mut payload = self.store.mouse_stats(&day).to_api_json();
            payload["day"] = json!(day);
            return payload;
        }

        if path == "/api/mouse/history" {
            let to = q("to").unwrap_or_else(|| today.clone());
            let from = q("from").unwrap_or_else(|| KeyCountStore::date_offset(&to, -29));
            let rows = self.store.mouse_history(&from, &to);
            return json!({
                "from": from,
                "to": to,
                "days": rows.iter().map(|(day, stats)| json!({
                    "day": day,
                    "clicks": stats.clicks_total(),
                    "clicksLeft": stats.clicks_left,
                    "clicksRight": stats.clicks_right,
                    "clicksMiddle": stats.clicks_middle,
                    "clicksForward": stats.clicks_forward,
                    "clicksBack": stats.clicks_back,
                    "clicksOther": stats.clicks_other,
                    "scroll": stats.scroll_total(),
                    "scrollUp": stats.scroll_up,
                    "scrollDown": stats.scroll_down,
                    "distancePx": stats.distance_px
                })).collect::<Vec<_>>()
            });
        }

        if let Some(rest) = path.strip_prefix("/api/key/") {
            if let Some(code_str) = rest.strip_suffix("/history") {
                if let Ok(key_code) = code_str.parse::<i32>() {
                    let to = q("to").unwrap_or_else(|| today.clone());
                    let from = q("from").unwrap_or_else(|| KeyCountStore::date_offset(&to, -29));
                    let rows = self.store.key_history(key_code, &from, &to);
                    return json!({
                        "keyCode": key_code,
                        "keyName": key_names::name(key_code),
                        "from": from,
                        "to": to,
                        "days": rows.iter().map(|(d, c)| json!({"day": d, "count": c})).collect::<Vec<_>>()
                    });
                }
                return json!({"error": "invalid key"});
            }
        }

        if path == "/api/health" || path == "/api/status" {
            let today_total = self.store.snapshot_today_total();
            let mut payload = json!({
                "ok": true,
                "day": today,
                "accessibilityTrusted": true,
                "monitoring": self.monitor.is_running(),
                "paused": self.monitor.is_paused(),
                "todayTotal": today_total,
                "todayMouseClicks": self.store.today_mouse_clicks(),
                "todayMouseScroll": self.store.today_mouse_scroll(),
                "todayMouseDistancePx": self.store.today_mouse_distance_px(),
                "deviceId": device::device_id(),
                "deviceName": device::device_name()
            });
            if let Some(err) = self.monitor.last_error() {
                payload["error"] = json!(err);
            }
            return payload;
        }

        json!({"error": "not found"})
    }
}

fn split_url(url: &str) -> (String, Vec<(String, String)>) {
    let mut parts = url.splitn(2, '?');
    let path = parts.next().unwrap_or("/").to_string();
    let mut query = Vec::new();
    if let Some(q) = parts.next() {
        for pair in q.split('&') {
            let mut kv = pair.splitn(2, '=');
            if let Some(k) = kv.next() {
                let v = kv.next().unwrap_or("").to_string();
                query.push((k.to_string(), urlencoding_decode(&v)));
            }
        }
    }
    (path, query)
}

fn urlencoding_decode(s: &str) -> String {
    // Minimal decode for simple query values.
    let mut out = String::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = &s[i + 1..i + 3];
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v as char);
                    i += 3;
                } else {
                    out.push('%');
                    i += 1;
                }
            }
            c => {
                out.push(c as char);
                i += 1;
            }
        }
    }
    out
}

fn cors_headers() -> Vec<Header> {
    vec![
        Header::from_bytes("Access-Control-Allow-Origin", "*").unwrap(),
        Header::from_bytes("Cache-Control", "no-cache").unwrap(),
        Header::from_bytes("Connection", "close").unwrap(),
    ]
}

fn json_response(status: u16, body: &Value) -> Response<Cursor<Vec<u8>>> {
    let data = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    let mut headers = cors_headers();
    headers.push(Header::from_bytes("Content-Type", "application/json; charset=utf-8").unwrap());
    Response::new(
        StatusCode(status),
        headers,
        Cursor::new(data.clone()),
        Some(data.len()),
        None,
    )
}

fn text_response(status: u16, body: &str) -> Response<Cursor<Vec<u8>>> {
    let data = body.as_bytes().to_vec();
    let mut headers = cors_headers();
    headers.push(Header::from_bytes("Content-Type", "text/plain").unwrap());
    Response::new(
        StatusCode(status),
        headers,
        Cursor::new(data.clone()),
        Some(data.len()),
        None,
    )
}

fn html_response(status: u16, body: &str) -> Response<Cursor<Vec<u8>>> {
    let data = body.as_bytes().to_vec();
    let mut headers = cors_headers();
    headers.push(Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap());
    Response::new(
        StatusCode(status),
        headers,
        Cursor::new(data.clone()),
        Some(data.len()),
        None,
    )
}
