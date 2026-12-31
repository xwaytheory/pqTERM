//! App state persistence (Electron `store.ts` twin) — lean serde snapshot.
//!
//! File: `{user_data_dir}/pq-state.json` (see [`crate::env::user_data_dir`]).
//! A missing file is a fresh profile. Another profile's workspaces are not copied.
//!
//! Provider merge: `pq_core::engines::merge_providers` (catalog + saved toggles).
//! Pane title sanitize similarly deferred — load/save roundtrip preserves JSON fields.

use crate::engines::{EngineId, ENGINE_ORDER};
use crate::env::user_data_dir;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Preset layouts shown in pickers (TS `LAYOUTS`); any `1..=9` is valid.
pub const LAYOUTS: [u8; 9] = [1, 2, 3, 4, 5, 6, 7, 8, 9];

/// Hard cap for panes in one workspace (TS `MAX_PANES`).
pub const MAX_PANES: usize = 20;

/// Normalized pane rectangle in unit space 0..1 (TS `PaneArea`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
pub struct Area {
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub w: f64,
    #[serde(default)]
    pub h: f64,
}

/// Agent permission mode per pane — `PQ_AGENT_MODE`, default `build`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum AgentMode {
    Plan,
    #[default]
    Build,
}

/// Built-in browser permission per pane — default `off` ("Wyłączona").
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum BrowserAccess {
    #[default]
    Off,
    ReadOnly,
    Full,
    Ask,
}

/// Tile lifecycle action (TS `EngineAction`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum EngineAction {
    Install,
    Update,
    Uninstall,
}

/// UI accent (TS `AccentId`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum AccentId {
    #[default]
    Mono,
    Mint,
    Blue,
    Amber,
}

/// Terminal font id (TS `FontId`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum FontId {
    #[default]
    Cascadia,
    Consolas,
    Jetbrains,
    Ibmplex,
}

/// Terminal cursor style (TS `CursorStyleId`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum CursorStyleId {
    #[default]
    Bar,
    Block,
    Underline,
}

/// Whole-app notification settings (TS `NotificationSettings` / `DEFAULT_NOTIFICATIONS`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct NotificationSettings {
    pub enabled: bool,
    pub sound: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            sound: false,
        }
    }
}

/// Whole-app UI settings (TS `UiSettings` / `DEFAULT_UI`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct UiSettings {
    pub accent: AccentId,
    pub font_id: FontId,
    pub font_size: u32,
    pub cursor_style: CursorStyleId,
    pub cursor_blink: bool,
    pub scrollback: u32,
    pub zoom: f64,
    pub favorite_engines: Vec<EngineId>,
    pub mode_shortcut: crate::modes::ModeShortcut,
    pub plan_dir: Option<String>,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            accent: AccentId::Mono,
            font_id: FontId::Cascadia,
            font_size: 13,
            cursor_style: CursorStyleId::Bar,
            cursor_blink: true,
            scrollback: 4000,
            zoom: 1.0,
            favorite_engines: Vec::new(),
            mode_shortcut: crate::modes::ModeShortcut::AltP,
            plan_dir: None,
        }
    }
}

pub const UI_FONT_MIN: u32 = 9;
pub const UI_FONT_MAX: u32 = 20;
pub const UI_SCROLLBACK_MAX: u32 = 50000;
pub const UI_ZOOM_MIN: f64 = 0.5;
pub const UI_ZOOM_MAX: f64 = 2.0;
pub const UI_PLAN_DIR_MAX: usize = 512;

fn clamp_int(v: f64, lo: u32, hi: u32) -> u32 {
    (v.round() as i64).clamp(lo as i64, hi as i64) as u32
}

fn clamp_zoom(v: f64) -> f64 {
    ((v * 100.0).round() / 100.0).clamp(UI_ZOOM_MIN, UI_ZOOM_MAX)
}

fn finite_number(obj: &serde_json::Value, key: &str) -> Option<f64> {
    obj.get(key)
        .and_then(|v| v.as_f64())
        .filter(|v| v.is_finite())
}

/// Pure `sanitizeUi(patch, base)` twin — a patch keeps everything it does not
/// mention; unknown/malformed values fall back to `base`; numbers are clamped.
/// `patch` is raw JSON so junk (wrong types, unknown enum strings) never reaches
/// the renderer. `None`/non-object = no change.
pub fn sanitize_ui(patch: Option<&serde_json::Value>, base: &UiSettings) -> UiSettings {
    let Some(patch) = patch.filter(|p| p.is_object()) else {
        return base.clone();
    };
    let parsed = |key: &str| -> Option<serde_json::Value> { patch.get(key).cloned() };
    let favorite_engines = match patch.get("favoriteEngines").and_then(|v| v.as_array()) {
        Some(items) => {
            let mut out: Vec<EngineId> = Vec::new();
            for item in items {
                let Some(s) = item.as_str() else { continue };
                // exact match, like TS `ENGINE_ORDER.includes(id)` (no case folding)
                let Some(id) = ENGINE_ORDER.iter().copied().find(|id| id.as_str() == s) else {
                    continue;
                };
                if !out.contains(&id) {
                    out.push(id);
                }
            }
            out
        }
        None => base.favorite_engines.clone(),
    };
    UiSettings {
        accent: parsed("accent")
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or(base.accent),
        font_id: parsed("fontId")
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or(base.font_id),
        font_size: finite_number(patch, "fontSize")
            .map(|v| clamp_int(v, UI_FONT_MIN, UI_FONT_MAX))
            .unwrap_or(base.font_size),
        cursor_style: parsed("cursorStyle")
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or(base.cursor_style),
        cursor_blink: patch
            .get("cursorBlink")
            .and_then(|v| v.as_bool())
            .unwrap_or(base.cursor_blink),
        scrollback: finite_number(patch, "scrollback")
            .map(|v| clamp_int(v, 0, UI_SCROLLBACK_MAX))
            .unwrap_or(base.scrollback),
        zoom: finite_number(patch, "zoom")
            .map(clamp_zoom)
            .unwrap_or(base.zoom),
        favorite_engines,
        mode_shortcut: parsed("modeShortcut")
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or(base.mode_shortcut),
        plan_dir: match patch.get("planDir") {
            None => base.plan_dir.clone(),
            Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(s)) => {
                let t = s.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(t.chars().take(512).collect())
                }
            }
            Some(_) => base.plan_dir.clone(),
        },
    }
}

/// Auth provider label (`google` | `local`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AuthProvider {
    Google,
    Local,
}

/// Signed-in user (optional in snapshot).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UserSession {
    pub email: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
    pub provider: AuthProvider,
    pub signed_in_at: i64,
}

/// Google OAuth client config stored in snapshot.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct GoogleOAuthConfig {
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub client_secret: String,
}

/// One model row under a provider.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelChoice {
    pub id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

/// Default `PaneState::orchestrator_max_rounds` (matches TS default 25).
pub fn default_max_rounds() -> u32 {
    crate::brain::BRAIN_DEFAULT_MAX_ROUNDS
}

/// Provider / engine row (kept lean; merge-with-ENGINE_SPECS is Electron-only for now).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub color: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<String>,
    #[serde(default)]
    pub installed: bool,
    #[serde(default)]
    pub actions: Vec<EngineAction>,
    #[serde(default)]
    pub detected_auth: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_path: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub models: Vec<ModelChoice>,
    #[serde(default)]
    pub hint: String,
}

/// One terminal pane inside a workspace.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PaneState {
    pub id: String,
    #[serde(default)]
    pub engine: Option<EngineId>,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_locked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_handle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<Area>,
    #[serde(default)]
    pub mode: AgentMode,
    #[serde(default)]
    pub browser_access: BrowserAccess,
    #[serde(default)]
    pub orchestrator: bool,
    #[serde(default = "default_max_rounds")]
    pub orchestrator_max_rounds: u32,
}

/// Workspace grid snapshot.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub id: String,
    pub title: String,
    pub cwd: String,
    /// Layout id: 1..=9 (TS `LayoutId`).
    pub layout: u8,
    #[serde(default)]
    pub panes: Vec<PaneState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoomed_pane_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Full app state file (`pq-state.json`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AppSnapshot {
    #[serde(default)]
    pub user: Option<UserSession>,
    #[serde(default)]
    pub google: GoogleOAuthConfig,
    #[serde(default)]
    pub workspaces: Vec<Workspace>,
    #[serde(default)]
    pub active_workspace_id: Option<String>,
    #[serde(default)]
    pub providers: Vec<ProviderInfo>,
    #[serde(default = "default_true")]
    pub sidebar_open: bool,
    #[serde(default)]
    pub notifications: NotificationSettings,
    #[serde(default)]
    pub ui: UiSettings,
}

impl Default for AppSnapshot {
    fn default() -> Self {
        empty_snapshot()
    }
}

/// Empty snapshot matching Electron `empty()` — providers from ENGINE_SPECS defaults.
pub fn empty_snapshot() -> AppSnapshot {
    AppSnapshot {
        user: None,
        google: GoogleOAuthConfig::default(),
        workspaces: Vec::new(),
        active_workspace_id: None,
        providers: crate::engines::merge_providers(None),
        sidebar_open: true,
        notifications: NotificationSettings::default(),
        ui: UiSettings::default(),
    }
}

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("io: {0}")]
    Io(#[from] io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
}

/// `{user_data}/pq-state.json` for the current product profile.
pub fn state_path() -> PathBuf {
    user_data_dir().join("pq-state.json")
}

/// Explicit path helper (tests / alternate roots).
pub fn state_path_in(user_data: impl AsRef<Path>) -> PathBuf {
    user_data.as_ref().join("pq-state.json")
}

/// Whether this profile already has a state file.
pub fn exists_state() -> bool {
    exists_state_at(&state_path())
}

pub fn exists_state_at(path: impl AsRef<Path>) -> bool {
    path.as_ref().is_file()
}

/// Load snapshot from disk; on any error returns [`empty_snapshot`] (Electron catch behaviour).
pub fn load_state() -> AppSnapshot {
    load_state_from(state_path()).unwrap_or_else(|_| empty_snapshot())
}

/// Load from an explicit path. Missing/invalid → error.
pub fn load_state_from(path: impl AsRef<Path>) -> Result<AppSnapshot, StoreError> {
    let raw = fs::read_to_string(path)?;
    let mut snap: AppSnapshot = serde_json::from_str(&raw)?;
    snap.providers = crate::engines::merge_providers(Some(&snap.providers));
    Ok(snap)
}

/// Persist snapshot to the current product `pq-state.json` (pretty JSON).
pub fn save_state(state: &AppSnapshot) -> Result<(), StoreError> {
    save_state_to(state_path(), state)
}

/// Persist to an explicit path (creates parent dirs).
pub fn save_state_to(path: impl AsRef<Path>, state: &AppSnapshot) -> Result<(), StoreError> {
    let path = path.as_ref();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let body = serde_json::to_string_pretty(state)?;
    fs::write(path, body)?;
    Ok(())
}

/// Bump `updated_at` to now (ms), matching Electron `touchWorkspace`.
pub fn touch_workspace(ws: &mut Workspace) {
    ws.updated_at = now_ms();
}

fn now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env_temp().join(format!("pq-store-test-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn env_temp() -> PathBuf {
        std::env::var_os("TEMP")
            .or_else(|| std::env::var_os("TMP"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    #[test]
    fn empty_snapshot_defaults() {
        let s = empty_snapshot();
        assert!(s.user.is_none());
        assert!(s.workspaces.is_empty());
        assert_eq!(s.providers.len(), crate::engines::ENGINE_SPECS.len());
        assert!(s.sidebar_open);
        assert_eq!(s.google.client_id, "");
    }

    #[test]
    fn roundtrip_tempfile() {
        let dir = temp_dir();
        let path = state_path_in(&dir);
        let mut snap = empty_snapshot();
        snap.sidebar_open = false;
        snap.active_workspace_id = Some("ws1".into());
        snap.google.client_id = "cid".into();
        snap.workspaces.push(Workspace {
            id: "ws1".into(),
            title: "Demo".into(),
            cwd: r"C:\proj".into(),
            layout: 2,
            panes: vec![PaneState {
                id: "p1".into(),
                engine: Some(EngineId::Grok),
                title: "Grok".into(),
                title_locked: Some(true),
                model: None,
                session_handle: None,
                session_id: None,
                parent_session_id: None,
                area: None,
                mode: AgentMode::Build,
                browser_access: BrowserAccess::Off,
                orchestrator: false,
                orchestrator_max_rounds: default_max_rounds(),
            }],
            zoomed_pane_id: None,
            created_at: 1,
            updated_at: 2,
        });
        if let Some(g) = snap.providers.iter_mut().find(|p| p.id == "grok") {
            g.installed = true;
        }
        snap.user = Some(UserSession {
            email: "a@b.c".into(),
            name: "A".into(),
            picture: None,
            provider: AuthProvider::Local,
            signed_in_at: 99,
        });

        save_state_to(&path, &snap).unwrap();
        assert!(exists_state_at(&path));
        let back = load_state_from(&path).unwrap();
        // load merges providers against ENGINE_SPECS (Electron twin)
        snap.providers = crate::engines::merge_providers(Some(&snap.providers));
        assert_eq!(back, snap);
        assert!(back.providers.iter().any(|p| p.id == "grok" && p.installed));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_missing_via_public_api_shape() {
        // empty_snapshot is the fallback contract; explicit path errors on missing.
        let dir = temp_dir();
        let path = state_path_in(&dir.join("nope"));
        assert!(load_state_from(&path).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pane_orchestrator_fields_default_and_roundtrip() {
        let old: PaneState = serde_json::from_value(serde_json::json!({
            "id": "p1", "engine": null, "title": "t"
        }))
        .unwrap();
        assert!(!old.orchestrator);
        assert_eq!(old.orchestrator_max_rounds, 25);
        assert_eq!(old.orchestrator_max_rounds, default_max_rounds());

        let mut on = old.clone();
        on.orchestrator = true;
        on.orchestrator_max_rounds = 9;
        let json = serde_json::to_value(&on).unwrap();
        assert_eq!(json.get("orchestrator").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(
            json.get("orchestratorMaxRounds").and_then(|v| v.as_u64()),
            Some(9)
        );
        let back: PaneState = serde_json::from_value(json).unwrap();
        assert_eq!(back, on);
    }

    #[test]
    fn realistic_state_roundtrip_keeps_every_field() {
        let dir = temp_dir();
        let path = state_path_in(&dir);
        let raw = r#"{
          "user": { "email": "a@b.c", "name": "A", "picture": "https://x/p.png", "provider": "google", "signedInAt": 42 },
          "google": { "clientId": "cid", "clientSecret": "sec" },
          "workspaces": [{
            "id": "ws1", "title": "Demo", "cwd": "C:\\proj", "layout": 5,
            "zoomedPaneId": "p2", "createdAt": 1, "updatedAt": 2,
            "panes": [
              {
                "id": "p1", "engine": "codebuddy", "title": "CB", "titleLocked": true,
                "model": "gpt-5", "sessionHandle": "h1", "sessionId": "s1",
                "parentSessionId": "s0", "area": { "x": 0.1, "y": 0.2, "w": 0.3, "h": 0.4 },
                "mode": "plan", "browserAccess": "read-only"
              },
              { "id": "p2", "engine": "cmd", "title": "cmd" }
            ]
          }],
          "activeWorkspaceId": "ws1",
          "providers": [
            { "id": "omp", "name": "x", "logo": "l.svg", "icon": "i.svg", "mark": "Om",
              "enabled": false, "actions": ["install", "update", "uninstall"], "models": [] }
          ],
          "sidebarOpen": false,
          "notifications": { "enabled": false, "sound": true },
          "ui": {
            "accent": "blue", "fontId": "jetbrains", "fontSize": 15, "cursorStyle": "block",
            "cursorBlink": false, "scrollback": 9000, "zoom": 1.25,
            "favoriteEngines": ["opencode", "freebuff"]
          }
        }"#;
        fs::write(&path, raw).unwrap();
        let snap = load_state_from(&path).unwrap();

        let ws = &snap.workspaces[0];
        assert_eq!(ws.layout, 5);
        assert_eq!(ws.zoomed_pane_id.as_deref(), Some("p2"));
        let p1 = &ws.panes[0];
        assert_eq!(p1.engine, Some(EngineId::Codebuddy));
        assert_eq!(p1.session_id.as_deref(), Some("s1"));
        assert_eq!(p1.parent_session_id.as_deref(), Some("s0"));
        assert_eq!(p1.session_handle.as_deref(), Some("h1"));
        assert_eq!(p1.area, Some(Area { x: 0.1, y: 0.2, w: 0.3, h: 0.4 }));
        assert_eq!(p1.mode, AgentMode::Plan);
        assert_eq!(p1.browser_access, BrowserAccess::ReadOnly);
        let p2 = &ws.panes[1];
        assert_eq!(p2.engine, Some(EngineId::Cmd));
        // missing mode/browserAccess get defaults
        assert_eq!(p2.mode, AgentMode::Build);
        assert_eq!(p2.browser_access, BrowserAccess::Off);
        assert!(!p1.orchestrator);
        assert_eq!(p1.orchestrator_max_rounds, 25);
        assert!(!p2.orchestrator);
        assert_eq!(p2.orchestrator_max_rounds, 25);
        assert_eq!(snap.notifications, NotificationSettings { enabled: false, sound: true });
        assert_eq!(snap.ui.accent, AccentId::Blue);
        assert_eq!(snap.ui.font_id, FontId::Jetbrains);
        assert_eq!(snap.ui.font_size, 15);
        assert_eq!(snap.ui.cursor_style, CursorStyleId::Block);
        assert!(!snap.ui.cursor_blink);
        assert_eq!(snap.ui.scrollback, 9000);
        assert_eq!(snap.ui.zoom, 1.25);
        assert_eq!(snap.ui.favorite_engines, vec![EngineId::Opencode, EngineId::Freebuff]);

        // provider: catalog fields (actions/logo/icon/mark) + user toggles survive merge
        let omp = snap.providers.iter().find(|p| p.id == "omp").unwrap();
        assert!(!omp.enabled);
        assert_eq!(omp.actions, vec![EngineAction::Install, EngineAction::Update, EngineAction::Uninstall]);
        assert_eq!(omp.mark.as_deref(), Some("Om"));
        assert!(snap.providers.iter().any(|p| p.id == "grok" && !p.actions.is_empty()));

        // re-serialize: every key still present, enum spellings exactly as TS
        let out = serde_json::to_value(&snap).unwrap();
        let pane1 = &out["workspaces"][0]["panes"][0];
        assert_eq!(pane1["sessionId"], "s1");
        assert_eq!(pane1["parentSessionId"], "s0");
        assert_eq!(pane1["sessionHandle"], "h1");
        assert_eq!(pane1["area"]["w"], 0.3);
        assert_eq!(pane1["mode"], "plan");
        assert_eq!(pane1["browserAccess"], "read-only");
        let pane2 = &out["workspaces"][0]["panes"][1];
        assert_eq!(pane2["mode"], "build");
        assert_eq!(pane2["browserAccess"], "off");
        assert_eq!(out["ui"]["fontId"], "jetbrains");
        assert_eq!(out["ui"]["favoriteEngines"][0], "opencode");
        assert_eq!(out["notifications"]["sound"], true);
        let omp_out = out["providers"].as_array().unwrap().iter().find(|p| p["id"] == "omp").unwrap();
        assert_eq!(omp_out["actions"][0], "install");
        assert!(omp_out.get("mark").is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_minimal_json_gets_defaults() {
        let raw = r#"{
          "user": null,
          "google": { "clientId": "", "clientSecret": "" },
          "workspaces": [{ "id": "w", "title": "W", "cwd": "C:\\p", "layout": 1,
            "panes": [{ "id": "p", "engine": "grok", "title": "Grok" }],
            "createdAt": 1, "updatedAt": 2 }],
          "activeWorkspaceId": null,
          "providers": [],
          "sidebarOpen": true
        }"#;
        let snap: AppSnapshot = serde_json::from_str(raw).unwrap();
        assert_eq!(snap.notifications, NotificationSettings::default());
        assert_eq!(snap.ui, UiSettings::default());
        let pane = &snap.workspaces[0].panes[0];
        assert_eq!(pane.engine, Some(EngineId::Grok));
        assert_eq!(pane.mode, AgentMode::Build);
        assert_eq!(pane.browser_access, BrowserAccess::Off);
        assert!(pane.area.is_none() && pane.session_id.is_none());
        let out = serde_json::to_value(&snap).unwrap();
        assert_eq!(out["workspaces"][0]["panes"][0]["mode"], "build");
        assert_eq!(out["workspaces"][0]["panes"][0]["browserAccess"], "off");
        assert_eq!(out["ui"]["accent"], "mono");
        assert_eq!(out["notifications"]["enabled"], true);
    }

    #[test]
    fn sanitize_ui_clamps_and_rejects_junk() {
        use serde_json::json;
        let base = UiSettings::default();
        let patched = sanitize_ui(Some(&json!({ "accent": "blue" })), &base);
        assert_eq!(patched.accent, AccentId::Blue);
        assert_eq!(patched.font_size, base.font_size);
        assert_eq!(patched.cursor_style, base.cursor_style);
        assert_eq!(patched.cursor_blink, base.cursor_blink);
        assert_eq!(patched.scrollback, base.scrollback);

        let junk = sanitize_ui(
            Some(&json!({
                "accent": "chartreuse", "cursorStyle": 7, "cursorBlink": "yes",
                "fontSize": "big", "fontId": "comic-sans"
            })),
            &base,
        );
        assert_eq!(junk, base);
        assert_eq!(sanitize_ui(None, &base), base);
        assert_eq!(sanitize_ui(Some(&json!(null)), &base), base);
        assert_eq!(sanitize_ui(Some(&json!([1, 2])), &base), base);

        let mine = UiSettings { accent: AccentId::Amber, font_size: 16, ..UiSettings::default() };
        assert_eq!(sanitize_ui(Some(&json!({ "fontSize": "big" })), &mine), mine);

        // numbers are clamped and rounded
        let clamp = |v: serde_json::Value| sanitize_ui(Some(&v), &base);
        assert_eq!(clamp(json!({ "fontSize": 4000 })).font_size, UI_FONT_MAX);
        assert_eq!(clamp(json!({ "fontSize": 2 })).font_size, UI_FONT_MIN);
        assert_eq!(clamp(json!({ "fontSize": 13.6 })).font_size, 14);
        assert_eq!(clamp(json!({ "scrollback": -5 })).scrollback, 0);
        assert_eq!(clamp(json!({ "scrollback": 1e9 })).scrollback, UI_SCROLLBACK_MAX);
        assert_eq!(clamp(json!({ "zoom": 5 })).zoom, UI_ZOOM_MAX);
        assert_eq!(clamp(json!({ "zoom": 0 })).zoom, UI_ZOOM_MIN);
        assert_eq!(clamp(json!({ "zoom": 1.249999 })).zoom, 1.25);
        assert_eq!(clamp(json!({ "zoom": "big" })).zoom, base.zoom);

        // favourites: exact-match ids only, deduped, keeps order
        let fav = |v: serde_json::Value| sanitize_ui(Some(&v), &base).favorite_engines;
        assert_eq!(fav(json!({ "favoriteEngines": ["opencode", "freebuff", "opencode"] })), vec![EngineId::Opencode, EngineId::Freebuff]);
        assert_eq!(fav(json!({ "favoriteEngines": ["opencode", "nope", "codex"] })), vec![EngineId::Opencode, EngineId::Codex]);
        assert_eq!(fav(json!({ "favoriteEngines": ["opencode", 7, null, { "id": "codex" }] })), vec![EngineId::Opencode]);
        assert!(fav(json!({ "favoriteEngines": ["OPENCODE", " opencode "] })).is_empty());
        assert!(fav(json!({ "favoriteEngines": "opencode" })).is_empty());
        let with_fav = UiSettings { favorite_engines: vec![EngineId::Claude, EngineId::Codex], ..UiSettings::default() };
        assert_eq!(sanitize_ui(Some(&json!({})), &with_fav).favorite_engines, with_fav.favorite_engines);
    }

    #[test]
    fn camel_case_wire_compat() {
        // Electron writes camelCase keys — ensure we accept them.
        let json = r#"{
          "user": null,
          "google": { "clientId": "x", "clientSecret": "y" },
          "workspaces": [],
          "activeWorkspaceId": null,
          "providers": [],
          "sidebarOpen": true
        }"#;
        let snap: AppSnapshot = serde_json::from_str(json).unwrap();
        assert_eq!(snap.google.client_id, "x");
        assert_eq!(snap.google.client_secret, "y");
        assert!(snap.sidebar_open);
    }

    #[test]
    fn ui_settings_mode_fields_roundtrip_and_sanitize() {
        use crate::modes::ModeShortcut;
        use serde_json::json;
        let base = UiSettings::default();
        assert_eq!(base.mode_shortcut, ModeShortcut::AltP);
        assert_eq!(base.plan_dir, None);
        let mine = UiSettings {
            mode_shortcut: ModeShortcut::ShiftTab,
            plan_dir: Some("D:\\plany".to_string()),
            ..UiSettings::default()
        };
        let raw = serde_json::to_string(&mine).unwrap();
        assert!(raw.contains("\"modeShortcut\":\"shift-tab\""));
        assert!(raw.contains("\"planDir\":\"D:\\\\plany\""));
        let back: UiSettings = serde_json::from_str(&raw).unwrap();
        assert_eq!(back, mine);

        // legacy JSON without the new keys keeps defaults
        let legacy: UiSettings = serde_json::from_str("{\"accent\":\"blue\"}").unwrap();
        assert_eq!(legacy.mode_shortcut, ModeShortcut::AltP);
        assert_eq!(legacy.plan_dir, None);

        let patched = sanitize_ui(Some(&json!({ "modeShortcut": "ctrl-dot", "planDir": "  C:\\plany  " })), &base);
        assert_eq!(patched.mode_shortcut, ModeShortcut::CtrlDot);
        assert_eq!(patched.plan_dir.as_deref(), Some("C:\\plany"));
        let cleared = sanitize_ui(Some(&json!({ "planDir": "   " })), &patched);
        assert_eq!(cleared.plan_dir, None);
        assert_eq!(cleared.mode_shortcut, ModeShortcut::CtrlDot);
        assert_eq!(sanitize_ui(Some(&json!({ "modeShortcut": "bogus" })), &patched).mode_shortcut, ModeShortcut::CtrlDot);
        assert_eq!(sanitize_ui(Some(&json!({ "planDir": 7 })), &patched).plan_dir, patched.plan_dir);
        let long = "x".repeat(900);
        assert_eq!(sanitize_ui(Some(&json!({ "planDir": long })), &base).plan_dir.unwrap().chars().count(), 512);
    }
}