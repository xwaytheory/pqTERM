//! Read-only transcript adapters + pure native-carry (Level 1) generators.
//!
//! Faithful ports of Electron `session-transcripts.ts`, `session-adapters.ts`,
//! `session-native.ts`, `opencode-session.ts` and the path/argv planning of
//! `session-carry.ts` / `session-import.ts`. Pure generators never write into a
//! real CLI store; tests use synthetic fixtures and explicit temp dirs.

use crate::sessions::EventRole;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Never load an unbounded transcript into memory.
pub const MAX_TRANSCRIPT_BYTES: usize = 8 * 1024 * 1024;

/// A single event longer than this is noise for the next agent, not context.
const MAX_EVENT: usize = 4000;

const OMP_IGNORED: &[&str] = &[
    "title",
    "session",
    "model_change",
    "thinking_level_change",
    "custom",
];
const CODEBUDDY_IGNORED: &[&str] = &[
    "session-meta",
    "reasoning",
    "file-history-snapshot",
    "ai-title",
    "summary",
    "turn-metrics",
    "function_call",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AdapterStatus {
    Ok,
    Empty,
    Degraded,
    SchemaUnknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptEvent {
    pub role: EventRole,
    pub text: String,
    #[serde(default)]
    pub failed: bool,
}

impl TranscriptEvent {
    pub fn user(text: impl Into<String>) -> Self {
        Self { role: EventRole::User, text: text.into(), failed: false }
    }
    pub fn assistant(text: impl Into<String>) -> Self {
        Self { role: EventRole::Assistant, text: text.into(), failed: false }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transcript {
    pub status: AdapterStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub events: Vec<TranscriptEvent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Engine-native session id discovered by the adapter (Pi: file header id).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
}

impl Transcript {
    fn simple(status: AdapterStatus, reason: Option<&str>, events: Vec<TranscriptEvent>) -> Self {
        Self {
            status,
            reason: reason.map(|s| s.to_string()),
            events,
            error: None,
            handle: None,
        }
    }
}

fn clip_chars(text: &str, max: usize) -> String {
    let t = text.trim();
    if t.chars().count() > max {
        let mut s: String = t.chars().take(max).collect();
        s.push('…');
        s
    } else {
        t.to_string()
    }
}

fn clip_event(text: &str) -> String {
    clip_chars(text, MAX_EVENT)
}

fn text_of(blocks: Option<&Value>) -> String {
    let Some(Value::Array(items)) = blocks else {
        return String::new();
    };
    items
        .iter()
        .filter_map(|b| {
            let ty = b.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if matches!(ty, "text" | "input_text" | "output_text") {
                b.get("text").and_then(|v| v.as_str()).map(|s| s.to_string())
            } else {
                None
            }
        })
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn finish(events: Vec<TranscriptEvent>, skipped: usize, error: Option<String>) -> Transcript {
    if events.is_empty() {
        return Transcript {
            status: AdapterStatus::Empty,
            reason: None,
            events,
            error,
            handle: None,
        };
    }
    if skipped > 0 {
        Transcript {
            status: AdapterStatus::Degraded,
            reason: Some(format!("pominięto {skipped} nieznanych wpisów")),
            events,
            error,
            handle: None,
        }
    } else {
        Transcript {
            status: AdapterStatus::Ok,
            reason: None,
            events,
            error,
            handle: None,
        }
    }
}

/// Parse `opencode session export <id>` JSON (`{ info, messages[] }`).
pub fn opencode_transcript(raw: &Value) -> Transcript {
    let Some(messages) = raw.get("messages").and_then(|m| m.as_array()) else {
        return Transcript::simple(
            AdapterStatus::SchemaUnknown,
            Some("brak messages[]"),
            Vec::new(),
        );
    };
    let mut events = Vec::new();
    let mut skipped = 0usize;
    let mut error: Option<String> = None;
    for item in messages {
        if !item.is_object() {
            skipped += 1;
            continue;
        }
        let ty = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if matches!(ty, "idle" | "synthetic" | "compaction") {
            continue;
        }
        if ty == "user" {
            match item.get("text").and_then(|v| v.as_str()) {
                Some(t) if !t.trim().is_empty() => events.push(TranscriptEvent::user(clip_event(t))),
                _ => skipped += 1,
            }
        } else if ty == "assistant" {
            let text = text_of(item.get("content"));
            if !text.trim().is_empty() {
                events.push(TranscriptEvent::assistant(clip_event(&text)));
            } else if let Some(msg) = item
                .get("error")
                .and_then(|e| e.get("message"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
            {
                error = Some(msg.to_string());
            } else if !item.get("content").is_some_and(|c| c.is_array()) {
                skipped += 1;
            }
        } else if ty == "tool" {
            let is_err = item
                .get("state")
                .and_then(|s| s.get("status"))
                .and_then(|v| v.as_str())
                == Some("error");
            if is_err {
                let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("tool");
                events.push(TranscriptEvent {
                    role: EventRole::Tool,
                    text: format!("{name} — błąd"),
                    failed: true,
                });
            }
        } else {
            skipped += 1;
        }
    }
    finish(events, skipped, error)
}

/// Parse omp session JSONL (`{ type:'message', message:{ role, content[] } }`).
pub fn omp_transcript(jsonl: &str) -> Transcript {
    let mut events = Vec::new();
    let mut skipped = 0usize;
    for line in jsonl.split('\n') {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let entry: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        let ty = entry.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let Some(msg) = entry.get("message").filter(|m| m.is_object()) else {
            if ty == "message" {
                // message row without payload is not a real turn
                skipped += 1;
            } else if !OMP_IGNORED.contains(&ty) {
                skipped += 1;
            }
            continue;
        };
        if ty != "message" {
            if !OMP_IGNORED.contains(&ty) {
                skipped += 1;
            }
            continue;
        }
        let role = msg.get("role").and_then(|v| v.as_str()).unwrap_or("");
        let text = text_of(msg.get("content"));
        if role == "user" && !text.trim().is_empty() {
            events.push(TranscriptEvent::user(clip_event(&text)));
        } else if role == "assistant" && !text.trim().is_empty() {
            events.push(TranscriptEvent::assistant(clip_event(&text)));
        } else if role == "toolResult" {
            if msg.get("isError").and_then(|v| v.as_bool()).unwrap_or(false) {
                let name = msg.get("toolName").and_then(|v| v.as_str()).unwrap_or("tool");
                events.push(TranscriptEvent {
                    role: EventRole::Tool,
                    text: format!("{name} — błąd"),
                    failed: true,
                });
            }
        } else if role != "user" && role != "assistant" {
            skipped += 1;
        }
    }
    finish(events, skipped, None)
}

/// Parse CodeBuddy project JSONL (`message | function_call | function_call_result | …`).
pub fn codebuddy_transcript(jsonl: &str) -> Transcript {
    let mut events = Vec::new();
    let mut skipped = 0usize;
    for line in jsonl.split('\n') {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let entry: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        let ty = entry.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if ty == "message" {
            let text = match entry.get("content") {
                Some(Value::String(s)) => s.clone(),
                other => text_of(other),
            };
            let role = entry.get("role").and_then(|v| v.as_str()).unwrap_or("");
            if role == "user" && !text.trim().is_empty() {
                events.push(TranscriptEvent::user(clip_event(&text)));
            } else if role == "assistant" && !text.trim().is_empty() {
                events.push(TranscriptEvent::assistant(clip_event(&text)));
            }
        } else if ty == "function_call_result" {
            let is_err = entry
                .get("isError")
                .and_then(|v| v.as_bool())
                .or_else(|| {
                    entry
                        .get("output")
                        .and_then(|o| o.get("isError"))
                        .and_then(|v| v.as_bool())
                })
                .unwrap_or(false);
            if is_err {
                let name = entry.get("name").and_then(|v| v.as_str()).unwrap_or("tool");
                events.push(TranscriptEvent {
                    role: EventRole::Tool,
                    text: format!("{name} — błąd"),
                    failed: true,
                });
            }
        } else if !CODEBUDDY_IGNORED.contains(&ty) {
            skipped += 1;
        }
    }
    finish(events, skipped, None)
}

/// Parse Pi session JSONL (`~/.pi/agent/sessions/<project>/<stamp>_<id>.jsonl`).
/// Rows: `{type:"message", message:{role, content:[{type:"text",text}]}}`;
/// `thinking` / `toolCall` blocks are ignored, failed `toolResult` becomes a Tool event.
pub fn pi_transcript(jsonl: &str) -> Transcript {
    const PI_IGNORED: &[&str] = &[
        "session",
        "model_change",
        "thinking_level_change",
        "compaction",
        "custom",
        "label",
        "branch_summary",
    ];
    let mut events = Vec::new();
    let mut skipped = 0usize;
    for line in jsonl.split('\n') {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let entry: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        let ty = entry.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if ty != "message" {
            if !PI_IGNORED.contains(&ty) {
                skipped += 1;
            }
            continue;
        }
        let Some(msg) = entry.get("message").filter(|m| m.is_object()) else {
            skipped += 1;
            continue;
        };
        let role = msg.get("role").and_then(|v| v.as_str()).unwrap_or("");
        let text = match msg.get("content") {
            Some(Value::String(s)) => s.clone(),
            other => text_of(other),
        };
        if role == "user" && !text.trim().is_empty() {
            events.push(TranscriptEvent::user(clip_event(&text)));
        } else if role == "assistant" && !text.trim().is_empty() {
            events.push(TranscriptEvent::assistant(clip_event(&text)));
        } else if role == "toolResult" {
            if msg.get("isError").and_then(|v| v.as_bool()).unwrap_or(false) {
                let name = msg.get("toolName").and_then(|v| v.as_str()).unwrap_or("tool");
                events.push(TranscriptEvent {
                    role: EventRole::Tool,
                    text: format!("{name} — błąd"),
                    failed: true,
                });
            }
        } else if role != "system" && role != "user" && role != "assistant" {
            skipped += 1;
        }
    }
    finish(events, skipped, None)
}

fn norm_cwd(p: &str) -> String {
    p.replace('\\', "/").trim_end_matches('/').to_lowercase()
}

fn pi_header(path: &Path) -> Option<Value> {
    let file = std::fs::File::open(path).ok()?;
    let mut buf = String::new();
    file.take(8192).read_to_string(&mut buf).ok()?;
    let first = buf.lines().next()?;
    serde_json::from_str::<Value>(first).ok()
}

/// Locate a Pi session file: by handle in the file name, else the newest file
/// whose `session` header `cwd` matches `cwd`.
pub fn pi_locate(root: &Path, handle: Option<&str>, cwd: &str) -> Option<(PathBuf, String)> {
    let want_handle = handle.map(str::trim).filter(|h| !h.is_empty());
    let want_cwd = norm_cwd(cwd);
    let mut best: Option<(std::time::SystemTime, PathBuf, String)> = None;
    let projects = std::fs::read_dir(root).ok()?;
    for proj in projects.flatten() {
        let Ok(files) = std::fs::read_dir(proj.path()) else {
            continue;
        };
        for f in files.flatten() {
            let path = f.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let name = f.file_name().to_string_lossy().to_string();
            let header = pi_header(&path);
            let id = header
                .as_ref()
                .and_then(|h| h.get("id"))
                .and_then(|v| v.as_str())
                .map(str::to_string);
            if let Some(h) = want_handle {
                if name.contains(h) || id.as_deref() == Some(h) {
                    return Some((path, id.unwrap_or_else(|| h.to_string())));
                }
                continue;
            }
            let Some(id) = id else {
                continue;
            };
            let file_cwd = header
                .as_ref()
                .and_then(|h| h.get("cwd"))
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let Some(file_cwd) = file_cwd else {
                continue;
            };
            if !want_cwd.is_empty() && norm_cwd(&file_cwd) != want_cwd {
                continue;
            }
            let mtime = f
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            if best.as_ref().map(|(t, _, _)| mtime > *t).unwrap_or(true) {
                best = Some((mtime, path, id));
            }
        }
    }
    best.map(|(_, p, id)| (p, id))
}

// ------------------------------------------------------------ file reading

fn read_capped(file: &Path) -> Option<String> {
    let meta = std::fs::metadata(file).ok()?;
    if meta.len() as usize > MAX_TRANSCRIPT_BYTES {
        return None;
    }
    std::fs::read_to_string(file).ok()
}

/// Find `<handle><suffix>` one level under root, or any file under it whose
/// name contains the handle (port of TS `findByHandle`).
pub fn find_by_handle(root: &Path, handle: &str, suffix: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(root).ok()?;
    for dir in entries.flatten() {
        let nested = dir.path();
        let direct = nested.join(format!("{handle}{suffix}"));
        if direct.exists() {
            return Some(direct);
        }
        let Ok(children) = std::fs::read_dir(&nested) else {
            continue;
        };
        for child in children.flatten() {
            let name = child.file_name().to_string_lossy().to_string();
            if name.ends_with(suffix) && name.contains(handle) {
                return Some(child.path());
            }
        }
    }
    None
}

#[derive(Debug, Clone, Default)]
pub struct TranscriptRequest {
    pub cwd: String,
    pub handle: Option<String>,
    /// Resolved CLI path for opencode, when the provider scan found one.
    pub target: Option<String>,
    /// Explicit home override (tests); defaults to USERPROFILE / HOME.
    pub home: Option<PathBuf>,
}

fn default_home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn run_opencode_export(target: &str, cwd: &str, handle: &str) -> Result<String, String> {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(target);
    cmd.args(["session", "export", handle])
        .current_dir(cwd)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let stdout = child.stdout.take();
    let reader = std::thread::spawn(move || -> Vec<u8> {
        let mut buf = Vec::new();
        if let Some(s) = stdout {
            let _ = s.take(MAX_TRANSCRIPT_BYTES as u64 + 1).read_to_end(&mut buf);
        }
        buf
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut status = None;
    loop {
        match child.try_wait() {
            Ok(Some(s)) => {
                status = Some(s);
                break;
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    let bytes = reader.join().unwrap_or_default();
    match status {
        Some(s) if s.success() => {
            if bytes.len() > MAX_TRANSCRIPT_BYTES {
                return Err("transkrypt przekracza limit 8 MiB".to_string());
            }
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        }
        Some(s) => Err(format!("opencode session export exited with {s}")),
        None => Err("opencode session export: timeout".to_string()),
    }
}

/// Read-only transcript reader. Never writes into another CLI's store and never
/// panics: unreadable or unsupported engines return `degraded`.
pub fn read_transcript(engine: &str, req: &TranscriptRequest) -> Transcript {
    let handle = req.handle.as_deref().filter(|h| !h.trim().is_empty());
    if handle.is_none() && engine != "pi" {
        return Transcript::simple(AdapterStatus::Empty, Some("brak uchwytu sesji"), Vec::new());
    }
    let handle = handle.unwrap_or("");
    let home = req.home.clone().unwrap_or_else(default_home);
    let result = match engine {
        "pi" => {
            let root = home.join(".pi").join("agent").join("sessions");
            match pi_locate(&root, req.handle.as_deref(), &req.cwd) {
                Some((path, id)) => match read_capped(&path) {
                    Some(text) => {
                        let mut t = pi_transcript(&text);
                        t.handle = Some(id);
                        Ok(t)
                    }
                    None => Ok(Transcript::simple(
                        AdapterStatus::Empty,
                        Some("plik sesji nieczytelny lub ponad 8 MiB"),
                        Vec::new(),
                    )),
                },
                None => Ok(Transcript::simple(
                    AdapterStatus::Empty,
                    Some("nie znaleziono pliku sesji"),
                    Vec::new(),
                )),
            }
        }
        "opencode" => {
            let target = req.target.as_deref().unwrap_or("opencode");
            match run_opencode_export(target, &req.cwd, handle) {
                Ok(stdout) => match serde_json::from_str::<Value>(&stdout) {
                    Ok(v) => Ok(opencode_transcript(&v)),
                    Err(e) => Err(format!("opencode JSON: {e}")),
                },
                Err(e) => Err(e),
            }
        }
        "omp" => {
            let root = home.join(".omp").join("agent").join("sessions");
            match find_by_handle(&root, handle, ".jsonl").and_then(|f| read_capped(&f)) {
                Some(text) => Ok(omp_transcript(&text)),
                None => Ok(Transcript::simple(
                    AdapterStatus::Empty,
                    Some("nie znaleziono pliku sesji"),
                    Vec::new(),
                )),
            }
        }
        "codebuddy" => {
            let root = home.join(".codebuddy").join("projects");
            match find_by_handle(&root, handle, ".jsonl").and_then(|f| read_capped(&f)) {
                Some(text) => Ok(codebuddy_transcript(&text)),
                None => Ok(Transcript::simple(
                    AdapterStatus::Empty,
                    Some("nie znaleziono pliku sesji"),
                    Vec::new(),
                )),
            }
        }
        _ => Ok(Transcript::simple(
            AdapterStatus::Degraded,
            Some("silnik bez adaptera"),
            Vec::new(),
        )),
    };
    match result {
        Ok(t) => t,
        Err(msg) => Transcript::simple(
            AdapterStatus::Degraded,
            Some(&clip_chars(&msg, 120)),
            Vec::new(),
        ),
    }
}

// ------------------------------------------------------------ opencode render

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpencodeModel {
    pub id: String,
    #[serde(rename = "providerID")]
    pub provider_id: String,
}

/// Parse `opencode models` output; prefer the built-in `opencode` provider.
pub fn parse_opencode_models(stdout: &str) -> Option<OpencodeModel> {
    let mut fallback = None;
    for line in stdout.split('\n') {
        let t = line.trim();
        let Some((provider, model)) = t.split_once('/') else {
            continue;
        };
        if provider.is_empty()
            || model.is_empty()
            || provider.chars().any(|c| c.is_whitespace() || c == '/')
            || model.chars().any(char::is_whitespace)
        {
            continue;
        }
        let m = OpencodeModel {
            id: model.to_string(),
            provider_id: provider.to_string(),
        };
        if m.provider_id == "opencode" {
            return Some(m);
        }
        if fallback.is_none() {
            fallback = Some(m);
        }
    }
    fallback
}

#[derive(Debug, Clone)]
pub struct OpencodeImportInput {
    pub id: String,
    pub title: String,
    pub cwd: String,
    pub events: Vec<TranscriptEvent>,
    pub model: OpencodeModel,
    pub now: i64,
}

fn prose(events: &[TranscriptEvent]) -> Vec<&TranscriptEvent> {
    events
        .iter()
        .filter(|e| {
            matches!(e.role, EventRole::User | EventRole::Assistant) && !e.text.trim().is_empty()
        })
        .collect()
}

/// JSON accepted by `opencode session import` (same shape as export).
pub fn render_opencode_session(input: &OpencodeImportInput) -> String {
    const PLACEHOLDER_PROJECT: &str = "0123456789abcdef0123456789abcdef01234567";
    let now = input.now;
    let mut messages: Vec<Value> = Vec::new();
    let mut at = now;
    for event in prose(&input.events) {
        let id = format!("msg_{}_{}", input.id.get(4..).unwrap_or(""), messages.len());
        if event.role == EventRole::User {
            messages.push(json!({
                "id": id,
                "time": { "created": at },
                "text": event.text,
                "files": [],
                "agents": [],
                "type": "user"
            }));
            at += 1;
        } else {
            messages.push(json!({
                "id": id,
                "time": { "created": at, "completed": at + 1 },
                "type": "assistant",
                "agent": "build",
                "model": { "id": input.model.id, "providerID": input.model.provider_id },
                "content": [{ "type": "text", "text": event.text }]
            }));
            at += 2;
        }
    }
    let doc = json!({
        "info": {
            "id": input.id,
            "projectID": PLACEHOLDER_PROJECT,
            "agent": "build",
            "model": { "id": input.model.id, "providerID": input.model.provider_id },
            "cost": 0,
            "tokens": { "input": 0, "output": 0, "reasoning": 0, "cache": { "read": 0, "write": 0 } },
            "outcome": "succeeded",
            "time": { "created": now, "updated": at },
            "title": input.title,
            "location": { "directory": input.cwd }
        },
        "messages": messages
    });
    serde_json::to_string_pretty(&doc).unwrap_or_default()
}

// ------------------------------------------------------------ native renders

#[derive(Debug, Clone)]
pub struct NativeSessionInput {
    pub id: String,
    pub title: String,
    pub cwd: String,
    pub events: Vec<TranscriptEvent>,
}

/// CodeBuddy session JSONL: chained message rows (`codebuddy --resume <uuid>`).
pub fn render_codebuddy_session(input: &NativeSessionInput, now: i64) -> String {
    let cwd = input.cwd.to_lowercase();
    let mut rows: Vec<Value> = vec![
        json!({ "type": "session-meta", "id": Uuid::new_v4().to_string(), "sessionId": input.id, "timestamp": now }),
        json!({
            "id": Uuid::new_v4().to_string(),
            "timestamp": now,
            "type": "ai-title",
            "aiTitle": input.title,
            "sessionId": input.id,
            "cwd": cwd
        }),
    ];
    let mut parent: Option<String> = None;
    for event in prose(&input.events) {
        let id = Uuid::new_v4().to_string();
        let mut row = json!({
            "id": id,
            "timestamp": now,
            "type": "message",
            "role": event.role.as_str(),
            "content": [{
                "type": if event.role == EventRole::User { "input_text" } else { "output_text" },
                "text": event.text
            }],
            "sessionId": input.id,
            "cwd": cwd
        });
        if let Some(p) = &parent {
            row["parentId"] = json!(p);
        }
        rows.push(row);
        parent = Some(id);
    }
    let mut out: String = rows
        .iter()
        .map(|r| serde_json::to_string(r).unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n");
    out.push('\n');
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmpModel {
    pub provider: String,
    pub model: String,
}

/// `default:` under `modelRoles` in `~/.omp/agent/config.yml`.
pub fn parse_omp_default_model(config: &str) -> Option<OmpModel> {
    let re = Regex::new(r"(?m)^\s*default:\s*([^\s#]+)").ok()?;
    let line = re.captures(config)?.get(1)?.as_str().to_string();
    let at = line.find('/')?;
    if at == 0 || at == line.len() - 1 {
        return None;
    }
    let model = Regex::new(r":\w+$")
        .ok()?
        .replace(&line[at + 1..], "")
        .into_owned();
    Some(OmpModel {
        provider: line[..at].to_string(),
        model,
    })
}

/// omp session JSONL under `~/.omp/agent/sessions/<project>/`.
pub fn render_omp_session(
    input: &NativeSessionInput,
    model: Option<&OmpModel>,
    now_iso: &str,
    now_ms: i64,
) -> String {
    let mut rows: Vec<Value> = vec![
        json!({
            "type": "title",
            "v": 1,
            "title": input.title,
            "updatedAt": now_iso,
            "pad": " ".repeat(110)
        }),
        json!({
            "type": "session",
            "version": 3,
            "id": input.id,
            "timestamp": now_iso,
            "cwd": input.cwd
        }),
    ];
    let mut parent: Option<String> = None;
    for event in prose(&input.events) {
        let id = Uuid::new_v4().simple().to_string()[..8].to_string();
        let message = if event.role == EventRole::User {
            json!({
                "role": "user",
                "content": [{ "type": "text", "text": event.text }],
                "attribution": "user",
                "timestamp": now_ms
            })
        } else {
            let mut m = json!({
                "role": "assistant",
                "content": [{ "type": "text", "text": event.text }],
                "timestamp": now_ms
            });
            if let Some(model) = model {
                m["api"] = json!("openai-completions");
                m["provider"] = json!(model.provider);
                m["model"] = json!(model.model);
            }
            m
        };
        rows.push(json!({
            "type": "message",
            "id": id,
            "parentId": parent,
            "timestamp": now_iso,
            "message": message
        }));
        parent = Some(id);
    }
    let mut out: String = rows
        .iter()
        .map(|r| serde_json::to_string(r).unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n");
    out.push('\n');
    out
}

/// `~/.grok/sessions/<url-encoded cwd>/<id>/`.
pub fn grok_session_dir(cwd: &str) -> String {
    encode_uri_component(&cwd.replace('\\', "/"))
}

fn encode_uri_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        let c = *b as char;
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '!' | '~' | '*' | '\'' | '(' | ')') {
            out.push(c);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrokSession {
    pub summary: String,
    pub history: String,
}

pub fn render_grok_session(
    input: &NativeSessionInput,
    model: &str,
    home: &str,
    now_iso: &str,
) -> GrokSession {
    let turns = prose(&input.events);
    let hex = |prefix: &str| format!("{prefix}{}", Uuid::new_v4().simple());
    let summary = json!({
        "info": { "id": input.id, "cwd": input.cwd },
        "agent_id": hex("ag1."),
        "attempt_id": hex("at1."),
        "session_summary": input.title,
        "created_at": now_iso,
        "updated_at": now_iso,
        "num_messages": turns.len(),
        "num_chat_messages": turns.len(),
        "current_model_id": model,
        "next_trace_turn": 1,
        "chat_format_version": 1,
        "request_id": Uuid::new_v4().to_string(),
        "grok_home": format!("{home}\\.grok"),
        "last_active_at": now_iso,
        "generated_title": input.title,
        "agent_name": "grok-build-plan",
        "sandbox_profile": "off",
        "reasoning_effort": "high"
    });
    let history: Vec<String> = turns
        .iter()
        .map(|event| {
            let row = if event.role == EventRole::User {
                json!({ "type": "user", "content": [{ "type": "text", "text": event.text }] })
            } else {
                json!({ "type": "assistant", "content": event.text, "model_id": model })
            };
            serde_json::to_string(&row).unwrap_or_default()
        })
        .collect();
    GrokSession {
        summary: serde_json::to_string_pretty(&summary).unwrap_or_default(),
        history: format!("{}\n", history.join("\n")),
    }
}

/// CodeBuddy project folder name: every non-alphanumeric run becomes one dash.
pub fn codebuddy_project_slug(cwd: &str) -> String {
    let lower = cwd.to_lowercase();
    let mut out = String::new();
    let mut dash = false;
    for c in lower.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c);
        } else {
            dash = true;
        }
    }
    out
}

/// omp folder name: cwd relative to home, separators as dashes, leading dash.
pub fn omp_project_slug(cwd: &str, home: &str) -> String {
    fn norm(p: &str) -> String {
        p.replace('\\', "/").trim_end_matches('/').to_string()
    }
    let dir = norm(cwd);
    let base = norm(home);
    let dir_lower = dir.to_lowercase();
    let base_lower = base.to_lowercase();
    let rel: String = if dir_lower.starts_with(&format!("{base_lower}/")) {
        dir.get(base.len() + 1..)
            .map(|s| s.to_string())
            .unwrap_or_default()
    } else {
        let bytes = dir.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'/'
        {
            dir[3..].to_string()
        } else {
            dir.to_string()
        }
    };
    let parts: Vec<String> = rel
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|part| {
            part.chars()
                .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') { '-' } else { c })
                .collect::<String>()
        })
        .collect();
    format!("-{}", parts.join("-"))
}

/// `default = "grok-4.7"` in `~/.grok/config.toml`.
pub fn parse_grok_default_model(config: &str) -> Option<String> {
    let re = Regex::new(r#"(?m)^\s*default\s*=\s*"([^"]+)""#).ok()?;
    Some(re.captures(config)?.get(1)?.as_str().to_string())
}

// ------------------------------------------------------------ carry planning

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CarryFile {
    pub path: PathBuf,
    pub content: String,
}

/// Pure carry plan: files to write + CLI argv + the handle to store. No disk I/O.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CarryPlan {
    pub engine: String,
    pub args: Vec<String>,
    pub handle: String,
    pub files: Vec<CarryFile>,
    pub cleanup_paths: Vec<PathBuf>,
}

/// Plan native import for `codebuddy` (`--resume <uuid>`).
pub fn plan_carry_codebuddy(
    cwd: &str,
    title: &str,
    events: &[TranscriptEvent],
    home: &Path,
    id: &str,
    now: i64,
) -> CarryPlan {
    let input = NativeSessionInput {
        id: id.to_string(),
        title: title.to_string(),
        cwd: cwd.to_string(),
        events: events.to_vec(),
    };
    let dir = home
        .join(".codebuddy")
        .join("projects")
        .join(codebuddy_project_slug(cwd));
    let file = dir.join(format!("{id}.jsonl"));
    CarryPlan {
        engine: "codebuddy".into(),
        args: vec!["--resume".into(), id.into()],
        handle: id.to_string(),
        files: vec![CarryFile {
            content: render_codebuddy_session(&input, now),
            path: file.clone(),
        }],
        cleanup_paths: vec![file],
    }
}

/// Plan native import for `omp` (spawn argv `-r <id>` as in `session-carry.ts`).
pub fn plan_carry_omp(
    cwd: &str,
    title: &str,
    events: &[TranscriptEvent],
    home: &Path,
    model: Option<&OmpModel>,
    id: &str,
    now_iso: &str,
    now_ms: i64,
) -> CarryPlan {
    let input = NativeSessionInput {
        id: id.to_string(),
        title: title.to_string(),
        cwd: cwd.to_string(),
        events: events.to_vec(),
    };
    let dir = home
        .join(".omp")
        .join("agent")
        .join("sessions")
        .join(omp_project_slug(cwd, &home.to_string_lossy()));
    let stamp: String = now_iso.chars().map(|c| if c == ':' || c == '.' { '-' } else { c }).collect();
    let file = dir.join(format!("{stamp}_{id}.jsonl"));
    CarryPlan {
        engine: "omp".into(),
        args: vec!["-r".into(), id.into()],
        handle: id.to_string(),
        files: vec![CarryFile {
            content: render_omp_session(&input, model, now_iso, now_ms),
            path: file.clone(),
        }],
        cleanup_paths: vec![file],
    }
}

/// Plan native import for `grok` (spawn argv `-r <id>`).
pub fn plan_carry_grok(
    cwd: &str,
    title: &str,
    events: &[TranscriptEvent],
    home: &Path,
    model: &str,
    id: &str,
    now_iso: &str,
) -> CarryPlan {
    let input = NativeSessionInput {
        id: id.to_string(),
        title: title.to_string(),
        cwd: cwd.to_string(),
        events: events.to_vec(),
    };
    let dir = home
        .join(".grok")
        .join("sessions")
        .join(grok_session_dir(cwd))
        .join(id);
    let rendered = render_grok_session(&input, model, &home.to_string_lossy(), now_iso);
    CarryPlan {
        engine: "grok".into(),
        args: vec!["-r".into(), id.into()],
        handle: id.to_string(),
        files: vec![
            CarryFile {
                path: dir.join("summary.json"),
                content: rendered.summary,
            },
            CarryFile {
                path: dir.join("chat_history.jsonl"),
                content: rendered.history,
            },
        ],
        cleanup_paths: vec![dir],
    }
}

/// Plan native import for `opencode`: writes the import JSON to `work_dir`, then
/// the host runs `opencode session import --directory <cwd> <file>`.
pub fn plan_carry_opencode(
    cwd: &str,
    title: &str,
    events: &[TranscriptEvent],
    work_dir: &Path,
    model: &OpencodeModel,
    id: &str,
    now: i64,
) -> CarryPlan {
    let input = OpencodeImportInput {
        id: id.to_string(),
        title: title.to_string(),
        cwd: cwd.to_string(),
        events: events.to_vec(),
        model: model.clone(),
        now,
    };
    let file = work_dir.join("opencode-import.json");
    CarryPlan {
        engine: "opencode".into(),
        args: vec!["--session".into(), id.into()],
        handle: id.to_string(),
        files: vec![CarryFile {
            content: render_opencode_session(&input),
            path: file.clone(),
        }],
        cleanup_paths: vec![file],
    }
}

pub fn fresh_session_id() -> String {
    Uuid::new_v4().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("pq-session-adapters-{tag}-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn max_transcript_limit_is_8_mib() {
        assert_eq!(MAX_TRANSCRIPT_BYTES, 8 * 1024 * 1024);
        let dir = fixture_dir("cap");
        let big = dir.join("big.jsonl");
        let f = std::fs::File::create(&big).unwrap();
        f.set_len(MAX_TRANSCRIPT_BYTES as u64 + 1).unwrap();
        drop(f);
        assert!(read_capped(&big).is_none(), "file over 8 MiB must be rejected");
        let small = dir.join("small.jsonl");
        std::fs::write(&small, "ok").unwrap();
        assert_eq!(read_capped(&small).as_deref(), Some("ok"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn transcript_parsers_on_synthetic_fixtures() {
        // opencode export fixture
        let opencode = json!({
            "info": { "id": "ses_1" },
            "messages": [
                { "type": "user", "text": "Napraw żółć" },
                { "type": "idle" },
                { "type": "assistant", "content": [{ "type": "text", "text": "Gotowe" }] },
                { "type": "tool", "name": "bash", "state": { "status": "error" } },
                { "type": "assistant", "content": [], "error": { "message": "429 Too Many Requests" } }
            ]
        });
        let t = opencode_transcript(&opencode);
        assert_eq!(t.status, AdapterStatus::Ok);
        assert_eq!(t.events.len(), 3);
        assert_eq!(t.events[0].text, "Napraw żółć");
        assert_eq!(t.events[1].role, EventRole::Assistant);
        assert!(t.events[2].failed);
        assert_eq!(t.error.as_deref(), Some("429 Too Many Requests"));

        let bad = opencode_transcript(&json!({ "info": {} }));
        assert_eq!(bad.status, AdapterStatus::SchemaUnknown);
        assert_eq!(bad.reason.as_deref(), Some("brak messages[]"));

        // omp jsonl fixture
        let omp_fixture = [
            r#"{"type":"title","title":"T"}"#,
            r#"{"type":"session","id":"s1"}"#,
            r#"{"type":"message","message":{"role":"user","content":[{"type":"text","text":"Hej"}]}}"#,
            r#"{"type":"message","message":{"role":"assistant","content":[{"type":"text","text":"Odpowiedź"}]}}"#,
            r#"{"type":"message","message":{"role":"toolResult","isError":true,"toolName":"read"}}"#,
            "not json",
        ]
        .join("\n");
        let omp = omp_transcript(&omp_fixture);
        // one malformed line => degraded, events preserved
        assert_eq!(omp.status, AdapterStatus::Degraded);
        assert_eq!(omp.events.len(), 3);
        assert!(omp.events[2].failed);
        assert!(omp.reason.unwrap().contains("pominięto 1"));

        // codebuddy jsonl fixture
        let cb_fixture = [
            r#"{"type":"session-meta","id":"m"}"#,
            r#"{"type":"ai-title","aiTitle":"T"}"#,
            r#"{"type":"message","role":"user","content":[{"type":"input_text","text":"Prośba"}]}"#,
            r#"{"type":"message","role":"assistant","content":"Odpowiedź"}"#,
            r#"{"type":"function_call_result","name":"edit","output":{"isError":true}}"#,
            r#"{"type":"reasoning","text":"x"}"#,
        ]
        .join("\n");
        let cb = codebuddy_transcript(&cb_fixture);
        assert_eq!(cb.status, AdapterStatus::Ok);
        assert_eq!(cb.events.len(), 3);
        assert_eq!(cb.events[0].role, EventRole::User);
        assert_eq!(cb.events[1].text, "Odpowiedź");
        assert!(cb.events[2].failed);
    }

    #[test]
    fn read_transcript_from_temp_home_and_degraded_engines() {
        let home = fixture_dir("home");
        let dir = home.join(".codebuddy").join("projects").join("proj");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("handle-123.jsonl"),
            "{\"type\":\"message\",\"role\":\"user\",\"content\":\"Cześć\"}\n",
        )
        .unwrap();
        let req = TranscriptRequest {
            cwd: "C:/repo".into(),
            handle: Some("handle-123".into()),
            target: None,
            home: Some(home.clone()),
        };
        let t = read_transcript("codebuddy", &req);
        assert_eq!(t.status, AdapterStatus::Ok);
        assert_eq!(t.events.len(), 1);
        assert_eq!(t.events[0].text, "Cześć");

        // Unknown engine -> degraded with clear reason.
        let deg = read_transcript("claude", &req);
        assert_eq!(deg.status, AdapterStatus::Degraded);
        assert_eq!(deg.reason.as_deref(), Some("silnik bez adaptera"));

        // Missing handle.
        let none = read_transcript(
            "omp",
            &TranscriptRequest { handle: None, ..req.clone() },
        );
        assert_eq!(none.status, AdapterStatus::Empty);

        // Missing session file -> empty, not crash.
        let missing = read_transcript(
            "omp",
            &TranscriptRequest {
                handle: Some("nope".into()),
                ..req.clone()
            },
        );
        assert_eq!(missing.status, AdapterStatus::Empty);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn pi_transcript_reads_real_jsonl_shape_by_cwd_and_handle() {
        let home = fixture_dir("pi");
        let dir = home
            .join(".pi")
            .join("agent")
            .join("sessions")
            .join("--C--Users-Jan-proj--");
        std::fs::create_dir_all(&dir).unwrap();
        let id = "01a2bdcd-51e5-7637-b2ce-8b40ff769d41";
        let fixture = [
            format!("{{\"type\":\"session\",\"version\":3,\"id\":\"{id}\",\"cwd\":\"C:\\\\Users\\\\Jan\\\\proj\"}}"),
            r#"{"type":"model_change","provider":"openrouter","modelId":"m"}"#.to_string(),
            r#"{"type":"message","message":{"role":"user","content":[{"type":"text","text":"Napraw żółć"}]}}"#.to_string(),
            r#"{"type":"message","message":{"role":"assistant","content":[{"type":"thinking","thinking":"sekret"},{"type":"toolCall","name":"bash"},{"type":"text","text":"Gotowe"}]}}"#.to_string(),
            r#"{"type":"message","message":{"role":"toolResult","toolName":"bash","isError":true,"content":[{"type":"text","text":"boom"}]}}"#.to_string(),
        ]
        .join("\n");
        std::fs::write(dir.join(format!("2026-12-28T17-57-59-397Z_{id}.jsonl")), fixture).unwrap();
        // by cwd (no handle yet in pqTERM for Pi)
        let req = TranscriptRequest {
            cwd: "C:\\Users\\Jan\\proj".into(),
            handle: None,
            target: None,
            home: Some(home.clone()),
        };
        let t = read_transcript("pi", &req);
        assert_eq!(t.status, AdapterStatus::Ok);
        assert_eq!(t.handle.as_deref(), Some(id));
        assert_eq!(t.events.len(), 3);
        assert_eq!(t.events[0].text, "Napraw żółć");
        assert_eq!(t.events[1].role, EventRole::Assistant);
        assert_eq!(t.events[1].text, "Gotowe");
        assert!(t.events[2].failed);
        // by handle
        let by_handle = read_transcript(
            "pi",
            &TranscriptRequest {
                handle: Some(id.into()),
                ..req.clone()
            },
        );
        assert_eq!(by_handle.handle.as_deref(), Some(id));
        assert_eq!(by_handle.events.len(), 3);
        // unknown cwd -> empty, never a crash
        let none = read_transcript(
            "pi",
            &TranscriptRequest { cwd: "D:/nope".into(), ..req },
        );
        assert_eq!(none.status, AdapterStatus::Empty);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn opencode_models_and_render_shape() {
        let models = parse_opencode_models("other/model-x\nopencode/big-pickle\nfoo/bar/baz\n");
        let m = models.unwrap();
        assert_eq!(m.provider_id, "opencode");
        assert_eq!(m.id, "big-pickle");
        assert!(parse_opencode_models("brak modeli\n").is_none());

        let events = vec![
            TranscriptEvent::user("Zrób to"),
            TranscriptEvent { role: EventRole::Tool, text: "bash — błąd".into(), failed: true },
            TranscriptEvent::assistant("Zrobione"),
        ];
        let json_text = render_opencode_session(&OpencodeImportInput {
            id: format!("ses_{}", "a".repeat(26)),
            title: "Tytuł".into(),
            cwd: "C:/repo".into(),
            events,
            model: m,
            now: 1000,
        });
        let v: Value = serde_json::from_str(&json_text).unwrap();
        assert_eq!(v["messages"].as_array().unwrap().len(), 2);
        assert_eq!(v["info"]["title"], "Tytuł");
        assert_eq!(v["info"]["location"]["directory"], "C:/repo");
    }

    #[test]
    fn native_slugs_and_renderers_are_pure() {
        assert_eq!(
            codebuddy_project_slug("C:\\Users\\Jan\\Moje Repo!"),
            "c-users-jan-moje-repo"
        );
        assert_eq!(
            omp_project_slug("C:\\Users\\Jan\\proj", "C:\\Users\\Jan"),
            "-proj"
        );
        assert_eq!(omp_project_slug("C:/x/y", "D:/home"), "-x-y");
        assert_eq!(grok_session_dir("C:\\a b"), "C%3A%2Fa%20b");

        let model = parse_omp_default_model("modelRoles:\n  default: anthropic/claude-sonnet:high\n").unwrap();
        assert_eq!(model.provider, "anthropic");
        assert_eq!(model.model, "claude-sonnet");
        assert!(parse_omp_default_model("modelRoles:\n  default: bad\n").is_none());
        assert_eq!(
            parse_grok_default_model("default = \"grok-4.7\"\n").as_deref(),
            Some("grok-4.7")
        );

        let input = NativeSessionInput {
            id: "id-1".into(),
            title: "Migracja".into(),
            cwd: "C:/repo".into(),
            events: vec![
                TranscriptEvent::user("Prośba"),
                TranscriptEvent::assistant("Odpowiedź"),
            ],
        };
        let cb = render_codebuddy_session(&input, 42);
        let parsed = codebuddy_transcript(&cb);
        assert_eq!(parsed.status, AdapterStatus::Ok);
        assert_eq!(parsed.events.len(), 2);

        let omp = render_omp_session(&input, Some(&OmpModel { provider: "anthropic".into(), model: "m".into() }), "2026-01-01T00:00:00.000Z", 42);
        let parsed_omp = omp_transcript(&omp);
        assert_eq!(parsed_omp.status, AdapterStatus::Ok);
        assert_eq!(parsed_omp.events.len(), 2);

        let grok = render_grok_session(&input, "grok-4.7", "C:\\Users\\Jan", "2026-01-01T00:00:00.000Z");
        let summary: Value = serde_json::from_str(&grok.summary).unwrap();
        assert_eq!(summary["num_messages"], 2);
        assert_eq!(grok.history.trim().lines().count(), 2);
    }

    #[test]
    fn carry_plans_only_name_paths_under_temp_home() {
        let home = fixture_dir("carry");
        let events = vec![TranscriptEvent::user("Hej"), TranscriptEvent::assistant("Cześć")];
        let cb = plan_carry_codebuddy("C:\\repo", "T", &events, &home, "cb-id", 1);
        assert_eq!(cb.args, vec!["--resume".to_string(), "cb-id".to_string()]);
        assert!(cb.files[0].path.starts_with(&home));
        assert!(!cb.files[0].path.exists(), "plan must not write files");

        let omp = plan_carry_omp("C:\\repo", "T", &events, &home, None, "omp-id", "2026-01-01T00:00:00.000Z", 42);
        assert_eq!(omp.args[0], "-r");
        assert!(omp.files[0].path.starts_with(&home));

        let grok = plan_carry_grok("C:\\repo", "T", &events, &home, "grok-4.7", "g-id", "2026-01-01T00:00:00.000Z");
        assert_eq!(grok.args[0], "-r");
        assert_eq!(grok.files.len(), 2);

        let model = OpencodeModel { id: "big".into(), provider_id: "opencode".into() };
        let oc = plan_carry_opencode("C:\\repo", "T", &events, &home, &model, &format!("ses_{}", "b".repeat(26)), 99);
        assert_eq!(oc.args[0], "--session");
        assert!(oc.files[0].path.starts_with(&home));
        let _ = std::fs::remove_dir_all(&home);
    }
}
