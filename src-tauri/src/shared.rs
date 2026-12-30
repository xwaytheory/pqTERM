//! Wire types for the Tauri shell — re-exported from `pq_core` (single source of
//! truth, 1:1 with `src/shared/types.ts`). Only Tauri-specific helpers stay here.

pub use pq_core::engines::{is_raw_shell, EngineId, ENGINE_ORDER};
pub use pq_core::remote::{RemoteInfo, TunnelState};
pub use pq_core::store::{
    AgentMode, AppSnapshot, Area, AuthProvider, BrowserAccess, EngineAction, GoogleOAuthConfig,
    ModelChoice, NotificationSettings, PaneState, ProviderInfo, UiSettings, UserSession, Workspace,
    LAYOUTS, MAX_PANES,
};
pub use pq_core::sync::SyncEvent;

use serde::{Deserialize, Deserializer, Serialize};

pub type LayoutId = u8;

pub fn layout_valid(l: LayoutId) -> bool {
    LAYOUTS.contains(&l)
}

pub fn pane_count(l: LayoutId) -> usize {
    l as usize
}

pub fn clip_title(raw: &str, max: usize) -> String {
    let t: String = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !is_ctl(*c))
        .collect::<String>()
        .trim()
        .to_string();
    if t.is_empty() {
        return String::new();
    }
    if t.chars().count() > max {
        let mut out: String = t.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    } else {
        t
    }
}

fn is_ctl(c: char) -> bool {
    (c as u32) < 0x20 || (c as u32) == 0x7f
}

pub fn is_default_pane_title(title: &str, engine_name: Option<&str>) -> bool {
    let t = title.trim();
    if t.is_empty() || t == "idle" {
        return true;
    }
    if t.to_lowercase().starts_with("pane ") {
        if t[5..].chars().all(|c| c.is_ascii_digit()) {
            return true;
        }
    }
    if let Some(name) = engine_name {
        if t.to_lowercase() == name.to_lowercase() {
            return true;
        }
    }
    false
}

pub fn looks_like_path_title(title: &str) -> bool {
    let t = title.trim();
    if t.is_empty() {
        return false;
    }
    let re_drive =
        regex::Regex::new(r"^[A-Za-z]:[\\/]").unwrap(); // [A-Za-z]:[\\/]
    if re_drive.is_match(t) {
        return true;
    }
    if (t.contains('/') || t.contains('\\'))
        && regex::Regex::new(r"\.(?:exe|cmd|bat|js|mjs|dll)$").unwrap().is_match(&t.to_lowercase())
    {
        return true;
    }
    false
}

/// Distinguish a missing field (`None`) from an explicit JSON `null` (`Some(None)`).
pub fn double_option<'de, D, T>(de: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(de).map(Some)
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct PanePatch {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "double_option")]
    pub engine: Option<Option<EngineId>>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "double_option")]
    pub model: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_locked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<AgentMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_access: Option<BrowserAccess>,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum BoardRelation {
    Independent,
    Related,
    Overlap,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BoardPane {
    pub pane_id: String,
    pub engine: EngineId,
    pub title: String,
    pub files: Vec<String>,
    pub alive: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BoardNote {
    pub relation: BoardRelation,
    pub engines: Vec<EngineId>,
    pub detail: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BoardSnapshot {
    pub cwd: String,
    pub board_path: String,
    pub updated_at: i64,
    pub panes: Vec<BoardPane>,
    pub git: Vec<String>,
    pub notes: Vec<BoardNote>,
}

pub fn board_relation() -> BoardRelation {
    BoardRelation::Independent
}

pub fn millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
