//! Browser contract (pure, testable): access policy, URL allowlist, per-tab lock,
//! compact AX snapshot and the per-pane `PQ_HINT`.

use crate::modes::effective_browser_access;
use crate::store::{AgentMode, BrowserAccess};
use serde::{Deserialize, Serialize};

pub const AX_SNAPSHOT_MAX: usize = 16 * 1024;
pub const AX_MAX_NODES: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserAction {
    Status,
    Snapshot,
    WaitText,
    Screenshot,
    Open,
    Click,
    Type,
    Press,
    Eval,
    Unlock,
}

impl BrowserAction {
    pub fn as_str(self) -> &'static str {
        match self {
            BrowserAction::Status => "status",
            BrowserAction::Snapshot => "snapshot",
            BrowserAction::WaitText => "wait_text",
            BrowserAction::Screenshot => "screenshot",
            BrowserAction::Open => "open",
            BrowserAction::Click => "click",
            BrowserAction::Type => "type",
            BrowserAction::Press => "press",
            BrowserAction::Eval => "eval",
            BrowserAction::Unlock => "unlock",
        }
    }

    pub fn is_read_only(self) -> bool {
        matches!(
            self,
            BrowserAction::Status
                | BrowserAction::Snapshot
                | BrowserAction::WaitText
                | BrowserAction::Screenshot
        )
    }

    pub fn is_mutation(self) -> bool {
        matches!(
            self,
            BrowserAction::Open
                | BrowserAction::Click
                | BrowserAction::Type
                | BrowserAction::Press
                | BrowserAction::Eval
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessDecision {
    Allow,
    AskUser,
    Deny(&'static str),
}

/// Decide one browser action for a pane. `mode == Plan` forces at most ReadOnly
/// through `modes::effective_browser_access`.
pub fn check_browser_action(
    mode: AgentMode,
    configured: BrowserAccess,
    action: BrowserAction,
) -> AccessDecision {
    let effective = effective_browser_access(mode, configured);
    match effective {
        BrowserAccess::Off => AccessDecision::Deny("przeglądarka wyłączona"),
        BrowserAccess::ReadOnly => {
            if action.is_read_only() {
                AccessDecision::Allow
            } else {
                AccessDecision::Deny("przeglądarka tylko do odczytu / tryb Plan")
            }
        }
        BrowserAccess::Ask => {
            if action.is_read_only() {
                AccessDecision::Allow
            } else {
                AccessDecision::AskUser
            }
        }
        BrowserAccess::Full => AccessDecision::Allow,
    }
}

/// Only `http://`, `https://` and exact `about:blank` are allowed.
pub fn is_allowed_browser_url(url: &str) -> bool {
    let t = url.trim();
    if t.eq_ignore_ascii_case("about:blank") {
        return true;
    }
    if t.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let lower = t.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        r
    } else if let Some(r) = lower.strip_prefix("http://") {
        r
    } else {
        return false;
    };
    !rest.is_empty() && !rest.starts_with('/') && !rest.starts_with('\\')
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct BrowserLock {
    pub holder: Option<String>,
    pub emergency_stop: bool,
}

impl BrowserLock {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn try_acquire(&mut self, pane_id: &str) -> Result<(), String> {
        if self.emergency_stop {
            return Err("Emergency Stop: przeglądarka zatrzymana".to_string());
        }
        match &self.holder {
            Some(h) if h != pane_id => {
                Err(format!("przeglądarka zajęta przez inne okno: {h}"))
            }
            _ => {
                self.holder = Some(pane_id.to_string());
                Ok(())
            }
        }
    }

    pub fn release(&mut self, pane_id: &str) {
        if self.holder.as_deref() == Some(pane_id) {
            self.holder = None;
        }
    }

    pub fn force_unlock(&mut self) {
        self.holder = None;
    }

    pub fn stop_all(&mut self) {
        self.emergency_stop = true;
    }

    pub fn resume(&mut self) {
        self.emergency_stop = false;
    }

    pub fn is_blocked_for(&self, pane_id: &str) -> bool {
        self.emergency_stop
            || matches!(&self.holder, Some(h) if h != pane_id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AxNode {
    pub ref_id: String,
    pub role: String,
    pub name: String,
    #[serde(default)]
    pub value: Option<String>,
}

impl AxNode {
    pub fn new(ref_id: impl Into<String>, role: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            ref_id: ref_id.into(),
            role: role.into(),
            name: name.into(),
            value: None,
        }
    }
}

fn clip_chars(s: &str, max: usize) -> String {
    let one_line = s.replace(['\r', '\n', '\t'], " ");
    if one_line.chars().count() <= max {
        one_line
    } else {
        let mut out: String = one_line.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn ref_label(raw: &str, index: usize) -> String {
    let r = raw.trim();
    if r.is_empty() {
        format!("e{}", index + 1)
    } else if let Some(stripped) = r.strip_prefix('@') {
        stripped.to_string()
    } else {
        r.to_string()
    }
}

/// Compact AX view with `@eN` refs, strictly within `max_chars` characters.
pub fn format_ax_snapshot(url: &str, title: &str, nodes: &[AxNode], max_chars: usize) -> String {
    let budget = max_chars.max(1);
    let mut out = String::new();
    let mut used = 0usize;
    let push_clipped = |out: &mut String, used: &mut usize, text: &str| -> bool {
        let remaining = budget.saturating_sub(*used);
        if remaining == 0 {
            return false;
        }
        let count = text.chars().count();
        if count <= remaining {
            out.push_str(text);
            *used += count;
            true
        } else {
            out.extend(text.chars().take(remaining));
            *used += remaining;
            false
        }
    };

    let header = format!(
        "URL: {}\nTytuł: {}\n",
        clip_chars(url, 400),
        clip_chars(title, 200)
    );
    if !push_clipped(&mut out, &mut used, &header) {
        return out;
    }

    for (i, node) in nodes.iter().enumerate() {
        let mut line = format!(
            "@{} {} \"{}\"",
            ref_label(&node.ref_id, i),
            clip_chars(&node.role, 40),
            clip_chars(&node.name, 200)
        );
        if let Some(v) = &node.value {
            if !v.trim().is_empty() {
                line.push_str(&format!(" value=\"{}\"", clip_chars(v, 200)));
            }
        }
        line.push('\n');
        let remaining = budget.saturating_sub(used);
        let need = line.chars().count();
        if need > remaining {
            let omitted = nodes.len() - i;
            let marker = format!("… (+{} elementów)\n", omitted);
            let marker_len = marker.chars().count();
            if marker_len <= remaining {
                out.push_str(&marker);
            }
            return out;
        }
        out.push_str(&line);
        used += need;
    }
    out
}

/// CDP `Input.dispatchKeyEvent` modifier bitmask.
pub const MOD_ALT: u32 = 1;
pub const MOD_CONTROL: u32 = 2;
pub const MOD_META: u32 = 4;
pub const MOD_SHIFT: u32 = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyChord {
    pub key: String,
    pub code: String,
    pub windows_virtual_key_code: u32,
    pub modifiers: u32,
    pub text: Option<String>,
}

/// Parse `Ctrl+Enter`, `Shift+Enter`, `Ctrl+A`, `Escape`, `a`, ... into CDP key
/// event fields. Control/Alt/Meta suppress `text` so shortcuts fire instead of
/// inserting characters (e.g. `Ctrl+Enter` in AI Studio must submit, not newline).
pub fn parse_key_chord(raw: &str) -> Result<KeyChord, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("pusty klawisz".to_string());
    }
    let parts: Vec<&str> = trimmed.split('+').map(str::trim).collect();
    if parts.iter().any(|p| p.is_empty()) {
        return Err(format!("nieznany klawisz: {raw}"));
    }
    let (key_token, mod_tokens) = parts.split_last().unwrap();
    let mut modifiers = 0u32;
    for m in mod_tokens {
        let bit = match m.to_ascii_lowercase().as_str() {
            "alt" | "option" | "opt" => MOD_ALT,
            "ctrl" | "control" => MOD_CONTROL,
            "meta" | "cmd" | "command" | "win" | "super" => MOD_META,
            "shift" => MOD_SHIFT,
            _ => return Err(format!("nieznany modyfikator: {m}")),
        };
        modifiers |= bit;
    }
    let shortcut = modifiers & (MOD_CONTROL | MOD_ALT | MOD_META) != 0;
    let low = key_token.to_ascii_lowercase();
    let (key, code, vk, base_text): (String, String, u32, Option<String>) = match low.as_str() {
        "enter" | "return" => ("Enter".into(), "Enter".into(), 13, Some("\r".into())),
        "escape" | "esc" => ("Escape".into(), "Escape".into(), 27, None),
        "tab" => ("Tab".into(), "Tab".into(), 9, None),
        "backspace" => ("Backspace".into(), "Backspace".into(), 8, None),
        "delete" | "del" => ("Delete".into(), "Delete".into(), 46, None),
        "arrowup" | "up" => ("ArrowUp".into(), "ArrowUp".into(), 38, None),
        "arrowdown" | "down" => ("ArrowDown".into(), "ArrowDown".into(), 40, None),
        "arrowleft" | "left" => ("ArrowLeft".into(), "ArrowLeft".into(), 37, None),
        "arrowright" | "right" => ("ArrowRight".into(), "ArrowRight".into(), 39, None),
        "space" => (" ".into(), "Space".into(), 32, Some(" ".into())),
        _ => {
            let mut chars = key_token.chars();
            let ch = chars.next().unwrap_or(' ');
            if chars.next().is_some() || !ch.is_ascii_alphanumeric() {
                return Err(format!("nieznany klawisz: {raw}"));
            }
            if ch.is_ascii_alphabetic() {
                let upper = ch.to_ascii_uppercase();
                let key = if modifiers & MOD_SHIFT != 0 {
                    upper.to_string()
                } else {
                    ch.to_ascii_lowercase().to_string()
                };
                (
                    key.clone(),
                    format!("Key{upper}"),
                    upper as u32,
                    Some(key),
                )
            } else {
                (ch.to_string(), format!("Digit{ch}"), ch as u32, Some(ch.to_string()))
            }
        }
    };
    let text = if shortcut { None } else { base_text };
    Ok(KeyChord {
        key,
        code,
        windows_virtual_key_code: vk,
        modifiers,
        text,
    })
}

/// Per-pane hint injected as `PQ_HINT`. When browser access is Off it contains
/// neither the word `browser` nor any Polish browser wording.
pub fn pq_hint_for_pane(mode: AgentMode, configured_browser: BrowserAccess) -> String {
    pq_hint_for_pane_ext(mode, configured_browser, false)
}

/// Like [`pq_hint_for_pane`], plus the WebOrchestrator brain commands/reminder
/// when the orchestrator is on and the browser allows sending (Ask/Full).
pub fn pq_hint_for_pane_ext(
    mode: AgentMode,
    configured_browser: BrowserAccess,
    orchestrator: bool,
) -> String {
    let effective = effective_browser_access(mode, configured_browser);
    let mut lines: Vec<String> = Vec::new();
    match mode {
        AgentMode::Plan => {
            lines.push("Tryb Plan (tylko odczyt). Dozwolone komendy:".to_string());
            lines.push(
                "  pqterm list | pqterm read <slot> | pqterm memory search \"<fraza>\" | pqterm memory window <event_id> | pqterm brief get | pqterm mode get"
                    .to_string(),
            );
            if effective != BrowserAccess::Off {
                lines.push(
                    "  pqterm browser status | pqterm browser snapshot (tylko odczyt)"
                        .to_string(),
                );
            }
            lines.push(
                "Akcje modyfikujące są zablokowane w Planie (m.in. spawn, send, handoff, brief update, mode set build)."
                    .to_string(),
            );
        }
        AgentMode::Build => {
            lines.push("Dostępne komendy:".to_string());
            lines.push(
                "  pqterm list | pqterm read <slot> | pqterm spawn <slot> <engine> | pqterm send <slot> <text> | pqterm handoff <slot> <engine> [--no-context]"
                    .to_string(),
            );
            lines.push(
                "  pqterm memory search \"<fraza>\" [--limit N] | pqterm memory window <event_id> [--radius N] | pqterm brief get | pqterm brief update ... | pqterm mode get | pqterm mode set <plan|build>"
                    .to_string(),
            );
            if effective != BrowserAccess::Off {
                lines.push(
                    "  pqterm browser status | pqterm browser open <url> | pqterm browser snapshot | pqterm browser click <ref> | pqterm browser type <ref> <text> | pqterm browser press <Enter|Ctrl+Enter|...> | pqterm browser wait-text <text> | pqterm browser eval <js> | pqterm browser screenshot | pqterm browser unlock"
                        .to_string(),
                );
            }
        }
    }
    if orchestrator
        && configured_browser != BrowserAccess::Off
        && configured_browser != BrowserAccess::ReadOnly
    {
        lines.push(
            "  pqterm brain ask \"<pytanie>\" | pqterm brain report \"<raport>\"".to_string(),
        );
        lines.push(
            "Jesteś Wykonawcą WebOrchestratora: 1 zadanie naraz, po nim pqterm brain report, czekaj na [[NEXT_TASK]] / [[ASK_USER]] / [[DONE]]."
                .to_string(),
        );
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modes::effective_browser_access;

    const MODES: [AgentMode; 2] = [AgentMode::Plan, AgentMode::Build];
    const ACCESS: [BrowserAccess; 4] = [
        BrowserAccess::Off,
        BrowserAccess::ReadOnly,
        BrowserAccess::Full,
        BrowserAccess::Ask,
    ];
    const ACTIONS: [BrowserAction; 10] = [
        BrowserAction::Status,
        BrowserAction::Snapshot,
        BrowserAction::WaitText,
        BrowserAction::Screenshot,
        BrowserAction::Open,
        BrowserAction::Click,
        BrowserAction::Type,
        BrowserAction::Press,
        BrowserAction::Eval,
        BrowserAction::Unlock,
    ];

    #[test]
    fn all_mode_access_action_combinations_follow_policy() {
        for mode in MODES {
            for access in ACCESS {
                let eff = effective_browser_access(mode, access);
                for action in ACTIONS {
                    let d = check_browser_action(mode, access, action);
                    match eff {
                        BrowserAccess::Off => assert!(matches!(d, AccessDecision::Deny(_))),
                        BrowserAccess::ReadOnly => {
                            if action.is_read_only() {
                                assert_eq!(d, AccessDecision::Allow);
                            } else {
                                assert!(matches!(d, AccessDecision::Deny(_)));
                            }
                        }
                        BrowserAccess::Ask => {
                            if action.is_read_only() {
                                assert_eq!(d, AccessDecision::Allow);
                            } else {
                                assert_eq!(d, AccessDecision::AskUser);
                            }
                        }
                        BrowserAccess::Full => assert_eq!(d, AccessDecision::Allow),
                    }
                }
            }
        }
    }

    #[test]
    fn plan_with_full_access_is_forced_to_read_only() {
        assert_eq!(
            effective_browser_access(AgentMode::Plan, BrowserAccess::Full),
            BrowserAccess::ReadOnly
        );
        assert_eq!(
            check_browser_action(AgentMode::Plan, BrowserAccess::Full, BrowserAction::Click),
            check_browser_action(AgentMode::Plan, BrowserAccess::ReadOnly, BrowserAction::Click)
        );
        assert!(matches!(
            check_browser_action(AgentMode::Plan, BrowserAccess::Full, BrowserAction::Open),
            AccessDecision::Deny(_)
        ));
        assert_eq!(
            check_browser_action(AgentMode::Plan, BrowserAccess::Full, BrowserAction::Snapshot),
            AccessDecision::Allow
        );
    }

    #[test]
    fn url_allowlist_allows_only_http_https_and_about_blank() {
        assert!(is_allowed_browser_url("http://example.com"));
        assert!(is_allowed_browser_url("https://example.com/a?b=1"));
        assert!(is_allowed_browser_url(" about:blank "));
        assert!(is_allowed_browser_url("ABOUT:BLANK"));
        assert!(!is_allowed_browser_url("file:///C:/secret.txt"));
        assert!(!is_allowed_browser_url("javascript:alert(1)"));
        assert!(!is_allowed_browser_url("data:text/html,<h1>x</h1>"));
        assert!(!is_allowed_browser_url("chrome://settings"));
        assert!(!is_allowed_browser_url(""));
        assert!(!is_allowed_browser_url("http://"));
        assert!(!is_allowed_browser_url("https:///path"));
        assert!(!is_allowed_browser_url("http://exa mple.com"));
    }

    #[test]
    fn browser_lock_serializes_panes_and_stop_all_blocks_both() {
        let mut lock = BrowserLock::new();
        assert!(lock.try_acquire("pane-a").is_ok());
        assert_eq!(lock.holder.as_deref(), Some("pane-a"));
        assert!(lock.try_acquire("pane-a").is_ok());
        let err = lock.try_acquire("pane-b").unwrap_err();
        assert!(err.contains("pane-a"));
        link_release_flow(&mut lock, "pane-a", "pane-b");
        lock.stop_all();
        assert!(lock.try_acquire("pane-a").is_err());
        assert!(lock.try_acquire("pane-b").is_err());
        lock.resume();
        assert!(lock.try_acquire("pane-a").is_err());
        lock.force_unlock();
        assert!(lock.holder.is_none());
        assert!(lock.try_acquire("pane-a").is_ok());
        lock.release("pane-a");
        assert!(lock.try_acquire("pane-b").is_ok());
    }

    fn link_release_flow(lock: &mut BrowserLock, owner: &str, other: &str) {
        lock.release(other);
        assert_eq!(lock.holder.as_deref(), Some(owner));
        lock.release(owner);
        assert!(lock.try_acquire(other).is_ok());
    }

    #[test]
    fn ax_snapshot_has_refs_and_respects_budget() {
        let nodes = vec![
            AxNode::new("e1", "button", "Wyślij"),
            AxNode::new("e2", "textbox", "Wiadomość"),
            {
                let mut n = AxNode::new("e3", "link", "Dokumentacja");
                n.value = Some("https://example.com/docs".into());
                n
            },
        ];
        let out = format_ax_snapshot("https://example.com", "Tytuł", &nodes, AX_SNAPSHOT_MAX);
        assert!(out.contains("URL: https://example.com"));
        assert!(out.contains("Tytuł: Tytuł"));
        assert!(out.contains("@e1 button \"Wyślij\""));
        assert!(out.contains("@e3 link \"Dokumentacja\" value=\"https://example.com/docs\""));
        assert!(out.chars().count() <= AX_SNAPSHOT_MAX);

        let small = format_ax_snapshot("https://example.com", "Tytuł", &nodes, 80);
        assert!(small.chars().count() <= 80);
        assert!(small.contains("@e1"));
        assert!(!small.contains("@e3"));
        assert!(small.contains("skr") || small.contains("… (+"));

        // huge SPA: capped output never exceeds default budget
        let many: Vec<AxNode> = (1..=1000)
            .map(|i| AxNode::new(format!("e{i}"), "button", format!("Przycisk numer {i}")))
            .collect();
        let capped = format_ax_snapshot("https://chat.example", "SPA", &many, AX_SNAPSHOT_MAX);
        assert!(capped.chars().count() <= AX_SNAPSHOT_MAX);
    }

    #[test]
    fn parse_key_chords_for_shortcuts_and_special_keys() {
        let ctrl_enter = parse_key_chord("Ctrl+Enter").unwrap();
        assert_eq!(ctrl_enter.key, "Enter");
        assert_eq!(ctrl_enter.code, "Enter");
        assert_eq!(ctrl_enter.modifiers, 2);
        assert_eq!(ctrl_enter.windows_virtual_key_code, 13);
        assert_eq!(ctrl_enter.text, None);

        let shift_enter = parse_key_chord("Shift+Enter").unwrap();
        assert_eq!(shift_enter.modifiers, 8);
        assert_eq!(shift_enter.windows_virtual_key_code, 13);

        let ctrl_shift_a = parse_key_chord("Ctrl+Shift+A").unwrap();
        assert_eq!(ctrl_shift_a.modifiers, 10);
        assert_eq!(ctrl_shift_a.windows_virtual_key_code, 65);
        assert_eq!(ctrl_shift_a.text, None);

        let enter = parse_key_chord("Enter").unwrap();
        assert_eq!(enter.modifiers, 0);
        assert_eq!(enter.text.as_deref(), Some("\r"));

        let esc = parse_key_chord("esc").unwrap();
        assert_eq!(esc.key, "Escape");
        assert_eq!(esc.windows_virtual_key_code, 27);
        assert_eq!(esc.text, None);

        let space = parse_key_chord("Space").unwrap();
        assert_eq!(space.windows_virtual_key_code, 32);
        assert_eq!(space.text.as_deref(), Some(" "));
        assert_eq!(parse_key_chord("Ctrl+A").unwrap().text, None);
        assert_eq!(parse_key_chord("Meta+Enter").unwrap().modifiers, 4);

        assert!(parse_key_chord("").is_err());
        assert!(parse_key_chord("   ").is_err());
        assert!(parse_key_chord("Bogus").is_err());
    }

    #[test]
    fn pq_hint_off_never_mentions_browser_in_either_mode() {
        for mode in MODES {
            let hint = pq_hint_for_pane(mode, BrowserAccess::Off);
            let lower = hint.to_lowercase();
            assert!(!lower.contains("browser"), "Off hint mentions browser: {hint}");
            assert!(!lower.contains("przegląd"), "Off hint mentions przegląd: {hint}");
            assert!(!hint.contains("browser"));
        }
    }

    #[test]
    fn pq_hint_ext_hides_brain_when_off_or_orchestrator_off() {
        for mode in MODES {
            for orchestrator in [false, true] {
                let hint = pq_hint_for_pane_ext(mode, BrowserAccess::Off, orchestrator);
                let lower = hint.to_lowercase();
                assert!(!lower.contains("browser"), "Off hint mentions browser: {hint}");
                assert!(!lower.contains("przegląd"), "Off hint mentions przegląd: {hint}");
                assert!(!lower.contains("brain"), "Off hint mentions brain: {hint}");
            }
            let plain = pq_hint_for_pane_ext(mode, BrowserAccess::Full, false);
            assert!(!plain.to_lowercase().contains("brain"));
            let ro = pq_hint_for_pane_ext(mode, BrowserAccess::ReadOnly, true);
            assert!(!ro.to_lowercase().contains("brain"));
        }
        let full = pq_hint_for_pane_ext(AgentMode::Build, BrowserAccess::Full, true);
        assert!(full.contains("pqterm brain ask"));
        assert!(full.contains("pqterm brain report"));
        assert!(full.contains("[[NEXT_TASK]]"));
        for mode in MODES {
            for access in ACCESS {
                assert_eq!(
                    pq_hint_for_pane(mode, access),
                    pq_hint_for_pane_ext(mode, access, false)
                );
            }
        }
    }

    #[test]
    fn pq_hint_plan_is_read_only_and_build_lists_mutations() {
        let plan = pq_hint_for_pane(AgentMode::Plan, BrowserAccess::ReadOnly);
        assert!(plan.contains("pqterm list"));
        assert!(plan.contains("pqterm read"));
        assert!(plan.contains("pqterm memory search"));
        assert!(plan.contains("pqterm memory window"));
        assert!(plan.contains("pqterm brief get"));
        assert!(plan.contains("pqterm mode get"));
        assert!(plan.contains("pqterm browser status"));
        assert!(plan.contains("pqterm browser snapshot"));
        assert!(!plan.contains("pqterm spawn"));
        assert!(!plan.contains("pqterm send"));
        assert!(!plan.contains("pqterm handoff"));
        assert!(!plan.contains("pqterm brief update"));
        assert!(!plan.contains("pqterm mode set"));
        assert!(!plan.contains("pqterm browser click"));

        let plan_no_browser = pq_hint_for_pane(AgentMode::Plan, BrowserAccess::Full);
        assert!(plan_no_browser.contains("pqterm browser status"));
        assert!(!plan_no_browser.contains("pqterm browser click"));

        let build = pq_hint_for_pane(AgentMode::Build, BrowserAccess::Ask);
        for needle in [
            "pqterm spawn",
            "pqterm send",
            "pqterm handoff",
            "pqterm brief update",
            "pqterm mode set",
            "pqterm browser open",
            "pqterm browser click",
            "pqterm browser screenshot",
        ] {
            assert!(build.contains(needle), "build hint missing {needle}: {build}");
        }
    }
}
