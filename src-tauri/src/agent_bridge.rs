//! Unified loopback HTTP bridge: per-pane token (`token -> pane_id` server-side),
//! mode/browser gates, memory/brief/panes/browser endpoints and `/tools`.
//! Runs on `127.0.0.1:0` with a tiny std TCP HTTP/1.1 server (no extra crates).

use crate::cmd::Pq;
use pq_core::brain::{check_brain_action, PQ_ORCHESTRATOR_ENV};
use pq_core::browser::{
    check_browser_action, is_allowed_browser_url, pq_hint_for_pane_ext, AccessDecision,
    BrowserAction, BrowserLock, AX_SNAPSHOT_MAX,
};
use pq_core::modes::{allow_mode_change, effective_browser_access};
use pq_core::store::{AgentMode, BrowserAccess};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{Emitter, Manager};

pub const MAX_BODY_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub struct WindowPolicy {
    pub pane_id: String,
    pub workspace_id: String,
    pub slot: u32,
    pub mode: AgentMode,
    pub browser: BrowserAccess,
    pub orchestrator: bool,
    pub orchestrator_max_rounds: u32,
}

#[derive(Debug, Clone)]
pub struct HttpReply {
    pub status: u16,
    pub body: Value,
}

impl HttpReply {
    pub fn ok(body: Value) -> Self {
        Self { status: 200, body }
    }
    pub fn err(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            body: json!({ "error": message.into() }),
        }
    }
}

fn mode_str(m: AgentMode) -> &'static str {
    match m {
        AgentMode::Plan => "plan",
        AgentMode::Build => "build",
    }
}

fn parse_mode(s: &str) -> Option<AgentMode> {
    match s.trim().to_ascii_lowercase().as_str() {
        "plan" => Some(AgentMode::Plan),
        "build" => Some(AgentMode::Build),
        _ => None,
    }
}

pub fn token_hash(token: &str) -> [u8; 32] {
    let digest = Sha256::digest(token.as_bytes());
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Constant-time SHA-256 token lookup in the server-side map (`token -> pane_id`).
pub fn authorize_token(tokens: &HashMap<String, String>, presented: &str) -> Option<String> {
    if presented.trim().is_empty() {
        return None;
    }
    let ph = token_hash(presented.trim());
    let mut matched: Option<String> = None;
    for (tok, pane) in tokens {
        let th = token_hash(tok);
        let mut diff = 0u8;
        for i in 0..32 {
            diff |= th[i] ^ ph[i];
        }
        if diff == 0 {
            matched = Some(pane.clone());
        }
    }
    matched
}

const BASE_READ_TOOLS: [&str; 6] = [
    "memory_search",
    "memory_window",
    "brief_get",
    "mode_get",
    "panes_list",
    "panes_read",
];
const BASE_BUILD_TOOLS: [&str; 11] = [
    "memory_search",
    "memory_window",
    "brief_get",
    "brief_update",
    "mode_get",
    "mode_set",
    "panes_list",
    "panes_read",
    "panes_spawn",
    "panes_send",
    "panes_handoff",
];
const BROWSER_TOOL_ACTIONS: [(&str, BrowserAction); 10] = [
    ("browser_status", BrowserAction::Status),
    ("browser_snapshot", BrowserAction::Snapshot),
    ("browser_wait_text", BrowserAction::WaitText),
    ("browser_screenshot", BrowserAction::Screenshot),
    ("browser_open", BrowserAction::Open),
    ("browser_click", BrowserAction::Click),
    ("browser_type", BrowserAction::Type),
    ("browser_press", BrowserAction::Press),
    ("browser_eval", BrowserAction::Eval),
    ("browser_unlock", BrowserAction::Unlock),
];

/// Exact tool list allowed for this pane's mode and browser access.
pub fn allowed_tool_names(policy: &WindowPolicy) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = match policy.mode {
        AgentMode::Plan => BASE_READ_TOOLS.to_vec(),
        AgentMode::Build => BASE_BUILD_TOOLS.to_vec(),
    };
    for (name, action) in BROWSER_TOOL_ACTIONS {
        match check_browser_action(policy.mode, policy.browser, action) {
            AccessDecision::Allow | AccessDecision::AskUser => out.push(name),
            AccessDecision::Deny(_) => {}
        }
    }
    if matches!(
        check_brain_action(policy.orchestrator, policy.browser),
        AccessDecision::Allow | AccessDecision::AskUser
    ) {
        out.push("brain_ask");
        out.push("brain_report");
    }
    out
}

fn base_tool_spec(name: &str) -> Option<Value> {
    let obj = match name {
        "memory_search" => json!({
            "name": "memory_search",
            "description": "Search session memory (FTS) for the current pane's thread.",
            "inputSchema": {"type":"object","properties":{"query":{"type":"string"},"limit":{"type":"integer"}},"required":["query"]}
        }),
        "memory_window" => json!({
            "name": "memory_window",
            "description": "Read a window of session events around an event id.",
            "inputSchema": {"type":"object","properties":{"event_id":{"type":"integer"},"radius":{"type":"integer"}},"required":["event_id"]}
        }),
        "brief_get" => json!({
            "name": "brief_get",
            "description": "Read the session brief for the current pane's thread.",
            "inputSchema": {"type":"object","properties":{}}
        }),
        "brief_update" => json!({
            "name": "brief_update",
            "description": "Update the session brief (goal, decisions, todos, failed_attempts, changed_files, plan_path).",
            "inputSchema": {"type":"object","properties":{"goal":{"type":"string"},"decisions":{"type":"string"},"todos":{"type":"string"},"failed_attempts":{"type":"string"},"changed_files":{"type":"string"},"plan_path":{"type":"string"}}}
        }),
        "mode_get" => json!({
            "name": "mode_get",
            "description": "Read this pane's agent mode (plan/build).",
            "inputSchema": {"type":"object","properties":{}}
        }),
        "mode_set" => json!({
            "name": "mode_set",
            "description": "Set this pane's agent mode. Plan -> Build is blocked for agents.",
            "inputSchema": {"type":"object","properties":{"mode":{"type":"string","enum":["plan","build"]}},"required":["mode"]}
        }),
        "panes_list" => json!({
            "name": "panes_list",
            "description": "List panes in the current workspace with slot numbers.",
            "inputSchema": {"type":"object","properties":{}}
        }),
        "panes_read" => json!({
            "name": "panes_read",
            "description": "Read the tail of another pane's terminal output.",
            "inputSchema": {"type":"object","properties":{"slot":{"type":"integer"},"max_chars":{"type":"integer"}},"required":["slot"]}
        }),
        "panes_spawn" => json!({
            "name": "panes_spawn",
            "description": "Spawn an engine in an idle pane slot.",
            "inputSchema": {"type":"object","properties":{"slot":{"type":"integer"},"engine":{"type":"string"}},"required":["slot","engine"]}
        }),
        "panes_send" => json!({
            "name": "panes_send",
            "description": "Send text (bracketed paste + Enter) to a pane slot.",
            "inputSchema": {"type":"object","properties":{"slot":{"type":"integer"},"text":{"type":"string"}},"required":["slot","text"]}
        }),
        "panes_handoff" => json!({
            "name": "panes_handoff",
            "description": "Handoff a pane slot to another engine with context (or without).",
            "inputSchema": {"type":"object","properties":{"slot":{"type":"integer"},"engine":{"type":"string"},"with_context":{"type":"boolean"}},"required":["slot","engine"]}
        }),
        "browser_status" => json!({
            "name": "browser_status",
            "description": "Browser connection and lock status.",
            "inputSchema": {"type":"object","properties":{}}
        }),
        "browser_snapshot" => json!({
            "name": "browser_snapshot",
            "description": "Compact accessibility snapshot with stable @eN refs.",
            "inputSchema": {"type":"object","properties":{"max_chars":{"type":"integer"}}}
        }),
        "browser_wait_text" => json!({
            "name": "browser_wait_text",
            "description": "Wait until text appears on the page.",
            "inputSchema": {"type":"object","properties":{"text":{"type":"string"},"timeout_ms":{"type":"integer"}},"required":["text"]}
        }),
        "browser_screenshot" => json!({
            "name": "browser_screenshot",
            "description": "PNG screenshot as base64.",
            "inputSchema": {"type":"object","properties":{}}
        }),
        "browser_open" => json!({
            "name": "browser_open",
            "description": "Navigate to an http(s) URL or about:blank.",
            "inputSchema": {"type":"object","properties":{"url":{"type":"string"}},"required":["url"]}
        }),
        "browser_click" => json!({
            "name": "browser_click",
            "description": "Click an element by @eN ref.",
            "inputSchema": {"type":"object","properties":{"ref":{"type":"string"}},"required":["ref"]}
        }),
        "browser_type" => json!({
            "name": "browser_type",
            "description": "Type text into an element by @eN ref (Input.insertText).",
            "inputSchema": {"type":"object","properties":{"ref":{"type":"string"},"text":{"type":"string"}},"required":["ref","text"]}
        }),
        "browser_press" => json!({
            "name": "browser_press",
            "description": "Press a key or chord (Enter, Escape, Tab, Ctrl+Enter, Shift+Enter, Ctrl+A, ...).",
            "inputSchema": {"type":"object","properties":{"key":{"type":"string"}},"required":["key"]}
        }),
        "browser_eval" => json!({
            "name": "browser_eval",
            "description": "Evaluate JS in the page (returnByValue).",
            "inputSchema": {"type":"object","properties":{"js":{"type":"string"}},"required":["js"]}
        }),
        "browser_unlock" => json!({
            "name": "browser_unlock",
            "description": "Release the browser tab lock.",
            "inputSchema": {"type":"object","properties":{}}
        }),
        "brain_ask" => json!({
            "name": "brain_ask",
            "description": "Send a question to the WebOrchestrator Brain in the browser and wait for the stable reply.",
            "inputSchema": {"type":"object","properties":{"text":{"type":"string"},"timeoutMs":{"type":"integer"}},"required":["text"]}
        }),
        "brain_report" => json!({
            "name": "brain_report",
            "description": "Send a compact report to the WebOrchestrator Brain and wait for the next directive.",
            "inputSchema": {"type":"object","properties":{"text":{"type":"string"},"errorSig":{"type":"string"},"timeoutMs":{"type":"integer"}},"required":["text"]}
        }),
        _ => return None,
    };
    Some(obj)
}

pub fn tools_json(policy: &WindowPolicy) -> Value {
    let list: Vec<Value> = allowed_tool_names(policy)
        .into_iter()
        .filter_map(base_tool_spec)
        .collect();
    Value::Array(list)
}

/// Host operations needed by the HTTP handler. All methods are sync; the real
/// Pq host bridges async CDP calls through Tauri's runtime.
pub trait BridgeHost: Send + Sync {
    fn policy(&self, pane_id: &str) -> Option<WindowPolicy>;
    fn browser_guard(&self) -> Arc<Mutex<BrowserLock>>;
    fn set_mode(&self, _pane_id: &str, _mode: AgentMode) -> Result<Value, String> {
        Err("not implemented".into())
    }
    fn memory_search(&self, _pane_id: &str, _query: &str, _limit: usize) -> Result<Value, String> {
        Err("not implemented".into())
    }
    fn memory_window(
        &self,
        _pane_id: &str,
        _event_id: i64,
        _radius: usize,
    ) -> Result<Value, String> {
        Err("not implemented".into())
    }
    fn brief_get(&self, _pane_id: &str) -> Result<Value, String> {
        Err("not implemented".into())
    }
    fn brief_update(&self, _pane_id: &str, _patch: &Value) -> Result<Value, String> {
        Err("not implemented".into())
    }
    fn panes_list(&self, _pane_id: &str) -> Result<Value, String> {
        Err("not implemented".into())
    }
    fn panes_read(&self, _pane_id: &str, _slot: u32, _max_chars: usize) -> Result<Value, String> {
        Err("not implemented".into())
    }
    fn panes_spawn(&self, _pane_id: &str, _slot: u32, _engine: &str) -> Result<Value, String> {
        Err("not implemented".into())
    }
    fn panes_send(&self, _pane_id: &str, _slot: u32, _text: &str) -> Result<Value, String> {
        Err("not implemented".into())
    }
    fn panes_handoff(
        &self,
        _pane_id: &str,
        _slot: u32,
        _engine: &str,
        _with_context: bool,
    ) -> Result<Value, String> {
        Err("not implemented".into())
    }
    fn request_browser_approval(&self, _pane_id: &str, _action: &str, _args: &Value) -> bool {
        false
    }
    fn browser_status(&self, _pane_id: &str) -> Result<Value, String> {
        Err("not implemented".into())
    }
    fn browser_open(&self, _pane_id: &str, _url: &str) -> Result<Value, String> {
        Err("not implemented".into())
    }
    fn browser_snapshot(&self, _pane_id: &str, _max_chars: usize) -> Result<Value, String> {
        Err("not implemented".into())
    }
    fn browser_click(&self, _pane_id: &str, _ref_id: &str) -> Result<Value, String> {
        Err("not implemented".into())
    }
    fn browser_type(&self, _pane_id: &str, _ref_id: &str, _text: &str) -> Result<Value, String> {
        Err("not implemented".into())
    }
    fn browser_press(&self, _pane_id: &str, _key: &str) -> Result<Value, String> {
        Err("not implemented".into())
    }
    fn browser_wait_text(
        &self,
        _pane_id: &str,
        _needle: &str,
        _timeout_ms: u64,
    ) -> Result<Value, String> {
        Err("not implemented".into())
    }
    fn browser_eval(&self, _pane_id: &str, _js: &str) -> Result<Value, String> {
        Err("not implemented".into())
    }
    fn browser_screenshot(&self, _pane_id: &str) -> Result<Value, String> {
        Err("not implemented".into())
    }
    fn notify_browser_unlocked(&self, _pane_id: &str) {}
    fn brain_state(&self, _pane_id: &str) -> Result<Value, (u16, String)> {
        Err((501, "not implemented".into()))
    }
    fn brain_ask(
        &self,
        _pane_id: &str,
        _text: &str,
        _error_sig: Option<&str>,
        _timeout_ms: u64,
    ) -> Result<Value, (u16, String)> {
        Err((501, "not implemented".into()))
    }
    fn brain_stop(&self, _pane_id: &str) -> Result<Value, (u16, String)> {
        Err((501, "not implemented".into()))
    }
}

fn parse_body(body: &[u8]) -> Result<Value, HttpReply> {
    if body.is_empty() || body.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(json!({}));
    }
    if body.len() > MAX_BODY_BYTES {
        return Err(HttpReply::err(413, "body przekracza limit 64 KB"));
    }
    let text = std::str::from_utf8(body).map_err(|_| HttpReply::err(400, "body nie jest UTF-8"))?;
    serde_json::from_str::<Value>(text).map_err(|_| HttpReply::err(400, "nieprawidłowy JSON"))
}

fn as_str_field<'a>(v: &'a Value, names: &[&str]) -> Option<&'a str> {
    for n in names {
        if let Some(s) = v.get(*n).and_then(|x| x.as_str()) {
            return Some(s);
        }
    }
    None
}

fn as_u32_field(v: &Value, name: &str) -> Option<u32> {
    v.get(name)
        .and_then(|x| x.as_u64())
        .and_then(|n| u32::try_from(n).ok())
}

fn parse_browser_action(name: &str) -> Option<BrowserAction> {
    match name {
        "status" => Some(BrowserAction::Status),
        "snapshot" => Some(BrowserAction::Snapshot),
        "wait_text" | "wait-text" => Some(BrowserAction::WaitText),
        "screenshot" => Some(BrowserAction::Screenshot),
        "open" => Some(BrowserAction::Open),
        "click" => Some(BrowserAction::Click),
        "type" => Some(BrowserAction::Type),
        "press" => Some(BrowserAction::Press),
        "eval" => Some(BrowserAction::Eval),
        "unlock" => Some(BrowserAction::Unlock),
        _ => None,
    }
}

fn brain_gate<H: BridgeHost>(
    host: &H,
    policy: &WindowPolicy,
    pane_id: &str,
    action: &str,
    args: &Value,
) -> Result<(), HttpReply> {
    match check_brain_action(policy.orchestrator, policy.browser) {
        AccessDecision::Allow => Ok(()),
        AccessDecision::AskUser => {
            if host.request_browser_approval(pane_id, action, args) {
                Ok(())
            } else {
                Err(HttpReply::err(
                    403,
                    "brak zgody użytkownika na akcję WebOrchestratora",
                ))
            }
        }
        AccessDecision::Deny(reason) => Err(HttpReply::err(403, reason)),
    }
}

/// Pure request dispatcher (testable without Tauri). `token` is resolved to a
/// pane on the server; `pane_id` from the body is never trusted.
pub fn handle_request<H: BridgeHost>(
    host: &H,
    tokens: &HashMap<String, String>,
    method: &str,
    target: &str,
    bearer: Option<&str>,
    body: &[u8],
) -> HttpReply {
    let (raw_path, _query) = target.split_once('?').unwrap_or((target, ""));
    let path = raw_path.trim_end_matches('/');
    if method.eq_ignore_ascii_case("GET") && path == "/health" {
        return HttpReply::ok(json!({"ok": true}));
    }
    let Some(token) = bearer.map(str::trim).filter(|t| !t.is_empty()) else {
        return HttpReply::err(401, "brak tokenu");
    };
    let Some(pane_id) = authorize_token(tokens, token) else {
        return HttpReply::err(401, "nieprawidłowy token");
    };
    let Some(policy) = host.policy(&pane_id) else {
        return HttpReply::err(401, "token nie odpowiada aktywnemu oknu");
    };
    let m = method.to_ascii_uppercase();

    match (m.as_str(), path) {
        ("GET", "/tools") => HttpReply::ok(json!({
            "tools": tools_json(&policy),
            "hint": pq_hint_for_pane_ext(policy.mode, policy.browser, policy.orchestrator),
            "mode": mode_str(policy.mode),
            "orchestrator": policy.orchestrator,
            "effectiveBrowser": effective_browser_access(policy.mode, policy.browser)
        })),
        ("GET", "/mode") => HttpReply::ok(json!({
            "mode": mode_str(policy.mode),
            "effectiveBrowser": effective_browser_access(policy.mode, policy.browser)
        })),
        ("POST", "/mode") => {
            let b = match parse_body(body) {
                Ok(v) => v,
                Err(e) => return e,
            };
            let Some(target_mode) = as_str_field(&b, &["mode"]).and_then(parse_mode) else {
                return HttpReply::err(400, "mode musi być plan lub build");
            };
            if let Err(reason) = allow_mode_change(false, policy.mode, target_mode) {
                return HttpReply::err(403, reason);
            }
            match host.set_mode(&pane_id, target_mode) {
                Ok(mut v) => {
                    if let Some(obj) = v.as_object_mut() {
                        obj.insert("mode".into(), json!(mode_str(target_mode)));
                    }
                    HttpReply::ok(v)
                }
                Err(e) => HttpReply::err(400, e),
            }
        }
        ("POST", "/memory/search") => {
            let b = match parse_body(body) {
                Ok(v) => v,
                Err(e) => return e,
            };
            let Some(query) = as_str_field(&b, &["query"]) else {
                return HttpReply::err(400, "brak query");
            };
            let limit = as_u32_field(&b, "limit").unwrap_or(20).clamp(1, 200) as usize;
            match host.memory_search(&pane_id, query, limit) {
                Ok(v) => HttpReply::ok(v),
                Err(e) => HttpReply::err(400, e),
            }
        }
        ("POST", "/memory/window") => {
            let b = match parse_body(body) {
                Ok(v) => v,
                Err(e) => return e,
            };
            let Some(event_id) = b.get("event_id").and_then(|x| x.as_i64()) else {
                return HttpReply::err(400, "brak event_id");
            };
            let radius = as_u32_field(&b, "radius").unwrap_or(5).clamp(0, 50) as usize;
            match host.memory_window(&pane_id, event_id, radius) {
                Ok(v) => HttpReply::ok(v),
                Err(e) => HttpReply::err(400, e),
            }
        }
        ("GET", "/brief") => match host.brief_get(&pane_id) {
            Ok(v) => HttpReply::ok(v),
            Err(e) => HttpReply::err(400, e),
        },
        ("POST", "/brief") => {
            if policy.mode == AgentMode::Plan {
                return HttpReply::err(403, "tryb Plan: brief update zablokowany");
            }
            let b = match parse_body(body) {
                Ok(v) => v,
                Err(e) => return e,
            };
            match host.brief_update(&pane_id, &b) {
                Ok(v) => HttpReply::ok(v),
                Err(e) => HttpReply::err(400, e),
            }
        }
        ("GET", "/panes") => match host.panes_list(&pane_id) {
            Ok(v) => HttpReply::ok(v),
            Err(e) => HttpReply::err(400, e),
        },
        ("POST", "/panes/read_tail") => {
            let b = match parse_body(body) {
                Ok(v) => v,
                Err(e) => return e,
            };
            let Some(slot) = as_u32_field(&b, "slot") else {
                return HttpReply::err(400, "brak slot");
            };
            let max_chars = as_u32_field(&b, "max_chars")
                .unwrap_or(4000)
                .clamp(1, 16_000) as usize;
            match host.panes_read(&pane_id, slot, max_chars) {
                Ok(v) => HttpReply::ok(v),
                Err(e) => HttpReply::err(400, e),
            }
        }
        ("POST", "/panes/spawn") => {
            if policy.mode == AgentMode::Plan {
                return HttpReply::err(403, "tryb Plan: spawn zablokowany");
            }
            let b = match parse_body(body) {
                Ok(v) => v,
                Err(e) => return e,
            };
            let Some(slot) = as_u32_field(&b, "slot") else {
                return HttpReply::err(400, "brak slot");
            };
            let Some(engine) = as_str_field(&b, &["engine"]) else {
                return HttpReply::err(400, "brak engine");
            };
            match host.panes_spawn(&pane_id, slot, engine) {
                Ok(v) => HttpReply::ok(v),
                Err(e) => HttpReply::err(400, e),
            }
        }
        ("POST", "/panes/send") => {
            if policy.mode == AgentMode::Plan {
                return HttpReply::err(403, "tryb Plan: send zablokowany");
            }
            let b = match parse_body(body) {
                Ok(v) => v,
                Err(e) => return e,
            };
            let Some(slot) = as_u32_field(&b, "slot") else {
                return HttpReply::err(400, "brak slot");
            };
            let Some(text) = as_str_field(&b, &["text"]) else {
                return HttpReply::err(400, "brak text");
            };
            match host.panes_send(&pane_id, slot, text) {
                Ok(v) => HttpReply::ok(v),
                Err(e) => HttpReply::err(400, e),
            }
        }
        ("POST", "/panes/handoff") => {
            if policy.mode == AgentMode::Plan {
                return HttpReply::err(403, "tryb Plan: handoff zablokowany");
            }
            let b = match parse_body(body) {
                Ok(v) => v,
                Err(e) => return e,
            };
            let Some(slot) = as_u32_field(&b, "slot") else {
                return HttpReply::err(400, "brak slot");
            };
            let Some(engine) = as_str_field(&b, &["engine"]) else {
                return HttpReply::err(400, "brak engine");
            };
            let with_context = b
                .get("with_context")
                .and_then(|x| x.as_bool())
                .unwrap_or(true);
            match host.panes_handoff(&pane_id, slot, engine, with_context) {
                Ok(v) => HttpReply::ok(v),
                Err(e) => HttpReply::err(400, e),
            }
        }
        ("GET", "/brain/state") => {
            if let Err(r) = brain_gate(host, &policy, &pane_id, "brain_state", &json!({})) {
                return r;
            }
            match host.brain_state(&pane_id) {
                Ok(v) => HttpReply::ok(v),
                Err((s, m)) => HttpReply::err(s, m),
            }
        }
        ("POST", "/brain/ask") | ("POST", "/brain/report") => {
            let action = if path == "/brain/ask" {
                "brain_ask"
            } else {
                "brain_report"
            };
            let b = match parse_body(body) {
                Ok(v) => v,
                Err(e) => return e,
            };
            let Some(text) = as_str_field(&b, &["text"]) else {
                return HttpReply::err(400, "brak text");
            };
            if let Err(r) = brain_gate(host, &policy, &pane_id, action, &b) {
                return r;
            }
            let error_sig = if action == "brain_report" {
                as_str_field(&b, &["errorSig", "error_sig"])
            } else {
                None
            };
            let timeout_ms = b
                .get("timeoutMs")
                .or_else(|| b.get("timeout_ms"))
                .and_then(|x| x.as_u64())
                .unwrap_or(crate::brain_hub::BRAIN_DEFAULT_TIMEOUT_MS);
            match host.brain_ask(&pane_id, text, error_sig, timeout_ms) {
                Ok(v) => HttpReply::ok(v),
                Err((s, m)) => HttpReply::err(s, m),
            }
        }
        ("POST", "/brain/stop") => match host.brain_stop(&pane_id) {
            Ok(v) => HttpReply::ok(v),
            Err((s, m)) => HttpReply::err(s, m),
        },
        ("POST", "/brain/reset") | ("GET", "/brain/reset") => {
            HttpReply::err(403, "reset licznika rund tylko z UI")
        }
        ("POST", p) if p.starts_with("/browser/") => {
            let action_name = &p["/browser/".len()..];
            let Some(action) = parse_browser_action(action_name) else {
                return HttpReply::err(404, "nieznana akcja przeglądarki");
            };
            let b = match parse_body(body) {
                Ok(v) => v,
                Err(e) => return e,
            };
            match check_browser_action(policy.mode, policy.browser, action) {
                AccessDecision::Allow => {}
                AccessDecision::AskUser => {
                    if !host.request_browser_approval(&pane_id, action.as_str(), &b) {
                        return HttpReply::err(403, "brak zgody użytkownika na akcję przeglądarki");
                    }
                }
                AccessDecision::Deny(reason) => return HttpReply::err(403, reason),
            }
            if action == BrowserAction::Unlock {
                let guard = host.browser_guard();
                let mut lock = guard.lock().unwrap_or_else(|e| e.into_inner());
                if lock.emergency_stop {
                    return HttpReply::err(423, "Emergency Stop: przeglądarka zatrzymana");
                }
                lock.force_unlock();
                drop(lock);
                host.notify_browser_unlocked(&pane_id);
                return HttpReply::ok(json!({"unlocked": true}));
            }
            {
                let guard = host.browser_guard();
                let mut lock = guard.lock().unwrap_or_else(|e| e.into_inner());
                if lock.emergency_stop {
                    return HttpReply::err(423, "Emergency Stop: przeglądarka zatrzymana");
                }
                if let Err(e) = lock.try_acquire(&pane_id) {
                    return HttpReply::err(423, e);
                }
            }
            let res = match action {
                BrowserAction::Status => host.browser_status(&pane_id),
                BrowserAction::Snapshot => {
                    let max_chars = as_u32_field(&b, "max_chars")
                        .map(|n| n as usize)
                        .unwrap_or(AX_SNAPSHOT_MAX);
                    host.browser_snapshot(&pane_id, max_chars)
                }
                BrowserAction::WaitText => {
                    let Some(text) = as_str_field(&b, &["text", "needle"]) else {
                        return HttpReply::err(400, "brak text");
                    };
                    let timeout_ms = b
                        .get("timeout_ms")
                        .and_then(|x| x.as_u64())
                        .unwrap_or(5000)
                        .min(120_000);
                    host.browser_wait_text(&pane_id, text, timeout_ms)
                }
                BrowserAction::Screenshot => host.browser_screenshot(&pane_id),
                BrowserAction::Open => {
                    let Some(url) = as_str_field(&b, &["url"]) else {
                        return HttpReply::err(400, "brak url");
                    };
                    if !is_allowed_browser_url(url) {
                        return HttpReply::err(403, "niedozwolony URL (dozwolone http/https/about:blank)");
                    }
                    host.browser_open(&pane_id, url.trim())
                }
                BrowserAction::Click => {
                    let Some(r) = as_str_field(&b, &["ref", "ref_id"]) else {
                        return HttpReply::err(400, "brak ref");
                    };
                    host.browser_click(&pane_id, r)
                }
                BrowserAction::Type => {
                    let Some(r) = as_str_field(&b, &["ref", "ref_id"]) else {
                        return HttpReply::err(400, "brak ref");
                    };
                    let Some(text) = as_str_field(&b, &["text"]) else {
                        return HttpReply::err(400, "brak text");
                    };
                    host.browser_type(&pane_id, r, text)
                }
                BrowserAction::Press => {
                    let Some(key) = as_str_field(&b, &["key"]) else {
                        return HttpReply::err(400, "brak key");
                    };
                    host.browser_press(&pane_id, key)
                }
                BrowserAction::Eval => {
                    let Some(js) = as_str_field(&b, &["js", "expression"]) else {
                        return HttpReply::err(400, "brak js");
                    };
                    host.browser_eval(&pane_id, js)
                }
                BrowserAction::Unlock => unreachable!(),
            };
            match res {
                Ok(v) => HttpReply::ok(v),
                Err(e) => HttpReply::err(400, e),
            }
        }
        _ => HttpReply::err(404, "nie znaleziono endpointu"),
    }
}

// ---------------------------------------------------------------- Pq host

pub struct PqHost {
    pub app: tauri::AppHandle,
}

impl PqHost {
    fn pq(&self) -> Result<tauri::State<'_, Pq>, String> {
        self.app
            .try_state::<Pq>()
            .ok_or_else(|| "pq state unavailable".to_string())
    }

    fn scope(&self, pane_id: &str) -> Result<(crate::hub::PaneContext, String), String> {
        let pq = self.pq()?;
        let ctx = crate::hub::pane_context(&pq, pane_id)
            .ok_or_else(|| "nie ma takiego okna".to_string())?;
        let tid = crate::hub::ensure_pane_thread(&pq, &ctx)?;
        if ctx.session_id.as_deref() != Some(tid.as_str()) {
            crate::hub::set_pane_session_id(&pq, pane_id, &tid);
        }
        Ok((ctx, tid))
    }

    fn target_pane(&self, workspace_id: &str, slot: u32) -> Result<String, String> {
        if slot == 0 {
            return Err("slot zaczyna się od 1".into());
        }
        let pq = self.pq()?;
        let g = pq.state.lock().unwrap_or_else(|e| e.into_inner());
        let ws = g
            .workspaces
            .iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| "brak workspace".to_string())?;
        ws.panes
            .get((slot - 1) as usize)
            .map(|p| p.id.clone())
            .ok_or_else(|| format!("brak okna o slocie {slot}"))
    }
}

fn apply_brief_patch(mut brief: pq_core::sessions::Brief, patch: &Value) -> pq_core::sessions::Brief {
    if let Some(v) = as_str_field(patch, &["goal"]) {
        brief.goal = v.to_string();
    }
    if let Some(v) = as_str_field(patch, &["decisions"]) {
        brief.decisions = v.to_string();
    }
    if let Some(v) = as_str_field(patch, &["todos"]) {
        brief.todos = v.to_string();
    }
    if let Some(v) = as_str_field(patch, &["failed_attempts", "failedAttempts"]) {
        brief.failed_attempts = v.to_string();
    }
    if let Some(v) = as_str_field(patch, &["changed_files", "changedFiles"]) {
        brief.changed_files = v.to_string();
    }
    if let Some(v) = as_str_field(patch, &["plan_path", "planPath"]) {
        brief.plan_path = if v.trim().is_empty() {
            None
        } else {
            Some(v.to_string())
        };
    }
    brief
}

fn block_on<F: std::future::Future>(fut: F) -> F::Output {
    tauri::async_runtime::block_on(fut)
}

impl BridgeHost for PqHost {
    fn policy(&self, pane_id: &str) -> Option<WindowPolicy> {
        let pq = self.app.try_state::<Pq>()?;
        let g = pq.state.lock().unwrap_or_else(|e| e.into_inner());
        for ws in &g.workspaces {
            if let Some((idx, p)) = ws
                .panes
                .iter()
                .enumerate()
                .find(|(_, p)| p.id == pane_id)
            {
                return Some(WindowPolicy {
                    pane_id: pane_id.to_string(),
                    workspace_id: ws.id.clone(),
                    slot: (idx + 1) as u32,
                    mode: p.mode,
                    browser: p.browser_access,
                    orchestrator: p.orchestrator,
                    orchestrator_max_rounds: p.orchestrator_max_rounds,
                });
            }
        }
        None
    }

    fn browser_guard(&self) -> Arc<Mutex<BrowserLock>> {
        match self.pq() {
            Ok(pq) => pq.browser.lock.clone(),
            Err(_) => Arc::new(Mutex::new(BrowserLock::new())),
        }
    }

    fn set_mode(&self, pane_id: &str, mode: AgentMode) -> Result<Value, String> {
        let pq = self.pq()?;
        let snap = {
            let mut g = pq.state.lock().unwrap_or_else(|e| e.into_inner());
            let mut found = false;
            for ws in g.workspaces.iter_mut() {
                if let Some(p) = ws.panes.iter_mut().find(|p| p.id == pane_id) {
                    p.mode = mode;
                    found = true;
                    pq_core::store::touch_workspace(ws);
                    break;
                }
            }
            if !found {
                return Err("nie ma takiego okna".into());
            }
            g.clone()
        };
        let _ = crate::cmd::emit_state(&self.app, &snap);
        Ok(json!({"mode": mode_str(mode)}))
    }

    fn memory_search(&self, pane_id: &str, query: &str, limit: usize) -> Result<Value, String> {
        let pq = self.pq()?;
        let (ctx, tid) = self.scope(pane_id)?;
        let items = crate::hub::search_events(&pq, &ctx.workspace_id, &tid, query, limit)?;
        serde_json::to_value(items).map_err(|e| e.to_string())
    }

    fn memory_window(&self, pane_id: &str, event_id: i64, radius: usize) -> Result<Value, String> {
        let pq = self.pq()?;
        let (ctx, tid) = self.scope(pane_id)?;
        let items = crate::hub::window_events(&pq, &ctx.workspace_id, &tid, event_id, radius)?;
        serde_json::to_value(items).map_err(|e| e.to_string())
    }

    fn brief_get(&self, pane_id: &str) -> Result<Value, String> {
        let pq = self.pq()?;
        let (ctx, tid) = self.scope(pane_id)?;
        let b = crate::hub::brief_for(&pq, &ctx.workspace_id, &tid)?;
        Ok(serde_json::to_value(b).unwrap_or(Value::Null))
    }

    fn brief_update(&self, pane_id: &str, patch: &Value) -> Result<Value, String> {
        let pq = self.pq()?;
        let (ctx, tid) = self.scope(pane_id)?;
        if crate::hub::ensure_workspace_thread(&pq, &ctx.workspace_id, &tid)?.is_none() {
            return Err("wątek nie należy do tego workspace".into());
        }
        let store = crate::hub::store(&pq);
        let current = store
            .get_brief(&tid)?
            .unwrap_or_else(|| pq_core::sessions::Brief::empty(&tid));
        let next = apply_brief_patch(current, patch);
        store.upsert_brief(&next)?;
        let saved = store
            .get_brief(&tid)?
            .ok_or_else(|| "nie udało się zapisać briefu".to_string())?;
        Ok(serde_json::to_value(saved).unwrap_or(Value::Null))
    }

    fn panes_list(&self, pane_id: &str) -> Result<Value, String> {
        let pq = self.pq()?;
        let ctx = crate::hub::pane_context(&pq, pane_id)
            .ok_or_else(|| "nie ma takiego okna".to_string())?;
        let g = pq.state.lock().unwrap_or_else(|e| e.into_inner());
        let ws = g
            .workspaces
            .iter()
            .find(|w| w.id == ctx.workspace_id)
            .ok_or_else(|| "brak workspace".to_string())?;
        let panes: Vec<Value> = ws
            .panes
            .iter()
            .enumerate()
            .map(|(i, p)| {
                json!({
                    "slot": i + 1,
                    "paneId": p.id,
                    "title": p.title,
                    "engine": p.engine.map(|e| e.as_str()),
                    "mode": mode_str(p.mode),
                    "browserAccess": effective_browser_access(p.mode, p.browser_access),
                    "alive": pq.pty.is_alive(&p.id),
                    "current": p.id == pane_id
                })
            })
            .collect();
        Ok(json!({"workspaceId": ws.id, "panes": panes}))
    }

    fn panes_read(&self, pane_id: &str, slot: u32, max_chars: usize) -> Result<Value, String> {
        let pq = self.pq()?;
        let ctx = crate::hub::pane_context(&pq, pane_id)
            .ok_or_else(|| "nie ma takiego okna".to_string())?;
        let target = self.target_pane(&ctx.workspace_id, slot)?;
        let data = pq.pty.maxbuf(&target).unwrap_or_default();
        let tail: String = {
            let mut chars: Vec<char> = data.chars().rev().take(max_chars).collect();
            chars.reverse();
            chars.into_iter().collect()
        };
        Ok(json!({"slot": slot, "paneId": target, "text": tail}))
    }

    fn panes_spawn(&self, pane_id: &str, slot: u32, engine: &str) -> Result<Value, String> {
        let pq = self.pq()?;
        let ctx = crate::hub::pane_context(&pq, pane_id)
            .ok_or_else(|| "nie ma takiego okna".to_string())?;
        let target = self.target_pane(&ctx.workspace_id, slot)?;
        let engine_id = crate::engines::parse_engine(engine)
            .ok_or_else(|| format!("nieznany silnik: {engine}"))?;
        let spec = crate::engines::spec_by_id(engine_id);
        let snap = {
            let mut g = pq.state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(ws) = g.workspaces.iter_mut().find(|w| w.id == ctx.workspace_id) else {
                return Err("brak workspace".into());
            };
            let Some(p) = ws.panes.iter_mut().find(|p| p.id == target) else {
                return Err("brak okna docelowego".into());
            };
            if p.engine.is_some() || pq.pty.is_alive(&target) {
                return Err("okno docelowe nie jest puste".into());
            }
            p.engine = Some(engine_id);
            if p.title_locked != Some(true) {
                p.title = spec.name.to_string();
            }
            pq_core::store::touch_workspace(ws);
            g.clone()
        };
        crate::cmd::emit_state(&self.app, &snap)?;
        let mut alive = false;
        for _ in 0..100 {
            if pq.pty.is_alive(&target) {
                alive = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(json!({
            "slot": slot,
            "paneId": target,
            "engine": engine_id.as_str(),
            "started": alive
        }))
    }

    fn panes_send(&self, pane_id: &str, slot: u32, text: &str) -> Result<Value, String> {
        let pq = self.pq()?;
        let ctx = crate::hub::pane_context(&pq, pane_id)
            .ok_or_else(|| "nie ma takiego okna".to_string())?;
        let target = self.target_pane(&ctx.workspace_id, slot)?;
        if !pq.pty.is_alive(&target) {
            return Err("okno docelowe nie działa".into());
        }
        let prev = pq
            .last_input_at
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&target)
            .copied()
            .unwrap_or(0);
        let payload = format!("{}\r", pq_core::modes::bracketed_paste(text));
        let ok = pq.pty.write(&target, &payload);
        if ok {
            pq.last_input_at
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(target.clone(), prev);
        }
        Ok(json!({"slot": slot, "paneId": target, "sent": ok}))
    }

    fn panes_handoff(
        &self,
        pane_id: &str,
        slot: u32,
        engine: &str,
        with_context: bool,
    ) -> Result<Value, String> {
        let pq = self.pq()?;
        let ctx = crate::hub::pane_context(&pq, pane_id)
            .ok_or_else(|| "nie ma takiego okna".to_string())?;
        let target = self.target_pane(&ctx.workspace_id, slot)?;
        let engine_id = crate::engines::parse_engine(engine)
            .ok_or_else(|| format!("nieznany silnik: {engine}"))?;
        let payload = crate::cmd::SwitchEnginePayload {
            workspace_id: ctx.workspace_id.clone(),
            pane_id: target,
            engine: engine_id,
            with_context,
        };
        let res = block_on(crate::hub::switch_engine(&pq, &payload));
        if !res.ok {
            return Err(res
                .reason
                .unwrap_or_else(|| "handoff nie powiódł się".to_string()));
        }
        Ok(json!({
            "ok": true,
            "slot": slot,
            "engine": engine_id.as_str(),
            "withContext": with_context,
            "checkpoint": res.checkpoint,
            "reason": res.reason
        }))
    }

    fn request_browser_approval(&self, pane_id: &str, action: &str, args: &Value) -> bool {
        match self.pq() {
            Ok(pq) => pq.browser.request_approval(pane_id, action, args),
            Err(_) => false,
        }
    }

    fn browser_status(&self, _pane_id: &str) -> Result<Value, String> {
        let pq = self.pq()?;
        Ok(block_on(pq.browser.status_async()))
    }

    fn browser_open(&self, _pane_id: &str, url: &str) -> Result<Value, String> {
        let pq = self.pq()?;
        pq.browser.open(url)
    }

    fn browser_snapshot(&self, _pane_id: &str, max_chars: usize) -> Result<Value, String> {
        let pq = self.pq()?;
        pq.browser.snapshot(max_chars)
    }

    fn browser_click(&self, _pane_id: &str, ref_id: &str) -> Result<Value, String> {
        let pq = self.pq()?;
        pq.browser.click(ref_id)
    }

    fn browser_type(&self, _pane_id: &str, ref_id: &str, text: &str) -> Result<Value, String> {
        let pq = self.pq()?;
        pq.browser.type_text(ref_id, text)
    }

    fn browser_press(&self, _pane_id: &str, key: &str) -> Result<Value, String> {
        let pq = self.pq()?;
        pq.browser.press(key)
    }

    fn browser_wait_text(&self, _pane_id: &str, needle: &str, timeout_ms: u64) -> Result<Value, String> {
        let pq = self.pq()?;
        pq.browser.wait_text(needle, timeout_ms)
    }

    fn browser_eval(&self, _pane_id: &str, js: &str) -> Result<Value, String> {
        let pq = self.pq()?;
        pq.browser.eval(js)
    }

    fn browser_screenshot(&self, _pane_id: &str) -> Result<Value, String> {
        let pq = self.pq()?;
        pq.browser.screenshot()
    }

    fn notify_browser_unlocked(&self, _pane_id: &str) {
        if let Ok(pq) = self.pq() {
            pq.browser.emit_changed(json!({"unlocked": true}));
        }
    }

    fn brain_state(&self, pane_id: &str) -> Result<Value, (u16, String)> {
        let pq = self.pq().map_err(|e| (400, e))?;
        let max_rounds = crate::hub::pane_orchestrator_max_rounds(&pq, pane_id);
        let mut loops = pq
            .brain_loops
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let st = crate::brain_hub::ensure_loop(&mut loops, pane_id, max_rounds);
        Ok(crate::brain_hub::loop_state_json(pane_id, st))
    }

    fn brain_ask(
        &self,
        pane_id: &str,
        text: &str,
        error_sig: Option<&str>,
        timeout_ms: u64,
    ) -> Result<Value, (u16, String)> {
        let pq = self.pq().map_err(|e| (400, e))?;
        let max_rounds = crate::hub::pane_orchestrator_max_rounds(&pq, pane_id);
        {
            let mut loops = pq
                .brain_loops
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            crate::brain_hub::ensure_loop(&mut loops, pane_id, max_rounds);
        }
        block_on(crate::brain_hub::brain_exchange(
            &pq.browser,
            &pq.brain_loops,
            pane_id,
            text,
            error_sig,
            timeout_ms,
        ))
        .map_err(|e| (e.status, e.message))
    }

    fn brain_stop(&self, pane_id: &str) -> Result<Value, (u16, String)> {
        let pq = self.pq().map_err(|e| (400, e))?;
        let max_rounds = crate::hub::pane_orchestrator_max_rounds(&pq, pane_id);
        let out = {
            let mut loops = pq
                .brain_loops
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let st = crate::brain_hub::ensure_loop(&mut loops, pane_id, max_rounds);
            st.stop();
            crate::brain_hub::loop_state_json(pane_id, st)
        };
        let _ = pq.app.emit("brain:changed", out.clone());
        Ok(out)
    }
}

// ---------------------------------------------------------------- server

pub struct AgentBridge {
    pub port: u16,
    tokens: Arc<Mutex<HashMap<String, String>>>,
    pane_tokens: Mutex<HashMap<String, String>>,
    stop: Arc<AtomicBool>,
}

impl Drop for AgentBridge {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl AgentBridge {
    pub fn new(app: tauri::AppHandle) -> Self {
        let tokens: Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(HashMap::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let port = match TcpListener::bind(("127.0.0.1", 0)) {
            Ok(listener) => match listener.local_addr() {
                Ok(addr) => {
                    let p = addr.port();
                    let _ = listener.set_nonblocking(true);
                    let tokens_srv = tokens.clone();
                    let stop_srv = stop.clone();
                    std::thread::spawn(move || {
                        let host = PqHost { app };
                        while !stop_srv.load(Ordering::SeqCst) {
                            match listener.accept() {
                                Ok((stream, _)) => {
                                    let host_app = host.app.clone();
                                    let toks = tokens_srv.clone();
                                    std::thread::spawn(move || {
                                        handle_connection(stream, host_app, toks);
                                    });
                                }
                                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                                    std::thread::sleep(Duration::from_millis(40));
                                }
                                Err(_) => std::thread::sleep(Duration::from_millis(100)),
                            }
                        }
                    });
                    p
                }
                Err(_) => 0,
            },
            Err(e) => {
                eprintln!("pq: agent bridge bind failed: {e}");
                0
            }
        };
        Self {
            port,
            tokens,
            pane_tokens: Mutex::new(HashMap::new()),
            stop,
        }
    }

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Reuse one random token per pane; token -> pane mapping stays server side.
    pub fn register_pane(&self, pane_id: &str) -> String {
        let mut pt = self.pane_tokens.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = pt.get(pane_id) {
            return t.clone();
        }
        let token = uuid::Uuid::new_v4().to_string();
        pt.insert(pane_id.to_string(), token.clone());
        self.tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(token.clone(), pane_id.to_string());
        token
    }

    pub fn revoke_pane(&self, pane_id: &str) {
        let mut pt = self.pane_tokens.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tok) = pt.remove(pane_id) {
            self.tokens
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&tok);
        }
    }
}

fn status_text(code: u16) -> &'static str {
    match code {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        413 => "Payload Too Large",
        423 => "Locked",
        _ => "Error",
    }
}

fn write_reply(stream: &mut TcpStream, reply: &HttpReply) {
    let body = reply.body.to_string();
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reply.status,
        status_text(reply.status),
        body.as_bytes().len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
}

fn handle_connection(
    mut stream: TcpStream,
    app: tauri::AppHandle,
    tokens: Arc<Mutex<HashMap<String, String>>>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let mut buf: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end;
    loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        if buf.len() > 32 * 1024 {
            write_reply(&mut stream, &HttpReply::err(400, "nagłówki za duże"));
            return;
        }
        match stream.read(&mut tmp) {
            Ok(0) => return,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(_) => return,
        }
    }
    let head = String::from_utf8_lossy(&buf[..header_end - 4]).to_string();
    let mut lines = head.split("\r\n");
    let Some(request_line) = lines.next() else {
        write_reply(&mut stream, &HttpReply::err(400, "brak linii żądania"));
        return;
    };
    let mut rl = request_line.split_whitespace();
    let Some(method) = rl.next() else {
        write_reply(&mut stream, &HttpReply::err(400, "brak metody"));
        return;
    };
    let Some(target) = rl.next() else {
        write_reply(&mut stream, &HttpReply::err(400, "brak ścieżki"));
        return;
    };
    let mut content_length: usize = 0;
    let mut bearer: Option<String> = None;
    for line in lines {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();
        if key == "content-length" {
            content_length = val.parse::<usize>().unwrap_or(usize::MAX);
        } else if key == "authorization" {
            let low = val.to_ascii_lowercase();
            if let Some(rest) = low.strip_prefix("bearer ") {
                let start = val.len() - rest.len();
                bearer = Some(val[start..].trim().to_string());
            } else if !val.is_empty() {
                bearer = Some(val.to_string());
            }
        } else if key == "x-pq-token" {
            bearer = Some(val.to_string());
        }
    }
    if content_length > MAX_BODY_BYTES {
        write_reply(&mut stream, &HttpReply::err(413, "body przekracza limit 64 KB"));
        return;
    }
    let already = buf.len().saturating_sub(header_end);
    let mut body: Vec<u8> = buf[header_end..].to_vec();
    while body.len() < content_length {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => body.extend_from_slice(&tmp[..n]),
            Err(_) => break,
        }
        if body.len() > MAX_BODY_BYTES {
            write_reply(&mut stream, &HttpReply::err(413, "body przekraca limit 64 KB"));
            return;
        }
    }
    if body.len() > MAX_BODY_BYTES {
        write_reply(&mut stream, &HttpReply::err(413, "body przekracza limit 64 KB"));
        return;
    }
    if already > content_length {
        body.truncate(content_length);
    }
    let host = PqHost { app };
    let toks = tokens.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let reply = handle_request(
        &host,
        &toks,
        method,
        target,
        bearer.as_deref(),
        &body[..body.len().min(content_length)],
    );
    write_reply(&mut stream, &reply);
}

/// `PQ_ORCHESTRATOR=1` only when the pane has WebOrchestrator enabled; removes
/// the variable otherwise so a stale shell env can never leak it.
pub fn apply_orchestrator_env(env: &mut HashMap<String, String>, orchestrator: bool) {
    if orchestrator {
        env.insert(PQ_ORCHESTRATOR_ENV.to_string(), "1".to_string());
    } else {
        env.remove(PQ_ORCHESTRATOR_ENV);
    }
}

/// Inject bridge env into a pane spawn: `PQ_BRIDGE`, `PQ_TOKEN`, `PQ_SLOT`,
/// `PQ_AGENT_MODE`, `PQ_HINT`, and prepend the exe directory to `PATH`.
pub fn inject_bridge_env(
    pq: &Pq,
    pane_id: &str,
    slot: u32,
    mode: AgentMode,
    env: &mut HashMap<String, String>,
) {
    let token = pq.agent_bridge.register_pane(pane_id);
    env.insert("PQ_BRIDGE".into(), pq.agent_bridge.base_url());
    env.insert("PQ_TOKEN".into(), token);
    if slot > 0 {
        env.insert("PQ_SLOT".into(), slot.to_string());
    }
    env.insert(
        pq_core::modes::PQ_AGENT_MODE_ENV.to_string(),
        pq_core::modes::mode_env_value(mode).to_string(),
    );
    let browser = crate::hub::pane_browser_access(pq, pane_id);
    let orchestrator = crate::hub::pane_orchestrator(pq, pane_id);
    apply_orchestrator_env(env, orchestrator);
    env.insert(
        "PQ_HINT".into(),
        pq_hint_for_pane_ext(mode, browser, orchestrator),
    );
    // `pqterm.exe` lives beside `pq.exe` (target/debug, target/release or the
    // install dir); put that directory first so the matching CLI wins over any
    // other pqterm on PATH.
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let dir_s = dir.to_string_lossy().to_string();
            let sep = if cfg!(windows) { ";" } else { ":" };
            let old = env
                .get("PATH")
                .cloned()
                .or_else(|| std::env::var("PATH").ok())
                .unwrap_or_default();
            let rest: Vec<&str> = old
                .split(sep)
                .filter(|p| !p.is_empty() && !p.eq_ignore_ascii_case(&dir_s))
                .collect();
            let new_path = if rest.is_empty() {
                dir_s
            } else {
                format!("{dir_s}{sep}{}", rest.join(sep))
            };
            env.insert("PATH".into(), new_path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockHost {
        policy: Mutex<WindowPolicy>,
        lock: Arc<Mutex<BrowserLock>>,
    }

    impl MockHost {
        fn new(mode: AgentMode, browser: BrowserAccess) -> Self {
            Self {
                policy: Mutex::new(WindowPolicy {
                    pane_id: "pane-a".into(),
                    workspace_id: "ws1".into(),
                    slot: 1,
                    mode,
                    browser,
                    orchestrator: false,
                    orchestrator_max_rounds: pq_core::brain::BRAIN_DEFAULT_MAX_ROUNDS,
                }),
                lock: Arc::new(Mutex::new(BrowserLock::new())),
            }
        }

        fn with_orchestrator(mode: AgentMode, browser: BrowserAccess) -> Self {
            let h = Self::new(mode, browser);
            h.policy.lock().unwrap().orchestrator = true;
            h
        }
    }

    impl BridgeHost for MockHost {
        fn policy(&self, pane_id: &str) -> Option<WindowPolicy> {
            let p = self.policy.lock().unwrap().clone();
            if p.pane_id == pane_id {
                Some(p)
            } else {
                None
            }
        }
        fn browser_guard(&self) -> Arc<Mutex<BrowserLock>> {
            self.lock.clone()
        }
        fn set_mode(&self, _pane_id: &str, mode: AgentMode) -> Result<Value, String> {
            self.policy.lock().unwrap().mode = mode;
            Ok(json!({"mode": mode_str(mode)}))
        }
        fn memory_search(&self, _p: &str, q: &str, _l: usize) -> Result<Value, String> {
            Ok(json!({"query": q, "items": []}))
        }
        fn panes_list(&self, _p: &str) -> Result<Value, String> {
            Ok(json!({"panes": []}))
        }
        fn brief_update(&self, _p: &str, _patch: &Value) -> Result<Value, String> {
            Ok(json!({"goal": "x"}))
        }
        fn browser_status(&self, _p: &str) -> Result<Value, String> {
            Ok(json!({"connected": true}))
        }
        fn browser_snapshot(&self, _p: &str, _m: usize) -> Result<Value, String> {
            Ok(json!({"snapshot": "ok"}))
        }
        fn browser_open(&self, _p: &str, url: &str) -> Result<Value, String> {
            Ok(json!({"opened": url}))
        }
        fn browser_click(&self, _p: &str, _r: &str) -> Result<Value, String> {
            Ok(json!({"result": "ok"}))
        }
        fn browser_eval(&self, _p: &str, _js: &str) -> Result<Value, String> {
            Ok(json!({"value": 1}))
        }
        fn brain_state(&self, _p: &str) -> Result<Value, (u16, String)> {
            Ok(json!({"round": 0, "maxRounds": 5}))
        }
        fn brain_ask(
            &self,
            _p: &str,
            text: &str,
            error_sig: Option<&str>,
            _timeout_ms: u64,
        ) -> Result<Value, (u16, String)> {
            Ok(json!({"reply": "echo", "echo": text, "errorSig": error_sig}))
        }
        fn brain_stop(&self, _p: &str) -> Result<Value, (u16, String)> {
            Ok(json!({"paused": true}))
        }
    }

    fn tokens(pane: &str) -> HashMap<String, String> {
        let mut m = HashMap::new();
        m.insert("tok-a".to_string(), pane.to_string());
        m
    }

    fn call(
        host: &MockHost,
        method: &str,
        target: &str,
        bearer: Option<&str>,
        body: &str,
    ) -> HttpReply {
        handle_request(host, &tokens("pane-a"), method, target, bearer, body.as_bytes())
    }

    #[test]
    fn bad_or_missing_token_returns_401() {
        let host = MockHost::new(AgentMode::Build, BrowserAccess::Off);
        assert_eq!(call(&host, "GET", "/mode", None, "").status, 401);
        assert_eq!(call(&host, "GET", "/mode", Some("wrong"), "").status, 401);
        assert_eq!(call(&host, "GET", "/mode", Some("tok-a"), "").status, 200);
        assert_eq!(call(&host, "GET", "/health", None, "").status, 200);
    }

    #[test]
    fn browser_tools_are_403_and_hidden_when_off() {
        let host = MockHost::new(AgentMode::Build, BrowserAccess::Off);
        assert_eq!(call(&host, "POST", "/browser/status", Some("tok-a"), "{}").status, 403);
        assert_eq!(call(&host, "POST", "/browser/open", Some("tok-a"), r#"{"url":"https://example.com"}"#).status, 403);
        let tools = call(&host, "GET", "/tools", Some("tok-a"), "");
        assert_eq!(tools.status, 200);
        let names: Vec<String> = tools.body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str().map(str::to_string))
            .collect();
        assert!(!names.iter().any(|n| n.starts_with("browser_")), "tools: {names:?}");
        let hint = tools.body["hint"].as_str().unwrap_or("");
        assert!(!hint.to_lowercase().contains("browser"));
        assert!(!hint.to_lowercase().contains("przegląd"));
    }

    #[test]
    fn plan_blocks_mode_set_build_and_mutating_tools() {
        let host = MockHost::new(AgentMode::Plan, BrowserAccess::Full);
        let r = call(&host, "POST", "/mode", Some("tok-a"), r#"{"mode":"build"}"#);
        assert_eq!(r.status, 403);
        assert_eq!(host.policy.lock().unwrap().mode, AgentMode::Plan);
        let tools = call(&host, "GET", "/tools", Some("tok-a"), "");
        let names: Vec<String> = tools.body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str().map(str::to_string))
            .collect();
        for hidden in [
            "mode_set",
            "brief_update",
            "panes_spawn",
            "panes_send",
            "panes_handoff",
            "browser_open",
            "browser_click",
            "browser_type",
            "browser_press",
            "browser_eval",
            "browser_unlock",
        ] {
            assert!(!names.iter().any(|n| n == hidden), "plan exposed {hidden}: {names:?}");
        }
        for shown in ["memory_search", "memory_window", "brief_get", "mode_get", "panes_list", "panes_read", "browser_status", "browser_snapshot"] {
            assert!(names.iter().any(|n| n == shown), "plan missing {shown}: {names:?}");
        }
        assert_eq!(call(&host, "POST", "/brief", Some("tok-a"), r#"{"goal":"x"}"#).status, 403);
        assert_eq!(call(&host, "POST", "/panes/spawn", Some("tok-a"), r#"{"slot":2,"engine":"grok"}"#).status, 403);
        assert_eq!(call(&host, "POST", "/panes/send", Some("tok-a"), r#"{"slot":2,"text":"x"}"#).status, 403);
        assert_eq!(call(&host, "POST", "/panes/handoff", Some("tok-a"), r#"{"slot":2,"engine":"grok"}"#).status, 403);
    }

    #[test]
    fn readonly_and_plan_deny_browser_click_even_when_full() {
        let ro = MockHost::new(AgentMode::Build, BrowserAccess::ReadOnly);
        assert_eq!(call(&ro, "POST", "/browser/click", Some("tok-a"), r#"{"ref":"@e1"}"#).status, 403);
        assert_eq!(call(&ro, "POST", "/browser/open", Some("tok-a"), r#"{"url":"https://example.com"}"#).status, 403);
        assert_eq!(call(&ro, "POST", "/browser/snapshot", Some("tok-a"), "{}").status, 200);
        let plan_full = MockHost::new(AgentMode::Plan, BrowserAccess::Full);
        assert_eq!(call(&plan_full, "POST", "/browser/click", Some("tok-a"), r#"{"ref":"@e1"}"#).status, 403);
        assert_eq!(call(&plan_full, "POST", "/browser/open", Some("tok-a"), r#"{"url":"https://example.com"}"#).status, 403);
        assert_eq!(call(&plan_full, "POST", "/browser/snapshot", Some("tok-a"), "{}").status, 200);
        let ask = MockHost::new(AgentMode::Build, BrowserAccess::Ask);
        assert_eq!(call(&ask, "POST", "/browser/click", Some("tok-a"), r#"{"ref":"@e1"}"#).status, 403);
        // disallowed URL is 403 even with Full access
        let full = MockHost::new(AgentMode::Build, BrowserAccess::Full);
        assert_eq!(call(&full, "POST", "/browser/open", Some("tok-a"), r#"{"url":"file:///C:/x"}"#).status, 403);
        assert_eq!(call(&full, "POST", "/browser/open", Some("tok-a"), r#"{"url":"javascript:alert(1)"}"#).status, 403);
    }

    #[test]
    fn mutex_and_emergency_stop_return_423() {
        let host = MockHost::new(AgentMode::Build, BrowserAccess::Full);
        // first pane acquires lock
        assert_eq!(call(&host, "POST", "/browser/snapshot", Some("tok-a"), "{}").status, 200);
        // second pane with its own token is blocked by mutex
        let mut toks = tokens("pane-a");
        toks.insert("tok-b".to_string(), "pane-b".to_string());
        let p = host.policy.lock().unwrap().clone();
        let host_b = MockHost {
            policy: Mutex::new(WindowPolicy { pane_id: "pane-b".into(), ..p }),
            lock: host.lock.clone(),
        };
        let r = handle_request(&host_b, &toks, "POST", "/browser/status", Some("tok-b"), b"{}");
        assert_eq!(r.status, 423);
        // emergency stop blocks the owner too
        host.lock.lock().unwrap().stop_all();
        let r2 = call(&host, "POST", "/browser/status", Some("tok-a"), "{}");
        assert_eq!(r2.status, 423);
        // user resumes and unlocks
        host.lock.lock().unwrap().resume();
        assert_eq!(call(&host, "POST", "/browser/unlock", Some("tok-a"), "{}").status, 200);
        let r3 = handle_request(&host_b, &toks, "POST", "/browser/status", Some("tok-b"), b"{}");
        assert_eq!(r3.status, 200);
    }

    #[test]
    fn brain_endpoints_are_403_when_orchestrator_off_off_or_readonly() {
        let no_orch = MockHost::new(AgentMode::Build, BrowserAccess::Full);
        assert_eq!(
            call(&no_orch, "POST", "/brain/ask", Some("tok-a"), r#"{"text":"hej"}"#).status,
            403
        );
        assert_eq!(
            call(&no_orch, "POST", "/brain/report", Some("tok-a"), r#"{"text":"r"}"#).status,
            403
        );
        assert_eq!(call(&no_orch, "GET", "/brain/state", Some("tok-a"), "").status, 403);

        let off = MockHost::with_orchestrator(AgentMode::Build, BrowserAccess::Off);
        assert_eq!(
            call(&off, "POST", "/brain/ask", Some("tok-a"), r#"{"text":"hej"}"#).status,
            403
        );
        assert_eq!(call(&off, "GET", "/brain/state", Some("tok-a"), "").status, 403);

        let ro = MockHost::with_orchestrator(AgentMode::Build, BrowserAccess::ReadOnly);
        assert_eq!(
            call(&ro, "POST", "/brain/ask", Some("tok-a"), r#"{"text":"hej"}"#).status,
            403
        );
        assert_eq!(call(&ro, "GET", "/brain/state", Some("tok-a"), "").status, 403);

        // Ask requires user approval; mock never approves -> 403.
        let ask = MockHost::with_orchestrator(AgentMode::Build, BrowserAccess::Ask);
        assert_eq!(
            call(&ask, "POST", "/brain/ask", Some("tok-a"), r#"{"text":"hej"}"#).status,
            403
        );

        // Full + orchestrator: allowed; report forwards errorSig.
        let full = MockHost::with_orchestrator(AgentMode::Build, BrowserAccess::Full);
        let ok = call(&full, "POST", "/brain/ask", Some("tok-a"), r#"{"text":"hej"}"#);
        assert_eq!(ok.status, 200);
        assert_eq!(ok.body["echo"], "hej");
        let rep = call(
            &full,
            "POST",
            "/brain/report",
            Some("tok-a"),
            r#"{"text":"r","errorSig":"boom"}"#,
        );
        assert_eq!(rep.status, 200);
        assert_eq!(rep.body["errorSig"], "boom");
        assert_eq!(call(&full, "GET", "/brain/state", Some("tok-a"), "").status, 200);
        assert_eq!(call(&full, "POST", "/brain/ask", Some("tok-a"), r#"{}"#).status, 400);
    }

    #[test]
    fn brain_tools_hidden_unless_orchestrator_and_send_access() {
        let tool_names = |host: &MockHost| -> Vec<String> {
            let tools = call(host, "GET", "/tools", Some("tok-a"), "");
            assert_eq!(tools.status, 200);
            tools.body["tools"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|t| t["name"].as_str().map(str::to_string))
                .collect()
        };
        for host in [
            MockHost::new(AgentMode::Build, BrowserAccess::Full),
            MockHost::with_orchestrator(AgentMode::Build, BrowserAccess::Off),
            MockHost::with_orchestrator(AgentMode::Build, BrowserAccess::ReadOnly),
        ] {
            let names = tool_names(&host);
            assert!(!names.iter().any(|n| n.starts_with("brain_")), "{names:?}");
        }
        for host in [
            MockHost::with_orchestrator(AgentMode::Build, BrowserAccess::Full),
            MockHost::with_orchestrator(AgentMode::Build, BrowserAccess::Ask),
        ] {
            let names = tool_names(&host);
            assert!(names.iter().any(|n| n == "brain_ask"), "{names:?}");
            assert!(names.iter().any(|n| n == "brain_report"), "{names:?}");
            let tools = call(&host, "GET", "/tools", Some("tok-a"), "");
            let hint = tools.body["hint"].as_str().unwrap_or("");
            assert!(hint.contains("pqterm brain ask"), "{hint}");
        }
    }

    #[test]
    fn agent_token_cannot_reset_rounds_and_can_always_stop() {
        let full = MockHost::with_orchestrator(AgentMode::Build, BrowserAccess::Full);
        assert_eq!(
            call(&full, "POST", "/brain/reset", Some("tok-a"), "{}").status,
            403
        );
        assert_eq!(
            call(&full, "GET", "/brain/reset", Some("tok-a"), "").status,
            403
        );
        let no_orch = MockHost::new(AgentMode::Build, BrowserAccess::Off);
        assert_eq!(
            call(&no_orch, "POST", "/brain/stop", Some("tok-a"), "{}").status,
            200
        );
    }

    #[test]
    fn pq_orchestrator_env_is_set_only_when_enabled() {
        let mut env = HashMap::new();
        apply_orchestrator_env(&mut env, false);
        assert!(!env.contains_key("PQ_ORCHESTRATOR"));
        apply_orchestrator_env(&mut env, true);
        assert_eq!(env.get("PQ_ORCHESTRATOR").map(String::as_str), Some("1"));
        apply_orchestrator_env(&mut env, false);
        assert!(!env.contains_key("PQ_ORCHESTRATOR"));
    }

    #[test]
    fn token_maps_pane_server_side_ignores_body_pane_id() {
        let mut toks = HashMap::new();
        toks.insert("tok-a".to_string(), "pane-a".to_string());
        let host = MockHost::new(AgentMode::Build, BrowserAccess::Off);
        // even if body says another pane, handler uses token mapping
        let r = handle_request(&host, &toks, "POST", "/browser/status", Some("tok-a"), br#"{"pane_id":"pane-b"}"#);
        assert_eq!(r.status, 403);
        let r2 = handle_request(&host, &toks, "GET", "/tools", Some("tok-a"), b"");
        assert_eq!(r2.status, 200);
    }
}
