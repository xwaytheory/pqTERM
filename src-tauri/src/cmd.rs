use pq_core::grid::{
    apply_areas_to_panes, default_areas, reorder_by_ids, resize_panes, resolve_areas, snap_areas,
    ResizeEdge,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use crate::auth::{AuthManager, GoogleAuthParams};
use crate::board::BoardManager;
use crate::bridge::{BridgeManager, VoiceCommandResult, WhisperJob};
use crate::engines::{parse_engine, spec_by_id};
use crate::pty::{PtyManager, PtySize2d};
use crate::remote::RemoteManager;
use crate::resolve::resolve_launch;
use crate::resume::{pick_resume, resume_flag};
use crate::shared::{
    double_option, millis, new_id, AgentMode, AppSnapshot, Area, AuthProvider,
    BrowserAccess, EngineId, NotificationSettings, PanePatch, PaneState, ProviderInfo, RemoteInfo,
    UserSession, Workspace, MAX_PANES,
};
use crate::store;
use crate::sync::{RelaySyncEvent, SyncManager};
use crate::trust::trust_workspace;
use crate::usage::{UsageManager, UsageDelta};
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

pub struct Pq {
    pub app: AppHandle,
    pub pty: PtyManager,
    pub usage: UsageManager,
    pub sync: SyncManager,
    pub board: BoardManager,
    pub auth: AuthManager,
    pub bridge: BridgeManager,
    pub remote: RemoteManager,
    pub state: std::sync::Arc<std::sync::Mutex<AppSnapshot>>,
    pub activity: std::sync::Arc<std::sync::Mutex<pq_core::activity::PaneActivityTracker>>,
    pub focused_pane: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    pub sessions: std::sync::Mutex<pq_core::sessions::SessionStore>,
    pub switching_panes: std::sync::Mutex<std::collections::HashSet<String>>,
    pub last_input_at: std::sync::Mutex<std::collections::HashMap<String, i64>>,
    pub last_quota_at: std::sync::Mutex<std::collections::HashMap<String, i64>>,
    pub pending_pty: std::sync::Mutex<std::collections::HashMap<String, String>>,
    pub active_segments: std::sync::Mutex<std::collections::HashMap<String, String>>,
    pub user_lines: std::sync::Mutex<std::collections::HashMap<String, String>>,
    pub cli_update: crate::cli_update::CliUpdateManager,
    pub agent_bridge: std::sync::Arc<crate::agent_bridge::AgentBridge>,
    pub browser: std::sync::Arc<crate::browser_hub::BrowserHub>,
    pub brain_loops:
        std::sync::Mutex<std::collections::HashMap<String, pq_core::brain::BrainLoopState>>,
}

/// Save the snapshot and notify the renderer. A save failure is logged and
/// returned (never swallowed); an emit failure is logged.
pub(crate) fn emit_state(app: &AppHandle, snap: &AppSnapshot) -> Result<(), String> {
    if let Err(e) = store::save_state(snap) {
        eprintln!("pq: state save failed: {e}");
        return Err(e);
    }
    if let Err(e) = app.emit("state:changed", snap) {
        eprintln!("pq: emit state:changed failed: {e}");
    }
    Ok(())
}

// ---------------------------------------------------------------- window/app

#[tauri::command]
pub fn app_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// TS `pq.app.info()` shape: `{ mode, name, edition, build, version }`.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub mode: String,
    pub name: String,
    pub edition: String,
    pub build: u32,
    pub version: String,
}

fn git_stdout(args: &[&str]) -> Option<String> {
    let mut cmd = std::process::Command::new("git");
    cmd.args(args).current_dir(env!("CARGO_MANIFEST_DIR"));
    #[cfg(target_os = "windows")]
    cmd.creation_flags(0x08000000);
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Edition from the git branch (`dev` | `test` | `pq`), fallback = product mode;
/// build = commit count on HEAD, `0` when git is missing (client machine).
fn app_edition_build() -> (String, u32) {
    let fallback = if crate::env::running_dev() { "dev" } else { "pq" };
    let branch = git_stdout(&["rev-parse", "--abbrev-ref", "HEAD"])
        .unwrap_or_default()
        .to_lowercase();
    let edition = if branch.is_empty() {
        fallback
    } else if branch == "dev" {
        "dev"
    } else if branch == "test" {
        "test"
    } else {
        "pq"
    };
    let build = git_stdout(&["rev-list", "--count", "HEAD"])
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    (edition.to_string(), build)
}

#[tauri::command]
pub fn app_info() -> AppInfo {
    let (edition, build) = app_edition_build();
    AppInfo {
        mode: if crate::env::running_dev() { "dev" } else { "prod" }.to_string(),
        name: "pqTERM".to_string(),
        edition,
        build,
        version: env!("CARGO_PKG_VERSION").to_string(),
    }
}

#[tauri::command]
pub fn window_minimize(app: AppHandle) {
    let _ = app.get_window("main").map(|w| w.minimize());
}

#[tauri::command]
pub fn window_maximize_toggle(app: AppHandle) {
    if let Some(w) = app.get_window("main") {
        if w.is_maximized().unwrap_or(false) {
            let _ = w.unmaximize();
        } else {
            let _ = w.maximize();
        }
    }
}

#[tauri::command]
pub fn window_is_maximized(app: AppHandle) -> bool {
    app.get_window("main").and_then(|w| w.is_maximized().ok()).unwrap_or(false)
}

#[tauri::command]
pub fn window_close(app: AppHandle) {
    // `get_window`, not `get_webview_window`: the embedded browser adds a child
    // webview (label `browser`) to the main window, and Tauri then reports
    // `get_webview_window("main")` as None — closing worked only with the panel closed.
    if let Some(w) = app.get_window("main") {
        let _ = w.close();
    }
}

#[tauri::command]
pub fn window_set_title(app: AppHandle, title: String) {
    if let Some(w) = app.get_window("main") {
        let _ = w.set_title(&title);
    }
}

// ---------------------------------------------------------------- state

#[tauri::command]
pub fn state_load(state: State<'_, Pq>) -> AppSnapshot {
    state.state.lock().unwrap().clone()
}

#[tauri::command]
pub fn state_save(app: AppHandle, state: State<'_, Pq>, snapshot: AppSnapshot) -> Result<bool, String> {
    {
        let mut g = state.state.lock().unwrap();
        *g = snapshot.clone();
    }
    emit_state(&app, &snapshot).map(|_| true)
}

#[tauri::command]
pub fn state_exists() -> bool {
    store::exists_state()
}

#[tauri::command]
pub fn app_toggle_sidebar(app: AppHandle, state: State<'_, Pq>) -> Result<(), String> {
    let snap = {
        let mut g = state.state.lock().unwrap();
        g.sidebar_open = !g.sidebar_open;
        g.clone()
    };
    emit_state(&app, &snap)
}

#[tauri::command]
pub fn notifications_set(
    app: AppHandle,
    state: State<'_, Pq>,
    settings: NotificationSettings,
) -> Result<(), String> {
    let snap = {
        let mut g = state.state.lock().unwrap();
        g.notifications = settings;
        g.clone()
    };
    emit_state(&app, &snap)
}

#[tauri::command]
pub fn ui_set(app: AppHandle, state: State<'_, Pq>, patch: serde_json::Value) -> Result<(), String> {
    if !patch.is_object() {
        return Err("Invalid ui settings".to_string());
    }
    let snap = {
        let mut g = state.state.lock().unwrap();
        let base = g.ui.clone();
        g.ui = pq_core::store::sanitize_ui(Some(&patch), &base);
        g.clone()
    };
    emit_state(&app, &snap)
}

// ---------------------------------------------------------------- auth

#[tauri::command]
pub fn auth_local(
    app: AppHandle,
    state: State<'_, Pq>,
    email: String,
    name: String,
) -> Result<UserSession, String> {
    let em = email.trim().to_lowercase();
    if !em.contains('@') {
        return Err("podaj adres e-mail (gmail)".to_string());
    }
    let display = if name.trim().is_empty() {
        em.split('@').next().unwrap_or("").to_string()
    } else {
        name.trim().to_string()
    };
    let user = UserSession {
        email: em.clone(),
        name: display,
        picture: None,
        provider: AuthProvider::Local,
        signed_in_at: millis(),
    };
    let snap = {
        let mut g = state.state.lock().unwrap();
        g.user = Some(user.clone());
        let scanned = crate::providers::scan_providers(Some(&em), &g.providers);
        g.providers = crate::providers::apply_email_match(scanned, Some(&em));
        g.clone()
    };
    emit_state(&app, &snap)?;
    Ok(user)
}

/// TS `auth:google`: PKCE loopback flow through `AuthManager`; requires a saved
/// Google OAuth client config, persists the `UserSession` and emits state.
#[tauri::command]
pub async fn auth_google(app: AppHandle, state: State<'_, Pq>) -> Result<UserSession, String> {
    let cfg = state.auth.get_config();
    if cfg.client_id.trim().is_empty() || cfg.client_secret.trim().is_empty() {
        return Err("najpierw zapisz konfigurację Google OAuth".to_string());
    }
    let user = state.auth.google_sign_in().await?;
    let snap = {
        let mut g = state.state.lock().unwrap();
        g.user = Some(user.clone());
        let scanned = crate::providers::scan_providers(Some(&user.email), &g.providers);
        g.providers = crate::providers::apply_email_match(scanned, Some(&user.email));
        g.clone()
    };
    emit_state(&app, &snap)?;
    Ok(user)
}

#[tauri::command]
pub fn auth_sign_out(app: AppHandle, state: State<'_, Pq>) -> Result<(), String> {
    state.pty.kill_all();
    let snap = {
        let mut g = state.state.lock().unwrap();
        g.user = None;
        g.clone()
    };
    emit_state(&app, &snap)
}

// ---------------------------------------------------------------- providers

#[tauri::command]
pub async fn providers_scan(
    app: AppHandle,
    state: State<'_, Pq>,
    email: Option<String>,
) -> Result<Vec<ProviderInfo>, String> {
    let snapshot = state.state.lock().unwrap().clone();
    let providers = crate::providers::scan_providers(email.as_deref(), &snapshot.providers);
    let snap = {
        let mut g = state.state.lock().unwrap();
        g.providers = providers.clone();
        g.clone()
    };
    emit_state(&app, &snap)?;
    if let Err(e) = app.emit("providers:changed", serde_json::to_string(&providers).unwrap_or_default()) {
        eprintln!("pq: emit providers:changed failed: {e}");
    }
    Ok(providers)
}

#[tauri::command]
pub fn providers_get(state: State<'_, Pq>) -> Vec<ProviderInfo> {
    state.state.lock().unwrap().providers.clone()
}

#[tauri::command]
pub fn providers_activate(
    app: AppHandle,
    state: State<'_, Pq>,
    id: String,
    active: bool,
) -> Result<Vec<ProviderInfo>, String> {
    let snap = {
        let mut g = state.state.lock().unwrap();
        if let Some(p) = g.providers.iter_mut().find(|p| p.id.as_str() == id) {
            p.enabled = active;
        }
        g.clone()
    };
    emit_state(&app, &snap)?;
    Ok(snap.providers)
}

#[tauri::command]
pub fn providers_set_enabled(
    app: AppHandle,
    state: State<'_, Pq>,
    id: String,
    enabled: bool,
) -> Result<(), String> {
    let engine = EngineId::parse(&id).ok_or_else(|| "unknown engine".to_string())?;
    let snap = {
        let mut g = state.state.lock().unwrap();
        let Some(p) = g.providers.iter_mut().find(|p| p.id == engine.as_str()) else {
            return Err("unknown engine".to_string());
        };
        p.enabled = enabled;
        g.clone()
    };
    emit_state(&app, &snap)
}

#[tauri::command]
pub fn providers_set_model(
    app: AppHandle,
    state: State<'_, Pq>,
    id: String,
    model_id: String,
    enabled: bool,
) -> Result<(), String> {
    let engine = EngineId::parse(&id).ok_or_else(|| "unknown engine".to_string())?;
    // Allowlist: only model ids from the engine spec ever reach the provider row.
    let spec = spec_by_id(engine);
    if !spec.models.iter().any(|(mid, _)| *mid == model_id) {
        return Err("unknown model".to_string());
    }
    let snap = {
        let mut g = state.state.lock().unwrap();
        let Some(p) = g.providers.iter_mut().find(|p| p.id == id) else {
            return Err("unknown engine".to_string());
        };
        for m in p.models.iter_mut() {
            if m.id == model_id {
                m.enabled = enabled;
            }
        }
        g.clone()
    };
    emit_state(&app, &snap)
}

#[tauri::command]
pub fn providers_auth_config(state: State<'_, Pq>) -> crate::shared::GoogleOAuthConfig {
    state.auth.get_config()
}

#[tauri::command]
pub fn providers_set_auth_config(
    app: AppHandle,
    state: State<'_, Pq>,
    config: crate::shared::GoogleOAuthConfig,
) -> Result<bool, String> {
    state.auth.set_config(config.clone());
    let snap = {
        let mut g = state.state.lock().unwrap();
        g.google = config;
        g.clone()
    };
    emit_state(&app, &snap).map(|_| true)
}

#[tauri::command]
pub async fn providers_list_accounts(
    state: State<'_, Pq>,
    hint: Option<String>,
) -> Result<Vec<String>, String> {
    state.auth.list_accounts(hint.as_deref()).await
}

#[tauri::command]
pub async fn providers_authorize(
    app: AppHandle,
    state: State<'_, Pq>,
    provider_id: String,
    email: String,
) -> Result<serde_json::Value, String> {
    let cfg = state.auth.get_config();
    let params = GoogleAuthParams {
        provider_id,
        client_id: Some(cfg.client_id.clone()),
        scopes: vec![
            "openid".into(),
            "email".into(),
            "profile".into(),
            "https://www.googleapis.com/auth/userinfo.email".into(),
            "https://www.googleapis.com/auth/userinfo.profile".into(),
        ],
        hint: Some(email),
    };
    let result = state.auth.oauth_flow(&params).await?;
    let snap = state.state.lock().unwrap().clone();
    emit_state(&app, &snap)?;
    Ok(result)
}

// ---------------------------------------------------------------- pty

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PtySpawnPayload {
    pub pane_id: String,
    pub spawn_file: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub cols: u16,
    pub rows: u16,
    pub cols_px: u32,
    pub rows_px: u32,
    pub env: std::collections::HashMap<String, String>,
}

#[tauri::command]
pub fn pty_spawn(state: State<'_, Pq>, payload: PtySpawnPayload) -> bool {
    let env = crate::resolve::sanitize_env(&payload.env);
    state.pty.spawn(
        &payload.pane_id,
        &payload.spawn_file,
        &payload.args,
        &payload.cwd,
        env,
        PtySize2d {
            cols: payload.cols,
            rows: payload.rows,
            cols_px: payload.cols_px as u16,
            rows_px: payload.rows_px as u16,
        },
        "",
        "",
        "",
    )
}

#[tauri::command]
pub fn pty_write(state: State<'_, Pq>, pane_id: String, data: String) -> bool {
    state.pty.write(&pane_id, &data)
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PtyResizePayload {
    pub pane_id: String,
    pub cols: u16,
    pub rows: u16,
    pub cols_px: u32,
    pub rows_px: u32,
}

#[tauri::command]
pub fn pty_resize(state: State<'_, Pq>, payload: PtyResizePayload) {
    state.pty.resize(
        &payload.pane_id,
        PtySize2d {
            cols: payload.cols,
            rows: payload.rows,
            cols_px: payload.cols_px as u16,
            rows_px: payload.rows_px as u16,
        },
    );
}

#[tauri::command]
pub fn pty_kill(state: State<'_, Pq>, pane_id: String) {
    state.sync.forget_session(&pane_id);
    state.pty.kill_pane(&pane_id);
}

#[tauri::command]
pub fn pty_kill_all(state: State<'_, Pq>) {
    state.pty.kill_all();
}

#[tauri::command]
pub fn pty_maxbuf(state: State<'_, Pq>, pane_id: String) -> Option<String> {
    state.pty.maxbuf(&pane_id)
}

// ---------------------------------------------------------------- term (renderer contract)

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TermSpawnPayload {
    pub pane_id: String,
    pub workspace_id: String,
    pub engine: EngineId,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub cols: Option<u16>,
    #[serde(default)]
    pub rows: Option<u16>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TermSpawnResult {
    pub id: String,
    pub replay: String,
    pub replay_seq: u32,
    pub existed: bool,
    pub replay_cols: u16,
    pub replay_rows: u16,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TermBufferResult {
    pub data: String,
    pub seq: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cols: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<u16>,
}

/// TS `term:spawn`: pane must belong to the workspace (path-traversal guard),
/// model must pass MODEL_RE, a live session for the same pane+engine is
/// returned as replay with `existed: true`.
#[tauri::command]
pub async fn term_spawn(
    app: AppHandle,
    state: State<'_, Pq>,
    payload: TermSpawnPayload,
) -> Result<TermSpawnResult, String> {
    let (cwd, pane_engine, pane_model, pane_handle, slot, pane_title, pane_title_locked, pane_session_id, ws_title, pane_mode) = {
        let g = state.state.lock().unwrap();
        let ws = g
            .workspaces
            .iter()
            .find(|w| w.id == payload.workspace_id)
            .ok_or_else(|| "brak workspace".to_string())?;
        let idx = ws
            .panes
            .iter()
            .position(|p| p.id == payload.pane_id)
            .ok_or_else(|| "nie ma takiego pane".to_string())?;
        let pane = &ws.panes[idx];
        (
            ws.cwd.clone(),
            pane.engine,
            pane.model.clone(),
            pane.session_handle.clone(),
            (idx + 1) as u32,
            pane.title.clone(),
            pane.title_locked,
            pane.session_id.clone(),
            ws.title.clone(),
            pane.mode,
        )
    };
    let _ = &ws_title;
    let model = payload.model.clone().or(pane_model);
    if let Some(m) = &model {
        if !valid_model_id(m) {
            return Err("Invalid model".to_string());
        }
    }

    // same pane + engine already live: keep it and hand back the replay
    if let Some(info) = state.pty.describe(&payload.pane_id) {
        if info.engine == payload.engine.as_str() && info.workspace_id == payload.workspace_id {
            return Ok(TermSpawnResult {
                id: payload.pane_id.clone(),
                replay: info.data,
                replay_seq: info.seq,
                existed: true,
                replay_cols: info.cols,
                replay_rows: info.rows,
            });
        }
    }

    let spec = spec_by_id(payload.engine);
    let target = state
        .state
        .lock()
        .unwrap()
        .providers
        .iter()
        .find(|p| p.id == payload.engine.as_str())
        .and_then(|p| p.resolved_path.clone())
        .unwrap_or_else(|| spec.binaries[0].to_string());
    let mut extra: Vec<String> = spec.args.iter().map(|s| s.to_string()).collect();
    if let Some(m) = &model {
        extra.extend(spec.model_flag_args(m));
    }
    // a handle belongs to the engine that minted it (same rule as term:spawn TS)
    let prev_handle = if pane_engine == Some(payload.engine) {
        pane_handle
    } else {
        None
    };
    let segment_handle = prev_handle.clone();
    let resume_handle = prev_handle.or_else(|| {
        pick_resume(&payload.workspace_id, payload.engine, None).map(|r| r.handle)
    });
    if let Some(h) = &resume_handle {
        if let Some(flags) = resume_flag(payload.engine, h) {
            extra.extend(flags);
        }
    }

    let lt = resolve_launch(payload.engine, &target, &extra);
    trust_workspace(&cwd);
    let mut env = crate::resolve::sanitize_env(&crate::resolve::yolo_env(payload.engine));
    env.insert("PQ_SLOT".into(), slot.to_string());
    crate::hub::apply_mode_env(&mut env, pane_mode);
    crate::agent_bridge::inject_bridge_env(&state, &payload.pane_id, slot, pane_mode, &mut env);
    let cols = payload.cols.unwrap_or(80);
    let rows = payload.rows.unwrap_or(24);
    let _sc = state.sync.register_session(&payload.pane_id);
    let seed = crate::pty::load_session_log(&payload.workspace_id, &payload.pane_id);
    let ok = state.pty.spawn(
        &payload.pane_id,
        &lt.spawn_file,
        &lt.args,
        &cwd,
        env,
        PtySize2d {
            cols,
            rows,
            cols_px: 0,
            rows_px: 0,
        },
        payload.engine.as_str(),
        &payload.workspace_id,
        &seed,
    );
    if !ok {
        return Err("nie udało się uruchomić sesji".to_string());
    }
    state
        .pty
        .set_meta(&payload.pane_id, payload.engine.as_str(), &payload.workspace_id);
    // ---- Session Hub: one durable thread per pane session, scoped to workspace
    let ctx = crate::hub::PaneContext {
        workspace_id: payload.workspace_id.clone(),
        cwd: cwd.clone(),
        ws_title,
        title: if pane_title.trim().is_empty() { "Sesja".to_string() } else { pane_title },
        title_locked: pane_title_locked,
        engine: Some(payload.engine),
        session_id: pane_session_id,
        session_handle: segment_handle.clone(),
        model,
        mode: pane_mode,
    };
    match crate::hub::ensure_pane_thread(&state, &ctx) {
        Ok(tid) => {
            crate::hub::set_pane_session_id(&state, &payload.pane_id, &tid);
            let mut ctx2 = ctx.clone();
            ctx2.session_id = Some(tid.clone());
            if let Err(e) = crate::hub::start_pane_session(
                &state,
                &payload.pane_id,
                &ctx2,
                &tid,
                payload.engine,
                segment_handle.as_deref(),
            ) {
                eprintln!("pq: session segment start failed: {e}");
            }
            if payload.engine == EngineId::Codebuddy {
                crate::hub::spawn_handle_capture(app.clone(), payload.pane_id.clone(), millis());
            }
        }
        Err(e) => eprintln!("pq: session store thread ensure failed: {e}"),
    }
    let info = state.pty.describe(&payload.pane_id);
    Ok(TermSpawnResult {
        id: payload.pane_id,
        replay: info.as_ref().map(|i| i.data.clone()).unwrap_or_default(),
        replay_seq: info.as_ref().map(|i| i.seq).unwrap_or(0),
        existed: false,
        replay_cols: cols,
        replay_rows: rows,
    })
}

/// TS `term:buffer`: decoded UTF-8 tail of the live session; no session → empty.
#[tauri::command]
pub fn term_buffer(state: State<'_, Pq>, pane_id: String) -> TermBufferResult {
    match state.pty.describe(&pane_id) {
        Some(info) => TermBufferResult {
            data: info.data,
            seq: info.seq,
            cols: Some(info.cols),
            rows: Some(info.rows),
        },
        None => TermBufferResult {
            data: String::new(),
            seq: 0,
            cols: None,
            rows: None,
        },
    }
}

// ---------------------------------------------------------------- workspace spawn

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSpawnPayload {
    pub workspace_id: String,
    pub pane_id: String,
    pub engine: EngineId,
    pub cwd: String,
    pub cols: u16,
    pub rows: u16,
    pub cols_px: u32,
    pub rows_px: u32,
    pub model: Option<String>,
    pub session_handle: Option<String>,
    pub env: Option<std::collections::HashMap<String, String>>,
}

#[tauri::command]
pub async fn workspace_spawn(app: AppHandle, state: State<'_, Pq>, payload: WorkspaceSpawnPayload) -> Result<bool, String> {
    let spec = spec_by_id(payload.engine);
    let target = state
        .state
        .lock()
        .unwrap()
        .providers
        .iter()
        .find(|p| p.id == payload.engine.as_str())
        .and_then(|p| p.resolved_path.clone())
        .unwrap_or_else(|| spec.binaries[0].to_string());
    let _ = app;
    let pane_id = payload.pane_id.clone();

    let mut extra: Vec<String> = Vec::new();
    if let Some(m) = &payload.model {
        extra.extend(spec.model_flag_args(m));
    }
    if let Some(handle) = &payload.session_handle {
        if let Some(flags) = resume_flag(payload.engine, handle) {
            extra.extend(flags);
        }
    } else if let Some(r) = pick_resume(&payload.workspace_id, payload.engine, None) {
        if let Some(flags) = resume_flag(payload.engine, &r.handle) {
            extra.extend(flags);
        }
    }

    let lt = resolve_launch(payload.engine, &target, &extra);
    trust_workspace(&payload.cwd);

    let mut env = crate::resolve::yolo_env(payload.engine);
    if let Some(extra_env) = payload.env {
        env.extend(extra_env);
    }
    env = crate::resolve::sanitize_env(&env);
    let (slot, pane_mode) = {
        let g = state.state.lock().unwrap();
        let ws = g.workspaces.iter().find(|w| w.id == payload.workspace_id);
        match ws.and_then(|w| w.panes.iter().position(|p| p.id == pane_id)) {
            Some(i) => {
                let ws = g.workspaces.iter().find(|w| w.id == payload.workspace_id).unwrap();
                ((i + 1) as u32, ws.panes[i].mode)
            }
            None => (0, AgentMode::Build),
        }
    };
    if slot > 0 {
        env.insert("PQ_SLOT".into(), slot.to_string());
    }
    crate::hub::apply_mode_env(&mut env, pane_mode);
    crate::agent_bridge::inject_bridge_env(&state, &pane_id, slot, pane_mode, &mut env);

    let _sc = state.sync.register_session(&pane_id);
    let seed = crate::pty::load_session_log(&payload.workspace_id, &pane_id);
    let ok = state.pty.spawn(
        &pane_id,
        &lt.spawn_file,
        &lt.args,
        &payload.cwd,
        env,
        PtySize2d {
            cols: payload.cols,
            rows: payload.rows,
            cols_px: payload.cols_px as u16,
            rows_px: payload.rows_px as u16,
        },
        payload.engine.as_str(),
        &payload.workspace_id,
        &seed,
    );
    if ok {
        let _ = state.remote.app.emit("board:changed", "spawned");
    }
    Ok(ok)
}

#[tauri::command]
pub async fn workspace_resume(
    _state: State<'_, Pq>,
    workspace_id: String,
    engine: EngineId,
    session_handle: String,
) -> Result<bool, String> {
    let r = pick_resume(&workspace_id, engine, Some(&session_handle));
    Ok(r.is_some())
}

// ---------------------------------------------------------------- workspaces

const NOT_FOUND_WS: &str = "Nie znaleziono projektu.";
const NOT_FOUND_PANE: &str = "Nie znaleziono panelu.";

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceUpdatePatch {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub zoomed_pane_id: Option<Option<String>>,
}

fn valid_model_id(m: &str) -> bool {
    static MODEL_RE: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| {
        regex::Regex::new(r"^[A-Za-z0-9_./:+-]{1,128}$").unwrap()
    });
    MODEL_RE.is_match(m)
}

fn idle_pane(title: String) -> PaneState {
    PaneState {
        id: new_id(),
        engine: None,
        title,
        title_locked: None,
        model: None,
        session_handle: None,
        session_id: None,
        parent_session_id: None,
        area: None,
        mode: AgentMode::Build,
        browser_access: BrowserAccess::Off,
        orchestrator: false,
        orchestrator_max_rounds: pq_core::brain::BRAIN_DEFAULT_MAX_ROUNDS,
    }
}

fn empty_panes(layout: u8, engines: &[EngineId]) -> Vec<PaneState> {
    let n = crate::shared::pane_count(layout).clamp(1, MAX_PANES);
    let areas = default_areas(n);
    (0..n)
        .map(|i| {
            let engine = if engines.is_empty() {
                None
            } else {
                Some(engines[i % engines.len()])
            };
            let title = match engine {
                Some(e) => spec_by_id(e).name.to_string(),
                None => format!("pane {}", i + 1),
            };
            let mut p = idle_pane(title);
            p.engine = engine;
            p.area = Some(areas[i]);
            p
        })
        .collect()
}

fn ws_create(
    snap: &mut AppSnapshot,
    title: String,
    cwd: String,
    layout: u8,
    engines: Vec<EngineId>,
) -> Result<Workspace, String> {
    if !crate::shared::layout_valid(layout) {
        return Err("Invalid layout".to_string());
    }
    let title = {
        let t = title.trim();
        if t.is_empty() {
            "untitled".to_string()
        } else {
            t.to_string()
        }
    };
    let cwd = {
        let c = cwd.trim();
        if c.is_empty() {
            crate::env::home_dir().to_string_lossy().to_string()
        } else {
            c.to_string()
        }
    };
    let enabled: Vec<&str> = snap
        .providers
        .iter()
        .filter(|p| p.enabled)
        .map(|p| p.id.as_str())
        .collect();
    let engines: Vec<EngineId> = engines
        .into_iter()
        .filter(|e| enabled.contains(&e.as_str()) || e.is_raw_shell())
        .collect();
    let now = millis();
    let ws = Workspace {
        id: new_id(),
        title,
        cwd: cwd.clone(),
        layout,
        panes: empty_panes(layout, &engines),
        zoomed_pane_id: None,
        created_at: now,
        updated_at: now,
    };
    // best-effort like index.ts: trust must never block workspace creation
    trust_workspace(&cwd);
    snap.workspaces.insert(0, ws.clone());
    snap.active_workspace_id = Some(ws.id.clone());
    Ok(ws)
}

fn ws_update(snap: &mut AppSnapshot, id: &str, patch: WorkspaceUpdatePatch) -> Result<(), String> {
    let ws = snap
        .workspaces
        .iter_mut()
        .find(|w| w.id == id)
        .ok_or_else(|| NOT_FOUND_WS.to_string())?;
    if let Some(title) = patch.title {
        ws.title = title;
    }
    if let Some(cwd) = patch.cwd {
        if cwd != ws.cwd {
            ws.cwd = cwd.clone();
            trust_workspace(&cwd);
        }
    }
    if let Some(zoomed) = patch.zoomed_pane_id {
        match zoomed {
            None => ws.zoomed_pane_id = None,
            Some(pid) => {
                if ws.panes.iter().any(|p| p.id == pid) {
                    ws.zoomed_pane_id = Some(pid);
                }
            }
        }
    }
    ws.updated_at = millis();
    Ok(())
}

/// Removes the workspace, fixes `active_workspace_id`, returns pane ids to kill.
fn ws_remove(snap: &mut AppSnapshot, id: &str) -> Vec<String> {
    let Some(pos) = snap.workspaces.iter().position(|w| w.id == id) else {
        return Vec::new();
    };
    let ws = snap.workspaces.remove(pos);
    if snap.active_workspace_id.as_deref() == Some(id) {
        snap.active_workspace_id = snap.workspaces.first().map(|w| w.id.clone());
    }
    ws.panes.into_iter().map(|p| p.id).collect()
}

fn ws_select(snap: &mut AppSnapshot, id: Option<String>) -> Result<(), String> {
    match id {
        None => {
            snap.active_workspace_id = None;
            Ok(())
        }
        Some(id) => {
            if !snap.workspaces.iter().any(|w| w.id == id) {
                return Err(NOT_FOUND_WS.to_string());
            }
            snap.active_workspace_id = Some(id);
            Ok(())
        }
    }
}

/// Reorders workspaces; `Ok(true)` when the order changed. Validation mirrors
/// `workspaces:reorder` (non-empty, <= 64, ids valid, no duplicates, same length).
fn ws_reorder(snap: &mut AppSnapshot, ids: &[String]) -> Result<bool, String> {
    let invalid = || "Invalid workspace order".to_string();
    if ids.is_empty() || ids.len() > 64 || ids.len() != snap.workspaces.len() {
        return Err(invalid());
    }
    if ids.iter().any(|id| id.is_empty() || id.len() > 128) {
        return Err(invalid());
    }
    let mut seen = std::collections::HashSet::new();
    if ids.iter().any(|id| !seen.insert(id.as_str())) {
        return Err(invalid());
    }
    let Some(next) = reorder_by_ids(snap.workspaces.clone(), ids, |w| w.id.as_str()) else {
        return Ok(false);
    };
    snap.workspaces = next;
    Ok(true)
}

/// Mirrors `workspaces:setLayout`: keep the first `n` panes, kill the rest;
/// add idle panes when short; re-tile with `defaultAreas`; drop a stale zoom.
/// Returns the dropped pane ids (caller kills their PTYs).
fn ws_set_layout(snap: &mut AppSnapshot, id: &str, layout: u8) -> Result<Vec<String>, String> {
    if !crate::shared::layout_valid(layout) {
        return Err("Invalid layout".to_string());
    }
    let n = crate::shared::pane_count(layout).min(MAX_PANES);
    let ws = snap
        .workspaces
        .iter_mut()
        .find(|w| w.id == id)
        .ok_or_else(|| NOT_FOUND_WS.to_string())?;
    let mut panes = std::mem::take(&mut ws.panes);
    let dropped: Vec<String> = if panes.len() > n {
        panes.split_off(n).into_iter().map(|p| p.id).collect()
    } else {
        while panes.len() < n {
            let title = format!("pane {}", panes.len() + 1);
            panes.push(idle_pane(title));
        }
        Vec::new()
    };
    let areas = default_areas(n);
    apply_areas_to_panes(&mut panes, &areas);
    let zoomed = match &ws.zoomed_pane_id {
        Some(zid) if panes.iter().any(|p| &p.id == zid) => ws.zoomed_pane_id.clone(),
        _ => None,
    };
    ws.layout = n as u8;
    ws.panes = panes;
    ws.zoomed_pane_id = zoomed;
    ws.updated_at = millis();
    Ok(dropped)
}

/// Mirrors `workspaces:setPane` + `updatePaneTitle`. On engine or model change
/// the pane starts a new conversation lineage (old session id becomes parent).
fn ws_set_pane(
    snap: &mut AppSnapshot,
    workspace_id: &str,
    pane_id: &str,
    patch: &PanePatch,
) -> Result<(), String> {
    if let Some(Some(m)) = &patch.model {
        if !valid_model_id(m) {
            return Err("Invalid pane patch".to_string());
        }
    }
    let ws = snap
        .workspaces
        .iter_mut()
        .find(|w| w.id == workspace_id)
        .ok_or_else(|| NOT_FOUND_WS.to_string())?;
    let p = ws
        .panes
        .iter_mut()
        .find(|p| p.id == pane_id)
        .ok_or_else(|| NOT_FOUND_PANE.to_string())?;
    let new_engine = match &patch.engine {
        Some(e) => *e,
        None => p.engine,
    };
    let engine_name = new_engine
        .map(|e| spec_by_id(e).name)
        .unwrap_or("idle");
    let engine_changed = matches!(&patch.engine, Some(e) if *e != p.engine);
    let model_changed = match &patch.model {
        Some(m) => *m != p.model,
        None => false,
    };
    // updatePaneTitle: a title without an explicit lock is an automatic source
    // and must not overwrite a user's locked title.
    let mut title = p.title.clone();
    if let Some(t) = &patch.title {
        if !p.title_locked.unwrap_or(false) || patch.title_locked.is_some() {
            title = t.clone();
        }
    } else if patch.engine.is_some() && !p.title_locked.unwrap_or(false) {
        title = engine_name.to_string();
    }
    p.engine = new_engine;
    p.title = title;
    p.title_locked = patch.title_locked.or(p.title_locked);
    if let Some(m) = &patch.model {
        p.model = m.clone();
    }
    if let Some(m) = patch.mode {
        p.mode = m;
    }
    if let Some(b) = patch.browser_access {
        p.browser_access = b;
    }
    if engine_changed || model_changed {
        p.parent_session_id = p.parent_session_id.take().or_else(|| p.session_id.clone());
        p.session_id = Some(new_id());
        p.session_handle = None;
    }
    ws.updated_at = millis();
    Ok(())
}

/// True slot swap: panes trade positions and areas (`Ok(false)` = no-op).
fn ws_swap_panes(
    snap: &mut AppSnapshot,
    workspace_id: &str,
    a_id: &str,
    b_id: &str,
) -> Result<bool, String> {
    if a_id.is_empty() || b_id.is_empty() || a_id == b_id {
        return Ok(false);
    }
    let ws = snap
        .workspaces
        .iter_mut()
        .find(|w| w.id == workspace_id)
        .ok_or_else(|| NOT_FOUND_WS.to_string())?;
    let ai = ws
        .panes
        .iter()
        .position(|p| p.id == a_id)
        .ok_or_else(|| NOT_FOUND_PANE.to_string())?;
    let bi = ws
        .panes
        .iter()
        .position(|p| p.id == b_id)
        .ok_or_else(|| NOT_FOUND_PANE.to_string())?;
    if ai == bi {
        return Ok(false);
    }
    let resolved = resolve_areas(&ws.panes);
    let mut area_a: Option<Area> = None;
    let mut area_b: Option<Area> = None;
    for (p, a) in ws.panes.iter().zip(resolved.iter()) {
        if p.id == a_id {
            area_a = Some(*a);
        }
        if p.id == b_id {
            area_b = Some(*a);
        }
    }
    let mut pa = ws.panes[ai].clone();
    let mut pb = ws.panes[bi].clone();
    pa.area = area_b;
    pb.area = area_a;
    ws.panes[ai] = pb;
    ws.panes[bi] = pa;
    ws.updated_at = millis();
    Ok(true)
}

fn ws_resize(
    snap: &mut AppSnapshot,
    workspace_id: &str,
    pane_id: &str,
    edge: ResizeEdge,
    dx: f64,
    dy: f64,
) -> Result<bool, String> {
    if !dx.is_finite() || !dy.is_finite() {
        return Err("Invalid pane resize".to_string());
    }
    let ws = snap
        .workspaces
        .iter_mut()
        .find(|w| w.id == workspace_id)
        .ok_or_else(|| NOT_FOUND_WS.to_string())?;
    if ws.zoomed_pane_id.is_some() || !ws.panes.iter().any(|p| p.id == pane_id) {
        return Err("Pane cannot be resized".to_string());
    }
    let current = resolve_areas(&ws.panes);
    let Some(next) = resize_panes(&current, &ws.panes, pane_id, edge, dx, dy) else {
        return Ok(false);
    };
    apply_areas_to_panes(&mut ws.panes, &next);
    ws.updated_at = millis();
    Ok(true)
}

fn ws_snap(snap: &mut AppSnapshot, workspace_id: &str, pane_id: &str, zone: &str) -> Result<bool, String> {
    if pane_id.is_empty() || zone.is_empty() {
        return Ok(false);
    }
    let ws = snap
        .workspaces
        .iter_mut()
        .find(|w| w.id == workspace_id)
        .ok_or_else(|| NOT_FOUND_WS.to_string())?;
    let Some(idx) = ws.panes.iter().position(|p| p.id == pane_id) else {
        return Err(NOT_FOUND_PANE.to_string());
    };
    if zone == "full" {
        ws.zoomed_pane_id = Some(pane_id.to_string());
        ws.updated_at = millis();
        return Ok(true);
    }
    let Some(areas) = snap_areas(ws.panes.len(), idx, zone) else {
        return Ok(false);
    };
    apply_areas_to_panes(&mut ws.panes, &areas);
    ws.updated_at = millis();
    Ok(true)
}

/// Add one idle pane; re-tile with `defaultAreas`; drop zoom. False at MAX_PANES.
fn ws_add_pane(snap: &mut AppSnapshot, workspace_id: &str) -> bool {
    let Some(ws) = snap.workspaces.iter_mut().find(|w| w.id == workspace_id) else {
        return false;
    };
    if ws.panes.len() >= MAX_PANES {
        return false;
    }
    let title = format!("pane {}", ws.panes.len() + 1);
    ws.panes.push(idle_pane(title));
    let areas = default_areas(ws.panes.len());
    apply_areas_to_panes(&mut ws.panes, &areas);
    ws.layout = ws.panes.len() as u8;
    ws.zoomed_pane_id = None;
    ws.updated_at = millis();
    true
}

/// Close a pane: re-tile the rest; the last pane is reset to idle (`pane 1`,
/// engine None, clean titleLocked/model/sessionHandle) and keeps its id/lineage.
fn ws_remove_pane(snap: &mut AppSnapshot, workspace_id: &str, pane_id: &str) -> bool {
    let Some(ws) = snap.workspaces.iter_mut().find(|w| w.id == workspace_id) else {
        return false;
    };
    let Some(pos) = ws.panes.iter().position(|p| p.id == pane_id) else {
        return false;
    };
    let pane = ws.panes.remove(pos);
    if ws.panes.is_empty() {
        ws.panes.push(PaneState {
            engine: None,
            title: "pane 1".to_string(),
            title_locked: Some(false),
            model: None,
            session_handle: None,
            ..pane
        });
    }
    let areas = default_areas(ws.panes.len());
    apply_areas_to_panes(&mut ws.panes, &areas);
    ws.layout = ws.panes.len() as u8;
    if ws.zoomed_pane_id.as_deref() == Some(pane_id) {
        ws.zoomed_pane_id = None;
    }
    ws.updated_at = millis();
    true
}

#[tauri::command]
pub fn workspace_create(
    app: AppHandle,
    state: State<'_, Pq>,
    title: String,
    cwd: String,
    layout: u8,
    engines: Vec<EngineId>,
) -> Result<Workspace, String> {
    let (ws, snap) = {
        let mut g = state.state.lock().unwrap();
        let ws = ws_create(&mut g, title, cwd, layout, engines)?;
        (ws, g.clone())
    };
    emit_state(&app, &snap)?;
    Ok(ws)
}

#[tauri::command]
pub fn workspace_update(
    app: AppHandle,
    state: State<'_, Pq>,
    id: String,
    patch: WorkspaceUpdatePatch,
) -> Result<(), String> {
    if id.is_empty() || id.len() > 128 {
        return Err("Invalid workspace id".to_string());
    }
    let snap = {
        let mut g = state.state.lock().unwrap();
        ws_update(&mut g, &id, patch)?;
        g.clone()
    };
    emit_state(&app, &snap)
}

#[tauri::command]
pub fn workspace_remove(app: AppHandle, state: State<'_, Pq>, id: String) -> Result<(), String> {
    if id.is_empty() || id.len() > 128 {
        return Err("Invalid workspace id".to_string());
    }
    let (panes, snap) = {
        let mut g = state.state.lock().unwrap();
        let panes = ws_remove(&mut g, &id);
        (panes, g.clone())
    };
    for pid in panes {
        state.sync.forget_session(&pid);
        state.pty.kill_pane(&pid);
    }
    emit_state(&app, &snap)
}

#[tauri::command]
pub fn workspace_reorder(app: AppHandle, state: State<'_, Pq>, ids: Vec<String>) -> Result<(), String> {
    let snap = {
        let mut g = state.state.lock().unwrap();
        if !ws_reorder(&mut g, &ids)? {
            return Ok(());
        }
        g.clone()
    };
    emit_state(&app, &snap)
}

#[tauri::command]
pub fn workspace_select(app: AppHandle, state: State<'_, Pq>, id: Option<String>) -> Result<(), String> {
    if let Some(ref s) = id {
        if s.is_empty() || s.len() > 128 {
            return Err("Invalid workspace id".to_string());
        }
    }
    let snap = {
        let mut g = state.state.lock().unwrap();
        ws_select(&mut g, id)?;
        g.clone()
    };
    emit_state(&app, &snap)
}

#[tauri::command]
pub async fn workspace_pick_folder(app: AppHandle) -> Result<Option<String>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title("katalog workspace")
        .pick_folder(move |f| {
            let _ = tx.send(f);
        });
    let picked = rx.await.map_err(|e| format!("dialog: {e}"))?;
    Ok(picked
        .and_then(|p| p.into_path().ok())
        .map(|p| p.to_string_lossy().to_string()))
}

#[tauri::command]
pub fn workspace_open_folder(app: AppHandle, state: State<'_, Pq>, id: String) -> Result<(), String> {
    if id.is_empty() || id.len() > 128 {
        return Err("Invalid workspace id".to_string());
    }
    let cwd = {
        let g = state.state.lock().unwrap();
        g.workspaces
            .iter()
            .find(|w| w.id == id)
            .map(|w| w.cwd.clone())
            .ok_or_else(|| NOT_FOUND_WS.to_string())?
    };
    if cwd.is_empty() || !std::path::Path::new(&cwd).is_dir() {
        return Err("Katalog projektu nie istnieje lub nie jest folderem.".to_string());
    }
    app.opener()
        .open_path(cwd, None::<&str>)
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn workspace_set_layout(
    app: AppHandle,
    state: State<'_, Pq>,
    id: String,
    layout: u8,
) -> Result<(), String> {
    if id.is_empty() || id.len() > 128 {
        return Err("Invalid workspace id".to_string());
    }
    let (dropped, snap) = {
        let mut g = state.state.lock().unwrap();
        let dropped = ws_set_layout(&mut g, &id, layout)?;
        (dropped, g.clone())
    };
    for pid in dropped {
        state.sync.forget_session(&pid);
        state.pty.kill_pane(&pid);
    }
    emit_state(&app, &snap)
}

#[tauri::command]
pub fn workspace_set_pane(
    app: AppHandle,
    state: State<'_, Pq>,
    workspace_id: String,
    pane_id: String,
    patch: PanePatch,
) -> Result<(), String> {
    if workspace_id.is_empty()
        || workspace_id.len() > 128
        || pane_id.is_empty()
        || pane_id.len() > 128
    {
        return Err("Invalid pane patch".to_string());
    }
    let snap = {
        let mut g = state.state.lock().unwrap();
        ws_set_pane(&mut g, &workspace_id, &pane_id, &patch)?;
        g.clone()
    };
    emit_state(&app, &snap)
}

#[tauri::command]
pub fn workspace_swap_panes(
    app: AppHandle,
    state: State<'_, Pq>,
    workspace_id: String,
    a_id: String,
    b_id: String,
) -> Result<(), String> {
    if workspace_id.is_empty() || workspace_id.len() > 128 {
        return Err("Invalid workspace id".to_string());
    }
    let snap = {
        let mut g = state.state.lock().unwrap();
        if !ws_swap_panes(&mut g, &workspace_id, &a_id, &b_id)? {
            return Ok(());
        }
        g.clone()
    };
    emit_state(&app, &snap)
}

#[tauri::command]
pub fn workspace_resize_pane(
    app: AppHandle,
    state: State<'_, Pq>,
    workspace_id: String,
    pane_id: String,
    edge: String,
    dx: f64,
    dy: f64,
) -> Result<(), String> {
    if workspace_id.is_empty()
        || workspace_id.len() > 128
        || pane_id.is_empty()
        || pane_id.len() > 128
    {
        return Err("Invalid pane resize".to_string());
    }
    let edge = ResizeEdge::parse(&edge).ok_or_else(|| "Invalid pane resize".to_string())?;
    let snap = {
        let mut g = state.state.lock().unwrap();
        if !ws_resize(&mut g, &workspace_id, &pane_id, edge, dx, dy)? {
            return Ok(());
        }
        g.clone()
    };
    emit_state(&app, &snap)
}

#[tauri::command]
pub fn workspace_snap_pane(
    app: AppHandle,
    state: State<'_, Pq>,
    workspace_id: String,
    pane_id: String,
    zone: String,
) -> Result<(), String> {
    if workspace_id.is_empty()
        || workspace_id.len() > 128
        || pane_id.len() > 128
    {
        return Err("Invalid pane snap".to_string());
    }
    let snap = {
        let mut g = state.state.lock().unwrap();
        if !ws_snap(&mut g, &workspace_id, &pane_id, &zone)? {
            return Ok(());
        }
        g.clone()
    };
    emit_state(&app, &snap)
}

#[tauri::command]
pub fn workspace_add_pane(app: AppHandle, state: State<'_, Pq>, workspace_id: String) -> Result<bool, String> {
    if workspace_id.is_empty() || workspace_id.len() > 128 {
        return Err("Invalid workspace id".to_string());
    }
    let (added, snap) = {
        let mut g = state.state.lock().unwrap();
        let added = ws_add_pane(&mut g, &workspace_id);
        if !added {
            return Ok(false);
        }
        (added, g.clone())
    };
    emit_state(&app, &snap)?;
    Ok(added)
}

#[tauri::command]
pub fn workspace_remove_pane(
    app: AppHandle,
    state: State<'_, Pq>,
    workspace_id: String,
    pane_id: String,
) -> Result<bool, String> {
    if workspace_id.is_empty()
        || workspace_id.len() > 128
        || pane_id.is_empty()
        || pane_id.len() > 128
    {
        return Err("Invalid pane close".to_string());
    }
    let (removed, snap) = {
        let mut g = state.state.lock().unwrap();
        let removed = ws_remove_pane(&mut g, &workspace_id, &pane_id);
        if !removed {
            return Ok(false);
        }
        (removed, g.clone())
    };
    state.sync.forget_session(&pane_id);
    state.pty.kill_pane(&pane_id);
    emit_state(&app, &snap)?;
    Ok(removed)
}

// ---------------------------------------------------------------- board / usage

#[tauri::command]
pub fn board_set_active(app: AppHandle, state: State<'_, Pq>, workspace_id: String) -> Result<(), String> {
    let snap = {
        let mut g = state.state.lock().unwrap();
        g.active_workspace_id = Some(workspace_id);
        g.clone()
    };
    emit_state(&app, &snap)
}

/// TS `board:get` shape (`cwd`, `boardPath`, `updatedAt`, `panes`, `git`, `notes`)
/// derived from the active workspace; `null` when there is no active workspace.
#[tauri::command]
pub fn board_get(state: State<'_, Pq>) -> Option<crate::shared::BoardSnapshot> {
    let g = state.state.lock().unwrap();
    let ws = g
        .workspaces
        .iter()
        .find(|w| g.active_workspace_id.as_deref() == Some(w.id.as_str()))?;
    let panes: Vec<crate::shared::BoardPane> = ws
        .panes
        .iter()
        .filter_map(|p| {
            let engine = p.engine?;
            Some(crate::shared::BoardPane {
                pane_id: p.id.clone(),
                engine,
                title: p.title.clone(),
                files: Vec::new(),
                alive: state.pty.is_alive(&p.id),
            })
        })
        .collect();
    Some(crate::shared::BoardSnapshot {
        cwd: ws.cwd.clone(),
        board_path: pq_core::board::board_md_path(&ws.cwd)
            .to_string_lossy()
            .to_string(),
        updated_at: millis(),
        panes,
        git: Vec::new(),
        notes: Vec::new(),
    })
}

#[tauri::command]
pub fn usage_get() -> serde_json::Value {
    serde_json::json!({})
}

#[tauri::command]
pub fn usage_update_panes(
    state: State<'_, Pq>,
    enabled: Vec<String>,
    mapped: Vec<(String, String)>,
) {
    state.usage.update_panes(enabled, mapped);
}

#[tauri::command]
pub fn usage_reset(state: State<'_, Pq>) {
    state.usage.reset_window();
}

#[tauri::command]
pub fn usage_tick(state: State<'_, Pq>, pane_id: String, cmd: String) -> Option<UsageDelta> {
    state.usage.add_usage(&pane_id, &cmd, millis())
}

// ---------------------------------------------------------------- remote

#[tauri::command]
pub fn remote_info(state: State<'_, Pq>) -> RemoteInfo {
    state.remote.info()
}

#[tauri::command]
pub async fn remote_start(app: AppHandle, state: State<'_, Pq>) -> Result<bool, String> {
    let _ = app;
    state.remote.start().await?;
    Ok(true)
}

#[tauri::command]
pub fn remote_stop(app: AppHandle, state: State<'_, Pq>) -> RemoteInfo {
    let _ = app;
    state.remote.stop(true)
}

#[tauri::command]
pub fn remote_regen_pin(app: AppHandle, state: State<'_, Pq>) -> RemoteInfo {
    let _ = app;
    state.remote.regen_pin()
}

#[tauri::command]
pub async fn remote_tunnel_start(
    _app: AppHandle,
    state: State<'_, Pq>,
    name: String,
) -> Result<String, String> {
    crate::remote::ensure_cloudflared().await?;
    crate::remote::spawn_tunnel(&state.remote.clone_for_conn(), &name).await
}

#[tauri::command]
pub fn remote_tunnel_stop(state: State<'_, Pq>) {
    crate::remote::stop_tunnel(&state.remote);
}

#[tauri::command]
pub async fn remote_ensure_binary() -> Result<String, String> {
    let p = crate::remote::ensure_cloudflared().await?;
    Ok(p.to_string_lossy().to_string())
}

#[tauri::command]
pub fn remote_relay_emit(state: State<'_, Pq>, event: serde_json::Value) {
    match serde_json::from_value::<RelaySyncEvent>(event) {
        Ok(ev) => {
            state.remote.relay.ev(ev);
        }
        Err(_) => {}
    }
}

// ---------------------------------------------------------------- sync

#[tauri::command]
pub fn sync_register_session(state: State<'_, Pq>, pane_id: String) -> String {
    state.sync.register_session(&pane_id).session_id
}

#[tauri::command]
pub fn sync_subscribe(state: State<'_, Pq>, channel: String, pane_id: String) {
    state.sync.subscribe(&channel, &pane_id);
}

#[tauri::command]
pub fn sync_unsubscribe(state: State<'_, Pq>, channel: String, pane_id: String) {
    state.sync.unsubscribe(&channel, &pane_id);
}

#[tauri::command]
pub fn sync_file_event(state: State<'_, Pq>, kind: String, file: String, content: Option<String>) {
    state.sync.file_event(&kind, &file, content.as_deref());
}

#[tauri::command]
pub fn sync_route(state: State<'_, Pq>, kind: String, payload: serde_json::Value) -> Option<String> {
    state.sync.route(&kind, payload, &state.usage)
}

#[tauri::command]
pub fn sync_emit(state: State<'_, Pq>, kind: String, payload: serde_json::Value) {
    state.sync.emit(RelaySyncEvent { kind, payload });
}

// ---------------------------------------------------------------- bridge / voice

#[tauri::command]
pub fn bridge_run_voice_command(command: String) -> VoiceCommandResult {
    crate::bridge::run_voice_command(&command)
}

#[tauri::command]
pub async fn bridge_whisper(state: State<'_, Pq>, job: WhisperJob) -> Result<serde_json::Value, String> {
    state.bridge.run_whisper(job).await
}

// ---------------------------------------------------------------- shell

#[tauri::command]
pub fn shell_open_external(url: String) -> Result<(), String> {
    open::that(&url).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn shell_open_path(path: String) -> Result<(), String> {
    let _ = std::process::Command::new("explorer.exe")
        .arg(&path)
        .creation_flags(0x08000000)
        .spawn();
    Ok(())
}

// ---------------------------------------------------------------- updates

#[tauri::command]
pub async fn update_check() -> Result<crate::update::UpdateInfo, String> {
    crate::update::check_latest().await
}

#[tauri::command]
pub fn update_ignore(version: String) -> bool {
    crate::update::ignore_version(&version);
    true
}

#[tauri::command]
pub fn update_clear_ignored() -> bool {
    crate::update::clear_ignored();
    true
}

// ---------------------------------------------------------------- activity

#[tauri::command]
pub fn activity_get(state: State<'_, Pq>) -> std::collections::HashMap<String, pq_core::activity::PaneActivity> {
    state.activity.lock().unwrap().get()
}

/// TS `activity:focus` handler: validate focused pane, acknowledge unread badge,
/// and notify the renderer with the exact `(workspaceId, paneId)` shape.
#[tauri::command]
pub fn activity_focus(
    app: AppHandle,
    state: State<'_, Pq>,
    workspace_id: Option<String>,
    pane_id: Option<String>,
) -> Result<(), String> {
    if workspace_id.is_none() && pane_id.is_none() {
        *state.focused_pane.lock().unwrap() = None;
        return Ok(());
    }
    let (Some(ws_id), Some(pane_id)) = (workspace_id, pane_id) else {
        return Err("Invalid terminal focus".to_string());
    };
    if ws_id.len() > 128 || pane_id.len() > 128 {
        return Err("Invalid terminal focus".to_string());
    }
    {
        let g = state.state.lock().unwrap();
        let ws = g
            .workspaces
            .iter()
            .find(|w| w.id == ws_id)
            .filter(|_| g.active_workspace_id.as_deref() == Some(ws_id.as_str()))
            .ok_or_else(|| "Invalid terminal focus".to_string())?;
        if !ws.panes.iter().any(|p| p.id == pane_id && p.engine.is_some()) {
            return Err("Invalid terminal focus".to_string());
        }
        if let Some(z) = &ws.zoomed_pane_id {
            if z != &pane_id {
                return Err("Invalid terminal focus".to_string());
            }
        }
    }
    *state.focused_pane.lock().unwrap() = Some(pane_id.clone());
    let window_ok = app
        .get_window("main")
        .map(|w| w.is_focused().unwrap_or(false) && w.is_visible().unwrap_or(false))
        .unwrap_or(false);
    if !window_ok {
        *state.focused_pane.lock().unwrap() = None;
        return Ok(());
    }
    state.activity.lock().unwrap().acknowledge(&pane_id);
    if let Err(e) = app.emit(
        "activity:focus",
        serde_json::json!({ "workspaceId": ws_id, "paneId": pane_id }),
    ) {
        eprintln!("pq: emit activity:focus failed: {e}");
    }
    Ok(())
}

// ---------------------------------------------------------------- panes fill

async fn wait_alive(pq: &Pq, pane_id: &str, timeout_ms: u64) -> bool {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
    loop {
        if pq.pty.is_alive(pane_id) {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    }
}

/// TS `panes:fill` / `fillPanes`: give every empty pane in the target workspace
/// the engine, wait for the spawned PTYs and send the optional prompt.
pub(crate) async fn panes_fill_impl(
    app: AppHandle,
    pq: &Pq,
    engine: String,
    prompt: Option<String>,
    skip_pane_id: Option<String>,
    workspace_id: Option<String>,
) -> Result<Vec<u32>, String> {
    let Some(engine_id) = parse_engine(&engine) else {
        return Ok(Vec::new());
    };
    let spec = spec_by_id(engine_id);
    let ws_snapshot = {
        let g = pq.state.lock().unwrap();
        match &workspace_id {
            Some(id) => g.workspaces.iter().find(|w| w.id == *id).cloned(),
            None => g
                .workspaces
                .iter()
                .find(|w| g.active_workspace_id.as_deref() == Some(w.id.as_str()))
                .cloned(),
        }
    };
    let Some(ws) = ws_snapshot else {
        return Ok(Vec::new());
    };
    let skip_slot: u32 = skip_pane_id
        .as_deref()
        .and_then(|id| ws.panes.iter().position(|p| p.id == id))
        .map(|i| (i + 1) as u32)
        .unwrap_or(0);
    let targets: Vec<(String, u32)> = ws
        .panes
        .iter()
        .enumerate()
        .filter(|(i, p)| ((i + 1) as u32) != skip_slot && p.engine.is_none())
        .map(|(i, p)| (p.id.clone(), (i + 1) as u32))
        .collect();
    if !targets.is_empty() {
        let snap = {
            let mut g = pq.state.lock().unwrap();
            if let Some(w) = g.workspaces.iter_mut().find(|w| w.id == ws.id) {
                for p in w.panes.iter_mut() {
                    if targets.iter().any(|(id, _)| id == &p.id) {
                        p.engine = Some(engine_id);
                        if p.title_locked != Some(true) {
                            p.title = spec.name.to_string();
                        }
                    }
                }
                pq_core::store::touch_workspace(w);
            }
            g.clone()
        };
        emit_state(&app, &snap)?;
    }
    let mut spawned: Vec<u32> = Vec::new();
    for (pane_id, slot) in &targets {
        if wait_alive(pq, pane_id, 14_000).await {
            spawned.push(*slot);
        }
    }
    spawned.sort_unstable();
    if let Some(prompt) = prompt.filter(|p| !p.trim().is_empty()) {
        if !spawned.is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(2_500)).await;
        }
        let fresh_panes = {
            let g = pq.state.lock().unwrap();
            let target = g
                .workspaces
                .iter()
                .find(|w| w.id == ws.id)
                .or_else(|| {
                    g.workspaces
                        .iter()
                        .find(|w| g.active_workspace_id.as_deref() == Some(w.id.as_str()))
                });
            target.map(|w| w.panes.clone()).unwrap_or_default()
        };
        let payload = if prompt.ends_with('\r') || prompt.ends_with('\n') {
            prompt
        } else {
            format!("{prompt}\r")
        };
        for (i, p) in fresh_panes.iter().enumerate() {
            let slot = (i + 1) as u32;
            if skip_slot != 0 && slot == skip_slot {
                continue;
            }
            if p.engine != Some(engine_id) {
                continue;
            }
            if !pq.pty.is_alive(&p.id) {
                let _ = wait_alive(pq, &p.id, 4_000).await;
            }
            pq.pty.write(&p.id, &payload);
        }
    }
    Ok(spawned)
}

#[tauri::command]
pub async fn panes_fill(
    app: AppHandle,
    state: State<'_, Pq>,
    engine: String,
    prompt: Option<String>,
    skip_pane_id: Option<String>,
) -> Result<Vec<u32>, String> {
    panes_fill_impl(app, &state, engine, prompt, skip_pane_id, None).await
}

// ---------------------------------------------------------------- zoom

fn apply_zoom(app: &AppHandle, state: &State<'_, Pq>, next_raw: f64) -> Result<f64, String> {
    if !next_raw.is_finite() {
        return Err("Invalid zoom".to_string());
    }
    let (zoom, snap) = {
        let mut g = state.state.lock().unwrap();
        let base = g.ui.clone();
        let patch = serde_json::json!({ "zoom": next_raw });
        g.ui = pq_core::store::sanitize_ui(Some(&patch), &base);
        let zoom = g.ui.zoom;
        if let Some(w) = app.get_webview("main") {
            w.set_zoom(zoom).map_err(|e| e.to_string())?;
        }
        (zoom, g.clone())
    };
    emit_state(app, &snap)?;
    Ok(zoom)
}

#[tauri::command]
pub fn zoom_step(app: AppHandle, state: State<'_, Pq>, delta: f64) -> Result<f64, String> {
    if !delta.is_finite() {
        return Err("Invalid zoom".to_string());
    }
    let base = state.state.lock().unwrap().ui.zoom;
    apply_zoom(&app, &state, base + delta)
}

#[tauri::command]
pub fn zoom_reset(app: AppHandle, state: State<'_, Pq>) -> Result<f64, String> {
    apply_zoom(&app, &state, 1.0)
}

// ---------------------------------------------------------------- clipboard

const PS_READ_TEXT: &str = "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; Add-Type -AssemblyName System.Windows.Forms; $t = [System.Windows.Forms.Clipboard]::GetText(); if ($t) { [Console]::Out.Write($t) }";
const PS_SAVE_IMAGE: &str = "Add-Type -AssemblyName System.Windows.Forms; Add-Type -AssemblyName System.Drawing; $img = [System.Windows.Forms.Clipboard]::GetImage(); if ($img -ne $null) { $img.Save($env:PQ_IMG_PATH, [System.Drawing.Imaging.ImageFormat]::Png); exit 0 }; exit 1";
const PS_WRITE_TEXT: &str = "[Console]::InputEncoding = New-Object System.Text.UTF8Encoding($false); $t = [Console]::In.ReadToEnd(); Set-Clipboard -Value $t";

fn ps_run(
    script: &str,
    stdin_data: Option<&str>,
    extra_env: &[(&str, &str)],
) -> Result<std::process::Output, String> {
    use std::io::Write as _;
    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-STA", "-Command", script]);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(0x08000000);
    cmd.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("powershell unavailable: {e}"))?;
    if let Some(data) = stdin_data {
        if let Some(mut si) = child.stdin.take() {
            let _ = si.write_all(data.as_bytes());
        }
    }
    child
        .wait_with_output()
        .map_err(|e| format!("powershell failed: {e}"))
}

/// Save the clipboard image (if any) as `<active ws cwd>/.pq/drops/clipboard-<ts>.png`.
/// Returns the path relative to the workspace cwd (Electron `readImage` branch) or "".
fn save_clipboard_image_png(state: &State<'_, Pq>) -> Result<String, String> {
    let cwd = {
        let g = state.state.lock().unwrap();
        g.workspaces
            .iter()
            .find(|w| g.active_workspace_id.as_deref() == Some(w.id.as_str()))
            .map(|w| w.cwd.clone())
            .unwrap_or_default()
    };
    if cwd.is_empty() {
        return Ok(String::new());
    }
    let dir = std::path::Path::new(&cwd).join(".pq").join("drops");
    std::fs::create_dir_all(&dir).map_err(|e| format!("drops dir failed: {e}"))?;
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let filename = format!("clipboard-{ts}.png");
    let filepath = dir.join(&filename);
    let path_str = filepath.to_string_lossy().to_string();
    let out = ps_run(PS_SAVE_IMAGE, None, &[("PQ_IMG_PATH", path_str.as_str())])?;
    let saved = filepath
        .metadata()
        .map(|m| m.len() > 0)
        .unwrap_or(false);
    if out.status.success() && saved {
        Ok(format!(".pq\\drops\\{filename}"))
    } else {
        Ok(String::new())
    }
}

#[tauri::command]
pub fn term_clipboard_read(state: State<'_, Pq>) -> Result<String, String> {
    let out = ps_run(PS_READ_TEXT, None, &[])?;
    if !out.status.success() {
        return Err(format!(
            "clipboard read failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    if !text.is_empty() {
        return Ok(text);
    }
    save_clipboard_image_png(&state)
}

#[tauri::command]
pub fn term_clipboard_read_image(state: State<'_, Pq>) -> Result<String, String> {
    save_clipboard_image_png(&state)
}

#[tauri::command]
pub fn term_clipboard_write(text: String) -> Result<(), String> {
    let out = ps_run(PS_WRITE_TEXT, Some(&text), &[])?;
    if !out.status.success() {
        return Err(format!(
            "clipboard write failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------- CLI updater / lifecycle

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct CliUpdateOptions {
    #[serde(default)]
    pub ids: Option<Vec<EngineId>>,
    #[serde(default)]
    pub stop_running: Option<bool>,
}

#[tauri::command]
pub async fn engines_lifecycle(
    id: String,
    action: String,
) -> Result<crate::cli_update::LifecycleOutcome, String> {
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        crate::cli_update::run_lifecycle(&id, &action)
    })
    .await
    .map_err(|e| format!("błąd zadania: {e}"))?;
    Ok(outcome)
}

#[tauri::command]
pub async fn cli_update_check(state: State<'_, Pq>) -> Result<pq_core::cli_updater::CliUpdateSnapshot, String> {
    if state
        .cli_update
        .busy
        .load(std::sync::atomic::Ordering::SeqCst)
    {
        return Err("aktualizacja już trwa".to_string());
    }
    let providers = state.state.lock().unwrap().providers.clone();
    let snap = tauri::async_runtime::spawn_blocking(move || {
        crate::cli_update::check_all(&providers)
    })
    .await
    .map_err(|e| format!("błąd sprawdzania wersji: {e}"))?;
    if !state
        .cli_update
        .busy
        .load(std::sync::atomic::Ordering::SeqCst)
    {
        *state.cli_update.snapshot.lock().unwrap() = snap.clone();
        let _ = state.cli_update.app.emit("cli:update", &snap);
    }
    Ok(snap)
}

#[tauri::command]
pub fn cli_update_all(
    app: AppHandle,
    state: State<'_, Pq>,
    options: CliUpdateOptions,
) -> Result<pq_core::cli_updater::CliUpdateSnapshot, String> {
    crate::cli_update::start_update(
        &app,
        &state.cli_update,
        options.ids,
        options.stop_running.unwrap_or(false),
    )
}

#[tauri::command]
pub fn cli_update_retry(
    app: AppHandle,
    state: State<'_, Pq>,
    id: EngineId,
    stop_running: Option<bool>,
) -> Result<pq_core::cli_updater::CliUpdateSnapshot, String> {
    crate::cli_update::start_update(
        &app,
        &state.cli_update,
        Some(vec![id]),
        stop_running.unwrap_or(false),
    )
}

#[tauri::command]
pub fn sync_start(app: AppHandle, state: State<'_, Pq>) -> Result<bool, String> {
    match crate::cli_update::start_update(&app, &state.cli_update, None, false) {
        Ok(_) => Ok(true),
        Err(e) if e == "aktualizacja już trwa" => Ok(false),
        Err(e) => Err(e),
    }
}

#[tauri::command]
pub fn sync_last(state: State<'_, Pq>) -> crate::shared::SyncEvent {
    state.cli_update.last_sync()
}

// ---------------------------------------------------------------- Plan / Build modes

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PaneSetModePayload {
    pub workspace_id: String,
    pub pane_id: String,
    pub mode: AgentMode,
    #[serde(default)]
    pub inject: Option<bool>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PaneModeResult {
    pub ok: bool,
    pub mode: AgentMode,
    pub injected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_file: Option<String>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ModePrompts {
    pub plan: String,
    pub build: String,
    pub plan_dir: String,
}

/// UI-only mode switch: persists `pane.mode`. By default it injects nothing —
/// the prompt is bundled with the first user message in the UI (OpenCode
/// behaviour). `inject: true` is the manual "Wyślij prompt" path.
#[tauri::command]
pub async fn pane_set_mode(
    app: AppHandle,
    state: State<'_, Pq>,
    payload: PaneSetModePayload,
) -> Result<PaneModeResult, String> {
    let (snap, prompt, browser_access) = {
        let mut g = state.state.lock().unwrap_or_else(|e| e.into_inner());
        let custom = g.ui.plan_dir.clone();
        let ws = g
            .workspaces
            .iter_mut()
            .find(|w| w.id == payload.workspace_id)
            .ok_or_else(|| NOT_FOUND_WS.to_string())?;
        let cwd = ws.cwd.clone();
        let p = ws
            .panes
            .iter_mut()
            .find(|p| p.id == payload.pane_id)
            .ok_or_else(|| NOT_FOUND_PANE.to_string())?;
        let engine = p.engine.ok_or_else(|| "okno jest puste — uruchom silnik".to_string())?;
        if engine.is_raw_shell() {
            return Err("tryb Plan/Build nie dotyczy surowej powłoki".to_string());
        }
        pq_core::modes::allow_mode_change(true, p.mode, payload.mode).map_err(|e| e.to_string())?;
        p.mode = payload.mode;
        let browser_access = p.browser_access;
        pq_core::store::touch_workspace(ws);
        let prompt = pq_core::modes::mode_prompt(payload.mode, &cwd, custom.as_deref());
        (g.clone(), prompt, browser_access)
    };
    emit_state(&app, &snap)?;

    let effective = pq_core::modes::effective_browser_access(payload.mode, browser_access);
    state.browser.emit_changed(serde_json::json!({
        "paneId": payload.pane_id,
        "mode": payload.mode,
        "effectiveBrowser": effective
    }));

    // Default: switch mode only. The prompt is bundled into the first user
    // message by the UI (OpenCode behaviour) — no standalone LLM turn.
    let inject = payload.inject.unwrap_or(false);
    if !inject {
        return Ok(PaneModeResult {
            ok: true,
            mode: payload.mode,
            injected: false,
            reason: None,
            prompt_file: None,
        });
    }
    if !state.pty.is_alive(&payload.pane_id) {
        let prompt_file = crate::hub::save_prompt_file(&payload.pane_id, &prompt);
        return Ok(PaneModeResult {
            ok: true,
            mode: payload.mode,
            injected: false,
            reason: Some("sesja CLI nie działa — prompt nie został wysłany".to_string()),
            prompt_file,
        });
    }
    let now = millis();
    let last = state
        .last_input_at
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&payload.pane_id)
        .copied()
        .unwrap_or(0);
    if last > 0 && now.saturating_sub(last) < 2000 {
        let prompt_file = crate::hub::save_prompt_file(&payload.pane_id, &prompt);
        return Ok(PaneModeResult {
            ok: true,
            mode: payload.mode,
            injected: false,
            reason: Some(
                "pisałeś właśnie w tym oknie — prompt zapisany do pliku, kopiuj lub wyślij ponownie"
                    .to_string(),
            ),
            prompt_file,
        });
    }
    if !crate::hub::send_paste_submit(&state, &payload.pane_id, &prompt, 200).await {
        let prompt_file = crate::hub::save_prompt_file(&payload.pane_id, &prompt);
        return Ok(PaneModeResult {
            ok: true,
            mode: payload.mode,
            injected: false,
            reason: Some("nie udało się wkleić promptu do PTY".to_string()),
            prompt_file,
        });
    }
    Ok(PaneModeResult {
        ok: true,
        mode: payload.mode,
        injected: true,
        reason: None,
        prompt_file: None,
    })
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PaneSendPromptPayload {
    pub pane_id: String,
    pub text: String,
    #[serde(default)]
    pub delay_ms: Option<u64>,
}

/// Send a bracketed paste and submit it with a SEPARATE `\r` after a short
/// pause (single-write `...\x1b[201~\r` is ignored by OpenCode/Kilo TUIs).
#[tauri::command]
pub async fn pane_send_prompt(
    state: State<'_, Pq>,
    payload: PaneSendPromptPayload,
) -> Result<bool, String> {
    if payload.text.trim().is_empty() {
        return Err("pusta wiadomość".to_string());
    }
    let delay = payload.delay_ms.unwrap_or(200).min(2000);
    Ok(crate::hub::send_paste_submit(&state, &payload.pane_id, &payload.text, delay).await)
}

/// Re-paste the last handoff brief saved for this pane's thread.
#[tauri::command]
pub async fn pane_repaste_brief(state: State<'_, Pq>, pane_id: String) -> Result<bool, String> {
    crate::hub::repaste_handoff(&state, &pane_id).await
}

/// Prompt preview for Settings (read-only) and copy helpers.
#[tauri::command]
pub fn pane_get_mode_prompts(state: State<'_, Pq>, workspace_id: Option<String>) -> ModePrompts {
    let g = state.state.lock().unwrap_or_else(|e| e.into_inner());
    let ws = workspace_id
        .as_deref()
        .and_then(|id| g.workspaces.iter().find(|w| w.id == id))
        .or_else(|| {
            g.active_workspace_id
                .as_deref()
                .and_then(|id| g.workspaces.iter().find(|w| w.id == id))
        })
        .or_else(|| g.workspaces.first());
    let cwd = ws.map(|w| w.cwd.as_str()).unwrap_or("");
    let plan_dir = pq_core::modes::effective_plan_dir(cwd, g.ui.plan_dir.as_deref());
    ModePrompts {
        plan: pq_core::modes::render_plan_prompt(&plan_dir),
        build: pq_core::modes::build_prompt(),
        plan_dir,
    }
}

// ---------------------------------------------------------------- session hub

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SwitchEnginePayload {
    pub workspace_id: String,
    pub pane_id: String,
    pub engine: EngineId,
    pub with_context: bool,
}

#[tauri::command]
pub async fn panes_switch_engine(
    app: AppHandle,
    state: State<'_, Pq>,
    payload: SwitchEnginePayload,
) -> Result<crate::hub::SwitchEngineResult, String> {
    let pane_id = payload.pane_id.clone();
    let res = crate::hub::switch_engine(&state, &payload).await;
    let mut payload = serde_json::to_value(&res).unwrap_or_else(|_| serde_json::json!({}));
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("paneId".into(), serde_json::json!(pane_id));
    }
    if let Err(e) = tauri::Emitter::emit(&app, "pane:switch-result", payload) {
        eprintln!("pq: emit pane:switch-result failed: {e}");
    }
    Ok(res)
}

#[tauri::command]
pub fn session_list_threads(
    state: State<'_, Pq>,
    workspace_id: String,
) -> Result<Vec<pq_core::sessions::Thread>, String> {
    crate::hub::list_threads(&state, &workspace_id)
}

#[tauri::command]
pub fn session_new_thread(
    app: AppHandle,
    state: State<'_, Pq>,
    workspace_id: String,
    pane_id: String,
    title: Option<String>,
) -> Result<pq_core::sessions::Thread, String> {
    let (cwd, old_session, pane_title, engine) = {
        let g = state.state.lock().unwrap();
        let ws = g
            .workspaces
            .iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| "brak workspace".to_string())?;
        let p = ws
            .panes
            .iter()
            .find(|p| p.id == pane_id)
            .ok_or_else(|| "nie ma takiego pane".to_string())?;
        (ws.cwd.clone(), p.session_id.clone(), p.title.clone(), p.engine)
    };
    let title = title
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| {
            if pane_title.trim().is_empty() {
                "Sesja".to_string()
            } else {
                pane_title.clone()
            }
        });
    let thread = crate::hub::store(&state).create_thread(&workspace_id, &cwd, &title)?;
    // close the old segment and start a fresh segment bound to the new thread
    let old_seg = state
        .active_segments
        .lock()
        .unwrap()
        .remove(&pane_id);
    if let Some(seg) = old_seg {
        let _ = crate::hub::store(&state).end_segment(&seg, "new_thread");
        state.active_segments.lock().unwrap().remove(&pane_id);
    }
    state.pending_pty.lock().unwrap().remove(&pane_id);
    state.user_lines.lock().unwrap().remove(&pane_id);
    let snap = {
        let mut g = state.state.lock().unwrap();
        for ws in g.workspaces.iter_mut() {
            if ws.id != workspace_id {
                continue;
            }
            if let Some(p) = ws.panes.iter_mut().find(|p| p.id == pane_id) {
                p.parent_session_id = old_session.clone().or(p.parent_session_id.take());
                p.session_id = Some(thread.id.clone());
                p.session_handle = None;
                p.model = None;
            }
            pq_core::store::touch_workspace(ws);
        }
        g.clone()
    };
    emit_state(&app, &snap)?;
    let _ = engine;
    Ok(thread)
}

#[tauri::command]
pub fn session_select_thread(
    app: AppHandle,
    state: State<'_, Pq>,
    workspace_id: String,
    pane_id: String,
    thread_id: String,
) -> Result<pq_core::sessions::Thread, String> {
    let thread = crate::hub::ensure_workspace_thread(&state, &workspace_id, &thread_id)?
        .ok_or_else(|| "wątek nie należy do tego workspace".to_string())?;
    let (cwd, engine, title) = {
        let g = state.state.lock().unwrap();
        let ws = g
            .workspaces
            .iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| "brak workspace".to_string())?;
        let p = ws
            .panes
            .iter()
            .find(|p| p.id == pane_id)
            .ok_or_else(|| "nie ma takiego pane".to_string())?;
        (ws.cwd.clone(), p.engine, p.title.clone())
    };
    let old_seg = state.active_segments.lock().unwrap().remove(&pane_id);
    if let Some(seg) = old_seg {
        let _ = crate::hub::store(&state).end_segment(&seg, "select_thread");
    }
    state.pending_pty.lock().unwrap().remove(&pane_id);
    state.user_lines.lock().unwrap().remove(&pane_id);
    let snap = {
        let mut g = state.state.lock().unwrap();
        for ws in g.workspaces.iter_mut() {
            if ws.id != workspace_id {
                continue;
            }
            if let Some(p) = ws.panes.iter_mut().find(|p| p.id == pane_id) {
                p.session_id = Some(thread.id.clone());
                p.session_handle = None;
                p.model = None;
            }
            pq_core::store::touch_workspace(ws);
        }
        g.clone()
    };
    emit_state(&app, &snap)?;
    if let Some(eng) = engine {
        let ctx = crate::hub::PaneContext {
            workspace_id: workspace_id.clone(),
            cwd,
            ws_title: String::new(),
            title,
            title_locked: None,
            engine: Some(eng),
            session_id: Some(thread.id.clone()),
            session_handle: None,
            model: None,
            mode: AgentMode::Build,
        };
        if let Err(e) = crate::hub::start_pane_session(
            &state,
            &pane_id,
            &ctx,
            &thread.id,
            eng,
            None,
        ) {
            eprintln!("pq: session segment start failed: {e}");
        }
    }
    Ok(thread)
}

#[tauri::command]
pub fn session_memory_search(
    state: State<'_, Pq>,
    workspace_id: String,
    thread_id: String,
    query: String,
    limit: Option<u32>,
) -> Result<Vec<pq_core::sessions::Event>, String> {
    crate::hub::search_events(
        &state,
        &workspace_id,
        &thread_id,
        &query,
        limit.unwrap_or(20).clamp(1, 200) as usize,
    )
}

#[tauri::command]
pub fn session_memory_window(
    state: State<'_, Pq>,
    workspace_id: String,
    thread_id: String,
    event_id: i64,
    radius: Option<u32>,
) -> Result<Vec<pq_core::sessions::Event>, String> {
    crate::hub::window_events(
        &state,
        &workspace_id,
        &thread_id,
        event_id,
        radius.unwrap_or(5).clamp(0, 50) as usize,
    )
}

#[tauri::command]
pub fn session_brief_get(
    state: State<'_, Pq>,
    workspace_id: String,
    thread_id: String,
) -> Result<Option<pq_core::sessions::Brief>, String> {
    crate::hub::brief_for(&state, &workspace_id, &thread_id)
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct BriefPatch {
    #[serde(default)]
    pub goal: Option<String>,
    #[serde(default)]
    pub decisions: Option<String>,
    #[serde(default)]
    pub todos: Option<String>,
    #[serde(default)]
    pub failed_attempts: Option<String>,
    #[serde(default)]
    pub changed_files: Option<String>,
    #[serde(default)]
    pub plan_path: Option<String>,
}

#[tauri::command]
pub fn session_brief_update(
    state: State<'_, Pq>,
    workspace_id: String,
    thread_id: String,
    patch: BriefPatch,
) -> Result<pq_core::sessions::Brief, String> {
    if crate::hub::ensure_workspace_thread(&state, &workspace_id, &thread_id)?.is_none() {
        return Err("wątek nie należy do tego workspace".to_string());
    }
    let mut brief = crate::hub::store(&state)
        .get_brief(&thread_id)?
        .unwrap_or_else(|| pq_core::sessions::Brief::empty(&thread_id));
    if let Some(v) = patch.goal {
        brief.goal = v;
    }
    if let Some(v) = patch.decisions {
        brief.decisions = v;
    }
    if let Some(v) = patch.todos {
        brief.todos = v;
    }
    if let Some(v) = patch.failed_attempts {
        brief.failed_attempts = v;
    }
    if let Some(v) = patch.changed_files {
        brief.changed_files = v;
    }
    if let Some(v) = patch.plan_path {
        brief.plan_path = if v.trim().is_empty() { None } else { Some(v) };
    }
    crate::hub::store(&state).upsert_brief(&brief)?;
    crate::hub::store(&state)
        .get_brief(&thread_id)?
        .ok_or_else(|| "nie udało się zapisać briefu".to_string())
}

// ---------------------------------------------------------------- browser / agent bridge

#[tauri::command]
pub async fn browser_status(state: State<'_, Pq>) -> Result<serde_json::Value, String> {
    Ok(state.browser.status_async().await)
}

#[tauri::command]
pub fn browser_detect_external(
    state: State<'_, Pq>,
) -> Vec<crate::browser_cdp::BrowserCandidate> {
    state.browser.detect_external()
}

#[tauri::command]
pub fn browser_launch_external(
    state: State<'_, Pq>,
    kind: String,
    port: Option<u16>,
) -> Result<serde_json::Value, String> {
    state.browser.launch_external(&kind, port)
}

#[tauri::command]
pub async fn browser_connect_cdp(
    state: State<'_, Pq>,
    port: u16,
) -> Result<serde_json::Value, String> {
    let backend = crate::browser_cdp::CdpBrowserBackend::connect(port).await?;
    Ok(state.browser.set_backend(backend))
}

#[tauri::command]
pub fn browser_disconnect(state: State<'_, Pq>) -> bool {
    state.browser.disconnect()
}

#[tauri::command]
pub fn browser_set_access(
    app: AppHandle,
    state: State<'_, Pq>,
    workspace_id: String,
    pane_id: String,
    access: BrowserAccess,
) -> Result<serde_json::Value, String> {
    let snap = {
        let mut g = state.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(ws) = g.workspaces.iter_mut().find(|w| w.id == workspace_id) else {
            return Err("brak workspace".into());
        };
        let Some(p) = ws.panes.iter_mut().find(|p| p.id == pane_id) else {
            return Err("nie ma takiego pane".into());
        };
        p.browser_access = access;
        pq_core::store::touch_workspace(ws);
        g.clone()
    };
    emit_state(&app, &snap)?;
    let effective = {
        let mode = crate::hub::pane_mode(&state, &pane_id);
        pq_core::modes::effective_browser_access(mode, access)
    };
    state.browser.emit_changed(serde_json::json!({
        "paneId": pane_id,
        "access": access,
        "effectiveBrowser": effective
    }));
    Ok(serde_json::json!({
        "workspaceId": workspace_id,
        "paneId": pane_id,
        "access": access,
        "effectiveBrowser": effective
    }))
}

#[tauri::command]
pub fn browser_emergency_stop(state: State<'_, Pq>, stopped: bool) -> serde_json::Value {
    state.browser.emergency_stop(stopped);
    state.browser.status_json()
}

#[tauri::command]
pub fn browser_unlock(state: State<'_, Pq>) -> bool {
    state.browser.unlock()
}

#[tauri::command]
pub fn browser_resolve_approval(
    state: State<'_, Pq>,
    id: String,
    allow: bool,
) -> Result<bool, String> {
    state.browser.resolve_approval(&id, allow)
}

#[tauri::command]
pub async fn browser_open_embedded(
    app: AppHandle,
    state: State<'_, Pq>,
    url: Option<String>,
    bounds: Option<crate::browser_webview::BrowserBounds>,
) -> Result<serde_json::Value, String> {
    let res = crate::browser_webview::open_embedded(&app, url.as_deref(), bounds)?;
    state.browser.remember_visible(true);
    let _ = crate::browser_webview::set_visible(&app, true);
    let backend = crate::browser_webview::WebView2Backend::new(app.clone());
    state.browser.set_embedded_backend(backend);
    Ok(res)
}

#[tauri::command]
pub fn browser_set_bounds(
    app: AppHandle,
    state: State<'_, Pq>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<serde_json::Value, String> {
    let b = crate::browser_webview::BrowserBounds {
        x,
        y,
        width,
        height,
    }
    .sanitized();
    state.browser.remember_bounds(b);
    let out = crate::browser_webview::set_bounds(&app, b.x, b.y, b.width, b.height)?;
    state.browser.emit_changed(serde_json::json!({ "bounds": out }));
    Ok(out)
}

#[tauri::command]
pub fn browser_set_visible(
    app: AppHandle,
    state: State<'_, Pq>,
    visible: bool,
) -> Result<serde_json::Value, String> {
    state.browser.remember_visible(visible);
    let out = crate::browser_webview::set_visible(&app, visible)?;
    state.browser.emit_changed(serde_json::json!({ "visible": visible, "applied": out.get("applied") }));
    Ok(out)
}

#[tauri::command]
pub fn browser_nav(
    app: AppHandle,
    state: State<'_, Pq>,
    action: String,
    url: Option<String>,
) -> Result<serde_json::Value, String> {
    let act = action.trim().to_ascii_lowercase();
    let out = match act.as_str() {
        "go" => {
            let target = url.unwrap_or_default();
            if !pq_core::browser::is_allowed_browser_url(&target) {
                return Err("niedozwolony URL (dozwolone http/https/about:blank)".to_string());
            }
            if state.browser.is_cdp() {
                state.browser.open(target.trim())?
            } else {
                let parsed: tauri::Url = target
                    .trim()
                    .parse()
                    .map_err(|_| "nieprawidłowy URL".to_string())?;
                let wv = app
                    .get_webview(crate::browser_webview::LABEL)
                    .ok_or_else(|| "wbudowana przeglądarka nie jest otwarta".to_string())?;
                wv.navigate(parsed)
                    .map_err(|e| format!("WebView2 navigate: {e}"))?;
                serde_json::json!({ "navigated": target.trim() })
            }
        }
        "back" | "forward" | "reload" => crate::browser_webview::nav_embedded(&app, &act)?,
        _ => return Err("nieznana akcja nawigacji (go/back/forward/reload)".to_string()),
    };
    state
        .browser
        .emit_changed(serde_json::json!({ "nav": out.clone() }));
    Ok(out)
}

#[tauri::command]
pub fn browser_close_embedded(app: AppHandle, state: State<'_, Pq>) -> Result<serde_json::Value, String> {
    let closed = crate::browser_webview::close_embedded(&app)?;
    let status = state.browser.clear_embedded_backend();
    Ok(serde_json::json!({ "closed": closed, "status": status }))
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PaneSetOrchestratorPayload {
    pub workspace_id: String,
    pub pane_id: String,
    pub enabled: bool,
    #[serde(default)]
    pub max_rounds: Option<u32>,
}

#[tauri::command]
pub fn pane_set_orchestrator(
    app: AppHandle,
    state: State<'_, Pq>,
    payload: PaneSetOrchestratorPayload,
) -> Result<serde_json::Value, String> {
    let (snap, max_rounds) = {
        let mut g = state.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(ws) = g.workspaces.iter_mut().find(|w| w.id == payload.workspace_id) else {
            return Err("brak workspace".into());
        };
        let Some(p) = ws.panes.iter_mut().find(|p| p.id == payload.pane_id) else {
            return Err("nie ma takiego pane".into());
        };
        let engine = p
            .engine
            .ok_or_else(|| "okno jest puste — uruchom silnik".to_string())?;
        if engine.is_raw_shell() {
            return Err("WebOrchestrator nie dotyczy surowej powłoki".to_string());
        }
        p.orchestrator = payload.enabled;
        let mr = payload
            .max_rounds
            .unwrap_or(p.orchestrator_max_rounds);
        p.orchestrator_max_rounds = pq_core::brain::clamp_max_rounds(mr);
        let mr = p.orchestrator_max_rounds;
        pq_core::store::touch_workspace(ws);
        (g.clone(), mr)
    };
    emit_state(&app, &snap)?;
    let mut out = {
        let mut loops = state
            .brain_loops
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let st = crate::brain_hub::ensure_loop(&mut loops, &payload.pane_id, max_rounds);
        if payload.enabled {
            st.resume();
        } else {
            st.stop();
        }
        crate::brain_hub::loop_state_json(&payload.pane_id, st)
    };
    if let Some(obj) = out.as_object_mut() {
        obj.insert("workspaceId".into(), serde_json::json!(payload.workspace_id));
        obj.insert("orchestrator".into(), serde_json::json!(payload.enabled));
    }
    let _ = app.emit("brain:changed", out.clone());
    Ok(out)
}

#[tauri::command]
pub fn brain_state(state: State<'_, Pq>, pane_id: String) -> Result<serde_json::Value, String> {
    let max_rounds = crate::hub::pane_orchestrator_max_rounds(&state, &pane_id);
    let mut loops = state
        .brain_loops
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let st = crate::brain_hub::ensure_loop(&mut loops, &pane_id, max_rounds);
    Ok(crate::brain_hub::loop_state_json(&pane_id, st))
}

#[tauri::command]
pub fn brain_reset(
    app: AppHandle,
    state: State<'_, Pq>,
    pane_id: String,
) -> Result<serde_json::Value, String> {
    let max_rounds = crate::hub::pane_orchestrator_max_rounds(&state, &pane_id);
    let out = {
        let mut loops = state
            .brain_loops
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let st = crate::brain_hub::ensure_loop(&mut loops, &pane_id, max_rounds);
        st.reset();
        crate::brain_hub::loop_state_json(&pane_id, st)
    };
    let _ = app.emit("brain:changed", out.clone());
    Ok(out)
}

#[tauri::command]
pub fn brain_stop(
    app: AppHandle,
    state: State<'_, Pq>,
    pane_id: String,
) -> Result<serde_json::Value, String> {
    let max_rounds = crate::hub::pane_orchestrator_max_rounds(&state, &pane_id);
    let out = {
        let mut loops = state
            .brain_loops
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let st = crate::brain_hub::ensure_loop(&mut loops, &pane_id, max_rounds);
        st.stop();
        crate::brain_hub::loop_state_json(&pane_id, st)
    };
    let _ = app.emit("brain:changed", out.clone());
    Ok(out)
}

#[tauri::command]
pub async fn brain_send_text(
    state: State<'_, Pq>,
    workspace_id: String,
    pane_id: String,
    text: String,
    error_sig: Option<String>,
) -> Result<serde_json::Value, String> {
    let max_rounds = {
        let g = state.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(ws) = g.workspaces.iter().find(|w| w.id == workspace_id) else {
            return Err("brak workspace".into());
        };
        let Some(p) = ws.panes.iter().find(|p| p.id == pane_id) else {
            return Err("nie ma takiego pane".into());
        };
        p.orchestrator_max_rounds
    };
    {
        let mut loops = state
            .brain_loops
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::brain_hub::ensure_loop(&mut loops, &pane_id, max_rounds);
    }
    crate::brain_hub::brain_exchange(
        &state.browser,
        &state.brain_loops,
        &pane_id,
        &text,
        error_sig.as_deref(),
        crate::brain_hub::BRAIN_DEFAULT_TIMEOUT_MS,
    )
    .await
    .map_err(|e| e.message)
}

fn git_diff_stat(cwd: &str) -> String {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let mut cmd = Command::new("git");
    cmd.args(["diff", "--stat"])
        .current_dir(cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    cmd.creation_flags(0x08000000);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return format!("git diff --stat niedostępny ({e})"),
    };
    let mut stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut out) = stdout.take() {
            let _ = out.read_to_string(&mut s);
        }
        s
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return "git diff --stat timeout 5 s".to_string();
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => {
                let _ = child.kill();
                return format!("git diff --stat błąd ({e})");
            }
        }
    };
    let out = reader.join().unwrap_or_default();
    let trimmed = out.trim();
    if status.map(|s| s.success()).unwrap_or(false) {
        if trimmed.is_empty() {
            "(brak zmian w git diff --stat)".to_string()
        } else {
            trimmed.chars().take(900).collect()
        }
    } else {
        format!(
            "git diff --stat exit {}: {}",
            status.and_then(|s| s.code()).unwrap_or(-1),
            trimmed.chars().take(300).collect::<String>()
        )
    }
}

fn session_tail(pq: &Pq, thread_id: Option<&str>) -> String {
    let Some(tid) = thread_id else {
        return "brak sesji (brak zdarzeń)".to_string();
    };
    let events = match crate::hub::store(pq).recent_events(tid, 8) {
        Ok(e) => e,
        Err(e) => return format!("SessionStore: {e}"),
    };
    if events.is_empty() {
        return "brak zdarzeń w sesji".to_string();
    }
    let lines: Vec<String> = events
        .iter()
        .flat_map(|ev| {
            let cleaned = pq_core::sessions::clean_pty_chunk(&ev.text);
            cleaned
                .lines()
                .filter_map(|line| {
                    let trimmed = line.trim();
                    let alnum = trimmed.chars().filter(|c| c.is_alphanumeric()).count();
                    if alnum < 3 {
                        return None;
                    }
                    let clipped: String = trimmed.chars().take(160).collect();
                    Some(format!("{}: {}", ev.role.as_str(), clipped))
                })
                .collect::<Vec<_>>()
        })
        .collect();
    if lines.is_empty() {
        return "brak zdarzeń w sesji".to_string();
    }
    format!("ostatnie zdarzenia: {}", lines.join(" | "))
}

#[tauri::command]
pub fn brain_build_auto_report(
    state: State<'_, Pq>,
    workspace_id: String,
    pane_id: String,
) -> Result<String, String> {
    let (cwd, thread_id) = {
        let g = state.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(ws) = g.workspaces.iter().find(|w| w.id == workspace_id) else {
            return Err("brak workspace".into());
        };
        let Some(p) = ws.panes.iter().find(|p| p.id == pane_id) else {
            return Err("nie ma takiego pane".into());
        };
        (ws.cwd.clone(), p.session_id.clone())
    };
    let changes = git_diff_stat(&cwd);
    let results = session_tail(&state, thread_id.as_deref());
    Ok(pq_core::brain::format_brain_report(
        "OK", &changes, &results, "brak", 1800,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap_with_ws(panes: Vec<PaneState>) -> AppSnapshot {
        let mut s = pq_core::store::empty_snapshot();
        let layout = panes.len().max(1) as u8;
        s.workspaces.push(Workspace {
            id: "ws1".into(),
            title: "Demo".into(),
            cwd: "C:/proj".into(),
            layout,
            panes,
            zoomed_pane_id: None,
            created_at: 1,
            updated_at: 1,
        });
        s.active_workspace_id = Some("ws1".into());
        s
    }

    fn pane(id: &str, engine: Option<EngineId>) -> PaneState {
        PaneState {
            id: id.into(),
            engine,
            title: "t".into(),
            title_locked: None,
            model: None,
            session_handle: None,
            session_id: None,
            parent_session_id: None,
            area: None,
            mode: AgentMode::Build,
            browser_access: BrowserAccess::Off,
            orchestrator: false,
            orchestrator_max_rounds: pq_core::brain::BRAIN_DEFAULT_MAX_ROUNDS,
        }
    }

    #[test]
    fn add_pane_re_tiles_and_caps_at_max() {
        let mut snap = snap_with_ws(vec![pane("p1", Some(EngineId::Grok))]);
        snap.workspaces[0].zoomed_pane_id = Some("p1".into());
        assert!(ws_add_pane(&mut snap, "ws1"));
        let ws = &snap.workspaces[0];
        assert_eq!(ws.panes.len(), 2);
        assert_eq!(ws.panes[1].title, "pane 2");
        assert_eq!(ws.panes[1].engine, None);
        assert_eq!(ws.panes[1].mode, AgentMode::Build);
        assert_eq!(ws.panes[1].browser_access, BrowserAccess::Off);
        assert_eq!(ws.layout, 2);
        assert!(ws.zoomed_pane_id.is_none());
        assert!(ws.panes.iter().all(|p| p.area.is_some()));
        while snap.workspaces[0].panes.len() < MAX_PANES {
            assert!(ws_add_pane(&mut snap, "ws1"));
        }
        assert!(!ws_add_pane(&mut snap, "ws1"));
        assert_eq!(snap.workspaces[0].panes.len(), MAX_PANES);
        assert!(!ws_add_pane(&mut snap, "nope"));
    }

    #[test]
    fn remove_pane_re_tiles_and_last_pane_resets_to_idle() {
        let mut a = pane("a", Some(EngineId::Claude));
        a.title = "Claude".into();
        a.title_locked = Some(true);
        a.model = Some("opus".into());
        a.session_handle = Some("h".into());
        a.session_id = Some("s1".into());
        a.parent_session_id = Some("p0".into());
        let b = pane("b", Some(EngineId::Grok));
        let mut snap = snap_with_ws(vec![a, b]);
        snap.workspaces[0].zoomed_pane_id = Some("b".into());
        assert!(ws_remove_pane(&mut snap, "ws1", "b"));
        let ws = &snap.workspaces[0];
        assert_eq!(ws.panes.len(), 1);
        assert_eq!(ws.panes[0].id, "a");
        assert_eq!(ws.layout, 1);
        assert!(ws.zoomed_pane_id.is_none());
        assert!(ws.panes[0].area.is_some());
        // removing the last pane keeps its id and lineage, resets the rest to idle
        assert!(ws_remove_pane(&mut snap, "ws1", "a"));
        let ws = &snap.workspaces[0];
        let p = &ws.panes[0];
        assert_eq!(ws.panes.len(), 1);
        assert_eq!(p.id, "a");
        assert_eq!(p.engine, None);
        assert_eq!(p.title, "pane 1");
        assert_eq!(p.title_locked, Some(false));
        assert_eq!(p.model, None);
        assert_eq!(p.session_handle, None);
        assert_eq!(p.session_id.as_deref(), Some("s1"));
        assert_eq!(p.parent_session_id.as_deref(), Some("p0"));
        assert!(!ws_remove_pane(&mut snap, "ws1", "zz"));
        assert!(!ws_remove_pane(&mut snap, "nope", "a"));
    }

    #[test]
    fn swap_panes_trades_positions_and_areas() {
        let mut a = pane("a", Some(EngineId::Grok));
        a.area = Some(Area { x: 0.0, y: 0.0, w: 0.5, h: 1.0 });
        let mut b = pane("b", Some(EngineId::Claude));
        b.area = Some(Area { x: 0.5, y: 0.0, w: 0.5, h: 1.0 });
        let mut snap = snap_with_ws(vec![a, b]);
        assert!(ws_swap_panes(&mut snap, "ws1", "a", "b").unwrap());
        let ws = &snap.workspaces[0];
        assert_eq!(ws.panes[0].id, "b");
        assert_eq!(ws.panes[1].id, "a");
        // each slot keeps its rectangle: moved pane takes the other pane's area
        assert_eq!(ws.panes[0].area, Some(Area { x: 0.0, y: 0.0, w: 0.5, h: 1.0 }));
        assert_eq!(ws.panes[1].area, Some(Area { x: 0.5, y: 0.0, w: 0.5, h: 1.0 }));
        assert!(!ws_swap_panes(&mut snap, "ws1", "a", "a").unwrap());
        assert!(ws_swap_panes(&mut snap, "ws1", "a", "zz").is_err());
        assert!(ws_swap_panes(&mut snap, "nope", "a", "b").is_err());
    }

    #[test]
    fn set_pane_lineage_mode_and_browser() {
        let mut p1 = pane("p1", Some(EngineId::Grok));
        p1.title = "Grok CLI".into();
        p1.title_locked = None;
        p1.session_id = Some("s1".into());
        p1.session_handle = Some("h1".into());
        let mut p2 = pane("p2", Some(EngineId::Grok));
        p2.title = "Moj".into();
        p2.title_locked = Some(true);
        let mut snap = snap_with_ws(vec![p1, p2]);

        // an automatic title patch must not overwrite a locked title
        let patch = PanePatch { title: Some("auto".into()), ..Default::default() };
        ws_set_pane(&mut snap, "ws1", "p2", &patch).unwrap();
        let p = &snap.workspaces[0].panes[1];
        assert_eq!(p.title, "Moj");
        assert_eq!(p.title_locked, Some(true));

        // engine change on an unlocked pane: new session, old session becomes
        // parent, handle cleared, title follows the new engine
        let patch = PanePatch { engine: Some(Some(EngineId::Claude)), ..Default::default() };
        ws_set_pane(&mut snap, "ws1", "p1", &patch).unwrap();
        let p = &snap.workspaces[0].panes[0];
        assert_eq!(p.engine, Some(EngineId::Claude));
        assert_eq!(p.title, spec_by_id(EngineId::Claude).name);
        assert_eq!(p.title_locked, None);
        assert_eq!(p.parent_session_id.as_deref(), Some("s1"));
        let s2 = p.session_id.clone().expect("new session id");
        assert_ne!(s2, "s1");
        assert_eq!(p.session_handle, None);

        // model change starts another lineage; parent stays the first session
        let patch = PanePatch {
            model: Some(Some("opus".into())),
            mode: Some(AgentMode::Plan),
            browser_access: Some(BrowserAccess::ReadOnly),
            ..Default::default()
        };
        ws_set_pane(&mut snap, "ws1", "p1", &patch).unwrap();
        let p = &snap.workspaces[0].panes[0];
        assert_eq!(p.model.as_deref(), Some("opus"));
        assert_eq!(p.parent_session_id.as_deref(), Some("s1"));
        assert_ne!(p.session_id.as_deref(), Some(s2.as_str()));
        assert_eq!(p.mode, AgentMode::Plan);
        assert_eq!(p.browser_access, BrowserAccess::ReadOnly);

        // explicit title + lock keeps lineage and modes
        let patch = PanePatch {
            title: Some("Moje okno".into()),
            title_locked: Some(true),
            ..Default::default()
        };
        ws_set_pane(&mut snap, "ws1", "p1", &patch).unwrap();
        let p = &snap.workspaces[0].panes[0];
        assert_eq!(p.title, "Moje okno");
        assert_eq!(p.title_locked, Some(true));
        assert_eq!(p.mode, AgentMode::Plan);
        assert_eq!(p.parent_session_id.as_deref(), Some("s1"));

        // clearing the engine resets lineage state; the locked title stays
        let clear = PanePatch {
            engine: Some(None),
            title_locked: Some(false),
            ..Default::default()
        };
        ws_set_pane(&mut snap, "ws1", "p1", &clear).unwrap();
        let p = &snap.workspaces[0].panes[0];
        assert_eq!(p.engine, None);
        assert_eq!(p.title, "Moje okno");
        assert_eq!(p.title_locked, Some(false));
        assert_eq!(p.session_handle, None);

        // invalid model shape / unknown ids
        let bad = PanePatch { model: Some(Some("bad model id!".into())), ..Default::default() };
        assert!(ws_set_pane(&mut snap, "ws1", "p1", &bad).is_err());
        let ok = PanePatch::default();
        assert!(ws_set_pane(&mut snap, "ws1", "zz", &ok).is_err());
        assert!(ws_set_pane(&mut snap, "nope", "p1", &ok).is_err());
    }

    #[test]
    fn pane_patch_deserializes_missing_null_and_values() {
        let missing: PanePatch = serde_json::from_str("{}").unwrap();
        assert_eq!(missing.engine, None);
        assert_eq!(missing.model, None);
        let nulls: PanePatch = serde_json::from_str(r#"{"engine":null,"model":null}"#).unwrap();
        assert_eq!(nulls.engine, Some(None));
        assert_eq!(nulls.model, Some(None));
        let vals: PanePatch = serde_json::from_str(
            r#"{"engine":"claude","model":"opus","title":"x","titleLocked":true,"mode":"plan","browserAccess":"read-only"}"#,
        )
        .unwrap();
        assert_eq!(vals.engine, Some(Some(EngineId::Claude)));
        assert_eq!(vals.model, Some(Some("opus".into())));
        assert_eq!(vals.title_locked, Some(true));
        assert_eq!(vals.mode, Some(AgentMode::Plan));
        assert_eq!(vals.browser_access, Some(BrowserAccess::ReadOnly));
        assert!(serde_json::from_str::<PanePatch>(r#"{"engine":"nope"}"#).is_err());
    }

    #[test]
    fn set_layout_trims_adds_and_re_tiles() {
        let mut a = pane("a", Some(EngineId::Grok));
        a.area = Some(Area { x: 0.0, y: 0.0, w: 0.5, h: 1.0 });
        let mut snap = snap_with_ws(vec![a, pane("b", Some(EngineId::Claude)), pane("c", None)]);
        snap.workspaces[0].zoomed_pane_id = Some("c".into());
        let dropped = ws_set_layout(&mut snap, "ws1", 2).unwrap();
        assert_eq!(dropped, vec!["c".to_string()]);
        let ws = &snap.workspaces[0];
        assert_eq!(ws.layout, 2);
        assert_eq!(ws.panes.len(), 2);
        assert_eq!(ws.panes[0].id, "a");
        assert_eq!(ws.panes[1].id, "b");
        assert!(ws.zoomed_pane_id.is_none());
        assert_eq!(ws.panes[0].area, Some(default_areas(2)[0]));
        assert_eq!(ws.panes[1].area, Some(default_areas(2)[1]));

        // grow: idle panes appended with default titles, existing panes kept
        let dropped = ws_set_layout(&mut snap, "ws1", 4).unwrap();
        assert!(dropped.is_empty());
        let ws = &snap.workspaces[0];
        assert_eq!(ws.layout, 4);
        assert_eq!(ws.panes.len(), 4);
        assert_eq!(ws.panes[2].title, "pane 3");
        assert_eq!(ws.panes[3].title, "pane 4");
        assert_eq!(ws.panes[2].engine, None);
        assert!(ws.panes.iter().all(|p| p.area.is_some()));

        assert!(ws_set_layout(&mut snap, "ws1", 0).is_err());
        assert!(ws_set_layout(&mut snap, "ws1", 10).is_err());
        assert!(ws_set_layout(&mut snap, "nope", 2).is_err());
    }

    #[test]
    fn reorder_snap_and_resize_validation() {
        let mut snap = snap_with_ws(vec![pane("a", None), pane("b", None), pane("c", None)]);
        for id in ["w2", "w3"] {
            let mut w = snap.workspaces[0].clone();
            w.id = id.into();
            w.panes = vec![];
            snap.workspaces.push(w);
        }
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // validation: duplicates, wrong length, empty
        assert!(ws_reorder(&mut snap, &ids(&["ws1", "ws1", "w2"])).is_err());
        assert!(ws_reorder(&mut snap, &ids(&["ws1", "w2"])).is_err());
        assert!(ws_reorder(&mut snap, &ids(&[])).is_err());
        // identity is a no-op; a real permutation reorders
        assert!(!ws_reorder(&mut snap, &ids(&["ws1", "w2", "w3"])).unwrap());
        assert!(ws_reorder(&mut snap, &ids(&["w3", "ws1", "w2"])).unwrap());
        let order: Vec<&str> = snap.workspaces.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(order, vec!["w3", "ws1", "w2"]);

        // snap: full sets zoom, right/left sets areas, unknown zone is a no-op
        assert!(ws_snap(&mut snap, "ws1", "a", "full").unwrap());
        assert_eq!(snap.workspaces.iter().find(|w| w.id == "ws1").unwrap().zoomed_pane_id.as_deref(), Some("a"));
        snap.workspaces.iter_mut().find(|w| w.id == "ws1").unwrap().zoomed_pane_id = None;
        assert!(ws_snap(&mut snap, "ws1", "a", "right").unwrap());
        let ws = snap.workspaces.iter().find(|w| w.id == "ws1").unwrap();
        assert_eq!(ws.panes[0].area, Some(Area { x: 0.5, y: 0.0, w: 0.5, h: 1.0 }));
        assert!(!ws_snap(&mut snap, "ws1", "a", "middle").unwrap());
        assert!(ws_snap(&mut snap, "ws1", "zz", "left").is_err());

        // resize: clamped, no-op at zero delta, rejected while zoomed
        let mut snap2 = snap_with_ws(vec![pane("a", None), pane("b", None)]);
        assert!(ws_resize(&mut snap2, "ws1", "a", ResizeEdge::E, 0.125, 0.0).unwrap());
        assert!((snap2.workspaces[0].panes[0].area.unwrap().w - 0.625).abs() < 1e-9);
        assert!(!ws_resize(&mut snap2, "ws1", "a", ResizeEdge::E, 0.0, 0.0).unwrap());
        assert!(!ws_resize(&mut snap2, "ws1", "a", ResizeEdge::W, 0.125, 0.0).unwrap());
        snap2.workspaces[0].zoomed_pane_id = Some("a".into());
        assert!(ws_resize(&mut snap2, "ws1", "a", ResizeEdge::E, 0.1, 0.0).is_err());
        assert!(ws_resize(&mut snap2, "ws1", "zz", ResizeEdge::E, 0.1, 0.0).is_err());
    }

    #[test]
    fn create_rejects_bad_layout_and_update_fixes_active() {
        let mut snap = pq_core::store::empty_snapshot();
        assert!(ws_create(&mut snap, "x".into(), "C:/x".into(), 0, vec![]).is_err());
        assert!(ws_create(&mut snap, "x".into(), "C:/x".into(), 10, vec![]).is_err());
        assert!(snap.workspaces.is_empty());

        let mut s = snap_with_ws(vec![pane("a", None)]);
        ws_update(&mut s, "ws1", WorkspaceUpdatePatch { title: Some("Nowy".into()), ..Default::default() }).unwrap();
        assert_eq!(s.workspaces[0].title, "Nowy");
        ws_update(&mut s, "ws1", WorkspaceUpdatePatch { zoomed_pane_id: Some(Some("zz".into())), ..Default::default() }).unwrap();
        assert!(s.workspaces[0].zoomed_pane_id.is_none());
        ws_update(&mut s, "ws1", WorkspaceUpdatePatch { zoomed_pane_id: Some(Some("a".into())), ..Default::default() }).unwrap();
        assert_eq!(s.workspaces[0].zoomed_pane_id.as_deref(), Some("a"));
        ws_update(&mut s, "ws1", WorkspaceUpdatePatch { zoomed_pane_id: Some(None), ..Default::default() }).unwrap();
        assert!(s.workspaces[0].zoomed_pane_id.is_none());
        assert!(ws_update(&mut s, "nope", WorkspaceUpdatePatch::default()).is_err());

        let panes = ws_remove(&mut s, "ws1");
        assert_eq!(panes, vec!["a".to_string()]);
        assert!(s.workspaces.is_empty());
        assert!(s.active_workspace_id.is_none());
        assert!(ws_select(&mut s, Some("zz".into())).is_err());
        assert!(ws_select(&mut s, None).is_ok());
    }
}