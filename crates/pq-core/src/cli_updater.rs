//! Global CLI updater — pure planning + version parsing core for `Update all`.
//!
//! One explicit `update_plan_for(spec)` covers every one of the 24 AI engines
//! (and raw shells return `None`): self-update argv, npm global, pip tool, or a
//! manual official installer script. No network or process I/O happens here.

use crate::engines::{is_raw_shell, EngineId, EngineSpec, ENGINE_ORDER};
use crate::install_scripts::install_special;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CliUpdatePlan {
    SelfUpdate { argv: Vec<String> },
    NpmGlobal { package: String },
    PipTool { package: String },
    Manual { command: String, hint: String },
    None,
}

/// Explicit update strategy for every engine id (never guessed from flags).
pub fn update_plan_for(spec: &EngineSpec) -> CliUpdatePlan {
    match spec.id {
        "grok" => self_update(&["update"]),
        "omp" => self_update(&["update"]),
        "pi" => self_update(&["update"]),
        "hermes" => self_update(&["update"]),
        // opencode upgrades itself; never mix the npm `opencode-ai` 1.x package
        // with the `@opencode/cli` 2.x line.
        "opencode" => self_update(&["upgrade"]),
        "claude" => self_update(&["update"]),
        "ori" => self_update(&["update"]),
        "qoder" => self_update(&["install", "--force"]),
        "codebuddy" => self_update(&["update"]),

        "codex" | "qwen" | "dsh" | "gemini" | "crush" | "copilot" | "zcode" | "freebuff"
        | "kimi" | "cline" | "kilocode" => CliUpdatePlan::NpmGlobal {
            package: spec.npm_package.unwrap_or("").to_string(),
        },

        "aider" => CliUpdatePlan::PipTool {
            package: spec.pip_package.unwrap_or("aider-chat").to_string(),
        },

        "antigravity" | "baicode" | "cursor" => CliUpdatePlan::Manual {
            command: install_special(spec.id).unwrap_or("").to_string(),
            hint: spec.hint.to_string(),
        },

        "shell" | "cmd" => CliUpdatePlan::None,
        // Unknown future id: be honest, never invent an updater.
        _ => CliUpdatePlan::None,
    }
}

fn self_update(argv: &[&str]) -> CliUpdatePlan {
    CliUpdatePlan::SelfUpdate {
        argv: argv.iter().map(|s| s.to_string()).collect(),
    }
}

pub fn is_manual(plan: &CliUpdatePlan) -> bool {
    matches!(plan, CliUpdatePlan::Manual { .. })
}

/// Strip ANSI and extract the first `X.Y.Z(-pre)?` version token.
pub fn parse_semver(raw: &str) -> Option<String> {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r"(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z][0-9A-Za-z.-]*))?").unwrap()
    });
    let clean = crate::sessions::strip_vt(raw);
    let caps = re.captures(&clean)?;
    let major = caps.get(1)?.as_str();
    let minor = caps.get(2)?.as_str();
    let patch = caps.get(3)?.as_str();
    let pre = caps.get(4).map(|m| m.as_str());
    Some(match pre {
        Some(p) => format!("{major}.{minor}.{patch}-{p}"),
        None => format!("{major}.{minor}.{patch}"),
    })
}

fn numeric_core(v: &str) -> Option<(u64, u64, u64)> {
    let parsed = parse_semver(v)?;
    let core = parsed.split('-').next().unwrap_or(&parsed);
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    Some((major, minor, patch))
}

/// Simple numeric comparison of major.minor.patch (`1.9.10 > 1.9.9`).
pub fn is_newer(current: &str, latest: &str) -> bool {
    let (Some(a), Some(b)) = (numeric_core(current), numeric_core(latest)) else {
        return false;
    };
    b > a
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CliUpdateStatus {
    Pending,
    Checking,
    Running,
    Updated,
    UpToDate,
    SkippedManual,
    LockedRunning,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliUpdateItem {
    pub id: String,
    pub name: String,
    pub status: CliUpdateStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_tail: Option<String>,
    /// Epoch millis when this item entered `checking`/`running`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    /// Elapsed millis for a finished item (slow updaters are visible in the UI).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
}

impl CliUpdateItem {
    pub fn new(spec: &EngineSpec) -> Self {
        Self {
            id: spec.id.to_string(),
            name: spec.name.to_string(),
            status: CliUpdateStatus::Pending,
            from_version: None,
            to_version: None,
            latest_version: None,
            reason: None,
            command: None,
            log_tail: None,
            started_at: None,
            elapsed_ms: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliUpdateSnapshot {
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    pub done: u32,
    pub total: u32,
    pub items: Vec<CliUpdateItem>,
}

impl Default for CliUpdateSnapshot {
    fn default() -> Self {
        Self {
            running: false,
            current: None,
            done: 0,
            total: 0,
            items: Vec::new(),
        }
    }
}

/// Engines that have an updater plan (all AI engines in catalog order).
pub fn updatable_engines() -> Vec<&'static EngineSpec> {
    ENGINE_ORDER
        .iter()
        .filter(|id| !is_raw_shell(id.as_str()))
        .filter_map(|id| crate::engines::spec_by_id(id.as_str()))
        .filter(|spec| update_plan_for(spec) != CliUpdatePlan::None)
        .collect()
}

/// Parse an engine id from `CliUpdateItem.id`.
pub fn engine_id_for_item(id: &str) -> Option<EngineId> {
    EngineId::parse(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engines::spec_by_id;

    #[test]
    fn every_ai_engine_has_a_plan_and_shells_do_not() {
        let mut ai = 0;
        for id in ENGINE_ORDER {
            let spec = spec_by_id(id.as_str()).unwrap();
            let plan = update_plan_for(spec);
            if id.is_raw_shell() {
                assert_eq!(plan, CliUpdatePlan::None, "{}", id.as_str());
            } else {
                ai += 1;
                assert_ne!(plan, CliUpdatePlan::None, "no updater for {}", id.as_str());
            }
        }
        assert_eq!(ai, 24);
        assert_eq!(updatable_engines().len(), 24);
    }

    #[test]
    fn opencode_uses_upgrade_never_npm_opencode_ai() {
        let spec = spec_by_id("opencode").unwrap();
        let plan = update_plan_for(spec);
        assert_eq!(
            plan,
            CliUpdatePlan::SelfUpdate {
                argv: vec!["upgrade".into()]
            }
        );
        match plan {
            CliUpdatePlan::SelfUpdate { argv } => {
                assert_eq!(argv, vec!["upgrade".to_string()]);
                assert!(!argv.iter().any(|a| a.contains("opencode-ai")));
            }
            other => panic!("unexpected opencode plan: {other:?}"),
        }
    }

    #[test]
    fn strategies_match_the_task_table() {
        let self_ids = [
            "grok", "omp", "pi", "hermes", "opencode", "claude", "ori", "qoder", "codebuddy",
        ];
        for id in self_ids {
            assert!(
                matches!(
                    update_plan_for(spec_by_id(id).unwrap()),
                    CliUpdatePlan::SelfUpdate { .. }
                ),
                "{id} should self-update"
            );
        }
        let self_argv: &[(&str, &[&str])] = &[
            ("grok", &["update"]),
            ("omp", &["update"]),
            ("pi", &["update"]),
            ("hermes", &["update"]),
            ("opencode", &["upgrade"]),
            ("claude", &["update"]),
            ("ori", &["update"]),
            ("qoder", &["install", "--force"]),
            ("codebuddy", &["update"]),
        ];
        for (id, argv) in self_argv {
            assert_eq!(
                update_plan_for(spec_by_id(id).unwrap()),
                CliUpdatePlan::SelfUpdate {
                    argv: argv.iter().map(|s| s.to_string()).collect()
                }
            );
        }
        let npm: &[(&str, &str)] = &[
            ("codex", "@openai/codex"),
            ("qwen", "@qwen-code/qwen-code"),
            ("dsh", "@deepseek-ai/dsh"),
            ("gemini", "@google/gemini-cli"),
            ("crush", "@charmland/crush"),
            ("copilot", "@github/copilot"),
            ("zcode", "zcode-app-cli"),
            ("freebuff", "freebuff"),
            ("kimi", "@moonshot-ai/kimi-code"),
            ("cline", "cline"),
            ("kilocode", "@kilocode/cli"),
        ];
        for (id, pkg) in npm {
            assert_eq!(
                update_plan_for(spec_by_id(id).unwrap()),
                CliUpdatePlan::NpmGlobal {
                    package: pkg.to_string()
                },
                "{id}"
            );
        }
        assert_eq!(
            update_plan_for(spec_by_id("aider").unwrap()),
            CliUpdatePlan::PipTool {
                package: "aider-chat".into()
            }
        );
        let manual_ids = ["antigravity", "baicode", "cursor"];
        let mut manual = Vec::new();
        for id in ENGINE_ORDER {
            if is_manual(&update_plan_for(spec_by_id(id.as_str()).unwrap())) {
                manual.push(id.as_str());
            }
        }
        assert_eq!(manual, manual_ids);
        for id in manual_ids {
            match update_plan_for(spec_by_id(id).unwrap()) {
                CliUpdatePlan::Manual { command, hint } => {
                    assert!(!command.is_empty(), "{id} manual command");
                    assert!(!hint.is_empty(), "{id} manual hint");
                }
                other => panic!("{id}: {other:?}"),
            }
        }
    }

    #[test]
    fn parse_semver_formats() {
        assert_eq!(parse_semver("opencode v2.6.7").as_deref(), Some("2.6.7"));
        assert_eq!(parse_semver("1.2.3-beta.1").as_deref(), Some("1.2.3-beta.1"));
        assert_eq!(
            parse_semver("\x1b[32mclaude 0.10.2\x1b[0m").as_deref(),
            Some("0.10.2")
        );
        assert_eq!(parse_semver("v1.9.10\nextra"), Some("1.9.10".into()));
        assert_eq!(parse_semver("brak wersji"), None);
        assert_eq!(parse_semver("1.2"), None);
        assert_eq!(parse_semver(""), None);
    }

    #[test]
    fn is_newer_compares_numbers_not_strings() {
        assert!(is_newer("1.9.9", "1.9.10"));
        assert!(is_newer("1.99.0", "2.0.0"));
        assert!(is_newer("1.2.3", "1.2.4-beta.1"));
        assert!(!is_newer("2.0.0", "1.99.0"));
        assert!(!is_newer("1.9.10", "1.9.10"));
        assert!(!is_newer("1.0.0", "1.0.0"));
        assert!(!is_newer("garbage", "1.0.0"));
        assert!(!is_newer("1.0.0", "garbage"));
    }

    #[test]
    fn snapshot_json_is_camel_case() {
        let snap = CliUpdateSnapshot {
            running: false,
            current: None,
            done: 1,
            total: 2,
            items: vec![CliUpdateItem {
                id: "grok".into(),
                name: "Grok CLI".into(),
                status: CliUpdateStatus::LockedRunning,
                from_version: Some("1.0.0".into()),
                to_version: None,
                latest_version: None,
                reason: Some("działa w oknach: 1".into()),
                command: None,
                log_tail: None,
                started_at: Some(1000),
                elapsed_ms: Some(2500),
            }],
        };
        let raw = serde_json::to_string(&snap).unwrap();
        assert!(raw.contains("\"fromVersion\":\"1.0.0\""));
        assert!(raw.contains("\"status\":\"lockedRunning\""));
        assert!(raw.contains("\"startedAt\":1000"));
        assert!(raw.contains("\"elapsedMs\":2500"));
    }
}
