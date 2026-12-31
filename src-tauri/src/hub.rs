//! Canonical Session Hub wiring for `src-tauri`: live PTY capture (`pty_fallback`),
//! quota detection, native transcript ingestion, handoff carry (Level 1) and the
//! universal checkpoint + bracketed-paste handoff (Level 2).

use crate::cmd::{emit_state, Pq};
use crate::engines::spec_by_id;
use crate::handle_capture::capture_codebuddy_handle;
use crate::shared::millis;
use pq_core::engines::EngineId;
use pq_core::session_adapters::{
    parse_grok_default_model, parse_omp_default_model, parse_opencode_models,
    plan_carry_codebuddy, plan_carry_grok, plan_carry_omp, plan_carry_opencode, read_transcript,
    OpencodeModel, TranscriptEvent, TranscriptRequest,
};
use pq_core::sessions::{
    clean_pty_chunk, plan_path_for, Brief, EventRole, NewEvent, SegmentSource, SessionStore,
};
use serde::Serialize;
use std::path::{Path, PathBuf};
use tauri::Manager as _;
use std::sync::MutexGuard;
use std::time::Duration;

pub const QUOTA_COOLDOWN_MS: i64 = 60_000;
const PENDING_CAP: usize = 64 * 1024;
const PENDING_FLUSH_AT: usize = 8 * 1024;

#[derive(Debug, Clone)]
pub struct PaneContext {
    pub workspace_id: String,
    pub cwd: String,
    pub ws_title: String,
    pub title: String,
    pub title_locked: Option<bool>,
    pub engine: Option<EngineId>,
    pub session_id: Option<String>,
    pub session_handle: Option<String>,
    pub model: Option<String>,
    pub mode: pq_core::store::AgentMode,
}

pub fn pane_context(pq: &Pq, pane_id: &str) -> Option<PaneContext> {
    let g = pq.state.lock().unwrap_or_else(|e| e.into_inner());
    for ws in &g.workspaces {
        if let Some(p) = ws.panes.iter().find(|p| p.id == pane_id) {
            return Some(PaneContext {
                workspace_id: ws.id.clone(),
                cwd: ws.cwd.clone(),
                ws_title: ws.title.clone(),
                title: p.title.clone(),
                title_locked: p.title_locked,
                engine: p.engine,
                session_id: p.session_id.clone(),
                session_handle: p.session_handle.clone(),
                model: p.model.clone(),
                mode: p.mode,
            });
        }
    }
    None
}

pub fn provider_resolved_path(pq: &Pq, engine: EngineId) -> Option<String> {
    let g = pq.state.lock().unwrap_or_else(|e| e.into_inner());
    g.providers
        .iter()
        .find(|p| p.id == engine.as_str())
        .and_then(|p| p.resolved_path.clone())
}

pub fn provider_available(pq: &Pq, engine: EngineId) -> bool {
    let g = pq.state.lock().unwrap_or_else(|e| e.into_inner());
    match g.providers.iter().find(|p| p.id == engine.as_str()) {
        Some(p) => p.installed || p.resolved_path.is_some(),
        None => engine.is_raw_shell(),
    }
}

pub fn launch_target(pq: &Pq, engine: EngineId) -> String {
    provider_resolved_path(pq, engine).unwrap_or_else(|| spec_by_id(engine).binaries[0].to_string())
}

pub fn store(pq: &Pq) -> MutexGuard<'_, SessionStore> {
    pq.sessions.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------- thread/segment setup

/// Ensure the pane's `session_id` is a thread in this workspace (create id when
/// missing). Returns the thread id.
pub fn ensure_pane_thread(pq: &Pq, ctx: &PaneContext) -> Result<String, String> {
    let thread_id = ctx
        .session_id
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let title = if ctx.title.trim().is_empty() {
        "Sesja"
    } else {
        &ctx.title
    };
    let s = store(pq);
    s.ensure_thread(&ctx.workspace_id, &ctx.cwd, &thread_id, title)?;
    Ok(thread_id)
}

/// Persist a freshly minted `session_id` on the pane (when it had none).
pub fn set_pane_session_id(pq: &Pq, pane_id: &str, thread_id: &str) {
    let snap = {
        let mut g = pq.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut changed = false;
        for ws in g.workspaces.iter_mut() {
            for p in ws.panes.iter_mut() {
                if p.id == pane_id && p.session_id.as_deref() != Some(thread_id) {
                    p.session_id = Some(thread_id.to_string());
                    changed = true;
                }
            }
        }
        if changed {
            Some(g.clone())
        } else {
            None
        }
    };
    if let Some(snap) = snap {
        let _ = emit_state(&pq.app, &snap);
    }
}

fn readable_source(engine: EngineId) -> bool {
    matches!(
        engine,
        EngineId::Opencode | EngineId::Omp | EngineId::Codebuddy | EngineId::Pi
    )
}

/// Start a new segment for `pane_id` under `thread_id` and reset capture buffers.
pub fn start_pane_session(
    pq: &Pq,
    pane_id: &str,
    ctx: &PaneContext,
    thread_id: &str,
    engine: EngineId,
    handle: Option<&str>,
) -> Result<String, String> {
    let source = if readable_source(engine) {
        SegmentSource::Native
    } else {
        SegmentSource::PtyFallback
    };
    let seg = {
        let s = store(pq);
        let seg = s.start_segment(thread_id, Some(pane_id), engine.as_str(), handle, source)?;
        let _ = s.set_active_engine(&ctx.workspace_id, thread_id, engine.as_str());
        seg
    };
    pq.active_segments
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(pane_id.to_string(), seg.id.clone());
    pq.pending_pty
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(pane_id);
    pq.user_lines
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(pane_id);
    // 0 = no user input yet in this segment; `record_input` updates the real time.
    pq.last_input_at
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(pane_id.to_string(), 0);
    Ok(seg.id)
}

/// Set `PQ_AGENT_MODE` on a spawn env map. Never touches `PQ_MODE` (dev/prod).
pub fn apply_mode_env(
    env: &mut std::collections::HashMap<String, String>,
    mode: pq_core::store::AgentMode,
) {
    env.insert(
        pq_core::modes::PQ_AGENT_MODE_ENV.to_string(),
        pq_core::modes::mode_env_value(mode).to_string(),
    );
}

pub fn pane_browser_access(pq: &Pq, pane_id: &str) -> pq_core::store::BrowserAccess {
    let g = pq.state.lock().unwrap_or_else(|e| e.into_inner());
    g.workspaces
        .iter()
        .flat_map(|w| w.panes.iter())
        .find(|p| p.id == pane_id)
        .map(|p| p.browser_access)
        .unwrap_or_default()
}

pub fn pane_mode(pq: &Pq, pane_id: &str) -> pq_core::store::AgentMode {
    let g = pq.state.lock().unwrap_or_else(|e| e.into_inner());
    g.workspaces
        .iter()
        .flat_map(|w| w.panes.iter())
        .find(|p| p.id == pane_id)
        .map(|p| p.mode)
        .unwrap_or_default()
}

pub fn pane_orchestrator(pq: &Pq, pane_id: &str) -> bool {
    let g = pq.state.lock().unwrap_or_else(|e| e.into_inner());
    g.workspaces
        .iter()
        .flat_map(|w| w.panes.iter())
        .find(|p| p.id == pane_id)
        .map(|p| p.orchestrator)
        .unwrap_or(false)
}

pub fn pane_orchestrator_max_rounds(pq: &Pq, pane_id: &str) -> u32 {
    let g = pq.state.lock().unwrap_or_else(|e| e.into_inner());
    g.workspaces
        .iter()
        .flat_map(|w| w.panes.iter())
        .find(|p| p.id == pane_id)
        .map(|p| p.orchestrator_max_rounds)
        .unwrap_or(pq_core::brain::BRAIN_DEFAULT_MAX_ROUNDS)
}

/// Prompt for `mode` in this pane, using the workspace cwd and `ui.planDir`.
pub fn prompt_for_pane(pq: &Pq, pane_id: &str, mode: pq_core::store::AgentMode) -> Option<String> {
    let ctx = pane_context(pq, pane_id)?;
    let custom = pq
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .ui
        .plan_dir
        .clone();
    Some(pq_core::modes::mode_prompt(mode, &ctx.cwd, custom.as_deref()))
}

/// Write a prompt through bracketed paste and restore `last_input_at`, so our
/// own paste is never mistaken for the user typing.
pub fn write_prompt(pq: &Pq, pane_id: &str, prompt: &str) -> bool {
    let prev = pq
        .last_input_at
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(pane_id)
        .copied()
        .unwrap_or(0);
    let ok = pq.pty.write(pane_id, &pq_core::modes::bracketed_paste(prompt));
    if ok {
        pq.last_input_at
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(pane_id.to_string(), prev);
    }
    ok
}

/// Send a bracketed paste and submit it with a SEPARATE `\r` after `delay_ms`.
/// OpenCode/Kilo-style TUIs ignore a `\r` glued to the paste-end marker.
/// Restores `last_input_at`, so our own paste is never mistaken for typing.
pub async fn send_paste_submit(pq: &Pq, pane_id: &str, text: &str, delay_ms: u64) -> bool {
    let prev = pq
        .last_input_at
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(pane_id)
        .copied()
        .unwrap_or(0);
    let clean = text.replace("\x1b[201~", "");
    let paste = format!("\x1b[200~{clean}\x1b[201~");
    if !pq.pty.write(pane_id, &paste) {
        return false;
    }
    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
    let ok = pq.pty.write(pane_id, "\r");
    if ok {
        pq.last_input_at
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(pane_id.to_string(), prev);
    }
    ok
}

/// Save a prompt copy to `%TEMP%\pq-mode\<pane_id>.md` when injection is unsafe.
pub fn save_prompt_file(pane_id: &str, prompt: &str) -> Option<String> {
    let safe: String = pane_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let dir = std::env::temp_dir().join("pq-mode");
    if std::fs::create_dir_all(&dir).is_err() {
        return None;
    }
    let file = dir.join(format!("{safe}.md"));
    std::fs::write(&file, prompt.as_bytes()).ok()?;
    Some(file.to_string_lossy().to_string())
}

#[cfg(test)]
mod mode_env_tests {
    use super::*;
    use crate::shared::AgentMode;

    #[test]
    fn agent_mode_env_never_touches_pq_mode_and_keeps_yolo() {
        let mut env = crate::resolve::yolo_env(EngineId::Hermes);
        env.insert("PQ_MODE".into(), "dev".into());
        env.insert("EXTRA".into(), "1".into());
        apply_mode_env(&mut env, AgentMode::Plan);
        assert_eq!(env.get("PQ_AGENT_MODE").map(String::as_str), Some("plan"));
        assert_eq!(env.get("PQ_MODE").map(String::as_str), Some("dev"));
        assert_eq!(env.get("HERMES_ACCEPT_HOOKS").map(String::as_str), Some("1"));
        apply_mode_env(&mut env, AgentMode::Build);
        assert_eq!(env.get("PQ_AGENT_MODE").map(String::as_str), Some("build"));
        assert_eq!(env.get("PQ_MODE").map(String::as_str), Some("dev"));
        assert!(!env.keys().any(|k| k == "PQ_PLAN_MODE"));
        let dsh = crate::resolve::yolo_env(EngineId::Dsh);
        assert_eq!(dsh.get("DSH_PERMISSION_MODE").map(String::as_str), Some("danger-full-access"));
    }
}

// ---------------------------------------------------------------- live capture

fn append_event(
    pq: &Pq,
    thread_id: &str,
    segment_id: Option<&str>,
    engine: &str,
    role: EventRole,
    text: &str,
    failed: bool,
    source: &str,
    dedup_key: Option<&str>,
) {
    let s = store(pq);
    if let Err(e) = s.append_event(&NewEvent {
        thread_id,
        segment_id,
        engine,
        role,
        text,
        failed,
        source,
        dedup_key,
    }) {
        eprintln!("pq: session event append failed: {e}");
    }
}

/// Save the buffered assistant output as one `pty_fallback` event.
pub fn flush_pending_pty(pq: &Pq, pane_id: &str) {
    let chunk = pq
        .pending_pty
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(pane_id)
        .unwrap_or_default();
    let text = chunk.trim().to_string();
    if text.is_empty() {
        return;
    }
    let Some(ctx) = pane_context(pq, pane_id) else {
        return;
    };
    let (Some(engine), Some(thread_id)) = (ctx.engine, ctx.session_id.clone()) else {
        return;
    };
    if engine.is_raw_shell() {
        return;
    }
    let seg = pq
        .active_segments
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(pane_id)
        .cloned();
    append_event(
        pq,
        &thread_id,
        seg.as_deref(),
        engine.as_str(),
        EventRole::Assistant,
        &text,
        false,
        "pty_fallback",
        None,
    );
}

/// PTY input hook: track last keystroke time and collect submitted user lines.
pub fn record_input(pq: &Pq, pane_id: &str, data: &str) {
    let now = millis();
    pq.last_input_at
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(pane_id.to_string(), now);
    if pq
        .switching_panes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(pane_id)
    {
        return;
    }
    let Some(ctx) = pane_context(pq, pane_id) else {
        return;
    };
    let Some(engine) = ctx.engine else {
        return;
    };
    if engine.is_raw_shell() {
        return;
    }
    let mut line = pq
        .user_lines
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(pane_id)
        .unwrap_or_default();
    let mut submit = false;
    let mut chars = data.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.peek().copied() {
                // CSI / bracketed-paste marker (`\x1b[200~`, `\x1b[201~`) or arrows
                Some('[') => {
                    chars.next();
                    for n in chars.by_ref() {
                        if ('\x40'..='\x7e').contains(&n) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(n) = chars.next() {
                        if n == '\x07' {
                            break;
                        }
                        if n == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            },
            '\r' | '\n' => submit = true,
            '\u{7f}' | '\u{8}' => {
                line.pop();
            }
            c if (c as u32) < 0x20 => {}
            c => {
                line.push(c);
                if line.chars().count() > 4000 {
                    let excess = line.chars().count() - 4000;
                    let cut = line
                        .char_indices()
                        .nth(excess)
                        .map(|(i, _)| i)
                        .unwrap_or(0);
                    line.drain(..cut);
                }
            }
        }
    }
    if submit {
        flush_pending_pty(pq, pane_id);
        let text = line.trim().to_string();
        line.clear();
        if !text.is_empty() {
            if let Some(thread_id) = ctx.session_id.clone() {
                let seg = pq
                    .active_segments
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(pane_id)
                    .cloned();
                append_event(
                    pq,
                    &thread_id,
                    seg.as_deref(),
                    engine.as_str(),
                    EventRole::User,
                    &text,
                    false,
                    "pty_fallback",
                    None,
                );
            }
        }
    } else if !line.is_empty() {
        pq.user_lines
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(pane_id.to_string(), line);
    }
}

/// PTY output hook: buffer cleaned assistant output, detect quota limits and emit
/// `pane:quota` (60 s cooldown per pane).
pub fn record_output(pq: &Pq, pane_id: &str, data: &str) {
    let Some(ctx) = pane_context(pq, pane_id) else {
        return;
    };
    let Some(engine) = ctx.engine else {
        return;
    };
    if engine.is_raw_shell() {
        return;
    }
    let clean = clean_pty_chunk(data);
    if clean.trim().is_empty() {
        return;
    }
    let switching = pq
        .switching_panes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(pane_id);
    let tail = if switching {
        // still watch for quota during a handoff, but do not capture output
        clean.clone()
    } else {
        let mut map = pq.pending_pty.lock().unwrap_or_else(|e| e.into_inner());
        let buf = map.entry(pane_id.to_string()).or_default();
        buf.push_str(&clean);
        if buf.len() > PENDING_CAP {
            let excess = buf.len() - PENDING_CAP;
            let mut start = excess;
            while start < buf.len() && !buf.is_char_boundary(start) {
                start += 1;
            }
            let drained: String = buf.drain(..start).collect();
            let _ = drained;
        }
        let mut start = buf.len().saturating_sub(4096);
        while start < buf.len() && !buf.is_char_boundary(start) {
            start += 1;
        }
        buf[start..].to_string()
    };
    if let Some(signal) = pq_core::quota::detect_quota_limit(&tail) {
        let now = millis();
        let mut last = pq.last_quota_at.lock().unwrap_or_else(|e| e.into_inner());
        let fresh = last
            .get(pane_id)
            .map(|t| now - *t >= QUOTA_COOLDOWN_MS)
            .unwrap_or(true);
        if fresh {
            last.insert(pane_id.to_string(), now);
            drop(last);
            let payload = serde_json::json!({
                "paneId": pane_id,
                "workspaceId": ctx.workspace_id,
                "engine": engine.as_str(),
                "signal": signal,
            });
            if let Err(e) = tauri::Emitter::emit(&pq.app, "pane:quota", payload) {
                eprintln!("pq: emit pane:quota failed: {e}");
            }
        }
    }
    if !switching {
        let len = pq
            .pending_pty
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(pane_id)
            .map(|s| s.len())
            .unwrap_or(0);
        if len >= PENDING_FLUSH_AT {
            flush_pending_pty(pq, pane_id);
        }
    }
}

fn append_native_transcript(
    pq: &Pq,
    ctx: &PaneContext,
    pane_id: &str,
    thread_id: &str,
    segment_id: Option<&str>,
) -> Option<String> {
    let engine = ctx.engine?;
    if !readable_source(engine) {
        return None;
    }
    let mut candidates: Vec<String> = Vec::new();
    if let Some(h) = ctx.session_handle.clone().filter(|h| !h.trim().is_empty()) {
        candidates.push(h);
    }
    if engine == EngineId::Codebuddy {
        if let Some(pid) = pq.pty.pid_of(pane_id) {
            if let Some(h) = crate::handle_capture::codebuddy_trace_handle(pid, &crate::env::home_dir())
            {
                if !candidates.contains(&h) {
                    candidates.push(h);
                }
            }
        }
    }
    // no handle: CodeBuddy can still publish a registry entry for this pid
    if candidates.is_empty() {
        if let Some(pid) = pq.pty.pid_of(pane_id) {
            if let Some(h) = capture_codebuddy_handle(pid, &ctx.cwd, 0, &crate::env::home_dir()) {
                candidates.push(h);
            }
        }
    }
    // Pi has no handle in pqTERM yet: the adapter locates the newest session
    // file for this cwd (its JSONL keeps the cwd in the header).
    if candidates.is_empty() && engine == EngineId::Pi {
        candidates.push(String::new());
    }
    for handle in candidates {
        let req = TranscriptRequest {
            cwd: ctx.cwd.clone(),
            handle: if handle.trim().is_empty() { None } else { Some(handle.clone()) },
            target: provider_resolved_path(pq, engine),
            home: None,
        };
        let transcript = read_transcript(engine.as_str(), &req);
        if transcript.events.is_empty() {
            continue;
        }
        let used = transcript
            .handle
            .clone()
            .filter(|h| !h.trim().is_empty())
            .unwrap_or(handle);
        let dedup_key = if used.trim().is_empty() { engine.as_str() } else { used.as_str() };
        for (i, ev) in transcript.events.iter().enumerate() {
            let dedup = format!("native:{dedup_key}:{i}");
            append_event(
                pq,
                thread_id,
                segment_id,
                engine.as_str(),
                ev.role,
                &ev.text,
                ev.failed,
                "native",
                Some(&dedup),
            );
        }
        let seg = pq
            .active_segments
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(pane_id)
            .cloned();
        if let Some(seg) = seg {
            if !used.trim().is_empty() {
                let _ = store(pq).update_segment_handle(&seg, Some(&used));
            }
        }
        return if used.trim().is_empty() { None } else { Some(used) };
    }
    None
}

/// PTY exit hook: flush fallback buffer, ingest a native transcript when available,
/// close the active segment and clear per-pane buffers.
pub fn record_exit(pq: &Pq, pane_id: &str, code: i32, intentional: bool) {
    if intentional {
        // switch/close already finalized or will finalize; only clear per-pane buffers
        let seg = pq
            .active_segments
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(pane_id);
        if let Some(seg) = seg {
            let _ = store(pq).end_segment(&seg, "closed");
        }
        pq.pending_pty
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(pane_id);
        pq.user_lines
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(pane_id);
        return;
    }
    let ctx = pane_context(pq, pane_id);
    flush_pending_pty(pq, pane_id);
    if let Some(ctx) = &ctx {
        if let Some(thread_id) = ctx.session_id.clone() {
            let seg = pq
                .active_segments
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(pane_id)
                .cloned();
            if let Some(handle) = append_native_transcript(pq, ctx, pane_id, &thread_id, seg.as_deref())
            {
                // remember the handle that actually produced turns
                if ctx.session_handle.as_deref() != Some(handle.as_str()) {
                    let snap = {
                        let mut g = pq.state.lock().unwrap_or_else(|e| e.into_inner());
                        for ws in g.workspaces.iter_mut() {
                            for p in ws.panes.iter_mut() {
                                if p.id == pane_id {
                                    p.session_handle = Some(handle.clone());
                                }
                            }
                        }
                        g.clone()
                    };
                    let _ = emit_state(&pq.app, &snap);
                }
            }
        }
    }
    let seg = pq
        .active_segments
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(pane_id);
    if let Some(seg) = seg {
        let reason = if code == 0 {
            "exit".to_string()
        } else {
            format!("exit:{code}")
        };
        let _ = store(pq).end_segment(&seg, &reason);
    }
    pq.pending_pty
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(pane_id);
    pq.user_lines
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(pane_id);
}

/// Background CodeBuddy handle capture: poll ~10 s after spawn (never blocks start).
pub fn spawn_handle_capture(app: tauri::AppHandle, pane_id: String, since: i64) {
    tauri::async_runtime::spawn(async move {
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let Some(pq) = app.try_state::<Pq>() else {
                return;
            };
            let Some(ctx) = pane_context(&pq, &pane_id) else {
                return;
            };
            if ctx.engine != Some(EngineId::Codebuddy) || ctx.session_handle.is_some() {
                return;
            }
            if !pq.pty.is_alive(&pane_id) {
                return;
            }
            let Some(pid) = pq.pty.pid_of(&pane_id) else {
                return;
            };
            let cwd = ctx.cwd.clone();
            let home = crate::env::home_dir();
            let found = tauri::async_runtime::spawn_blocking(move || {
                capture_codebuddy_handle(pid, &cwd, since - 5000, &home)
            })
            .await
            .ok()
            .flatten();
            if let Some(handle) = found {
                if !pq.pty.is_alive(&pane_id) {
                    return;
                }
                {
                    let mut g = pq.state.lock().unwrap_or_else(|e| e.into_inner());
                    for ws in g.workspaces.iter_mut() {
                        for p in ws.panes.iter_mut() {
                            if p.id == pane_id && p.engine == Some(EngineId::Codebuddy) {
                                p.session_handle = Some(handle.clone());
                            }
                        }
                    }
                    let snap = g.clone();
                    drop(g);
                    let _ = emit_state(&pq.app, &snap);
                }
                let seg = pq
                    .active_segments
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&pane_id)
                    .cloned();
                if let Some(seg) = seg {
                    let _ = store(&pq).update_segment_handle(&seg, Some(&handle));
                }
                return;
            }
        }
    });
}

// ---------------------------------------------------------------- checkpoint / plan / git

pub fn checkpoint_root() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            pq_core::env::user_data_dir()
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| pq_core::env::user_data_dir())
        });
    base.join(pq_core::env::profile_dir_name()).join("sessions")
}

pub fn ensure_plan_file(cwd: &str, thread_id: &str, title: &str) -> String {
    let path = plan_path_for(cwd, thread_id);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if !path.exists() {
        let content = format!(
            "# Plan — {title}\n\nWątek: `{thread_id}`\n\n- [ ] Cel\n- [ ] Kroki\n- [ ] Weryfikacja\n"
        );
        if let Err(e) = std::fs::write(&path, content) {
            eprintln!("pq: plan write failed: {e}");
        }
    }
    path.to_string_lossy().into_owned()
}

pub fn write_checkpoint(
    pq: &Pq,
    ctx: &PaneContext,
    thread_id: &str,
    source_engine: EngineId,
    handle: Option<&str>,
    git_changes: &[String],
    quota_recent: bool,
    plan_path: &str,
) -> Result<String, String> {
    let (title, goal, recent) = {
        let s = store(pq);
        let thread = s.get_thread(&ctx.workspace_id, thread_id)?;
        let brief = s.get_brief(thread_id)?;
        let events = s.recent_events(thread_id, 12)?;
        (
            thread.map(|t| t.title).unwrap_or_else(|| ctx.title.clone()),
            brief.map(|b| b.goal).unwrap_or_default(),
            events,
        )
    };
    let dir = checkpoint_root().join(thread_id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("checkpoint.md");
    let mut out = String::new();
    out.push_str(&format!(
        "<!-- pq-checkpoint v1\nsession: {thread_id}\nengine: {}\nhandle: {}\ncwd: {}\nwritten: {}\n-->\n\n",
        source_engine.as_str(),
        handle.unwrap_or("none"),
        ctx.cwd,
        millis()
    ));
    out.push_str(&format!("# Checkpoint — {title}\n\n"));
    out.push_str(&format!("Silnik źródłowy: `{}`. Silnik docelowy: wybrany w pqTERM.\n\n", source_engine.as_str()));
    out.push_str("## Cel\n\n");
    out.push_str(if goal.trim().is_empty() { "_(brak w briefie)_\n" } else { goal.trim() });
    out.push_str("\n\n");
    if quota_recent {
        out.push_str("## Limit / błąd\n\nWykryto limit modelu lub quota — rozmowa przeniesiona przed przerwaniem pracy.\n\n");
    }
    let last_user = recent
        .iter()
        .rev()
        .find(|e| e.role == EventRole::User && !e.text.trim().is_empty());
    let last_assistant = recent
        .iter()
        .rev()
        .find(|e| e.role == EventRole::Assistant && !e.text.trim().is_empty());
    out.push_str("## Ostatnia prośba użytkownika\n\n");
    out.push_str(
        &last_user
            .map(|e| clip(&e.text.replace('\n', " "), 800))
            .unwrap_or_else(|| "_(brak w transkrypcie)_".to_string()),
    );
    out.push_str("\n\n## Ostatnia odpowiedź\n\n");
    out.push_str(
        &last_assistant
            .map(|e| clip(&e.text, 1200))
            .unwrap_or_else(|| "_(brak w transkrypcie)_".to_string()),
    );
    out.push_str("\n\n## Błędy narzędzi\n\n");
    let failed: Vec<String> = recent
        .iter()
        .filter(|e| e.role == EventRole::Tool && e.failed)
        .rev()
        .take(5)
        .map(|e| format!("- {}", clip(e.text.trim(), 200)))
        .collect();
    if failed.is_empty() {
        out.push_str("_(brak)_\n");
    } else {
        out.push_str(&failed.join("\n"));
        out.push('\n');
    }
    out.push_str("\n## Zmiany w repo (git status)\n\nWspólne dla całego workspace.\n\n```text\n");
    if git_changes.is_empty() {
        out.push_str("(czysto)\n");
    } else {
        for line in git_changes.iter().take(40) {
            out.push_str(line.trim_end());
            out.push('\n');
        }
    }
    out.push_str("```\n");
    out.push_str("\n## Pliki kontekstu\n\n");
    out.push_str(&format!("- plan: `{plan_path}`\n"));
    out.push_str(&format!("- checkpoint: `{}`\n", path.to_string_lossy()));
    out.push_str("- pełna historia: tabela `events` w `sessions.sqlite`\n");
    std::fs::write(&path, out.as_bytes()).map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

fn clip(text: &str, max: usize) -> String {
    let t = text.trim();
    if t.chars().count() > max {
        let mut s: String = t.chars().take(max).collect();
        s.push('…');
        s
    } else {
        t.to_string()
    }
}

/// `git status --porcelain --untracked-files=no`: timeout 5 s, hidden window,
/// max 40 lines, never throws.
pub fn repo_changes(cwd: &str) -> Vec<String> {
    match run_command_timeout("git", &["status", "--porcelain", "--untracked-files=no"], Some(cwd), 5000, false) {
        Ok(stdout) => stdout
            .split('\n')
            .map(|l| l.trim_end().to_string())
            .filter(|l| !l.trim().is_empty())
            .take(40)
            .collect(),
        Err(_) => Vec::new(),
    }
}

fn run_command_timeout(
    program: &str,
    args: &[&str],
    cwd: Option<&str>,
    timeout_ms: u64,
    no_color: bool,
) -> Result<String, String> {
    use std::io::Read as _;
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(c) = cwd {
        cmd.current_dir(c);
    }
    if no_color {
        cmd.env("NO_COLOR", "1");
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let stdout = child.stdout.take();
    let reader = std::thread::spawn(move || -> Vec<u8> {
        let mut buf = Vec::new();
        if let Some(out) = stdout {
            let _ = out.take(2 * 1024 * 1024).read_to_end(&mut buf);
        }
        buf
    });
    let deadline = std::time::Instant::now() + Duration::from_millis(timeout_ms);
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
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    let bytes = reader.join().unwrap_or_default();
    match status {
        Some(s) if s.success() => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Some(s) => Err(format!("{program} exited with {s}")),
        None => Err(format!("{program}: timeout")),
    }
}

// ---------------------------------------------------------------- Level 1 carry (pure plans)

pub struct CarryOutcome {
    pub args: Vec<String>,
    pub handle: String,
    pub cleanup_files: Vec<PathBuf>,
    pub opencode_delete: Option<(String, String, String)>, // target, cwd, session id
}

/// Apply a pure carry plan to disk (creating files only for the chosen target CLI).
fn write_carry_files(files: &[pq_core::session_adapters::CarryFile]) -> bool {
    for f in files {
        if let Some(parent) = f.path.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                eprintln!("pq: carry dir failed: {e}");
                return false;
            }
        }
        if let Err(e) = std::fs::write(&f.path, f.content.as_bytes()) {
            eprintln!("pq: carry write failed: {e}");
            return false;
        }
    }
    true
}

pub fn cleanup_carry(outcome: &CarryOutcome) {
    for p in &outcome.cleanup_files {
        if p.is_dir() {
            let _ = std::fs::remove_dir_all(p);
        } else {
            let _ = std::fs::remove_file(p);
        }
    }
    if let Some((target, cwd, id)) = &outcome.opencode_delete {
        let _ = run_command_timeout(target, &["session", "delete", id], Some(cwd), 15000, true);
    }
}

/// Level 1: native import for opencode / omp / codebuddy / grok. Returns `None`
/// (→ Level 2 handoff) when the target has no usable model or import fails.
pub fn try_level1_carry(
    target: EngineId,
    target_path: &str,
    cwd: &str,
    title: &str,
    session_dir: &Path,
    events: &[TranscriptEvent],
) -> Option<CarryOutcome> {
    if events.is_empty() {
        return None;
    }
    let home = crate::env::home_dir();
    let now = millis();
    let now_iso = format!("{now}");
    let uuid = uuid::Uuid::new_v4();
    match target {
        EngineId::Codebuddy => {
            let id = uuid.to_string();
            let plan = plan_carry_codebuddy(cwd, title, events, &home, &id, now);
            if !write_carry_files(&plan.files) {
                return None;
            }
            Some(CarryOutcome {
                args: plan.args,
                handle: plan.handle,
                cleanup_files: plan.cleanup_paths,
                opencode_delete: None,
            })
        }
        EngineId::Omp => {
            let cfg = std::fs::read_to_string(home.join(".omp").join("agent").join("config.yml")).ok()?;
            let model = parse_omp_default_model(&cfg)?;
            let id = uuid.to_string();
            let plan = plan_carry_omp(cwd, title, events, &home, Some(&model), &id, &now_iso, now);
            if !write_carry_files(&plan.files) {
                return None;
            }
            Some(CarryOutcome {
                args: plan.args,
                handle: plan.handle,
                cleanup_files: plan.cleanup_paths,
                opencode_delete: None,
            })
        }
        EngineId::Grok => {
            let cfg = std::fs::read_to_string(home.join(".grok").join("config.toml")).ok()?;
            let model = parse_grok_default_model(&cfg)?;
            let id = uuid.to_string();
            let plan = plan_carry_grok(cwd, title, events, &home, &model, &id, &now_iso);
            if !write_carry_files(&plan.files) {
                return None;
            }
            Some(CarryOutcome {
                args: plan.args,
                handle: plan.handle,
                cleanup_files: plan.cleanup_paths,
                opencode_delete: None,
            })
        }
        EngineId::Opencode => {
            let models_out =
                run_command_timeout(target_path, &["models"], Some(cwd), 15000, true).ok()?;
            let model: OpencodeModel = parse_opencode_models(&models_out)?;
            let short: String = uuid.simple().to_string().chars().take(26).collect();
            let id = format!("ses_{short}");
            let plan = plan_carry_opencode(cwd, title, events, session_dir, &model, &id, now);
            if !write_carry_files(&plan.files) {
                return None;
            }
            let file = &plan.files[0].path;
            let import = run_command_timeout(
                target_path,
                &[
                    "session",
                    "import",
                    "--directory",
                    cwd,
                    &file.to_string_lossy(),
                ],
                Some(cwd),
                30000,
                true,
            );
            let ok = import.ok().is_some_and(|out| {
                let marker = "Imported session:";
                out.split_once(marker)
                    .map(|(_, rest)| rest.split_whitespace().next() == Some(id.as_str()))
                    .unwrap_or(false)
            });
            if !ok {
                let _ = std::fs::remove_file(file);
                if let Some(parent) = file.parent() {
                    let _ = parent;
                }
                return None;
            }
            Some(CarryOutcome {
                args: plan.args,
                handle: plan.handle,
                cleanup_files: plan.cleanup_paths,
                opencode_delete: Some((target_path.to_string(), cwd.to_string(), id)),
            })
        }
        _ => None,
    }
}

// ---------------------------------------------------------------- spawn helpers

pub fn spawn_engine_for_pane(
    pq: &Pq,
    workspace_id: &str,
    cwd: &str,
    pane_id: &str,
    engine: EngineId,
    extra_args: &[String],
    cols: u16,
    rows: u16,
) -> bool {
    let spec = spec_by_id(engine);
    let target = launch_target(pq, engine);
    let mut args: Vec<String> = spec.args.iter().map(|s| s.to_string()).collect();
    args.extend(extra_args.iter().cloned());
    let lt = crate::resolve::resolve_launch(engine, &target, &args);
    crate::trust::trust_workspace(cwd);
    let mut env = crate::resolve::sanitize_env(&crate::resolve::yolo_env(engine));
    let (slot, mode) = {
        let g = pq.state.lock().unwrap_or_else(|e| e.into_inner());
        match g
            .workspaces
            .iter()
            .find(|w| w.id == workspace_id)
            .and_then(|w| w.panes.iter().position(|p| p.id == pane_id))
        {
            Some(i) => {
                let ws = g.workspaces.iter().find(|w| w.id == workspace_id).unwrap();
                ((i + 1) as u32, ws.panes[i].mode)
            }
            None => (0, pq_core::store::AgentMode::Build),
        }
    };
    apply_mode_env(&mut env, mode);
    if slot > 0 {
        env.insert("PQ_SLOT".into(), slot.to_string());
    }
    crate::agent_bridge::inject_bridge_env(pq, pane_id, slot, mode, &mut env);
    let _ = pq.sync.register_session(pane_id);
    let ok = pq.pty.spawn(
        pane_id,
        &lt.spawn_file,
        &lt.args,
        cwd,
        env,
        crate::pty::PtySize2d {
            cols: cols.max(20),
            rows: rows.max(5),
            cols_px: 0,
            rows_px: 0,
        },
        engine.as_str(),
        workspace_id,
        "",
    );
    if ok {
        pq.pty.set_meta(pane_id, engine.as_str(), workspace_id);
    }
    ok
}

pub fn update_pane_after_switch(
    pq: &Pq,
    workspace_id: &str,
    pane_id: &str,
    engine: Option<EngineId>,
    session_id: Option<&str>,
    parent_session_id: Option<&str>,
    session_handle: Option<&str>,
    title: &str,
) -> Result<(), String> {
    let snap = {
        let mut g = pq.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(ws) = g.workspaces.iter_mut().find(|w| w.id == workspace_id) else {
            return Err("brak workspace".to_string());
        };
        let Some(p) = ws.panes.iter_mut().find(|p| p.id == pane_id) else {
            return Err("nie ma takiego pane".to_string());
        };
        p.engine = engine;
        if let Some(sid) = session_id {
            p.session_id = Some(sid.to_string());
        }
        if let Some(pid) = parent_session_id {
            p.parent_session_id = Some(pid.to_string());
        }
        p.session_handle = session_handle.map(|s| s.to_string());
        p.model = None;
        if engine.is_some() {
            p.title = title.to_string();
        } else {
            p.title = "idle".to_string();
        }
        pq_core::store::touch_workspace(ws);
        g.clone()
    };
    emit_state(&pq.app, &snap)
}

/// Before stopping a pane for a CLI update: flush capture, ingest a native
/// transcript and close the segment (thread_id and history stay intact).
pub fn finalize_pane_for_stop(pq: &Pq, pane_id: &str) {
    flush_pending_pty(pq, pane_id);
    if let Some(ctx) = pane_context(pq, pane_id) {
        if let Some(thread_id) = ctx.session_id.clone() {
            let seg = pq
                .active_segments
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(pane_id)
                .cloned();
            if let Some(handle) =
                append_native_transcript(pq, &ctx, pane_id, &thread_id, seg.as_deref())
            {
                if ctx.session_handle.as_deref() != Some(handle.as_str()) {
                    let snap = {
                        let mut g = pq.state.lock().unwrap_or_else(|e| e.into_inner());
                        for ws in g.workspaces.iter_mut() {
                            for p in ws.panes.iter_mut() {
                                if p.id == pane_id {
                                    p.session_handle = Some(handle.clone());
                                }
                            }
                        }
                        g.clone()
                    };
                    let _ = emit_state(&pq.app, &snap);
                }
            }
        }
    }
    let seg = pq
        .active_segments
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(pane_id);
    if let Some(seg) = seg {
        let _ = store(pq).end_segment(&seg, "update_stop");
    }
    pq.pending_pty
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(pane_id);
    pq.user_lines
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(pane_id);
}

/// Re-open a pane stopped for a CLI update under the same `thread_id` (non-shell).
pub fn resume_pane_after_update(pq: &Pq, pane_id: &str, cols: u16, rows: u16) -> bool {
    let Some(ctx) = pane_context(pq, pane_id) else {
        return false;
    };
    let Some(engine) = ctx.engine else {
        return false;
    };
    if engine.is_raw_shell() || pq.pty.is_alive(pane_id) {
        return false;
    }
    let Ok(thread_id) = ensure_pane_thread(pq, &ctx) else {
        return false;
    };
    let handle = ctx.session_handle.clone();
    let mut extra: Vec<String> = Vec::new();
    if let Some(h) = handle.as_deref() {
        if let Some(flags) = crate::resume::resume_flag(engine, h) {
            extra.extend(flags);
        }
    }
    if !spawn_engine_for_pane(
        pq,
        &ctx.workspace_id,
        &ctx.cwd,
        pane_id,
        engine,
        &extra,
        cols,
        rows,
    ) {
        return false;
    }
    let mut ctx2 = ctx.clone();
    ctx2.session_id = Some(thread_id.clone());
    if let Err(e) = start_pane_session(pq, pane_id, &ctx2, &thread_id, engine, handle.as_deref()) {
        eprintln!("pq: resume segment start failed: {e}");
    }
    if engine == EngineId::Codebuddy {
        spawn_handle_capture(pq.app.clone(), pane_id.to_string(), millis());
    }
    // Plan mode: the UI shows the pending-prompt bar (no standalone paste).
    true
}

// ---------------------------------------------------------------- wait for prompt + handoff

async fn wait_for_prompt_async(pq: &Pq, pane_id: &str, timeout_ms: u64) -> bool {
    let start = std::time::Instant::now();
    let mut first_at: Option<std::time::Instant> = None;
    let mut last_seq: i64 = -1;
    let mut quiet_since = std::time::Instant::now();
    while (start.elapsed().as_millis() as u64) < timeout_ms {
        if !pq.pty.is_alive(pane_id) {
            return false;
        }
        let seq = pq.pty.describe(pane_id).map(|i| i.seq as i64).unwrap_or(0);
        if seq != last_seq {
            last_seq = seq;
            if seq > 0 {
                let now = std::time::Instant::now();
                if first_at.is_none() {
                    first_at = Some(now);
                }
                quiet_since = now;
            }
        }
        // TUIs (OpenCode/Kilo/Pi) keep animating their status line, so a
        // "quiet" heuristic never fires. First output + a short settle is enough.
        let _ = quiet_since;
        if first_at.is_some_and(|first| {
            std::time::Instant::now().duration_since(first) >= Duration::from_millis(1500)
        }) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
    first_at.is_some()
}

pub fn quota_recent(pq: &Pq, pane_id: &str) -> bool {
    let now = millis();
    pq.last_quota_at
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(pane_id)
        .map(|t| now - *t <= QUOTA_COOLDOWN_MS)
        .unwrap_or(false)
}

fn map_events_to_transcript(events: &[pq_core::sessions::Event]) -> Vec<TranscriptEvent> {
    events
        .iter()
        .map(|e| TranscriptEvent {
            role: e.role,
            text: e.text.clone(),
            failed: e.failed,
        })
        .collect()
}

/// Result of `panes_switch_engine` (TS `{ ok, checkpoint, reason? }`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchEngineResult {
    pub ok: bool,
    pub checkpoint: Option<String>,
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turns: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handoff_file: Option<String>,
}

impl SwitchEngineResult {
    fn fail(reason: impl Into<String>, checkpoint: Option<String>) -> Self {
        Self {
            ok: false,
            checkpoint,
            reason: Some(reason.into()),
            transport: None,
            turns: None,
            handoff_file: None,
        }
    }
    fn ok(checkpoint: Option<String>, reason: Option<String>) -> Self {
        Self {
            ok: true,
            checkpoint,
            reason,
            transport: None,
            turns: None,
            handoff_file: None,
        }
    }
    fn with_transport(
        checkpoint: Option<String>,
        reason: Option<String>,
        transport: Option<&str>,
        turns: Option<usize>,
        handoff_file: Option<String>,
    ) -> Self {
        Self {
            ok: true,
            checkpoint,
            reason,
            transport: transport.map(str::to_string),
            turns,
            handoff_file,
        }
    }
}

/// Saved handoff brief for a thread: `<LOCALAPPDATA>/<profile>/sessions/<thread>/handoff-latest.md`.
pub fn handoff_path(thread_id: &str) -> PathBuf {
    checkpoint_root().join(thread_id).join("handoff-latest.md")
}

fn save_handoff_file(thread_id: &str, text: &str) -> Option<String> {
    let path = handoff_path(thread_id);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match std::fs::write(&path, text.as_bytes()) {
        Ok(()) => Some(path.to_string_lossy().to_string()),
        Err(e) => {
            eprintln!("pq: handoff save failed: {e}");
            None
        }
    }
}

/// Re-paste the saved handoff brief for this pane's thread (fallback when the
/// automatic paste did not land or the user typed first).
pub async fn repaste_handoff(pq: &Pq, pane_id: &str) -> Result<bool, String> {
    let ctx = pane_context(pq, pane_id).ok_or_else(|| "nie ma takiego pane".to_string())?;
    let thread_id = ctx
        .session_id
        .clone()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "to okno nie ma zapisanej sesji".to_string())?;
    let path = handoff_path(&thread_id);
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("brak zapisanego briefu ({}): {e}", path.display()))?;
    if ctx.engine.map(|e| e.is_raw_shell()).unwrap_or(true) {
        return Ok(false);
    }
    if !pq.pty.is_alive(pane_id) {
        return Err("sesja CLI nie działa".to_string());
    }
    Ok(send_paste_submit(pq, pane_id, &text, 250).await)
}

const PLAN_BRIEF_HEADER: &str = "## Tryb Plan (obowiązuje w tej sesji)\nPracuj wyłącznie w trybie Plan — tylko odczyt, bez edycji plików i bez zmieniających stan poleceń. Plany zapisuj wyłącznie w katalogu planów.\n\n";

/// Markers for the panes_switch_engine payload struct live in `cmd.rs`.
pub async fn switch_engine(
    pq: &Pq,
    payload: &crate::cmd::SwitchEnginePayload,
) -> SwitchEngineResult {
    let pane_id = payload.pane_id.clone();
    let workspace_id = payload.workspace_id.clone();
    let target = payload.engine;
    let with_context = payload.with_context;

    let Some(first) = pane_context(pq, &pane_id) else {
        return SwitchEngineResult::fail("nie ma takiego pane", None);
    };
    if first.workspace_id != workspace_id {
        return SwitchEngineResult::fail("nie ma takiego pane", None);
    }
    let Some(source_engine) = first.engine else {
        return SwitchEngineResult::fail("okno jest puste — uruchom silnik z pickera", None);
    };
    let pane_mode = first.mode;
    if source_engine == target {
        return SwitchEngineResult::fail("to CLI już działa w tym oknie", None);
    }
    if !provider_available(pq, target) {
        return SwitchEngineResult::fail("silnik niezainstalowany", None);
    }
    {
        let mut sw = pq.switching_panes.lock().unwrap_or_else(|e| e.into_inner());
        if sw.contains(&pane_id) {
            return SwitchEngineResult::fail("przełączanie tego okna już trwa", None);
        }
        sw.insert(pane_id.clone());
    }
    struct Guard<'a> {
        pq: &'a Pq,
        pane_id: String,
    }
    impl Drop for Guard<'_> {
        fn drop(&mut self) {
            self.pq
                .switching_panes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&self.pane_id);
        }
    }
    let _guard = Guard { pq, pane_id: pane_id.clone() };

    let target_spec = spec_by_id(target);
    let next_title = if first.title_locked.unwrap_or(false)
        || (!first.title.trim().is_empty() && first.title != spec_by_id(source_engine).name)
    {
        first.title.clone()
    } else {
        target_spec.name.to_string()
    };

    // old PTY geometry survives the switch spawn
    let (cols, rows) = pq
        .pty
        .describe(&pane_id)
        .map(|i| (i.cols, i.rows))
        .unwrap_or((80, 24));

    // ---- clean swap (new session in the same workspace)
    if !with_context {
        flush_pending_pty(pq, &pane_id);
        let old_thread = first.session_id.clone();
        let old_seg = pq
            .active_segments
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&pane_id);
        if let Some(seg) = old_seg {
            let _ = store(pq).end_segment(&seg, "switch");
        }
        let new_thread = match store(pq).create_thread(&workspace_id, &first.cwd, &next_title) {
            Ok(t) => t.id,
            Err(e) => return SwitchEngineResult::fail(format!("nie udało się utworzyć wątku: {e}"), None),
        };
        pq.pty.kill_pane(&pane_id);
        let ok = spawn_engine_for_pane(pq, &workspace_id, &first.cwd, &pane_id, target, &[], cols, rows);
        if !ok {
            let _ = update_pane_after_switch(
                pq, &workspace_id, &pane_id, None, Some(&new_thread),
                old_thread.as_deref(), None, "idle",
            );
            return SwitchEngineResult::fail(
                "nowy CLI nie wystartował — stare CLI zostało zatrzymane",
                None,
            );
        }
        let mut ctx2 = first.clone();
        ctx2.engine = Some(target);
        if let Err(e) = start_pane_session(pq, &pane_id, &ctx2, &new_thread, target, None) {
            eprintln!("pq: start segment failed: {e}");
        }
        if let Err(e) = update_pane_after_switch(
            pq,
            &workspace_id,
            &pane_id,
            Some(target),
            Some(&new_thread),
            old_thread.as_deref(),
            None,
            &next_title,
        ) {
            eprintln!("pq: pane update failed: {e}");
        }
        if target == EngineId::Codebuddy {
            spawn_handle_capture(pq.app.clone(), pane_id.clone(), millis());
        }
        return SwitchEngineResult::with_transport(None, None, Some("clean"), Some(0), None);
    }

    // ---- with context: same thread_id
    let thread_id = first
        .session_id
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    if let Err(e) = store(pq).ensure_thread(&workspace_id, &first.cwd, &thread_id, &next_title) {
        return SwitchEngineResult::fail(format!("nie udało się otworzyć wątku: {e}"), None);
    }
    flush_pending_pty(pq, &pane_id);
    let old_seg = pq
        .active_segments
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&pane_id)
        .cloned();
    // try to pull the native transcript before the source CLI dies
    let mut handle_used = first.session_handle.clone();
    if readable_source(source_engine) {
        let ctx_for_read = first.clone();
        let pane_for_read = pane_id.clone();
        let tid = thread_id.clone();
        let app_for_read = pq.app.clone();
        if let Ok(Some(h)) = tauri::async_runtime::spawn_blocking(move || {
            let st = app_for_read.try_state::<Pq>()?;
            append_native_transcript(&st, &ctx_for_read, &pane_for_read, &tid, old_seg.as_deref())
        })
        .await
        {
            handle_used = Some(h);
        }
    }
    // pause capture: the checkpoint/collect below must see a frozen conversation
    let events: Vec<pq_core::sessions::Event> =
        match store(pq).recent_events(&thread_id, 400) {
            Ok(ev) => ev,
            Err(e) => {
                return SwitchEngineResult::fail(format!("nie udało się odczytać historii: {e}"), None)
            }
        };
    let turns = events
        .iter()
        .filter(|e| {
            matches!(e.role, EventRole::User | EventRole::Assistant) && !e.text.trim().is_empty()
        })
        .count();
    let git_changes = {
        let cwd = first.cwd.clone();
        tauri::async_runtime::spawn_blocking(move || repo_changes(&cwd))
            .await
            .unwrap_or_default()
    };
    let plan_path = ensure_plan_file(&first.cwd, &thread_id, &next_title);
    let _ = store(pq).record_plan(&thread_id, &plan_path);
    let recent_quota = quota_recent(pq, &pane_id);
    let checkpoint = match write_checkpoint(
        pq,
        &first,
        &thread_id,
        source_engine,
        handle_used.as_deref(),
        &git_changes,
        recent_quota,
        &plan_path,
    ) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("pq: checkpoint write failed: {e}");
            String::new()
        }
    };
    let checkpoint_opt = if checkpoint.is_empty() { None } else { Some(checkpoint.clone()) };

    // Level 1: native carry (before the old CLI dies; failure costs nothing)
    let transcript_events = map_events_to_transcript(&events);
    let level1_input = {
        let target_path = launch_target(pq, target);
        let cwd = first.cwd.clone();
        let title = next_title.clone();
        let session_dir = PathBuf::from(&checkpoint)
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| checkpoint_root().join(&thread_id));
        let events = transcript_events.clone();
        move || -> Option<CarryOutcome> {
            try_level1_carry(target, &target_path, &cwd, &title, &session_dir, &events)
        }
    };
    let carried: Option<CarryOutcome> =
        tauri::async_runtime::spawn_blocking(level1_input).await.ok().flatten();

    // pane may have changed while we awaited the CLI/import
    let again = pane_context(pq, &pane_id);
    let still_same = again
        .as_ref()
        .is_some_and(|c| c.workspace_id == workspace_id && c.engine == Some(source_engine));
    if !still_same {
        if let Some(c) = &carried {
            cleanup_carry(c);
        }
        return SwitchEngineResult::fail("silnik zmienił się w trakcie przełączania", checkpoint_opt);
    }

    // close the old segment before killing its PTY
    let old_seg = pq
        .active_segments
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&pane_id);
    if let Some(seg) = old_seg {
        let reason = if recent_quota { "limit" } else { "switch" };
        let _ = store(pq).end_segment(&seg, reason);
    }
    pq.pending_pty
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&pane_id);
    pq.user_lines
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&pane_id);

    pq.pty.kill_pane(&pane_id);
    let carry_args = carried.as_ref().map(|c| c.args.clone()).unwrap_or_default();
    let ok = spawn_engine_for_pane(
        pq,
        &workspace_id,
        &first.cwd,
        &pane_id,
        target,
        &carry_args,
        cols,
        rows,
    );
    if !ok {
        if let Some(c) = &carried {
            cleanup_carry(c);
        }
        let _ = update_pane_after_switch(
            pq,
            &workspace_id,
            &pane_id,
            None,
            Some(&thread_id),
            first.session_id.as_deref(),
            None,
            "idle",
        );
        return SwitchEngineResult::fail(
            "nowy CLI nie wystartował — stare CLI zostało zatrzymane",
            checkpoint_opt,
        );
    }
    let imported_handle = carried.as_ref().map(|c| c.handle.clone());
    let seg_ok = {
        let mut ctx2 = first.clone();
        ctx2.engine = Some(target);
        start_pane_session(
            pq,
            &pane_id,
            &ctx2,
            &thread_id,
            target,
            imported_handle.as_deref(),
        )
    };
    if let Err(e) = seg_ok {
        eprintln!("pq: start segment failed: {e}");
    }
    let spawn_at = millis();
    if let Err(e) = update_pane_after_switch(
        pq,
        &workspace_id,
        &pane_id,
        Some(target),
        Some(&thread_id),
        first.session_id.as_deref(),
        imported_handle.as_deref(),
        &next_title,
    ) {
        eprintln!("pq: pane update failed: {e}");
    }
    if target == EngineId::Codebuddy {
        spawn_handle_capture(pq.app.clone(), pane_id.clone(), spawn_at);
    }

    // Level 1 imported the conversation natively: no seed paste needed
    if imported_handle.is_some() {
        return SwitchEngineResult::with_transport(
            checkpoint_opt,
            Some(format!(
                "rozmowa przeniesiona natywnie do {} — {} tur (Plan: prompt dołączy do pierwszej wiadomości)",
                target_spec.name, turns
            )),
            Some("native"),
            Some(turns),
            None,
        );
    }
    if events.is_empty() {
        return SwitchEngineResult::with_transport(
            Some(checkpoint.clone()),
            Some(format!(
                "Brak zapisanej rozmowy do przeniesienia — otwarto czyste {}",
                target_spec.name
            )),
            Some("none"),
            Some(0),
            None,
        );
    }
    if target.is_raw_shell() {
        return SwitchEngineResult::with_transport(
            checkpoint_opt,
            Some(format!(
                "powłoka nie przyjmuje seeda — kontekst: {}",
                checkpoint
            )),
            Some("none"),
            Some(turns),
            None,
        );
    }
    let base_brief = {
        let paths_block_len = format!("\nCheckpoint: `{checkpoint}`\nPlan: `{plan_path}`\n").chars().count();
        let budget = 4000usize.saturating_sub(paths_block_len + 260).max(500);
        let s = store(pq);
        s.build_handoff_brief(&thread_id, target.as_str(), &git_changes, budget)
            .unwrap_or_else(|e| {
                format!("# Handoff\n\nCel: kontynuuj zadanie. (brief: {e})\n")
            })
    };
    let plan_header = if pane_mode == pq_core::store::AgentMode::Plan {
        PLAN_BRIEF_HEADER
    } else {
        ""
    };
    let seed_text = format!(
        "{}{}\nPrzejmujesz zadanie po `{}`. Przeczytaj checkpoint i plan, sprawdź `git status` i kontynuuj bez powtarzania pracy.\n\nCheckpoint: `{}`\nPlan: `{}`\n",
        plan_header,
        base_brief.trim_end(),
        source_engine.as_str(),
        checkpoint,
        plan_path
    );
    let handoff_file = save_handoff_file(&thread_id, &seed_text);
    let ready = wait_for_prompt_async(pq, &pane_id, 25_000).await;
    let after = pane_context(pq, &pane_id);
    let still_target = after
        .as_ref()
        .is_some_and(|c| c.engine == Some(target) && c.session_id.as_deref() == Some(thread_id.as_str()));
    if !still_target {
        return SwitchEngineResult::with_transport(
            checkpoint_opt,
            Some("pane zmienił się w trakcie — seed pominięty".to_string()),
            Some("none"),
            Some(turns),
            None,
        );
    }
    if pq
        .last_input_at
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&pane_id)
        .copied()
        .unwrap_or(0)
        > spawn_at
    {
        return SwitchEngineResult::with_transport(
            checkpoint_opt,
            Some(format!(
                "wpisałeś już tekst — seed pominięty, kontekst: {}",
                checkpoint
            )),
            Some("none"),
            Some(turns),
            handoff_file,
        );
    }
    if !ready {
        return SwitchEngineResult::with_transport(
            checkpoint_opt,
            Some(format!(
                "CLI nie odpowiedział w 25 s — brief zapisany, użyj „Wklej brief ponownie”"
            )),
            Some("none"),
            Some(turns),
            handoff_file,
        );
    }
    // Bracketed paste, then a SEPARATE `\r` after 250 ms (OpenCode/Kilo TUIs
    // ignore an Enter glued to the paste end marker).
    let pasted = send_paste_submit(pq, &pane_id, &seed_text, 250).await;
    SwitchEngineResult::with_transport(
        checkpoint_opt,
        Some(if pasted {
            format!(
                "kontekst wklejony do {} — {} tur (brief), checkpoint: {}",
                target_spec.name, turns, checkpoint
            )
        } else {
            format!(
                "nie udało się wkleić briefu do {} — użyj „Wklej brief ponownie”",
                target_spec.name
            )
        }),
        Some(if pasted { "brief" } else { "none" }),
        Some(turns),
        handoff_file,
    )
}

// ---------------------------------------------------------------- memory/brief helpers

pub fn list_threads(pq: &Pq, workspace_id: &str) -> Result<Vec<pq_core::sessions::Thread>, String> {
    store(pq).list_threads(workspace_id)
}

pub fn ensure_workspace_thread(
    pq: &Pq,
    workspace_id: &str,
    thread_id: &str,
) -> Result<Option<pq_core::sessions::Thread>, String> {
    store(pq).get_thread(workspace_id, thread_id)
}

pub fn brief_for(pq: &Pq, workspace_id: &str, thread_id: &str) -> Result<Option<Brief>, String> {
    if ensure_workspace_thread(pq, workspace_id, thread_id)?.is_none() {
        return Ok(None);
    }
    store(pq).get_brief(thread_id)
}

pub fn search_events(
    pq: &Pq,
    workspace_id: &str,
    thread_id: &str,
    query: &str,
    limit: usize,
) -> Result<Vec<pq_core::sessions::Event>, String> {
    store(pq).search_events(workspace_id, thread_id, query, limit)
}

pub fn window_events(
    pq: &Pq,
    workspace_id: &str,
    thread_id: &str,
    event_id: i64,
    radius: usize,
) -> Result<Vec<pq_core::sessions::Event>, String> {
    store(pq).window_events(workspace_id, thread_id, event_id, radius)
}

