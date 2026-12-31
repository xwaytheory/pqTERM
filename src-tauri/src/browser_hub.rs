//! Active browser backend (built-in WebView2 or external CDP), per-pane lock
//! and pending `Ask` approvals with a 60 s timeout.

use crate::browser_cdp::{
    detect_external_browsers, launch_external_browser, BrowserBackend, BrowserCandidate,
    CdpBrowserBackend,
};
use crate::browser_webview::{BrowserBounds, WebView2Backend};
use pq_core::browser::BrowserLock;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter};

pub const APPROVAL_TIMEOUT_MS: u64 = 60_000;
const DEFAULT_CDP_PORT: u16 = 9222;

pub(crate) struct PendingApproval {
    decision: Arc<(Mutex<Option<bool>>, Condvar)>,
}

/// Both backends share the same `BrowserBackend` trait; this enum lets the hub
/// swap them at runtime without an object-safe wrapper.
#[derive(Clone)]
pub enum ActiveBrowser {
    Cdp(CdpBrowserBackend),
    Embedded(WebView2Backend),
}

impl ActiveBrowser {
    pub fn kind(&self) -> &'static str {
        match self {
            ActiveBrowser::Cdp(_) => "cdp",
            ActiveBrowser::Embedded(_) => "embedded",
        }
    }

    pub fn is_embedded(&self) -> bool {
        matches!(self, ActiveBrowser::Embedded(_))
    }

    pub fn port(&self) -> Option<u16> {
        match self {
            ActiveBrowser::Cdp(b) => Some(b.port()),
            ActiveBrowser::Embedded(_) => None,
        }
    }

    pub fn profile_dir(&self) -> String {
        match self {
            ActiveBrowser::Cdp(_) => pq_core::env::user_data_dir()
                .join("browser-cdp-profile")
                .to_string_lossy()
                .to_string(),
            ActiveBrowser::Embedded(_) => crate::browser_webview::profile_dir()
                .to_string_lossy()
                .to_string(),
        }
    }

    pub async fn status(&self) -> Result<Value, String> {
        match self {
            ActiveBrowser::Cdp(b) => BrowserBackend::status(b).await,
            ActiveBrowser::Embedded(b) => BrowserBackend::status(b).await,
        }
    }

    pub async fn open(&self, url: &str) -> Result<String, String> {
        match self {
            ActiveBrowser::Cdp(b) => BrowserBackend::open(b, url).await,
            ActiveBrowser::Embedded(b) => BrowserBackend::open(b, url).await,
        }
    }

    pub async fn snapshot(&self, max_chars: usize) -> Result<String, String> {
        match self {
            ActiveBrowser::Cdp(b) => BrowserBackend::snapshot(b, max_chars).await,
            ActiveBrowser::Embedded(b) => BrowserBackend::snapshot(b, max_chars).await,
        }
    }

    pub async fn click(&self, ref_id: &str) -> Result<String, String> {
        match self {
            ActiveBrowser::Cdp(b) => BrowserBackend::click(b, ref_id).await,
            ActiveBrowser::Embedded(b) => BrowserBackend::click(b, ref_id).await,
        }
    }

    pub async fn type_text(&self, ref_id: &str, text: &str) -> Result<String, String> {
        match self {
            ActiveBrowser::Cdp(b) => BrowserBackend::type_text(b, ref_id, text).await,
            ActiveBrowser::Embedded(b) => BrowserBackend::type_text(b, ref_id, text).await,
        }
    }

    pub async fn press(&self, key: &str) -> Result<String, String> {
        match self {
            ActiveBrowser::Cdp(b) => BrowserBackend::press(b, key).await,
            ActiveBrowser::Embedded(b) => BrowserBackend::press(b, key).await,
        }
    }

    pub async fn wait_text(&self, needle: &str, timeout_ms: u64) -> Result<bool, String> {
        match self {
            ActiveBrowser::Cdp(b) => BrowserBackend::wait_text(b, needle, timeout_ms).await,
            ActiveBrowser::Embedded(b) => BrowserBackend::wait_text(b, needle, timeout_ms).await,
        }
    }

    pub async fn eval(&self, js: &str) -> Result<Value, String> {
        match self {
            ActiveBrowser::Cdp(b) => BrowserBackend::eval(b, js).await,
            ActiveBrowser::Embedded(b) => BrowserBackend::eval(b, js).await,
        }
    }

    pub async fn screenshot_png_b64(&self) -> Result<String, String> {
        match self {
            ActiveBrowser::Cdp(b) => BrowserBackend::screenshot_png_b64(b).await,
            ActiveBrowser::Embedded(b) => BrowserBackend::screenshot_png_b64(b).await,
        }
    }
}

impl BrowserBackend for ActiveBrowser {
    async fn status(&self) -> Result<Value, String> {
        match self {
            ActiveBrowser::Cdp(b) => BrowserBackend::status(b).await,
            ActiveBrowser::Embedded(b) => BrowserBackend::status(b).await,
        }
    }
    async fn open(&self, url: &str) -> Result<String, String> {
        match self {
            ActiveBrowser::Cdp(b) => BrowserBackend::open(b, url).await,
            ActiveBrowser::Embedded(b) => BrowserBackend::open(b, url).await,
        }
    }
    async fn snapshot(&self, max_chars: usize) -> Result<String, String> {
        match self {
            ActiveBrowser::Cdp(b) => BrowserBackend::snapshot(b, max_chars).await,
            ActiveBrowser::Embedded(b) => BrowserBackend::snapshot(b, max_chars).await,
        }
    }
    async fn click(&self, ref_id: &str) -> Result<String, String> {
        match self {
            ActiveBrowser::Cdp(b) => BrowserBackend::click(b, ref_id).await,
            ActiveBrowser::Embedded(b) => BrowserBackend::click(b, ref_id).await,
        }
    }
    async fn type_text(&self, ref_id: &str, text: &str) -> Result<String, String> {
        match self {
            ActiveBrowser::Cdp(b) => BrowserBackend::type_text(b, ref_id, text).await,
            ActiveBrowser::Embedded(b) => BrowserBackend::type_text(b, ref_id, text).await,
        }
    }
    async fn insert_text(&self, text: &str) -> Result<String, String> {
        match self {
            ActiveBrowser::Cdp(b) => BrowserBackend::insert_text(b, text).await,
            ActiveBrowser::Embedded(b) => BrowserBackend::insert_text(b, text).await,
        }
    }
    async fn press(&self, key: &str) -> Result<String, String> {
        match self {
            ActiveBrowser::Cdp(b) => BrowserBackend::press(b, key).await,
            ActiveBrowser::Embedded(b) => BrowserBackend::press(b, key).await,
        }
    }
    async fn wait_text(&self, needle: &str, timeout_ms: u64) -> Result<bool, String> {
        match self {
            ActiveBrowser::Cdp(b) => BrowserBackend::wait_text(b, needle, timeout_ms).await,
            ActiveBrowser::Embedded(b) => BrowserBackend::wait_text(b, needle, timeout_ms).await,
        }
    }
    async fn eval(&self, js: &str) -> Result<Value, String> {
        match self {
            ActiveBrowser::Cdp(b) => BrowserBackend::eval(b, js).await,
            ActiveBrowser::Embedded(b) => BrowserBackend::eval(b, js).await,
        }
    }
    async fn screenshot_png_b64(&self) -> Result<String, String> {
        match self {
            ActiveBrowser::Cdp(b) => BrowserBackend::screenshot_png_b64(b).await,
            ActiveBrowser::Embedded(b) => BrowserBackend::screenshot_png_b64(b).await,
        }
    }
}

pub struct BrowserHub {
    pub app: AppHandle,
    pub backend: Mutex<Option<ActiveBrowser>>,
    pub lock: Arc<Mutex<BrowserLock>>,
    pub(crate) pending: Mutex<HashMap<String, PendingApproval>>,
    pub profile_dir: std::path::PathBuf,
    pub active_kind: Mutex<Option<String>>,
    pub embedded_open: Mutex<bool>,
    pub embedded_bounds: Mutex<Option<BrowserBounds>>,
    pub embedded_visible: Mutex<bool>,
}

fn block_on<F: std::future::Future>(fut: F) -> F::Output {
    tauri::async_runtime::block_on(fut)
}

impl BrowserHub {
    pub fn new(app: AppHandle) -> Self {
        let profile_dir = pq_core::env::user_data_dir().join("browser-cdp-profile");
        Self {
            app,
            backend: Mutex::new(None),
            lock: Arc::new(Mutex::new(BrowserLock::new())),
            pending: Mutex::new(HashMap::new()),
            profile_dir,
            active_kind: Mutex::new(None),
            embedded_open: Mutex::new(false),
            embedded_bounds: Mutex::new(None),
            embedded_visible: Mutex::new(true),
        }
    }

    pub fn emit_changed(&self, extra: Value) {
        let mut payload = json!({
            "status": self.status_json(),
            "lock": self.lock.lock().map(|g| g.clone()).unwrap_or_default()
        });
        if let (Some(obj), Some(extra_obj)) = (payload.as_object_mut(), extra.as_object()) {
            for (k, v) in extra_obj {
                obj.insert(k.clone(), v.clone());
            }
        }
        let _ = self.app.emit("browser:changed", payload);
    }

    pub fn detect_external(&self) -> Vec<BrowserCandidate> {
        detect_external_browsers()
    }

    pub fn launch_external(&self, kind: &str, port: Option<u16>) -> Result<Value, String> {
        let k = kind.trim().to_ascii_lowercase();
        let candidates = detect_external_browsers();
        let found = candidates
            .iter()
            .find(|c| c.kind == k)
            .or_else(|| candidates.iter().find(|c| c.label.to_ascii_lowercase().contains(&k)))
            .ok_or_else(|| format!("nie znaleziono zewnętrznej przeglądarki: {kind}"))?;
        let p = port.filter(|p| *p > 0).unwrap_or(DEFAULT_CDP_PORT);
        let pid = launch_external_browser(&found.path, p, &self.profile_dir)?;
        *self.active_kind.lock().unwrap_or_else(|e| e.into_inner()) = Some(found.kind.clone());
        // wait briefly for the CDP endpoint instead of returning before Chrome listens
        let ready = block_on(crate::browser_cdp::wait_for_cdp(p, 8_000));
        let out = json!({
            "pid": pid,
            "port": p,
            "kind": found.kind,
            "path": found.path,
            "profileDir": self.profile_dir.to_string_lossy(),
            "ready": ready
        });
        self.emit_changed(json!({ "lastLaunch": out.clone() }));
        Ok(out)
    }

    pub fn set_backend(&self, backend: CdpBrowserBackend) -> Value {
        *self.backend.lock().unwrap_or_else(|e| e.into_inner()) = Some(ActiveBrowser::Cdp(backend));
        if crate::browser_webview::is_open(&self.app) {
            let _ = crate::browser_webview::set_visible(&self.app, false);
            *self.embedded_visible.lock().unwrap_or_else(|e| e.into_inner()) = false;
            crate::browser_webview::set_visible_state(false);
        }
        let out = self.status_json();
        self.emit_changed(json!({ "connected": true, "backend": "cdp" }));
        out
    }

    pub fn set_embedded_backend(&self, backend: WebView2Backend) -> Value {
        *self.backend.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(ActiveBrowser::Embedded(backend));
        *self.embedded_open.lock().unwrap_or_else(|e| e.into_inner()) = true;
        let out = self.status_json();
        self.emit_changed(json!({ "connected": true, "backend": "embedded" }));
        out
    }

    pub fn clear_embedded_backend(&self) -> Value {
        *self.embedded_open.lock().unwrap_or_else(|e| e.into_inner()) = false;
        {
            let mut g = self.backend.lock().unwrap_or_else(|e| e.into_inner());
            if g.as_ref().map(|b| b.is_embedded()).unwrap_or(false) {
                *g = None;
            }
        }
        let out = self.status_json();
        self.emit_changed(json!({ "connected": false, "backend": Value::Null, "closed": true }));
        out
    }

    pub fn remember_bounds(&self, b: BrowserBounds) {
        *self.embedded_bounds.lock().unwrap_or_else(|e| e.into_inner()) = Some(b.sanitized());
    }

    pub fn pending_bounds(&self) -> Option<BrowserBounds> {
        *self.embedded_bounds.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn remember_visible(&self, visible: bool) {
        *self.embedded_visible.lock().unwrap_or_else(|e| e.into_inner()) = visible;
        crate::browser_webview::set_visible_state(visible);
    }

    pub fn embedded_open(&self) -> bool {
        *self.embedded_open.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn connect_cdp(&self, port: u16) -> Result<Value, String> {
        let backend = block_on(CdpBrowserBackend::connect(port))?;
        Ok(self.set_backend(backend))
    }

    pub fn disconnect(&self) -> bool {
        let removed = self
            .backend
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(b) = removed {
            if let ActiveBrowser::Cdp(cdp) = b {
                cdp.disconnect();
            }
            self.emit_changed(json!({ "connected": false }));
            true
        } else {
            false
        }
    }

    pub(crate) fn backend(&self) -> Option<ActiveBrowser> {
        self.backend
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn status_json(&self) -> Value {
        let ext_kind = self
            .active_kind
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let lock = self
            .lock
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let embedded_open = self.embedded_open();
        let embedded_visible = *self
            .embedded_visible
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match self.backend() {
            Some(b) => json!({
                "connected": true,
                "backend": b.kind(),
                "port": b.port(),
                "kind": if b.is_embedded() { Some("webview2".to_string()) } else { ext_kind },
                "profileDir": b.profile_dir(),
                "embeddedOpen": embedded_open,
                "embeddedVisible": embedded_visible,
                "lock": lock
            }),
            None => json!({
                "connected": false,
                "backend": Value::Null,
                "port": Value::Null,
                "kind": ext_kind,
                "profileDir": self.profile_dir.to_string_lossy(),
                "embeddedOpen": embedded_open,
                "embeddedVisible": embedded_visible,
                "lock": lock
            }),
        }
    }

    pub async fn status_async(&self) -> Value {
        let mut v = self.status_json();
        let backend_kind = v
            .get("backend")
            .and_then(|x| x.as_str())
            .map(str::to_string);
        if let Some(b) = self.backend() {
            match b.status().await {
                Ok(remote) => {
                    if let (Some(obj), Some(rem)) = (v.as_object_mut(), remote.as_object()) {
                        for (k, val) in rem {
                            if k == "connected" || k == "port" || k == "profileDir" {
                                continue;
                            }
                            // keep `backend` enum ("embedded"/"cdp") separate from `kind`
                            if k == "kind" && backend_kind.as_deref() == Some("embedded") {
                                continue;
                            }
                            obj.insert(k.clone(), val.clone());
                        }
                        obj.insert("backend".into(), json!(backend_kind));
                        obj.insert("connected".into(), json!(true));
                    }
                }
                Err(e) => {
                    if let Some(obj) = v.as_object_mut() {
                        obj.insert("error".into(), json!(e));
                    }
                }
            }
        }
        v
    }

    fn need_backend(&self) -> Result<ActiveBrowser, String> {
        self.backend().ok_or_else(|| {
            "przeglądarka nie jest podłączona (najpierw otwórz wbudowaną albo podłącz CDP)"
                .to_string()
        })
    }

    pub fn open(&self, url: &str) -> Result<Value, String> {
        let b = self.need_backend()?;
        let nav = block_on(b.open(url))?;
        Ok(json!({ "opened": nav }))
    }

    /// True when the active backend is external CDP (not built-in WebView2).
    pub fn is_cdp(&self) -> bool {
        self.backend()
            .map(|b| !b.is_embedded())
            .unwrap_or(false)
    }

    pub fn snapshot(&self, max_chars: usize) -> Result<Value, String> {
        let b = self.need_backend()?;
        let text = block_on(b.snapshot(max_chars))?;
        Ok(json!({ "snapshot": text }))
    }

    pub fn click(&self, ref_id: &str) -> Result<Value, String> {
        let b = self.need_backend()?;
        let r = block_on(b.click(ref_id))?;
        Ok(json!({ "result": r }))
    }

    pub fn type_text(&self, ref_id: &str, text: &str) -> Result<Value, String> {
        let b = self.need_backend()?;
        let r = block_on(b.type_text(ref_id, text))?;
        Ok(json!({ "result": r }))
    }

    pub fn press(&self, key: &str) -> Result<Value, String> {
        let b = self.need_backend()?;
        let r = block_on(b.press(key))?;
        Ok(json!({ "result": r }))
    }

    pub fn wait_text(&self, needle: &str, timeout_ms: u64) -> Result<Value, String> {
        let b = self.need_backend()?;
        let found = block_on(b.wait_text(needle, timeout_ms))?;
        Ok(json!({ "found": found }))
    }

    pub fn eval(&self, js: &str) -> Result<Value, String> {
        let b = self.need_backend()?;
        let v = block_on(b.eval(js))?;
        Ok(json!({ "value": v }))
    }

    pub fn screenshot(&self) -> Result<Value, String> {
        let b = self.need_backend()?;
        let b64 = block_on(b.screenshot_png_b64())?;
        Ok(json!({ "pngBase64": b64 }))
    }

    /// Ask the user (event `browser:approval`) and block up to 60 s.
    pub fn request_approval(&self, pane_id: &str, action: &str, args: &Value) -> bool {
        let id = uuid::Uuid::new_v4().to_string();
        let decision = Arc::new((Mutex::new(None::<bool>), Condvar::new()));
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.clone(), PendingApproval { decision: decision.clone() });
        let _ = self.app.emit(
            "browser:approval",
            json!({
                "id": id,
                "paneId": pane_id,
                "action": action,
                "args": args,
                "timeoutMs": APPROVAL_TIMEOUT_MS
            }),
        );
        let (lock, cv) = &*decision;
        let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let (guard, _) = cv
            .wait_timeout_while(guard, Duration::from_millis(APPROVAL_TIMEOUT_MS), |d| d.is_none())
            .unwrap_or_else(|e| e.into_inner());
        let allowed = guard.unwrap_or(false);
        drop(guard);
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id);
        allowed
    }

    pub fn resolve_approval(&self, id: &str, allow: bool) -> Result<bool, String> {
        let resolved = {
            let map = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            let Some(p) = map.get(id) else {
                return Ok(false);
            };
            let (lock, cv) = &*p.decision;
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            *guard = Some(allow);
            cv.notify_all();
            true
        };
        if resolved {
            self.emit_changed(json!({ "approvalResolved": id, "allow": allow }));
        }
        Ok(resolved)
    }

    pub fn emergency_stop(&self, stopped: bool) {
        let mut lock = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        if stopped {
            lock.stop_all();
        } else {
            lock.resume();
        }
        drop(lock);
        self.emit_changed(json!({ "emergencyStop": stopped }));
    }

    pub fn unlock(&self) -> bool {
        let changed = {
            let mut lock = self.lock.lock().unwrap_or_else(|e| e.into_inner());
            let had = lock.holder.is_some();
            lock.force_unlock();
            had
        };
        self.emit_changed(json!({ "unlocked": true }));
        changed
    }
}
