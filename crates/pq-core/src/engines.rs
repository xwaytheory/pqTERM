//! Engine catalog + provider merge (Electron `engines.ts` / `store.mergeProviders` twin).
//!
//! Source of truth: `ENGINE_ORDER` in `src/shared/types.ts` (parity-checked by
//! `src/shared/engine-parity.test.ts`).
//! Static specs only — PATH probing stays Electron `providers.ts` / Tauri `providers.rs`.

use crate::store::{EngineAction, ModelChoice, ProviderInfo};
use serde::{Deserialize, Serialize};

/// Engine id — 26 variants, 1:1 with `EngineId` in `src/shared/types.ts` (`ENGINE_ORDER`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EngineId {
    Grok,
    Omp,
    Pi,
    Hermes,
    Opencode,
    Codex,
    Claude,
    Qwen,
    Dsh,
    Gemini,
    Crush,
    Aider,
    Copilot,
    Antigravity,
    Zcode,
    Ori,
    Freebuff,
    Kimi,
    Cline,
    Qoder,
    Baicode,
    Cursor,
    Kilocode,
    Codebuddy,
    Shell,
    Cmd,
}

/// Catalog order — exact `ENGINE_ORDER` from `src/shared/types.ts`.
pub const ENGINE_ORDER: [EngineId; 26] = [
    EngineId::Grok,
    EngineId::Omp,
    EngineId::Pi,
    EngineId::Hermes,
    EngineId::Opencode,
    EngineId::Codex,
    EngineId::Claude,
    EngineId::Qwen,
    EngineId::Dsh,
    EngineId::Gemini,
    EngineId::Crush,
    EngineId::Aider,
    EngineId::Copilot,
    EngineId::Antigravity,
    EngineId::Zcode,
    EngineId::Ori,
    EngineId::Freebuff,
    EngineId::Kimi,
    EngineId::Cline,
    EngineId::Qoder,
    EngineId::Baicode,
    EngineId::Cursor,
    EngineId::Kilocode,
    EngineId::Codebuddy,
    EngineId::Shell,
    EngineId::Cmd,
];

impl EngineId {
    pub fn as_str(self) -> &'static str {
        match self {
            EngineId::Grok => "grok",
            EngineId::Omp => "omp",
            EngineId::Pi => "pi",
            EngineId::Hermes => "hermes",
            EngineId::Opencode => "opencode",
            EngineId::Codex => "codex",
            EngineId::Claude => "claude",
            EngineId::Qwen => "qwen",
            EngineId::Dsh => "dsh",
            EngineId::Gemini => "gemini",
            EngineId::Crush => "crush",
            EngineId::Aider => "aider",
            EngineId::Copilot => "copilot",
            EngineId::Antigravity => "antigravity",
            EngineId::Zcode => "zcode",
            EngineId::Ori => "ori",
            EngineId::Freebuff => "freebuff",
            EngineId::Kimi => "kimi",
            EngineId::Cline => "cline",
            EngineId::Qoder => "qoder",
            EngineId::Baicode => "baicode",
            EngineId::Cursor => "cursor",
            EngineId::Kilocode => "kilocode",
            EngineId::Codebuddy => "codebuddy",
            EngineId::Shell => "shell",
            EngineId::Cmd => "cmd",
        }
    }

    /// Case-insensitive parse (trims whitespace); unknown → `None`.
    pub fn parse(raw: &str) -> Option<EngineId> {
        let lowered = raw.trim().to_lowercase();
        ENGINE_ORDER.iter().copied().find(|id| id.as_str() == lowered)
    }

    pub fn is_raw_shell(self) -> bool {
        matches!(self, EngineId::Shell | EngineId::Cmd)
    }
}

impl std::fmt::Display for EngineId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Flag pattern that selects a model (Electron `modelFlag` closures).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelFlag {
    /// `["--model", id]`
    Model,
    /// `["-m", id]`
    ShortM,
    /// Hermes: `["-m", id]`, plus `["--provider", "custom"]` for `LongCat-2.0`.
    Hermes,
}

impl ModelFlag {
    pub fn args(&self, model_id: &str) -> Vec<String> {
        match self {
            ModelFlag::Model => vec!["--model".into(), model_id.into()],
            ModelFlag::ShortM => vec!["-m".into(), model_id.into()],
            ModelFlag::Hermes => {
                if model_id == "LongCat-2.0" {
                    vec![
                        "-m".into(),
                        model_id.into(),
                        "--provider".into(),
                        "custom".into(),
                    ]
                } else {
                    vec!["-m".into(), model_id.into()]
                }
            }
        }
    }
}

/// How an engine is updated (data model for the future updater; mirrors `install-scripts.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateStrategy {
    /// Engine-native updater (`self_update`, or native `hermes update` / `ori update`).
    SelfUpdate,
    /// `npm install -g <npm_package>@latest`
    NpmGlobal,
    /// `pip install -U <pip_package>`
    PipTool,
    /// Re-run the official installer script (idempotent).
    OfficialScript,
    /// Raw shell — no updater.
    None,
}

/// Static engine definition (no PATH resolve / auth probe).
#[derive(Debug, Clone)]
pub struct EngineSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub vendor: &'static str,
    pub color: &'static str,
    pub binaries: &'static [&'static str],
    pub args: &'static [&'static str],
    pub hint: &'static str,
    pub models: &'static [(&'static str, &'static str)],
    pub extra_path_dirs: &'static [&'static str],
    pub model_flag: Option<ModelFlag>,
    pub npm_package: Option<&'static str>,
    pub pip_package: Option<&'static str>,
    pub self_update: Option<&'static [&'static str]>,
    pub update_strategy: UpdateStrategy,
    pub mark: Option<&'static str>,
    pub logo: Option<&'static str>,
    pub icon: Option<&'static str>,
}

impl EngineSpec {
    /// Model selection argv for this engine (empty when the engine has no model flag).
    pub fn model_flag_args(&self, model_id: &str) -> Vec<String> {
        match self.model_flag {
            Some(flag) => flag.args(model_id),
            None => Vec::new(),
        }
    }
}

/// Built-in engines — 26 ids in `ENGINE_ORDER`, parity-checked against `src/shared/types.ts`.
pub static ENGINE_SPECS: &[EngineSpec] = &[
    EngineSpec {
        id: "grok",
        name: "Grok CLI",
        vendor: "xAI",
        color: "#39ffb6",
        binaries: &["grok", "grok.exe"],
        args: &["--always-approve", "--trust"],
        hint: "Grok Build TUI — sesja lokalna z ~/.grok",
        models: &[
            ("grok-4.6", "Grok 4.6"),
            ("grok-4.5", "Grok 4.5"),
            ("grok-4-fast", "Grok 4 Fast"),
            ("grok-code", "Grok Code"),
        ],
        extra_path_dirs: &["%USERPROFILE%\\.grok\\bin"],
        model_flag: Some(ModelFlag::ShortM),
        npm_package: None,
        pip_package: None,
        self_update: Some(&["update"]),
        update_strategy: UpdateStrategy::SelfUpdate,
        mark: Some("Gr"),
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "omp",
        name: "Omp",
        vendor: "oh-my-pi",
        color: "#c084fc",
        binaries: &["omp", "omp.cmd"],
        args: &["--yolo"],
        hint: "Oh My Pi — open-source terminal coding agent",
        models: &[
            ("anthropic/claude-sonnet-4", "Sonnet 4"),
            ("openai/gpt-5", "GPT-5"),
            ("xai/grok-4", "Grok 4"),
            ("google/gemini-2.5-pro", "Gemini 2.5 Pro"),
            ("zhipuai/glm-4.7", "GLM 4.7"),
            ("deepseek/deepseek-chat", "DeepSeek"),
        ],
        extra_path_dirs: &["%APPDATA%\\npm"],
        model_flag: Some(ModelFlag::Model),
        npm_package: Some("@oh-my-pi/pi-coding-agent"),
        pip_package: None,
        self_update: Some(&["update"]),
        update_strategy: UpdateStrategy::SelfUpdate,
        mark: Some("Om"),
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "pi",
        name: "Pi",
        vendor: "Earendil",
        color: "#4d9abf",
        binaries: &["pi", "pi.cmd"],
        args: &["--approve"],
        hint: r#"Pi — minimalny, rozszerzalny agent terminalowy (pi.dev). Instalacja: powershell -c "irm https://pi.dev/install.ps1 | iex" albo npm i -g --ignore-scripts @earendil-works/pi-coding-agent (Node ≥22.19). Login: /login w środku."#,
        models: &[],
        extra_path_dirs: &["%APPDATA%\\npm", "%LOCALAPPDATA%\\pi-node\\current"],
        model_flag: None,
        npm_package: Some("@earendil-works/pi-coding-agent"),
        pip_package: None,
        self_update: Some(&["update"]),
        update_strategy: UpdateStrategy::SelfUpdate,
        mark: None,
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "hermes",
        name: "Hermes",
        vendor: "Nous / Hermes",
        color: "#f5c542",
        binaries: &["hermes", "hermes.cmd"],
        args: &["--yolo", "--accept-hooks"],
        hint: "Hermes agent CLI. Same as typing `hermes` in CMD. LongCat: jednorazowo `hermes config set model.provider custom` + base_url https://api.longcat.chat/openai/v1 + api_key z longcat.chat",
        models: &[
            ("LongCat-2.0", "LongCat 2.0 (free)"),
            ("hermes-default", "Hermes default"),
            ("hermes-large", "Hermes large"),
        ],
        extra_path_dirs: &["%LOCALAPPDATA%\\hermes\\bin"],
        model_flag: Some(ModelFlag::Hermes),
        npm_package: None,
        pip_package: None,
        // install-scripts.ts NATIVE_UPDATE: `hermes update`
        self_update: None,
        update_strategy: UpdateStrategy::SelfUpdate,
        mark: None,
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "opencode",
        name: "OpenCode",
        vendor: "OpenCode",
        color: "#7aa2ff",
        binaries: &["opencode", "opencode.cmd"],
        args: &["--auto"],
        hint: "OpenCode TUI — konta i klucze z lokalnej sesji",
        models: &[
            ("opencode-default", "OpenCode default"),
            ("anthropic/claude-sonnet-4", "Sonnet 4"),
            ("openai/gpt-5", "GPT-5"),
            ("xai/grok-4", "Grok 4"),
            ("zhipuai/glm-4.7", "GLM 4.7"),
            ("deepseek/deepseek-chat", "DeepSeek"),
        ],
        extra_path_dirs: &["%APPDATA%\\npm"],
        model_flag: Some(ModelFlag::Model),
        // npm package is `opencode-ai` (1.x line). `@opencode/cli` (2.x) is a SEPARATE
        // package — never mix the two in install/update scripts.
        npm_package: Some("opencode-ai"),
        pip_package: None,
        self_update: Some(&["upgrade"]),
        update_strategy: UpdateStrategy::SelfUpdate,
        mark: Some("Oc"),
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "codex",
        name: "Codex",
        vendor: "OpenAI",
        color: "#9ae6b4",
        binaries: &["codex", "codex.cmd"],
        args: &["--yolo"],
        hint: "OpenAI Codex CLI",
        models: &[
            ("gpt-5.6-sol", "GPT-5.6 Sol"),
            ("gpt-5.5", "GPT-5.5"),
            ("gpt-5.4", "GPT-5.4"),
            ("codex-mini", "Codex mini"),
        ],
        extra_path_dirs: &["%APPDATA%\\npm"],
        model_flag: Some(ModelFlag::Model),
        npm_package: Some("@openai/codex"),
        pip_package: None,
        self_update: None,
        update_strategy: UpdateStrategy::NpmGlobal,
        mark: Some("Cx"),
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "claude",
        name: "Claude Code",
        vendor: "Anthropic",
        color: "#d4a574",
        binaries: &["claude", "claude.cmd"],
        args: &["--dangerously-skip-permissions"],
        hint: "Claude Code TUI",
        models: &[
            ("claude-sonnet-4", "Sonnet 4"),
            ("claude-opus-4", "Opus 4"),
            ("claude-haiku-4", "Haiku 4"),
        ],
        extra_path_dirs: &["%APPDATA%\\npm"],
        model_flag: Some(ModelFlag::Model),
        npm_package: Some("@anthropic-ai/claude-code"),
        pip_package: None,
        self_update: Some(&["update"]),
        update_strategy: UpdateStrategy::SelfUpdate,
        mark: Some("Cl"),
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "qwen",
        name: "Qwen Code",
        vendor: "Alibaba / Qwen",
        color: "#7c5cff",
        binaries: &["qwen", "qwen.cmd"],
        args: &["--yolo"],
        hint: "Qwen Code — OSS agent (Qwen + OpenAI/Anthropic/Gemini compatible)",
        models: &[
            ("qwen3-coder-plus", "Qwen3 Coder Plus"),
            ("qwen3.6-plus", "Qwen3.6 Plus"),
        ],
        extra_path_dirs: &["%APPDATA%\\npm"],
        model_flag: Some(ModelFlag::Model),
        npm_package: Some("@qwen-code/qwen-code"),
        pip_package: None,
        self_update: None,
        update_strategy: UpdateStrategy::NpmGlobal,
        mark: None,
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "dsh",
        name: "DeepSeek Harness",
        vendor: "DeepSeek",
        color: "#4cc9f0",
        binaries: &["dsh", "dsh.cmd"],
        args: &["--profile", "web"],
        hint: "dsh — oficjalny OSS harness DeepSeek (profil web: serwer UI lokalnie, URL w terminalu)",
        models: &[
            ("deepseek-v4-pro", "DeepSeek V4 Pro"),
            ("deepseek-v4-flash", "DeepSeek V4 Flash"),
        ],
        extra_path_dirs: &["%APPDATA%\\npm"],
        model_flag: None,
        npm_package: Some("@deepseek-ai/dsh"),
        pip_package: None,
        self_update: None,
        update_strategy: UpdateStrategy::NpmGlobal,
        mark: None,
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "gemini",
        name: "Gemini CLI",
        vendor: "Google",
        color: "#4285f4",
        binaries: &["gemini", "gemini.cmd"],
        args: &["--yolo", "--skip-trust"],
        hint: "Gemini CLI (OSS). Consumer Gemini CLI jest wygaszany — zostawiamy binarkę jeśli działa.",
        models: &[
            ("gemini-2.5-pro", "Gemini 2.5 Pro"),
            ("gemini-2.5-flash", "Gemini 2.5 Flash"),
        ],
        extra_path_dirs: &["%APPDATA%\\npm"],
        model_flag: None,
        npm_package: Some("@google/gemini-cli"),
        pip_package: None,
        self_update: None,
        update_strategy: UpdateStrategy::NpmGlobal,
        mark: Some("Ge"),
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "crush",
        name: "Crush",
        vendor: "Charmbracelet",
        color: "#ff387b",
        binaries: &["crush", "crush.cmd"],
        args: &["--yolo"],
        hint: "Crush — OSS TUI Charmbracelet, multi-provider",
        models: &[],
        extra_path_dirs: &["%APPDATA%\\npm"],
        model_flag: None,
        npm_package: Some("@charmland/crush"),
        pip_package: None,
        self_update: None,
        update_strategy: UpdateStrategy::NpmGlobal,
        mark: Some("Cr"),
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "aider",
        name: "Aider",
        vendor: "Aider-AI",
        color: "#e8c547",
        binaries: &["aider", "aider.exe"],
        args: &["--yes-always"],
        hint: "Aider — git-native OSS pair programmer (pip)",
        models: &[],
        extra_path_dirs: &["%APPDATA%\\Python", "%LOCALAPPDATA%\\Programs\\Python"],
        model_flag: None,
        npm_package: None,
        pip_package: Some("aider-chat"),
        self_update: None,
        update_strategy: UpdateStrategy::PipTool,
        mark: None,
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "copilot",
        name: "Copilot CLI",
        vendor: "GitHub",
        color: "#f0f6fc",
        binaries: &["copilot", "copilot.cmd"],
        args: &["--yolo"],
        hint: "GitHub Copilot CLI",
        models: &[],
        extra_path_dirs: &["%APPDATA%\\npm"],
        model_flag: None,
        npm_package: Some("@github/copilot"),
        pip_package: None,
        self_update: None,
        update_strategy: UpdateStrategy::NpmGlobal,
        mark: Some("Co"),
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "antigravity",
        name: "Antigravity CLI",
        vendor: "Google",
        color: "#ea4335",
        binaries: &["agy", "agy.exe"],
        args: &["--dangerously-skip-permissions"],
        hint: "Antigravity CLI (agy) — TUI Google. Instalacja: curl -fsSL https://antigravity.google/cli/install.cmd -o install.cmd && install.cmd. Logowanie przez keyring/Google przy pierwszym starcie.",
        models: &[],
        extra_path_dirs: &["%LOCALAPPDATA%\\agy\\bin"],
        model_flag: None,
        npm_package: None,
        pip_package: None,
        self_update: None,
        update_strategy: UpdateStrategy::OfficialScript,
        mark: Some("Ag"),
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "zcode",
        name: "ZCode",
        vendor: "Z.AI",
        color: "#ff8c1a",
        binaries: &["zcode", "zcode.cmd"],
        args: &["--mode", "yolo"],
        hint: "ZCode (Z.AI, GLM) — TUI. Instalacja: npm install -g zcode-app-cli. Setup wizard przy pierwszym starcie (/setup wraca do kreatora).",
        models: &[],
        extra_path_dirs: &["%APPDATA%\\npm"],
        model_flag: None,
        npm_package: Some("zcode-app-cli"),
        pip_package: None,
        self_update: None,
        update_strategy: UpdateStrategy::NpmGlobal,
        mark: None,
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "ori",
        name: "Ori",
        vendor: "OpenRouter",
        color: "#8b5cf6",
        binaries: &["ori", "ori.exe"],
        args: &["code", "-i", "--tty", "--approvals", "self-drive"],
        hint: "Ori Code (OpenRouter) — natywny coding agent. Instalacja (Windows): irm https://openrouter.ai/labs/ori/install.ps1 | iex",
        models: &[
            ("anthropic/claude-sonnet-4", "Sonnet 4"),
            ("anthropic/claude-opus-4", "Opus 4"),
            ("openai/gpt-5", "GPT-5"),
            ("google/gemini-2.5-pro", "Gemini 2.5 Pro"),
            ("deepseek/deepseek-v4-pro", "DeepSeek V4 Pro"),
            ("xai/grok-4", "Grok 4"),
        ],
        extra_path_dirs: &["%USERPROFILE%\\.local\\bin"],
        model_flag: Some(ModelFlag::Model),
        npm_package: None,
        pip_package: None,
        // install-scripts.ts NATIVE_UPDATE: `ori update`
        self_update: None,
        update_strategy: UpdateStrategy::SelfUpdate,
        mark: Some("Or"),
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "freebuff",
        name: "Freebuff",
        vendor: "Freebuff",
        color: "#00d4aa",
        binaries: &["freebuff", "freebuff.cmd"],
        args: &["--trust-agents"],
        hint: "Freebuff — AI coding agent. Install: npm install -g freebuff",
        models: &[],
        extra_path_dirs: &["%APPDATA%\\npm"],
        model_flag: None,
        npm_package: Some("freebuff"),
        pip_package: None,
        self_update: None,
        update_strategy: UpdateStrategy::NpmGlobal,
        mark: None,
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "kimi",
        name: "Kimi Code",
        vendor: "Moonshot AI",
        color: "#e85d75",
        binaries: &["kimi", "kimi.cmd"],
        args: &["--auto"],
        hint: "Kimi Code — Moonshot AI coding agent",
        models: &[],
        extra_path_dirs: &["%APPDATA%\\npm"],
        model_flag: None,
        npm_package: Some("@moonshot-ai/kimi-code"),
        pip_package: None,
        self_update: None,
        update_strategy: UpdateStrategy::NpmGlobal,
        mark: None,
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "cline",
        name: "Cline CLI",
        vendor: "Cline",
        color: "#3b82f6",
        binaries: &["cline", "cline.cmd"],
        args: &["--auto-approve", "true"],
        hint: "Cline CLI — autonomous coding agent (npm install -g cline)",
        models: &[],
        extra_path_dirs: &["%APPDATA%\\npm"],
        model_flag: None,
        npm_package: Some("cline"),
        pip_package: None,
        self_update: None,
        update_strategy: UpdateStrategy::NpmGlobal,
        mark: None,
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "qoder",
        name: "Qoder CLI",
        vendor: "Alibaba / Qoder",
        color: "#2adb5c",
        binaries: &["qodercli", "qodercli.exe"],
        args: &["--yolo"],
        hint: "Qoder CLI — oficjalny instalator Windows: irm https://qoder-ide.oss-accelerate.aliyuncs.com/qodercli/install.ps1 | iex",
        models: &[],
        extra_path_dirs: &["%USERPROFILE%\\.qoder\\bin\\qodercli"],
        model_flag: None,
        npm_package: None,
        pip_package: None,
        self_update: Some(&["install", "--force"]),
        update_strategy: UpdateStrategy::SelfUpdate,
        mark: Some("Qd"),
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "baicode",
        name: "BAI code",
        vendor: "B.AI",
        color: "#cdbd09",
        binaries: &["baicode", "baicode.exe"],
        args: &[],
        hint: "BAI code — CLI od B.AI (klient OpenAI-compatible; wymaga BAI_API_KEY)",
        models: &[],
        extra_path_dirs: &["%USERPROFILE%\\.baicode\\.venv\\Scripts"],
        model_flag: None,
        npm_package: None,
        pip_package: None,
        self_update: None,
        update_strategy: UpdateStrategy::OfficialScript,
        mark: None,
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "cursor",
        name: "Cursor CLI",
        vendor: "Anysphere",
        color: "#2563eb",
        binaries: &[
            "cursor",
            "cursor.exe",
            "cursor-agent",
            "cursor-agent.exe",
            "cursor-agent.cmd",
        ],
        args: &["--yolo", "--approve-mcps"],
        hint: "Cursor Agent CLI — instalacja (Windows): irm 'https://cursor.com/install?win32=true' | iex",
        models: &[
            ("gpt-5.6-sol", "GPT-5.6 Sol"),
            ("gpt-5.5", "GPT-5.5"),
            ("claude-opus-5", "Opus 5"),
            ("gemini-2.5-pro", "Gemini 2.5 Pro"),
            ("grok-4.6", "Grok 4.6"),
        ],
        extra_path_dirs: &[
            "%LOCALAPPDATA%\\cursor-agent",
            "%LOCALAPPDATA%\\Cursor\\resources\\app\\bin",
            "%APPDATA%\\npm",
        ],
        model_flag: Some(ModelFlag::Model),
        npm_package: None,
        pip_package: None,
        self_update: None,
        update_strategy: UpdateStrategy::OfficialScript,
        mark: Some("Cu"),
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "kilocode",
        name: "Kilo Code",
        vendor: "Kilo",
        color: "#e6e6e6",
        binaries: &["kilocode", "kilocode.cmd", "kilo", "kilo.cmd"],
        args: &["--auto"],
        hint: "Kilo Code CLI — npm install -g @kilocode/cli (komendy: kilocode / kilo)",
        models: &[],
        extra_path_dirs: &["%APPDATA%\\npm"],
        model_flag: None,
        npm_package: Some("@kilocode/cli"),
        pip_package: None,
        self_update: None,
        update_strategy: UpdateStrategy::NpmGlobal,
        mark: Some("Kc"),
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "codebuddy",
        name: "CodeBuddy Code",
        vendor: "Tencent Cloud",
        color: "#6c4dff",
        binaries: &["codebuddy", "codebuddy.cmd", "cbc", "cbc.cmd"],
        args: &["--dangerously-skip-permissions"],
        hint: "CodeBuddy Code (Tencent Cloud) — TUI. npm install -g @tencent-ai/codebuddy-code (komendy: codebuddy / cbc). Start z --dangerously-skip-permissions; HIGH/CRITICAL (rm -rf, git reset --hard, DROP TABLE, force-push na main) pytają zawsze — pełny pass tylko w sandboxie: CODEBUDDY_IS_SANDBOX=1 + -y. trustAll = tylko zaufanie katalogu.",
        models: &[],
        extra_path_dirs: &["%APPDATA%\\npm"],
        model_flag: None,
        npm_package: Some("@tencent-ai/codebuddy-code"),
        pip_package: None,
        self_update: Some(&["update"]),
        update_strategy: UpdateStrategy::SelfUpdate,
        mark: Some("Cb"),
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "shell",
        name: "PowerShell",
        vendor: "Windows",
        color: "#5b9fd6",
        binaries: &["pwsh", "powershell"],
        args: &["-NoLogo"],
        hint: "Czysty shell — bez agenta",
        models: &[],
        extra_path_dirs: &[],
        model_flag: None,
        npm_package: None,
        pip_package: None,
        self_update: None,
        update_strategy: UpdateStrategy::None,
        mark: None,
        logo: None,
        icon: None,
    },
    EngineSpec {
        id: "cmd",
        name: "cmd",
        vendor: "Windows",
        color: "#4ec9b0",
        binaries: &["cmd.exe"],
        args: &["/K"],
        hint: "Czysty cmd — bez agenta",
        models: &[],
        extra_path_dirs: &[],
        model_flag: None,
        npm_package: None,
        pip_package: None,
        self_update: None,
        update_strategy: UpdateStrategy::None,
        mark: None,
        logo: None,
        icon: None,
    },
];

/// Raw shells (never auto-enabled, never synced/updated) — Electron `isRawShell`.
pub fn is_raw_shell(id: &str) -> bool {
    matches!(id, "shell" | "cmd")
}

/// Engines whose uninstall has no package manager (install-scripts.ts `NATIVE_UNINSTALL`).
fn native_uninstall(id: &str) -> bool {
    matches!(
        id,
        "hermes" | "grok" | "qoder" | "antigravity" | "cursor" | "baicode" | "ori"
    )
}

/// Electron `lifecycleActions(spec)` twin — which tile actions have a real script.
pub fn lifecycle_actions(spec: &EngineSpec) -> Vec<EngineAction> {
    let installable = spec.npm_package.is_some()
        || spec.pip_package.is_some()
        || spec.update_strategy == UpdateStrategy::OfficialScript;
    let mut actions = Vec::new();
    if installable {
        actions.push(EngineAction::Install);
    }
    if installable || spec.self_update.is_some() || spec.update_strategy == UpdateStrategy::SelfUpdate {
        actions.push(EngineAction::Update);
    }
    if spec.npm_package.is_some() || spec.pip_package.is_some() || native_uninstall(spec.id) {
        actions.push(EngineAction::Uninstall);
    }
    actions
}

/// Look up a static engine by id.
pub fn spec_by_id(id: &str) -> Option<&'static EngineSpec> {
    ENGINE_SPECS.iter().find(|s| s.id == id)
}

/// Electron `defaultProvider(spec)` twin (no PATH / auth extras).
pub fn default_provider(spec: &EngineSpec) -> ProviderInfo {
    ProviderInfo {
        id: spec.id.to_string(),
        name: spec.name.to_string(),
        vendor: spec.vendor.to_string(),
        command: spec.binaries.first().unwrap_or(&"").to_string(),
        args: spec.args.iter().map(|s| (*s).to_string()).collect(),
        color: spec.color.to_string(),
        logo: spec.logo.map(|s| s.to_string()),
        icon: spec.icon.map(|s| s.to_string()),
        mark: spec.mark.map(|s| s.to_string()),
        installed: false,
        detected_auth: false,
        matched_email: None,
        resolved_path: None,
        enabled: !is_raw_shell(spec.id),
        actions: lifecycle_actions(spec),
        models: spec
            .models
            .iter()
            .map(|(id, name)| ModelChoice {
                id: (*id).to_string(),
                name: (*name).to_string(),
                enabled: true,
            })
            .collect(),
        hint: spec.hint.to_string(),
    }
}

/// Electron `mergeProviders(saved)` twin — catalog wins; preserves user toggles.
pub fn merge_providers(saved: Option<&[ProviderInfo]>) -> Vec<ProviderInfo> {
    let by_id: std::collections::HashMap<&str, &ProviderInfo> = saved
        .unwrap_or(&[])
        .iter()
        .map(|p| (p.id.as_str(), p))
        .collect();
    ENGINE_SPECS
        .iter()
        .map(|spec| {
            let mut base = default_provider(spec);
            let Some(prev) = by_id.get(spec.id) else {
                return base;
            };
            base.enabled = prev.enabled;
            base.installed = prev.installed;
            base.detected_auth = prev.detected_auth;
            base.matched_email = prev.matched_email.clone();
            base.resolved_path = prev.resolved_path.clone();
            base.models = spec
                .models
                .iter()
                .map(|(id, name)| {
                    let enabled = prev
                        .models
                        .iter()
                        .find(|m| m.id == *id)
                        .map(|m| m.enabled)
                        .unwrap_or(true);
                    ModelChoice {
                        id: (*id).to_string(),
                        name: (*name).to_string(),
                        enabled,
                    }
                })
                .collect();
            base
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ENGINE_ORDER` from `src/shared/types.ts`.
    const ORDER: &[&str] = &[
        "grok",
        "omp",
        "pi",
        "hermes",
        "opencode",
        "codex",
        "claude",
        "qwen",
        "dsh",
        "gemini",
        "crush",
        "aider",
        "copilot",
        "antigravity",
        "zcode",
        "ori",
        "freebuff",
        "kimi",
        "cline",
        "qoder",
        "baicode",
        "cursor",
        "kilocode",
        "codebuddy",
        "shell",
        "cmd",
    ];

    fn has_auto_approve_flag(spec: &EngineSpec) -> bool {
        let args = spec.args;
        let has = |flag: &str| args.iter().any(|a| *a == flag);
        has("--yolo")
            || has("--always-approve")
            || has("--dangerously-skip-permissions")
            || has("--auto")
            || has("--yes-always")
            || has("--auto-approve")
            || (has("--mode") && has("yolo"))
            || (has("--approvals") && has("self-drive"))
    }

    #[test]
    fn catalog_has_26_engines_in_engine_order() {
        let ids: Vec<&str> = ENGINE_SPECS.iter().map(|s| s.id).collect();
        assert_eq!(ids.len(), 26);
        assert_eq!(ids, ORDER);
        assert!(spec_by_id("grok").is_some());
        assert!(spec_by_id("shell").is_some());
        assert!(spec_by_id("cmd").is_some());
    }

    #[test]
    fn engine_id_serde_roundtrip_matches_engine_order() {
        for (i, id) in ENGINE_ORDER.iter().enumerate() {
            assert_eq!(id.as_str(), ORDER[i]);
            let json = serde_json::to_string(id).unwrap();
            assert_eq!(json, format!("\"{}\"", ORDER[i]));
            let back: EngineId = serde_json::from_str(&json).unwrap();
            assert_eq!(back, *id);
            assert_eq!(EngineId::parse(ORDER[i]), Some(*id));
            assert_eq!(ENGINE_SPECS[i].id, id.as_str());
        }
        assert_eq!(EngineId::parse("nope"), None);
        assert_eq!(EngineId::parse("  CODEX "), Some(EngineId::Codex));
    }

    #[test]
    fn lifecycle_actions_match_ts() {
        let ids = |id: &str| -> Vec<EngineAction> {
            lifecycle_actions(spec_by_id(id).unwrap())
        };
        use EngineAction::*;
        assert_eq!(ids("grok"), vec![Update, Uninstall]);
        assert_eq!(ids("hermes"), vec![Update, Uninstall]);
        assert_eq!(ids("omp"), vec![Install, Update, Uninstall]);
        assert_eq!(ids("antigravity"), vec![Install, Update, Uninstall]);
        assert_eq!(ids("aider"), vec![Install, Update, Uninstall]);
        assert!(ids("shell").is_empty());
        assert!(ids("cmd").is_empty());
    }

    #[test]
    fn raw_shell_is_only_shell_and_cmd() {
        for spec in ENGINE_SPECS {
            assert_eq!(is_raw_shell(spec.id), spec.id == "shell" || spec.id == "cmd");
        }
        assert!(is_raw_shell("shell"));
        assert!(is_raw_shell("cmd"));
        assert!(!is_raw_shell("grok"));
    }

    #[test]
    fn every_ai_engine_has_update_strategy() {
        for spec in ENGINE_SPECS {
            if is_raw_shell(spec.id) {
                assert_eq!(spec.update_strategy, UpdateStrategy::None, "{}", spec.id);
            } else {
                assert_ne!(spec.update_strategy, UpdateStrategy::None, "{}", spec.id);
            }
        }
    }

    /// Informational YOLO guard: an AI engine counts as auto-approve when it has
    /// a bypass flag OR a YOLO env var (`dsh` → `DSH_PERMISSION_MODE=danger-full-access`).
    /// Only `pi`, `freebuff`, `baicode` stay as explicit exceptions without a bypass.
    /// Adding/removing a flag must be a deliberate decision, not an accident.
    #[test]
    fn yolo_flag_exceptions_are_explicit() {
        let has_bypass = |s: &EngineSpec| {
            has_auto_approve_flag(s) || !crate::resolve_launch::yolo_env(s.id).is_empty()
        };
        assert_eq!(
            crate::resolve_launch::yolo_env("dsh"),
            vec![("DSH_PERMISSION_MODE".to_string(), "danger-full-access".to_string())]
        );
        let without: Vec<&str> = ENGINE_SPECS
            .iter()
            .filter(|s| !is_raw_shell(s.id) && !has_bypass(s))
            .map(|s| s.id)
            .collect();
        assert_eq!(without, vec!["pi", "freebuff", "baicode"]);
        let with = ENGINE_SPECS
            .iter()
            .filter(|s| !is_raw_shell(s.id) && has_bypass(s))
            .count();
        assert_eq!(with, 21);
    }

    #[test]
    fn model_flag_args() {
        assert_eq!(ModelFlag::Model.args("gpt-5"), vec!["--model", "gpt-5"]);
        assert_eq!(ModelFlag::ShortM.args("grok-4.6"), vec!["-m", "grok-4.6"]);
        assert_eq!(
            ModelFlag::Hermes.args("LongCat-2.0"),
            vec!["-m", "LongCat-2.0", "--provider", "custom"]
        );
        assert_eq!(ModelFlag::Hermes.args("hermes-large"), vec!["-m", "hermes-large"]);
    }

    #[test]
    fn merge_preserves_enabled_and_model_flags() {
        let mut saved = default_provider(spec_by_id("grok").unwrap());
        saved.enabled = false;
        saved.models[0].enabled = false;
        let merged = merge_providers(Some(&[saved]));
        let grok = merged.iter().find(|p| p.id == "grok").unwrap();
        assert!(!grok.enabled);
        assert!(!grok.models[0].enabled);
        assert_eq!(merged.len(), ENGINE_SPECS.len());
        // raw shells are disabled by default
        assert!(merged.iter().any(|p| p.id == "shell" && !p.enabled));
        assert!(merged.iter().any(|p| p.id == "cmd" && !p.enabled));
    }

    #[test]
    fn empty_merge_equals_defaults() {
        let a = merge_providers(None);
        let b: Vec<_> = ENGINE_SPECS.iter().map(default_provider).collect();
        assert_eq!(a, b);
    }
}
