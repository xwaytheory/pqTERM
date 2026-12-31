use std::fs;
use std::path::PathBuf;

use pq_core::engines::ENGINE_SPECS;

use crate::env::{app_data_dir, home_dir};
use crate::shared::{AppSnapshot, PaneState, Workspace};

fn save_file() -> PathBuf {
    app_data_dir().join("pq-state.json")
}

/// Old `%APPDATA%\pq\pq-state.json` — READ-ONLY fallback only when the current
/// `pqTERM-*` profile has no state file yet. Never copied, never written, and
/// ignored completely once the profile file exists.
fn legacy_file() -> PathBuf {
    home_dir()
        .join("AppData")
        .join("Roaming")
        .join("pq")
        .join("pq-state.json")
}

fn load_file() -> PathBuf {
    let dest = save_file();
    if dest.exists() {
        dest
    } else {
        let legacy = legacy_file();
        if legacy.exists() {
            legacy
        } else {
            dest
        }
    }
}

fn sanitize_pane(p: &PaneState) -> PaneState {
    let engine_name = p
        .engine
        .and_then(|e| {
            ENGINE_SPECS
                .iter()
                .find(|s| s.id == e.as_str())
                .map(|s| s.name.to_string())
        })
        .unwrap_or_else(|| "idle".to_string());
    let keep = p.title_locked.unwrap_or(false)
        && !p.title.trim().is_empty()
        && !crate::shared::looks_like_path_title(&p.title);
    PaneState {
        id: p.id.clone(),
        engine: p.engine,
        title: if keep { p.title.clone() } else { engine_name },
        title_locked: Some(keep),
        model: p.model.clone(),
        session_handle: p.session_handle.clone(),
        session_id: p.session_id.clone(),
        parent_session_id: p.parent_session_id.clone(),
        area: p.area,
        mode: p.mode,
        browser_access: p.browser_access,
        orchestrator: p.orchestrator,
        orchestrator_max_rounds: p.orchestrator_max_rounds,
    }
}

pub fn load_state() -> AppSnapshot {
    let raw = fs::read_to_string(load_file());
    let parsed = raw
        .ok()
        .and_then(|s| serde_json::from_str::<AppSnapshot>(&s).ok());
    match parsed {
        Some(mut parsed) => {
            let workspaces: Vec<Workspace> = parsed
                .workspaces
                .iter()
                .map(|w| Workspace {
                    id: w.id.clone(),
                    title: w.title.clone(),
                    cwd: w.cwd.clone(),
                    layout: w.layout,
                    panes: w.panes.iter().map(sanitize_pane).collect(),
                    zoomed_pane_id: w.zoomed_pane_id.clone(),
                    created_at: w.created_at,
                    updated_at: w.updated_at,
                })
                .collect();
            parsed.workspaces = workspaces;
            parsed.providers = pq_core::engines::merge_providers(Some(&parsed.providers));
            parsed
        }
        None => pq_core::store::empty_snapshot(),
    }
}

/// Always writes the current `pqTERM-*` profile file (never the legacy `pq` one).
/// Errors are returned so callers can log or propagate them (never swallowed).
pub fn save_state(state: &AppSnapshot) -> Result<(), String> {
    let file = save_file();
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
    fs::write(&file, json).map_err(|e| format!("{}: {e}", file.display()))
}

/// True when the current profile has its own state file (legacy file does not count).
pub fn exists_state() -> bool {
    save_file().exists()
}

#[allow(dead_code)]
pub fn touch_workspace(mut ws: Workspace) -> Workspace {
    pq_core::store::touch_workspace(&mut ws);
    ws
}
