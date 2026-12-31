//! Browser backend trait + external Chromium (Helium/Chrome/Edge) CDP client.
//! Always launches with an isolated `--user-data-dir` profile.

use futures_util::{SinkExt, StreamExt};
use pq_core::browser::{
    format_ax_snapshot, is_allowed_browser_url, parse_key_chord, AxNode, AX_SNAPSHOT_MAX,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex as AsyncMutex;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

#[allow(async_fn_in_trait)]
pub trait BrowserBackend: Send + Sync {
    async fn status(&self) -> Result<Value, String>;
    async fn open(&self, url: &str) -> Result<String, String>;
    async fn snapshot(&self, max_chars: usize) -> Result<String, String>;
    async fn click(&self, ref_id: &str) -> Result<String, String>;
    async fn type_text(&self, ref_id: &str, text: &str) -> Result<String, String>;
    async fn insert_text(&self, text: &str) -> Result<String, String>;
    async fn press(&self, key: &str) -> Result<String, String>;
    async fn wait_text(&self, needle: &str, timeout_ms: u64) -> Result<bool, String>;
    async fn eval(&self, js: &str) -> Result<Value, String>;
    async fn screenshot_png_b64(&self) -> Result<String, String>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserCandidate {
    pub kind: String,
    pub label: String,
    pub path: String,
}

fn env_path(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(PathBuf::from)
}

/// Read-only detection of known Windows browser installations.
pub fn detect_external_browsers() -> Vec<BrowserCandidate> {
    let mut out: Vec<BrowserCandidate> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut push = |kind: &str, label: &str, path: PathBuf| {
        let p = path.to_string_lossy().to_string();
        if path.is_file() && !seen.contains(&p) {
            seen.push(p.clone());
            out.push(BrowserCandidate {
                kind: kind.to_string(),
                label: label.to_string(),
                path: p,
            });
        }
    };

    let local = env_path("LOCALAPPDATA");
    let pf = env_path("ProgramFiles");
    let pf86 = env_path("ProgramFiles(x86)");

    // Helium
    if let Some(base) = &local {
        push(
            "helium",
            "Helium",
            base.join("Helium").join("Application").join("helium.exe"),
        );
    }
    if let Some(base) = &pf {
        push(
            "helium",
            "Helium",
            base.join("Helium").join("Application").join("helium.exe"),
        );
    }

    // Google Chrome
    if let Some(base) = &pf {
        push(
            "chrome",
            "Google Chrome",
            base.join("Google")
                .join("Chrome")
                .join("Application")
                .join("chrome.exe"),
        );
    }
    if let Some(base) = &pf86 {
        push(
            "chrome",
            "Google Chrome",
            base.join("Google")
                .join("Chrome")
                .join("Application")
                .join("chrome.exe"),
        );
    }
    if let Some(base) = &local {
        push(
            "chrome",
            "Google Chrome",
            base.join("Google")
                .join("Chrome")
                .join("Application")
                .join("chrome.exe"),
        );
    }

    // Microsoft Edge
    if let Some(base) = &pf86 {
        push(
            "edge",
            "Microsoft Edge",
            base.join("Microsoft")
                .join("Edge")
                .join("Application")
                .join("msedge.exe"),
        );
    }
    if let Some(base) = &pf {
        push(
            "edge",
            "Microsoft Edge",
            base.join("Microsoft")
                .join("Edge")
                .join("Application")
                .join("msedge.exe"),
        );
    }
    out
}

/// Launch an external Chromium browser with isolated profile and CDP port.
pub fn launch_external_browser(exe: &str, port: u16, profile_dir: &Path) -> Result<u32, String> {
    if !Path::new(exe).is_file() {
        return Err(format!("nie znaleziono przeglądarki: {exe}"));
    }
    if port == 0 {
        return Err("nieprawidłowy port CDP".to_string());
    }
    std::fs::create_dir_all(profile_dir)
        .map_err(|e| format!("nie można utworzyć profilu CDP: {e}"))?;
    let profile_arg = format!("--user-data-dir={}", profile_dir.to_string_lossy());
    let port_arg = format!("--remote-debugging-port={port}");
    let mut cmd = std::process::Command::new(exe);
    cmd.args([
        &profile_arg,
        &port_arg,
        "--no-first-run",
        "--no-default-browser-check",
        "about:blank",
    ]);
    let child = cmd
        .spawn()
        .map_err(|e| format!("nie można uruchomić przeglądarki: {e}"))?;
    Ok(child.id())
}

/// `/json/list` target (all optional: Chrome may omit fields or add new ones).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CdpTarget {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default, rename = "type")]
    pub target_type: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default, rename = "webSocketDebuggerUrl")]
    pub web_socket_debugger_url: Option<String>,
}

fn body_head(body: &str, max: usize) -> String {
    let clean: String = body.chars().take(max).collect();
    clean.replace(['\r', '\n'], " ")
}

/// Decode `/json/list` from a raw HTTP status + body. Non-2xx and non-JSON both
/// report the status code and the first 160 chars of the body.
pub fn decode_json_list(status: u16, body: &str) -> Result<Vec<CdpTarget>, String> {
    if !(200..300).contains(&status) {
        return Err(format!(
            "CDP /json/list HTTP {status}: {}",
            body_head(body, 160)
        ));
    }
    serde_json::from_str::<Vec<CdpTarget>>(body).map_err(|e| {
        format!(
            "CDP /json/list JSON: {e}: {}",
            body_head(body, 160)
        )
    })
}

/// First `page` target with a non-empty `webSocketDebuggerUrl`, preferring a
/// real tab over devtools / extension pages.
pub fn pick_page_target(targets: &[CdpTarget]) -> Result<CdpTarget, String> {
    let pages: Vec<&CdpTarget> = targets
        .iter()
        .filter(|t| t.target_type.as_deref() == Some("page"))
        .filter(|t| {
            t.web_socket_debugger_url
                .as_deref()
                .is_some_and(|u| !u.trim().is_empty())
        })
        .collect();
    if pages.is_empty() {
        return Err("CDP: brak aktywnej karty page z webSocketDebuggerUrl".to_string());
    }
    let is_internal = |t: &CdpTarget| {
        let u = t.url.as_deref().unwrap_or("");
        u.starts_with("devtools://") || u.starts_with("chrome-extension://") || u.starts_with("extension://")
    };
    pages
        .iter()
        .find(|t| !is_internal(t))
        .or_else(|| pages.first())
        .map(|t| (*t).clone())
        .ok_or_else(|| "CDP: brak aktywnej karty page".to_string())
}

fn cdp_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| e.to_string())
}

async fn fetch_json_list(port: u16) -> Result<Vec<CdpTarget>, String> {
    let url = format!("http://127.0.0.1:{port}/json/list");
    let client = cdp_client()?;
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("CDP /json/list: {e}"))?;
    let status = resp.status().as_u16();
    let body = resp
        .text()
        .await
        .map_err(|e| format!("CDP /json/list body: {e}"))?;
    decode_json_list(status, &body)
}

/// Poll `/json/list` until it answers with a page target (used right after
/// launching an external browser). Returns `true` when ready.
pub async fn wait_for_cdp(port: u16, timeout_ms: u64) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        if let Ok(targets) = fetch_json_list(port).await {
            if pick_page_target(&targets).is_ok() {
                return true;
            }
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

struct CdpConn {
    ws: WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>,
    next_id: u64,
    target_url: String,
    target_title: String,
}

impl CdpConn {
    async fn send(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let msg = json!({ "id": id, "method": method, "params": params });
        self.ws
            .send(Message::Text(msg.to_string().into()))
            .await
            .map_err(|e| format!("CDP send failed: {e}"))?;
        let fut = async {
            loop {
                let Some(incoming) = self.ws.next().await else {
                    return Err("CDP connection closed".to_string());
                };
                let msg = incoming.map_err(|e| format!("CDP recv failed: {e}"))?;
                match msg {
                    Message::Text(txt) => {
                        let v: Value = match serde_json::from_str(txt.as_str()) {
                            Ok(v) => v,
                            Err(_) => continue,
                        };
                        if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                            if let Some(err) = v.get("error") {
                                let m = err
                                    .get("message")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("CDP error");
                                return Err(m.to_string());
                            }
                            return Ok(v.get("result").cloned().unwrap_or(Value::Null));
                        }
                    }
                    Message::Ping(p) => {
                        let _ = self.ws.send(Message::Pong(p)).await;
                    }
                    Message::Close(_) => {
                        return Err("CDP connection closed".to_string());
                    }
                    _ => {}
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(30), fut)
            .await
            .map_err(|_| format!("CDP timeout: {method}"))?
    }

    async fn eval_value(&mut self, expression: &str) -> Result<Value, String> {
        let res = self
            .send(
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "returnByValue": true,
                    "awaitPromise": true
                }),
            )
            .await?;
        if let Some(details) = res.pointer("/exceptionDetails") {
            let text = details
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("JS exception");
            return Err(text.to_string());
        }
        Ok(res.pointer("/result/value").cloned().unwrap_or(Value::Null))
    }
}

#[derive(Clone)]
pub struct CdpBrowserBackend {
    port: u16,
    conn: Arc<AsyncMutex<Option<CdpConn>>>,
}

impl CdpBrowserBackend {
    /// Connect to the first active `page` target exposed on `/json/list`.
    pub async fn connect(port: u16) -> Result<Self, String> {
        if port == 0 {
            return Err("nieprawidłowy port CDP".to_string());
        }
        let targets = fetch_json_list(port).await?;
        let page = pick_page_target(&targets)?;
        let ws_url = page
            .web_socket_debugger_url
            .clone()
            .filter(|u| !u.trim().is_empty())
            .ok_or_else(|| "CDP: brak webSocketDebuggerUrl".to_string())?;
        let (ws, _) = tokio::time::timeout(Duration::from_secs(10), connect_async(&ws_url))
            .await
            .map_err(|_| "CDP WebSocket timeout".to_string())?
            .map_err(|e| format!("CDP WebSocket: {e}"))?;
        let backend = Self {
            port,
            conn: Arc::new(AsyncMutex::new(Some(CdpConn {
                ws,
                next_id: 0,
                target_url: page.url.unwrap_or_default(),
                target_title: page.title.unwrap_or_default(),
            }))),
        };
        // make sure the protocol answers and refresh target metadata
        let _ = backend.command("Runtime.enable", json!({})).await;
        if let Ok(v) = backend
            .eval_value("({url: location.href, title: document.title})")
            .await
        {
            let mut guard = backend.conn.lock().await;
            if let Some(c) = guard.as_mut() {
                if let Some(u) = v.get("url").and_then(|x| x.as_str()) {
                    c.target_url = u.to_string();
                }
                if let Some(t) = v.get("title").and_then(|x| x.as_str()) {
                    c.target_title = t.to_string();
                }
            }
        }
        Ok(backend)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    async fn command(&self, method: &str, params: Value) -> Result<Value, String> {
        let mut guard = self.conn.lock().await;
        let Some(conn) = guard.as_mut() else {
            return Err("brak połączenia CDP".to_string());
        };
        conn.send(method, params).await
    }

    async fn eval_value(&self, expression: &str) -> Result<Value, String> {
        let mut guard = self.conn.lock().await;
        let Some(conn) = guard.as_mut() else {
            return Err("brak połączenia CDP".to_string());
        };
        conn.eval_value(expression).await
    }

    pub fn disconnect(&self) {
        if let Ok(mut guard) = self.conn.try_lock() {
            *guard = None;
        }
    }
}

/// Shared snapshot payload parser/formatter (used by CDP and WebView2 backends).
pub(crate) fn snapshot_from_value(v: &Value, max_chars: usize) -> String {
    let budget = if max_chars == 0 {
        AX_SNAPSHOT_MAX
    } else {
        max_chars.min(64 * 1024)
    };
    let url = v.get("url").and_then(|x| x.as_str()).unwrap_or("");
    let title = v.get("title").and_then(|x| x.as_str()).unwrap_or("");
    let mut nodes: Vec<AxNode> = Vec::new();
    if let Some(arr) = v.get("nodes").and_then(|x| x.as_array()) {
        for n in arr {
            nodes.push(AxNode {
                ref_id: n
                    .get("ref_id")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
                role: n
                    .get("role")
                    .and_then(|x| x.as_str())
                    .unwrap_or("element")
                    .to_string(),
                name: n
                    .get("name")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
                value: n.get("value").and_then(|x| x.as_str()).map(str::to_string),
            });
        }
    }
    format_ax_snapshot(url, title, &nodes, budget)
}

pub(crate) fn click_js(ref_id: &str) -> Result<String, String> {
    let r = norm_ref(ref_id)?;
    Ok(format!(
        "(() => {{ const el = document.querySelector('[data-pq-ref={}]'); if (!el) return 'not_found'; el.scrollIntoView({{block:'center', inline:'center'}}); el.focus(); el.click(); return 'ok'; }})()",
        js_quote(&r)
    ))
}

pub(crate) fn focus_js(ref_id: &str) -> Result<String, String> {
    let r = norm_ref(ref_id)?;
    Ok(format!(
        "(() => {{ const el = document.querySelector('[data-pq-ref={}]'); if (!el) return 'not_found'; el.scrollIntoView({{block:'center'}}); el.focus(); return 'ok'; }})()",
        js_quote(&r)
    ))
}

pub(crate) fn press_events(key: &str) -> Result<(Value, Value), String> {
    let chord = parse_key_chord(key)?;
    let down_type = if chord.text.is_some() {
        "keyDown"
    } else {
        "rawKeyDown"
    };
    let mut down = json!({
        "type": down_type,
        "key": &chord.key,
        "code": &chord.code,
        "windowsVirtualKeyCode": chord.windows_virtual_key_code,
        "modifiers": chord.modifiers
    });
    if let Some(t) = &chord.text {
        down["text"] = json!(t);
    }
    let up = json!({
        "type": "keyUp",
        "key": &chord.key,
        "code": &chord.code,
        "windowsVirtualKeyCode": chord.windows_virtual_key_code,
        "modifiers": chord.modifiers
    });
    Ok((down, up))
}

pub(crate) fn wait_text_js(needle: &str) -> String {
    let needle_json = js_quote(needle);
    format!(
        "(() => {{ const t = document.body ? (document.body.innerText || document.body.textContent || '') : ''; return t.includes({needle_json}); }})()"
    )
}

pub(crate) fn norm_ref(ref_id: &str) -> Result<String, String> {
    let r = ref_id.trim().trim_start_matches('@');
    if r.is_empty()
        || r.len() > 64
        || !r
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err("nieprawidłowa referencja elementu".to_string());
    }
    Ok(r.to_string())
}

pub(crate) fn js_quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

pub(crate) const SNAPSHOT_JS: &str = r#"(() => {
  const sel = 'a, button, input, textarea, select, [role=button], [role=textbox], [contenteditable=true]';
  const els = Array.from(document.querySelectorAll(sel));
  const out = [];
  let i = 0;
  for (const el of els) {
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) continue;
    i++;
    el.setAttribute('data-pq-ref', 'e' + i);
    const role = (el.getAttribute('role') || el.tagName.toLowerCase() || 'element').trim();
    const rawName = el.getAttribute('aria-label') || el.innerText || el.placeholder || el.value || '';
    const name = String(rawName).replace(/\s+/g, ' ').trim().slice(0, 200);
    const value = ('value' in el && el.value != null) ? String(el.value).slice(0, 200) : '';
    out.push({ ref_id: 'e' + i, role: role.slice(0, 40), name, value: value || null });
    if (out.length >= 400) break;
  }
  return { url: location.href || '', title: document.title || '', nodes: out };
})()"#;

impl BrowserBackend for CdpBrowserBackend {
    async fn status(&self) -> Result<Value, String> {
        let mut guard = self.conn.lock().await;
        let Some(conn) = guard.as_mut() else {
            return Ok(json!({ "connected": false, "port": self.port }));
        };
        Ok(json!({
            "connected": true,
            "port": self.port,
            "url": conn.target_url,
            "title": conn.target_title
        }))
    }

    async fn open(&self, url: &str) -> Result<String, String> {
        if !is_allowed_browser_url(url) {
            return Err("niedozwolony URL".to_string());
        }
        let target = url.trim();
        if target.eq_ignore_ascii_case("about:blank") {
            self.command("Page.navigate", json!({ "url": "about:blank" }))
                .await?;
            return Ok("about:blank".to_string());
        }
        let res = self
            .command("Page.navigate", json!({ "url": target }))
            .await?;
        if let Some(err) = res.get("errorText").and_then(|v| v.as_str()) {
            if !err.is_empty() {
                return Err(format!("nawigacja nie powiodła się: {err}"));
            }
        }
        let mut guard = self.conn.lock().await;
        if let Some(conn) = guard.as_mut() {
            conn.target_url = target.to_string();
        }
        Ok(target.to_string())
    }

    async fn snapshot(&self, max_chars: usize) -> Result<String, String> {
        let v = self.eval_value(SNAPSHOT_JS).await?;
        let url = v.get("url").and_then(|x| x.as_str()).unwrap_or("");
        let title = v.get("title").and_then(|x| x.as_str()).unwrap_or("");
        let mut guard = self.conn.lock().await;
        if let Some(conn) = guard.as_mut() {
            conn.target_url = url.to_string();
            conn.target_title = title.to_string();
        }
        Ok(snapshot_from_value(&v, max_chars))
    }

    async fn click(&self, ref_id: &str) -> Result<String, String> {
        let js = click_js(ref_id)?;
        let v = self.eval_value(&js).await?;
        if v.as_str() == Some("ok") {
            Ok("ok".to_string())
        } else {
            Err("nie znaleziono elementu (zrób snapshot)".to_string())
        }
    }

    async fn type_text(&self, ref_id: &str, text: &str) -> Result<String, String> {
        let focus = focus_js(ref_id)?;
        let v = self.eval_value(&focus).await?;
        if v.as_str() != Some("ok") {
            return Err("nie znaleziono elementu (zrób snapshot)".to_string());
        }
        self.command("Input.insertText", json!({ "text": text }))
            .await?;
        Ok("ok".to_string())
    }

    async fn insert_text(&self, text: &str) -> Result<String, String> {
        self.command("Input.insertText", json!({ "text": text }))
            .await?;
        Ok("ok".to_string())
    }

    async fn press(&self, key: &str) -> Result<String, String> {
        let (down, up) = press_events(key)?;
        self.command("Input.dispatchKeyEvent", down).await?;
        self.command("Input.dispatchKeyEvent", up).await?;
        Ok("ok".to_string())
    }

    async fn wait_text(&self, needle: &str, timeout_ms: u64) -> Result<bool, String> {
        let js = wait_text_js(needle);
        let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms.min(120_000));
        loop {
            let v = self.eval_value(&js).await?;
            if v.as_bool() == Some(true) {
                return Ok(true);
            }
            if tokio::time::Instant::now() >= deadline {
                return Ok(false);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    async fn eval(&self, js: &str) -> Result<Value, String> {
        self.eval_value(js).await
    }

    async fn screenshot_png_b64(&self) -> Result<String, String> {
        let res = self
            .command("Page.captureScreenshot", json!({ "format": "png" }))
            .await?;
        res.get("data")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| "brak danych zrzutu ekranu".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ref_validation_and_two_browsers_use_same_profile_helper() {
        assert_eq!(norm_ref("@e12").unwrap(), "e12");
        assert_eq!(norm_ref("e1").unwrap(), "e1");
        assert!(norm_ref("").is_err());
        assert!(norm_ref("e1']").is_err());
        assert!(norm_ref("e1;alert(1)").is_err());
        let dir = std::env::temp_dir().join("pq-launch-helper-test");
        let exe = if cfg!(windows) { "C:/Windows/System32/cmd.exe" } else { "/bin/sh" };
        if Path::new(exe).is_file() {
            let _ = dir;
            assert!(launch_external_browser(exe, 0, &dir).is_err());
        }
    }

    #[test]
    fn json_list_decodes_missing_fields_and_skips_service_workers() {
        let body = r#"[
            {"id":"sw","type":"service_worker","url":"https://x/sw.js"},
            {"id":"p1","type":"page","title":"Nowa karta","url":"about:blank","webSocketDebuggerUrl":"ws://127.0.0.1:9222/devtools/page/1","extra":1},
            {"id":"p2","type":"page","url":"devtools://devtools/bundled/inspector.html","webSocketDebuggerUrl":"ws://127.0.0.1:9222/devtools/page/2"}
        ]"#;
        let targets = decode_json_list(200, body).unwrap();
        assert_eq!(targets.len(), 3);
        assert!(targets[0].web_socket_debugger_url.is_none());
        let page = pick_page_target(&targets).unwrap();
        assert_eq!(page.id.as_deref(), Some("p1"));
        assert_eq!(
            page.web_socket_debugger_url.as_deref(),
            Some("ws://127.0.0.1:9222/devtools/page/1")
        );
        // a page without webSocketDebuggerUrl is never picked
        let only_bad = vec![CdpTarget {
            target_type: Some("page".into()),
            ..Default::default()
        }];
        assert!(pick_page_target(&only_bad).is_err());
    }

    #[test]
    fn json_list_reports_http_status_and_non_json_body_head() {
        let html = "<html><body>404 Not Found — /json/list</body></html>";
        let err = decode_json_list(404, html).unwrap_err();
        assert!(err.contains("HTTP 404"), "{err}");
        assert!(err.contains("404 Not Found"), "{err}");
        let err = decode_json_list(200, html).unwrap_err();
        assert!(err.contains("JSON"), "{err}");
        assert!(err.contains("<html>"), "{err}");
        // body head is capped at 160 chars
        let long = "x".repeat(500);
        let err = decode_json_list(200, &long).unwrap_err();
        assert!(!err.contains(&"x".repeat(161)));
    }
}
