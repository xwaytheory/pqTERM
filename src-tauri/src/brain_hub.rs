//! WebOrchestrator "brain" exchange: send one message to the active AI web chat,
//! wait for the stable reply, parse the directive, update the loop safety state
//! and emit `brain:changed`.

use crate::browser_cdp::BrowserBackend;
use crate::browser_hub::BrowserHub;
use pq_core::brain::{
    clamp_max_rounds, detect_brain_site, parse_brain_directive, submit_chord, worker_reminder,
    BrainDirective, BrainLoopState, BrainSite, LoopDecision, BRAIN_DEFAULT_MAX_ROUNDS,
};
use pq_core::browser::BrowserLock;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::Emitter;

pub const BRAIN_DEFAULT_TIMEOUT_MS: u64 = 120_000;
const BRAIN_MAX_TIMEOUT_MS: u64 = 300_000;
const BRAIN_POLL_MS: u64 = 700;
const BRAIN_STABLE_READS: u32 = 3;
const BRAIN_SETTLE_MS: u64 = 80;

#[derive(Debug, Clone)]
pub struct BrainError {
    pub status: u16,
    pub message: String,
}

impl BrainError {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
}

impl fmt::Display for BrainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct BrainTiming {
    pub poll_ms: u64,
    pub stable_reads: u32,
    pub settle_ms: u64,
}

const DEFAULT_TIMING: BrainTiming = BrainTiming {
    poll_ms: BRAIN_POLL_MS,
    stable_reads: BRAIN_STABLE_READS,
    settle_ms: BRAIN_SETTLE_MS,
};

fn site_name(site: BrainSite) -> &'static str {
    match site {
        BrainSite::AiStudio => "aistudio",
        BrainSite::ChatGpt => "chatgpt",
        BrainSite::Claude => "claude",
        BrainSite::Gemini => "gemini",
        BrainSite::Generic => "generic",
    }
}

/// JS probe returning `{ inputFound, isGenerating, count, lastText }` for a site.
/// `__SITE__` is replaced with the JSON string site name. Safe on missing
/// selectors (always falls back to the last visible editable / main text).
const PROBE_JS: &str = r#"(() => {
  const site = __SITE__;
  const vis = (el) => {
    if (!el) return false;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return false;
    const s = getComputedStyle(el);
    return s.visibility !== 'hidden' && s.display !== 'none';
  };
  const txt = (el) => ((el && (el.innerText || el.textContent)) || '').trim();
  let input = null;
  if (site === 'aistudio') {
    input = document.querySelector('ms-prompt-box textarea') ||
      Array.from(document.querySelectorAll('textarea')).filter(vis).pop() || null;
  } else if (site === 'chatgpt') {
    input = document.querySelector('#prompt-textarea') ||
      Array.from(document.querySelectorAll('textarea, [contenteditable="true"]')).filter(vis).pop() || null;
  } else if (site === 'claude') {
    input = document.querySelector('div[contenteditable="true"].ProseMirror') ||
      Array.from(document.querySelectorAll('div[contenteditable="true"], textarea')).filter(vis).pop() || null;
  } else if (site === 'gemini') {
    input = document.querySelector('rich-textarea [contenteditable="true"], .ql-editor[contenteditable="true"]') ||
      Array.from(document.querySelectorAll('textarea, [contenteditable="true"]')).filter(vis).pop() || null;
  }
  if (!input) {
    const cands = Array.from(document.querySelectorAll('textarea, [contenteditable="true"]'))
      .filter(el => vis(el) && !el.disabled && el.getAttribute('aria-disabled') !== 'true')
      .filter(el => el.getBoundingClientRect().top > window.innerHeight * 0.35);
    input = cands.length ? cands[cands.length - 1] : null;
  }
  const inputFound = !!input && vis(input);
  const bodyText = txt(document.body);
  const stopBtn = Array.from(document.querySelectorAll('button')).some(b => {
    if (!vis(b)) return false;
    const label = ((b.getAttribute('aria-label') || '') + ' ' + (b.innerText || '')).trim();
    return /^(stop|stop generating|stop response|stop streaming|zatrzymaj)$/i.test(label);
  });
  let isGenerating = stopBtn || /\bRunning\.\.\.\b/.test(bodyText);
  let count = 0;
  let lastText = '';
  if (site === 'aistudio') {
    const turns = Array.from(document.querySelectorAll('ms-chat-turn.agent-turn, ms-chat-turn[class*="agent-turn"]'));
    const texts = turns.map(t => txt(t.querySelector('.turn-content') || t)).filter(t => t.length > 0 && !/^edit\s/i.test(t));
    count = texts.length;
    lastText = count ? texts[count - 1] : '';
    if (Array.from(document.querySelectorAll('button')).some(b => vis(b) && /^stop$/i.test(txt(b)))) isGenerating = true;
  } else if (site === 'chatgpt') {
    const nodes = Array.from(document.querySelectorAll('[data-message-author-role="assistant"]')).map(txt).filter(Boolean);
    count = nodes.length;
    lastText = count ? nodes[count - 1] : '';
    if (document.querySelector('[data-testid="stop-button"]')) isGenerating = true;
  } else if (site === 'claude') {
    const nodes = Array.from(document.querySelectorAll('[data-testid="assistant-message"], .font-claude-message')).map(txt).filter(Boolean);
    count = nodes.length;
    lastText = count ? nodes[count - 1] : '';
    if (document.querySelector('[data-is-streaming="true"]')) isGenerating = true;
  } else if (site === 'gemini') {
    const nodes = Array.from(document.querySelectorAll('model-response, .model-response-text')).map(txt).filter(Boolean);
    count = nodes.length;
    lastText = count ? nodes[count - 1] : '';
  } else {
    const nodes = Array.from(document.querySelectorAll('main article, article, [role="article"], .assistant')).map(txt).filter(Boolean);
    count = nodes.length;
    lastText = count ? nodes[count - 1] : txt(document.querySelector('main') || document.body);
  }
  return { inputFound, isGenerating: !!isGenerating, count, lastText };
})()"#;

/// JS that focuses the chat input (textarea or contenteditable near the bottom).
const FOCUS_JS: &str = r#"(() => {
  const site = __SITE__;
  const vis = (el) => {
    if (!el) return false;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return false;
    const s = getComputedStyle(el);
    return s.visibility !== 'hidden' && s.display !== 'none';
  };
  let input = null;
  if (site === 'aistudio') {
    input = document.querySelector('ms-prompt-box textarea') ||
      Array.from(document.querySelectorAll('textarea')).filter(vis).pop() || null;
  } else if (site === 'chatgpt') {
    input = document.querySelector('#prompt-textarea') ||
      Array.from(document.querySelectorAll('textarea, [contenteditable="true"]')).filter(vis).pop() || null;
  } else if (site === 'claude') {
    input = document.querySelector('div[contenteditable="true"].ProseMirror') ||
      Array.from(document.querySelectorAll('div[contenteditable="true"], textarea')).filter(vis).pop() || null;
  } else if (site === 'gemini') {
    input = document.querySelector('rich-textarea [contenteditable="true"], .ql-editor[contenteditable="true"]') ||
      Array.from(document.querySelectorAll('textarea, [contenteditable="true"]')).filter(vis).pop() || null;
  }
  if (!input) {
    const cands = Array.from(document.querySelectorAll('textarea, [contenteditable="true"]'))
      .filter(el => vis(el) && !el.disabled && el.getAttribute('aria-disabled') !== 'true')
      .filter(el => el.getBoundingClientRect().top > window.innerHeight * 0.35);
    input = cands.length ? cands[cands.length - 1] : null;
  }
  if (!input) return 'not_found';
  input.scrollIntoView({ block: 'center' });
  input.focus();
  return 'ok';
})()"#;

pub fn probe_js(site: BrainSite) -> String {
    let site_js = serde_json::to_string(site_name(site)).unwrap_or_else(|_| "\"generic\"".into());
    PROBE_JS.replace("__SITE__", &site_js)
}

pub fn focus_input_js(site: BrainSite) -> String {
    let site_js = serde_json::to_string(site_name(site)).unwrap_or_else(|_| "\"generic\"".into());
    FOCUS_JS.replace("__SITE__", &site_js)
}

#[derive(Debug, Clone, Default)]
struct Probe {
    input_found: bool,
    is_generating: bool,
    count: u64,
    last_text: String,
}

fn parse_probe(v: &Value) -> Probe {
    let owned;
    let v = if let Some(s) = v.as_str() {
        owned = serde_json::from_str::<Value>(s).unwrap_or(Value::Null);
        &owned
    } else {
        v
    };
    Probe {
        input_found: v.get("inputFound").and_then(Value::as_bool).unwrap_or(false),
        is_generating: v.get("isGenerating").and_then(Value::as_bool).unwrap_or(false),
        count: v.get("count").and_then(Value::as_u64).unwrap_or(0),
        last_text: v
            .get("lastText")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    }
}

async fn read_probe<B: BrowserBackend + ?Sized>(
    backend: &B,
    site: BrainSite,
) -> Result<Probe, BrainError> {
    let v = backend
        .eval(&probe_js(site))
        .await
        .map_err(|e| BrainError::new(400, e))?;
    Ok(parse_probe(&v))
}

struct LockGuard {
    lock: Arc<Mutex<BrowserLock>>,
    pane_id: String,
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        let mut g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        g.release(&self.pane_id);
    }
}

fn emergency_stopped(lock: &Arc<Mutex<BrowserLock>>) -> bool {
    let g = lock.lock().unwrap_or_else(|e| e.into_inner());
    g.emergency_stop
}

fn decision_str(d: LoopDecision) -> &'static str {
    match d {
        LoopDecision::Continue => "continue",
        LoopDecision::StopMaxRounds => "stop_max_rounds",
        LoopDecision::StopRepeatedError => "stop_repeated_error",
        LoopDecision::StopPaused => "stop_paused",
    }
}

fn directive_parts(d: &BrainDirective) -> (&'static str, String) {
    match d {
        BrainDirective::NextTask(s) => ("next_task", s.clone()),
        BrainDirective::AskUser(s) => ("ask_user", s.clone()),
        BrainDirective::Done(s) => ("done", s.clone()),
        BrainDirective::Plain(s) => ("plain", s.clone()),
    }
}

fn set_last_directive(st: &mut BrainLoopState, kind: &str, payload: &str) {
    st.last_directive = Some(format!("{kind}\u{1f}{payload}"));
}

fn split_last_directive(raw: &Option<String>) -> (&str, &str) {
    match raw.as_deref() {
        Some(s) => s.split_once('\u{1f}').unwrap_or((s, "")),
        None => ("", ""),
    }
}

/// Ensure the loop state entry exists and follows the pane's max rounds.
pub fn ensure_loop<'a>(
    loops: &'a mut HashMap<String, BrainLoopState>,
    pane_id: &str,
    max_rounds: u32,
) -> &'a mut BrainLoopState {
    let clamped = clamp_max_rounds(max_rounds);
    let st = loops
        .entry(pane_id.to_string())
        .or_insert_with(|| BrainLoopState::new(clamped));
    st.max_rounds = clamped;
    st
}

pub fn loop_state_json(pane_id: &str, st: &BrainLoopState) -> Value {
    let (kind, payload) = split_last_directive(&st.last_directive);
    json!({
        "paneId": pane_id,
        "round": st.round,
        "maxRounds": st.max_rounds,
        "paused": st.paused,
        "lastDirectiveKind": kind,
        "lastDirectivePayload": payload,
        "repeatedErrorCount": st.repeated_error_count,
        "lastErrorSig": st.last_error_sig
    })
}

pub fn brain_changed_payload(
    pane_id: &str,
    st: &BrainLoopState,
    decision: LoopDecision,
    site: &str,
) -> Value {
    let (kind, payload) = split_last_directive(&st.last_directive);
    json!({
        "paneId": pane_id,
        "round": st.round,
        "maxRounds": st.max_rounds,
        "paused": st.paused,
        "lastDirectiveKind": kind,
        "lastDirectivePayload": payload,
        "repeatedErrorCount": st.repeated_error_count,
        "decision": decision_str(decision),
        "site": site
    })
}

/// Full brain exchange against an arbitrary `BrowserBackend` (testable).
#[allow(clippy::too_many_arguments)]
pub async fn brain_exchange_with<B: BrowserBackend + ?Sized>(
    backend: &B,
    lock: &Arc<Mutex<BrowserLock>>,
    loops: &Mutex<HashMap<String, BrainLoopState>>,
    pane_id: &str,
    text: &str,
    error_sig: Option<&str>,
    timeout_ms: u64,
    timing: BrainTiming,
    emit: &(dyn Fn(Value) + Send + Sync),
) -> Result<Value, BrainError> {
    if text.trim().is_empty() {
        return Err(BrainError::new(400, "pusta treść wiadomości"));
    }
    {
        let mut l = lock.lock().unwrap_or_else(|e| e.into_inner());
        if l.emergency_stop {
            return Err(BrainError::new(
                423,
                "Emergency Stop: przeglądarka zatrzymana",
            ));
        }
        l.try_acquire(pane_id)
            .map_err(|e| BrainError::new(423, e))?;
    }
    let _guard = LockGuard {
        lock: lock.clone(),
        pane_id: pane_id.to_string(),
    };

    let status = backend
        .status()
        .await
        .map_err(|e| BrainError::new(400, e))?;
    let url = status.get("url").and_then(Value::as_str).unwrap_or("");
    let site = detect_brain_site(url);
    let before = read_probe(backend, site).await?;
    if !before.input_found {
        return Err(BrainError::new(
            400,
            "nie znaleziono pola wpisywania (inputFound=false)",
        ));
    }
    let focused = backend
        .eval(&focus_input_js(site))
        .await
        .map_err(|e| BrainError::new(400, e))?;
    if focused.as_str() != Some("ok") {
        return Err(BrainError::new(
            400,
            "nie udało się ustawić fokusu na polu wpisywania",
        ));
    }
    backend
        .insert_text(text)
        .await
        .map_err(|e| BrainError::new(400, e))?;
    tokio::time::sleep(Duration::from_millis(timing.settle_ms)).await;
    backend
        .press(submit_chord(site))
        .await
        .map_err(|e| BrainError::new(400, e))?;

    let timeout = if timeout_ms == 0 {
        BRAIN_DEFAULT_TIMEOUT_MS
    } else {
        timeout_ms.min(BRAIN_MAX_TIMEOUT_MS)
    };
    let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout);
    let mut stable: u32 = 0;
    let mut last_reply = String::new();
    loop {
        if emergency_stopped(lock) {
            return Err(BrainError::new(
                423,
                "Emergency Stop: przeglądarka zatrzymana",
            ));
        }
        let probe = read_probe(backend, site).await?;
        if probe.last_text != last_reply {
            last_reply = probe.last_text.clone();
            stable = 0;
        }
        let changed = probe.count > before.count || probe.last_text != before.last_text;
        if changed && !probe.is_generating {
            stable = stable.saturating_add(1);
            if stable >= timing.stable_reads {
                break;
            }
        } else {
            stable = 0;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(BrainError::new(
                408,
                format!("brak stabilnej odpowiedzi Mozgu w ciągu {timeout} ms"),
            ));
        }
        tokio::time::sleep(Duration::from_millis(timing.poll_ms.max(1))).await;
    }

    let reply = last_reply;
    let directive = parse_brain_directive(&reply);
    let (kind, payload) = directive_parts(&directive);
    let (decision, round, max_rounds, paused) = {
        let mut map = loops.lock().unwrap_or_else(|e| e.into_inner());
        let st = map
            .entry(pane_id.to_string())
            .or_insert_with(|| BrainLoopState::new(BRAIN_DEFAULT_MAX_ROUNDS));
        let decision = st.record_round(error_sig);
        set_last_directive(st, kind, &payload);
        (decision, st.round, st.max_rounds, st.paused)
    };
    let event = {
        let map = loops.lock().unwrap_or_else(|e| e.into_inner());
        map.get(pane_id)
            .map(|st| brain_changed_payload(pane_id, st, decision, site_name(site)))
    };
    if let Some(ev) = event {
        emit(ev);
    }
    let reminder = worker_reminder(round, max_rounds);
    Ok(json!({
        "reply": reply,
        "directive": kind,
        "payload": payload,
        "site": site_name(site),
        "round": round,
        "maxRounds": max_rounds,
        "decision": decision_str(decision),
        "reminder": reminder,
        "paused": paused
    }))
}

/// Production entry: active browser backend + `brain:changed` event emission.
pub async fn brain_exchange(
    browser: &BrowserHub,
    loops: &Mutex<HashMap<String, BrainLoopState>>,
    pane_id: &str,
    text: &str,
    error_sig: Option<&str>,
    timeout_ms: u64,
) -> Result<Value, BrainError> {
    let backend = browser.backend().ok_or_else(|| {
        BrainError::new(
            400,
            "przeglądarka nie jest podłączona (najpierw otwórz wbudowaną albo podłącz CDP)",
        )
    })?;
    let emit_app = browser.app.clone();
    let emit = move |payload: Value| {
        let _ = emit_app.emit("brain:changed", payload);
    };
    brain_exchange_with(
        &backend,
        &browser.lock,
        loops,
        pane_id,
        text,
        error_sig,
        timeout_ms,
        DEFAULT_TIMING,
        &emit,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct MockBrain {
        probes: Mutex<std::collections::VecDeque<Value>>,
        inserted: Mutex<Vec<String>>,
        keys: Mutex<Vec<String>>,
    }

    impl MockBrain {
        fn new(probes: Vec<Value>) -> Self {
            Self {
                probes: Mutex::new(probes.into()),
                inserted: Mutex::new(Vec::new()),
                keys: Mutex::new(Vec::new()),
            }
        }
    }

    #[allow(async_fn_in_trait)]
    impl BrowserBackend for MockBrain {
        async fn status(&self) -> Result<Value, String> {
            Ok(json!({"connected": true, "url": "https://aistudio.google.com/prompts/test"}))
        }
        async fn open(&self, _url: &str) -> Result<String, String> {
            Err("unused".into())
        }
        async fn snapshot(&self, _max_chars: usize) -> Result<String, String> {
            Err("unused".into())
        }
        async fn click(&self, _ref_id: &str) -> Result<String, String> {
            Err("unused".into())
        }
        async fn type_text(&self, _ref_id: &str, _text: &str) -> Result<String, String> {
            Err("unused".into())
        }
        async fn insert_text(&self, text: &str) -> Result<String, String> {
            self.inserted.lock().unwrap().push(text.to_string());
            Ok("ok".into())
        }
        async fn press(&self, key: &str) -> Result<String, String> {
            self.keys.lock().unwrap().push(key.to_string());
            Ok("ok".into())
        }
        async fn wait_text(&self, _needle: &str, _timeout_ms: u64) -> Result<bool, String> {
            Err("unused".into())
        }
        async fn eval(&self, js: &str) -> Result<Value, String> {
            if js.contains("inputFound") {
                Ok(self
                    .probes
                    .lock()
                    .unwrap()
                    .pop_front()
                    .ok_or_else(|| "brak kolejnego probe".to_string())?)
            } else {
                Ok(Value::String("ok".into()))
            }
        }
        async fn screenshot_png_b64(&self) -> Result<String, String> {
            Err("unused".into())
        }
    }

    fn fast_timing() -> BrainTiming {
        BrainTiming {
            poll_ms: 1,
            stable_reads: 3,
            settle_ms: 0,
        }
    }

    fn probes_for(reply: &str) -> Vec<Value> {
        vec![
            json!({"inputFound": true, "isGenerating": false, "count": 1, "lastText": "old"}),
            json!({"inputFound": true, "isGenerating": true, "count": 2, "lastText": "partial"}),
            json!({"inputFound": true, "isGenerating": false, "count": 2, "lastText": reply}),
            json!({"inputFound": true, "isGenerating": false, "count": 2, "lastText": reply}),
            json!({"inputFound": true, "isGenerating": false, "count": 2, "lastText": reply}),
        ]
    }

    fn run_cycle(
        reply: &str,
        loops: &Mutex<HashMap<String, BrainLoopState>>,
        lock: &Arc<Mutex<BrowserLock>>,
        error_sig: Option<&str>,
    ) -> Value {
        let mock = MockBrain::new(probes_for(reply));
        let events = Mutex::new(Vec::new());
        let emit = |v: Value| events.lock().unwrap().push(v);
        let out = tauri::async_runtime::block_on(brain_exchange_with(
            &mock,
            lock,
            loops,
            "pane-a",
            "pytanie",
            error_sig,
            5_000,
            fast_timing(),
            &emit,
        ))
        .expect("exchange ok");
        assert_eq!(mock.inserted.lock().unwrap().as_slice(), ["pytanie"]);
        assert_eq!(mock.keys.lock().unwrap().as_slice(), ["Ctrl+Enter"]);
        let ev = events.lock().unwrap().clone();
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0]["paneId"], "pane-a");
        assert!(lock.lock().unwrap().holder.is_none(), "lock must be released");
        out
    }

    #[test]
    fn full_cycle_parses_directive_and_stops_on_max_rounds() {
        let lock = Arc::new(Mutex::new(BrowserLock::new()));
        let loops = Mutex::new(HashMap::new());
        loops.lock().unwrap().insert(
            "pane-a".into(),
            BrainLoopState::new(2),
        );
        let first = run_cycle(
            "Wstep\n[[NEXT_TASK]] ZADANIE #2\nzrob cos",
            &loops,
            &lock,
            None,
        );
        assert_eq!(first["directive"], "next_task");
        assert_eq!(first["payload"], "ZADANIE #2\nzrob cos");
        assert_eq!(first["round"], 1);
        assert_eq!(first["maxRounds"], 2);
        assert_eq!(first["decision"], "continue");
        assert_eq!(first["site"], "aistudio");
        assert!(first["reminder"].as_str().unwrap().contains("1/2"));

        let second = run_cycle("[[DONE]] koniec", &loops, &lock, None);
        assert_eq!(second["directive"], "done");
        assert_eq!(second["round"], 2);
        assert_eq!(second["decision"], "stop_max_rounds");
    }

    #[test]
    fn stops_on_two_identical_error_sigs_and_on_emergency_stop() {
        let lock = Arc::new(Mutex::new(BrowserLock::new()));
        let loops = Mutex::new(HashMap::new());
        loops.lock().unwrap().insert(
            "pane-a".into(),
            BrainLoopState::new(10),
        );
        let a = run_cycle(
            "[[NEXT_TASK]] dalej",
            &loops,
            &lock,
            Some("Error at 12:30:01 line 42 hex 0xDEAD"),
        );
        assert_eq!(a["decision"], "continue");
        let b = run_cycle(
            "[[NEXT_TASK]] dalej",
            &loops,
            &lock,
            Some("error at 15:44:59 line 99 hex 0xBEEF"),
        );
        assert_eq!(b["decision"], "stop_repeated_error");
        let st = loops.lock().unwrap().get("pane-a").cloned().unwrap();
        assert_eq!(st.repeated_error_count, 2);

        // Emergency Stop is checked before any browser call (423) and lock is free.
        lock.lock().unwrap().stop_all();
        let mock = MockBrain::new(probes_for("x"));
        let res = tauri::async_runtime::block_on(brain_exchange_with(
            &mock,
            &lock,
            &loops,
            "pane-a",
            "pytanie",
            None,
            1000,
            fast_timing(),
            &|_| {},
        ));
        let err = res.expect_err("emergency stop must fail");
        assert_eq!(err.status, 423);
        assert!(mock.inserted.lock().unwrap().is_empty());
        lock.lock().unwrap().resume();
        assert!(lock.lock().unwrap().holder.is_none());
    }

    #[test]
    fn missing_input_fails_and_releases_lock() {
        let lock = Arc::new(Mutex::new(BrowserLock::new()));
        let loops = Mutex::new(HashMap::new());
        let mock = MockBrain::new(vec![
            json!({"inputFound": false, "isGenerating": false, "count": 0, "lastText": ""}),
        ]);
        let res = tauri::async_runtime::block_on(brain_exchange_with(
            &mock,
            &lock,
            &loops,
            "pane-a",
            "pytanie",
            None,
            1000,
            fast_timing(),
            &|_| {},
        ));
        let err = res.expect_err("inputFound=false must fail");
        assert_eq!(err.status, 400);
        assert!(mock.inserted.lock().unwrap().is_empty());
        assert!(lock.lock().unwrap().holder.is_none());
    }

    #[test]
    fn probe_js_contains_site_and_fallback_fields() {
        let js = probe_js(BrainSite::AiStudio);
        assert!(js.contains("aistudio"));
        assert!(js.contains("inputFound"));
        assert!(js.contains("isGenerating"));
        assert!(!js.contains("__SITE__"));
        let focus = focus_input_js(BrainSite::ChatGpt);
        assert!(focus.contains("chatgpt"));
        assert!(focus.contains("not_found"));
    }
}
