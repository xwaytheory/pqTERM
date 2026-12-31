//! Built-in WebView2 browser under `BrowserBackend` — in-process CDP through
//! `ICoreWebView2::CallDevToolsProtocolMethod` (NO `--remote-debugging-port`),
//! lazy child webview `"browser"`, isolated profile, navigation allowlist.

use crate::browser_cdp::{
    click_js, focus_js, press_events, snapshot_from_value, wait_text_js, BrowserBackend,
    SNAPSHOT_JS,
};
use pq_core::browser::is_allowed_browser_url;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Manager};

pub const LABEL: &str = "browser";
pub const CDP_TIMEOUT_MS: u64 = 8000;

static EMBEDDED_VISIBLE: AtomicBool = AtomicBool::new(true);

pub fn set_visible_state(visible: bool) {
    EMBEDDED_VISIBLE.store(visible, Ordering::SeqCst);
}

pub fn embedded_visible() -> bool {
    EMBEDDED_VISIBLE.load(Ordering::SeqCst)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BrowserBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl BrowserBounds {
    pub fn sanitized(self) -> Self {
        let clean = |v: f64| if v.is_finite() { v.max(0.0) } else { 0.0 };
        Self {
            x: clean(self.x),
            y: clean(self.y),
            width: clean(self.width).max(1.0),
            height: clean(self.height).max(1.0),
        }
    }
}

pub fn profile_dir() -> PathBuf {
    pq_core::env::user_data_dir().join("browser-webview-profile")
}

pub fn is_open(app: &AppHandle) -> bool {
    app.get_webview(LABEL).is_some()
}

fn target_url(url: Option<&str>) -> Result<String, String> {
    match url {
        Some(u) if !u.trim().is_empty() => {
            if !is_allowed_browser_url(u) {
                return Err("niedozwolony URL (dozwolone http/https/about:blank)".to_string());
            }
            Ok(u.trim().to_string())
        }
        _ => Ok("about:blank".to_string()),
    }
}

fn apply_bounds(app: &AppHandle, b: BrowserBounds) -> Result<bool, String> {
    let Some(wv) = app.get_webview(LABEL) else {
        return Ok(false);
    };
    let b = b.sanitized();
    let scale = app
        .get_window("main")
        .and_then(|w| w.scale_factor().ok())
        .unwrap_or(1.0);
    let res = wv.set_bounds(tauri::Rect {
        position: tauri::LogicalPosition::new(b.x, b.y).into(),
        size: tauri::LogicalSize::new(b.width, b.height).into(),
    });
    eprintln!(
        "pq: webview2 bounds logical x={:.1} y={:.1} w={:.1} h={:.1} scaleFactor={scale:.2} -> {:?}",
        b.x, b.y, b.width, b.height, res
    );
    res.map_err(|e| format!("WebView2 bounds: {e}"))?;
    Ok(true)
}

/// Lazy create (or reuse) the child webview `"browser"` with isolated profile.
/// MUST be called from an async command / separate thread on Windows.
pub fn open_embedded(
    app: &AppHandle,
    url: Option<&str>,
    bounds: Option<BrowserBounds>,
) -> Result<Value, String> {
    let target = target_url(url)?;
    let parsed: tauri::Url = target
        .parse()
        .map_err(|_| "nieprawidłowy URL".to_string())?;
    if let Some(wv) = app.get_webview(LABEL) {
        if url.map(|u| !u.trim().is_empty()).unwrap_or(false) {
            wv.navigate(parsed).map_err(|e| format!("WebView2 navigate: {e}"))?;
        }
        if let Some(b) = bounds {
            apply_bounds(app, b)?;
        }
        return Ok(json!({
            "created": false,
            "url": target,
            "profileDir": profile_dir().to_string_lossy(),
            "kind": "webview2"
        }));
    }
    let window = app
        .get_window("main")
        .ok_or_else(|| "brak okna głównego".to_string())?;
    let profile = profile_dir();
    std::fs::create_dir_all(&profile)
        .map_err(|e| format!("nie można utworzyć profilu WebView2: {e}"))?;
    let b = bounds
        .map(BrowserBounds::sanitized)
        .unwrap_or(BrowserBounds {
            x: 0.0,
            y: 0.0,
            width: 480.0,
            height: 600.0,
        });
    let builder = tauri::webview::WebviewBuilder::new(
        LABEL,
        tauri::WebviewUrl::External(parsed),
    )
    .data_directory(profile.clone())
    .on_navigation(|u| is_allowed_browser_url(u.as_str()))
    .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny);
    let wv = window
        .add_child(
            builder,
            tauri::LogicalPosition::new(b.x, b.y),
            tauri::LogicalSize::new(b.width, b.height),
        )
        .map_err(|e| format!("nie można utworzyć WebView2: {e}"))?;
    // Re-apply bounds once the child HWND exists, then show only when wanted.
    apply_bounds(app, b)?;
    if embedded_visible() {
        let _ = wv.show();
    } else {
        let _ = set_visible(app, false);
    }
    Ok(json!({
        "created": true,
        "url": target,
        "profileDir": profile.to_string_lossy(),
        "kind": "webview2"
    }))
}

pub fn set_bounds(app: &AppHandle, x: f64, y: f64, w: f64, h: f64) -> Result<Value, String> {
    let b = BrowserBounds { x, y, width: w, height: h }.sanitized();
    let applied = apply_bounds(app, b)?;
    Ok(json!({
        "x": b.x, "y": b.y, "width": b.width, "height": b.height,
        "applied": applied
    }))
}

pub fn set_visible(app: &AppHandle, visible: bool) -> Result<Value, String> {
    let Some(wv) = app.get_webview(LABEL) else {
        return Ok(json!({ "visible": visible, "applied": false }));
    };
    if visible {
        wv.show().map_err(|e| format!("WebView2 show: {e}"))?;
    } else {
        // Belt and braces: hide the HWND and shrink it to 1x1 so a stale paint
        // cannot stay visible over the grid (e.g. after switching to external).
        wv.hide().map_err(|e| format!("WebView2 hide: {e}"))?;
        let _ = apply_bounds(
            app,
            BrowserBounds { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
        );
    }
    Ok(json!({ "visible": visible, "applied": true }))
}

pub fn close_embedded(app: &AppHandle) -> Result<bool, String> {
    if let Some(wv) = app.get_webview(LABEL) {
        wv.close().map_err(|e| format!("WebView2 close: {e}"))?;
        Ok(true)
    } else {
        Ok(false)
    }
}

#[cfg(target_os = "windows")]
fn native_action(app: &AppHandle, action: &str) -> Result<Value, String> {
    let Some(wv) = app.get_webview(LABEL) else {
        return Err("wbudowana przeglądarka nie jest otwarta".to_string());
    };
    let action = action.to_string();
    let action_label = action.clone();
    let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
    wv.with_webview(move |platform| {
        let controller = platform.controller();
        let core = match unsafe { controller.CoreWebView2() } {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(Err(format!("WebView2 CoreWebView2: {e}")));
                return;
            }
        };
        let res = unsafe {
            match action.as_str() {
                "back" => core.GoBack(),
                "forward" => core.GoForward(),
                "reload" => core.Reload(),
                _ => Ok(()),
            }
        };
        let _ = tx.send(res.map_err(|e| format!("WebView2 {action}: {e}")));
    })
    .map_err(|e| format!("with_webview: {e}"))?;
    rx.recv_timeout(Duration::from_millis(CDP_TIMEOUT_MS))
        .map_err(|_| "WebView2 timeout".to_string())??;
    Ok(json!({ "navigated": action_label }))
}

pub fn nav_embedded(app: &AppHandle, action: &str) -> Result<Value, String> {
    match action {
        "back" | "forward" | "reload" => native_action(app, action),
        _ => Err("nieznana akcja nawigacji".to_string()),
    }
}

#[derive(Clone)]
pub struct WebView2Backend {
    app: AppHandle,
}

impl WebView2Backend {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }

    #[cfg(target_os = "windows")]
    fn call_cdp(&self, method: &str, params: Value) -> Result<Value, String> {
        let Some(wv) = self.app.get_webview(LABEL) else {
            return Err("wbudowana przeglądarka nie jest otwarta".to_string());
        };
        let method_s = method.to_string();
        let params_s = params.to_string();
        let (tx, rx) = std::sync::mpsc::channel::<Result<String, String>>();
        let tx_call = tx.clone();
        wv.with_webview(move |platform| {
            let controller = platform.controller();
            let core = match unsafe { controller.CoreWebView2() } {
                Ok(c) => c,
                Err(e) => {
                    let _ = tx_call.send(Err(format!("WebView2 CoreWebView2: {e}")));
                    return;
                }
            };
            let method_w = webview2_com::CoTaskMemPWSTR::from(method_s.as_str());
            let params_w = webview2_com::CoTaskMemPWSTR::from(params_s.as_str());
            let method_ref = method_w.as_ref();
            let params_ref = params_w.as_ref();
            let tx_cb = tx_call.clone();
            let handler = webview2_com::CallDevToolsProtocolMethodCompletedHandler::create(
                Box::new(move |error_code, result| {
                    let outcome = match error_code {
                        Ok(()) => Ok(result),
                        Err(e) => Err(format!("CDP HRESULT: {e}: {result}")),
                    };
                    let _ = tx_cb.send(outcome);
                    Ok(())
                }),
            );
            let call = unsafe {
                core.CallDevToolsProtocolMethod(
                    *method_ref.as_pcwstr(),
                    *params_ref.as_pcwstr(),
                    &handler,
                )
            };
            if let Err(e) = call {
                let _ = tx_call.send(Err(format!("CDP {method_s}: {e}")));
            }
        })
        .map_err(|e| format!("with_webview: {e}"))?;
        let raw = rx
            .recv_timeout(Duration::from_millis(CDP_TIMEOUT_MS))
            .map_err(|_| format!("CDP timeout {}ms: {method}", CDP_TIMEOUT_MS))??;
        let parsed: Value = serde_json::from_str(&raw).unwrap_or(Value::String(raw));
        Ok(normalize_cdp(parsed))
    }

    #[cfg(not(target_os = "windows"))]
    fn call_cdp(&self, _method: &str, _params: Value) -> Result<Value, String> {
        Err("wbudowana przeglądarka WebView2 działa tylko na Windows".to_string())
    }

    fn eval_value(&self, expression: &str) -> Result<Value, String> {
        let root = self.call_cdp(
            "Runtime.evaluate",
            json!({
                "expression": expression,
                "returnByValue": true,
                "awaitPromise": true
            }),
        )?;
        if let Some(details) = root.get("exceptionDetails") {
            let text = details
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("JS exception");
            return Err(text.to_string());
        }
        Ok(root
            .pointer("/result/value")
            .cloned()
            .unwrap_or(Value::Null))
    }
}

/// Accept both WebView2's bare result object and a full CDP envelope.
fn normalize_cdp(v: Value) -> Value {
    if v.get("id").is_some() {
        v.get("result").cloned().unwrap_or(Value::Null)
    } else {
        v
    }
}

impl BrowserBackend for WebView2Backend {
    async fn status(&self) -> Result<Value, String> {
        let app = self.app.clone();
        tokio::task::spawn_blocking(move || {
            let b = WebView2Backend::new(app.clone());
            if !is_open(&app) {
                return Ok(json!({
                    "connected": false,
                    "kind": "webview2",
                    "profileDir": profile_dir().to_string_lossy()
                }));
            }
            let v = b.eval_value("({url: location.href, title: document.title})")?;
            Ok(json!({
                "connected": true,
                "kind": "webview2",
                "url": v.get("url").and_then(|x| x.as_str()).unwrap_or(""),
                "title": v.get("title").and_then(|x| x.as_str()).unwrap_or(""),
                "profileDir": profile_dir().to_string_lossy()
            }))
        })
        .await
        .map_err(|e| format!("task: {e}"))?
    }

    async fn open(&self, url: &str) -> Result<String, String> {
        if !is_allowed_browser_url(url) {
            return Err("niedozwolony URL".to_string());
        }
        let target = url.trim().to_string();
        let app = self.app.clone();
        let nav_target = target.clone();
        tokio::task::spawn_blocking(move || {
            let b = WebView2Backend::new(app);
            b.call_cdp("Page.navigate", json!({ "url": nav_target }))?;
            Ok::<(), String>(())
        })
        .await
        .map_err(|e| format!("task: {e}"))??;
        Ok(target)
    }

    async fn snapshot(&self, max_chars: usize) -> Result<String, String> {
        let app = self.app.clone();
        tokio::task::spawn_blocking(move || {
            let b = WebView2Backend::new(app);
            let v = b.eval_value(SNAPSHOT_JS)?;
            Ok(snapshot_from_value(&v, max_chars))
        })
        .await
        .map_err(|e| format!("task: {e}"))?
    }

    async fn click(&self, ref_id: &str) -> Result<String, String> {
        let js = click_js(ref_id)?;
        let app = self.app.clone();
        tokio::task::spawn_blocking(move || {
            let b = WebView2Backend::new(app);
            let v = b.eval_value(&js)?;
            if v.as_str() == Some("ok") {
                Ok("ok".to_string())
            } else {
                Err("nie znaleziono elementu (zrób snapshot)".to_string())
            }
        })
        .await
        .map_err(|e| format!("task: {e}"))?
    }

    async fn type_text(&self, ref_id: &str, text: &str) -> Result<String, String> {
        let focus = focus_js(ref_id)?;
        let text = text.to_string();
        let app = self.app.clone();
        tokio::task::spawn_blocking(move || {
            let b = WebView2Backend::new(app);
            let v = b.eval_value(&focus)?;
            if v.as_str() != Some("ok") {
                return Err("nie znaleziono elementu (zrób snapshot)".to_string());
            }
            b.call_cdp("Input.insertText", json!({ "text": text }))?;
            Ok("ok".to_string())
        })
        .await
        .map_err(|e| format!("task: {e}"))?
    }

    async fn insert_text(&self, text: &str) -> Result<String, String> {
        let text = text.to_string();
        let app = self.app.clone();
        tokio::task::spawn_blocking(move || {
            let b = WebView2Backend::new(app);
            b.call_cdp("Input.insertText", json!({ "text": text }))?;
            Ok("ok".to_string())
        })
        .await
        .map_err(|e| format!("task: {e}"))?
    }

    async fn press(&self, key: &str) -> Result<String, String> {
        let (down, up) = press_events(key)?;
        let app = self.app.clone();
        tokio::task::spawn_blocking(move || {
            let b = WebView2Backend::new(app);
            b.call_cdp("Input.dispatchKeyEvent", down)?;
            b.call_cdp("Input.dispatchKeyEvent", up)?;
            Ok("ok".to_string())
        })
        .await
        .map_err(|e| format!("task: {e}"))?
    }

    async fn wait_text(&self, needle: &str, timeout_ms: u64) -> Result<bool, String> {
        let js = wait_text_js(needle);
        let deadline = tokio::time::Instant::now()
            + Duration::from_millis(timeout_ms.min(120_000));
        loop {
            let app = self.app.clone();
            let expr = js.clone();
            let found = tokio::task::spawn_blocking(move || {
                let b = WebView2Backend::new(app);
                let v = b.eval_value(&expr)?;
                Ok::<bool, String>(v.as_bool() == Some(true))
            })
            .await
            .map_err(|e| format!("task: {e}"))??;
            if found {
                return Ok(true);
            }
            if tokio::time::Instant::now() >= deadline {
                return Ok(false);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    async fn eval(&self, js: &str) -> Result<Value, String> {
        let expr = js.to_string();
        let app = self.app.clone();
        tokio::task::spawn_blocking(move || WebView2Backend::new(app).eval_value(&expr))
            .await
            .map_err(|e| format!("task: {e}"))?
    }

    async fn screenshot_png_b64(&self) -> Result<String, String> {
        let app = self.app.clone();
        tokio::task::spawn_blocking(move || {
            let b = WebView2Backend::new(app);
            let res = b.call_cdp("Page.captureScreenshot", json!({ "format": "png" }))?;
            res.get("data")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .ok_or_else(|| "brak danych zrzutu ekranu".to_string())
        })
        .await
        .map_err(|e| format!("task: {e}"))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_are_sanitized_and_profile_is_isolated() {
        let b = BrowserBounds { x: -5.0, y: f64::NAN, width: 0.0, height: 400.0 }.sanitized();
        assert_eq!(b.x, 0.0);
        assert_eq!(b.y, 0.0);
        assert_eq!(b.width, 1.0);
        assert_eq!(b.height, 400.0);
        let p = profile_dir().to_string_lossy().to_lowercase();
        assert!(p.ends_with("browser-webview-profile"));
        assert_ne!(profile_dir(), pq_core::env::user_data_dir().join("browser-cdp-profile"));
    }

    #[test]
    fn target_url_guard_allows_http_and_about_blank_only() {
        assert_eq!(target_url(None).unwrap(), "about:blank");
        assert_eq!(target_url(Some("https://example.com")).unwrap(), "https://example.com");
        assert!(target_url(Some("file:///C:/x")).is_err());
        assert!(target_url(Some("javascript:alert(1)")).is_err());
        assert!(target_url(Some("chrome://settings")).is_err());
    }

    #[test]
    fn cdp_normalize_accepts_bare_result_and_envelope() {
        let bare = normalize_cdp(json!({"result": {"type": "string", "value": "ok"}}));
        assert_eq!(bare.pointer("/result/value").and_then(|v| v.as_str()), Some("ok"));
        let env = normalize_cdp(json!({"id": 4, "result": {"result": {"type": "string", "value": "ok"}}}));
        assert_eq!(env.pointer("/result/value").and_then(|v| v.as_str()), Some("ok"));
    }
}
