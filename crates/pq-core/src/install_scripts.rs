//! Faithful Rust port of Electron `src/main/install-scripts.ts`.
//!
//! One click on a CLI tile runs the official install/update/uninstall command in a
//! visible elevated cmd/PowerShell window. Commands live in a temp script file so
//! paths (Program Files, %TEMP%) and quoted URLs survive without nested-quote bugs.

use crate::engines::EngineSpec;
use crate::store::EngineAction;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptKind {
    Cmd,
    Ps1,
}

impl ScriptKind {
    pub fn ext(self) -> &'static str {
        match self {
            ScriptKind::Cmd => "cmd",
            ScriptKind::Ps1 => "ps1",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LifecycleScript {
    pub kind: ScriptKind,
    pub body: String,
}

/// Installers that are NOT a package manager. All URLs verified 2026-10-25.
pub fn install_special(id: &str) -> Option<&'static str> {
    match id {
        "pi" => Some("irm https://pi.dev/install.ps1 | iex"),
        "qoder" => {
            Some("irm https://qoder-ide.oss-accelerate.aliyuncs.com/qodercli/install.ps1 | iex")
        }
        "baicode" => Some(
            "iwr -useb https://raw.githubusercontent.com/BAI-labs/BAI-tools/main/scripts/baicode_install.ps1 | iex",
        ),
        "cursor" => Some("irm 'https://cursor.com/install?win32=true' | iex"),
        "antigravity" => Some(
            "curl -fsSL https://antigravity.google/cli/install.cmd -o \"%TEMP%\\agy-install.cmd\" && call \"%TEMP%\\agy-install.cmd\"",
        ),
        "ori" => Some("irm https://openrouter.ai/labs/ori/install.ps1 | iex"),
        _ => None,
    }
}

fn native_uninstall(id: &str) -> Option<&'static str> {
    match id {
        "hermes" => Some("hermes uninstall"),
        "grok" => Some("rmdir /s /q \"%USERPROFILE%\\.grok\\bin\""),
        "qoder" => Some("rmdir /s /q \"%USERPROFILE%\\.qoder\\bin\\qodercli\""),
        "antigravity" => Some("rmdir /s /q \"%LOCALAPPDATA%\\agy\""),
        // NOT %LOCALAPPDATA%\Cursor: that is the IDE's bundled CLI, not ours to delete.
        "cursor" => Some("rmdir /s /q \"%LOCALAPPDATA%\\cursor-agent\""),
        "baicode" => Some("rmdir /s /q \"%USERPROFILE%\\.baicode\\.venv\""),
        "ori" => Some(
            "if exist \"%USERPROFILE%\\.local\\bin\\ori.exe\" del /f /q \"%USERPROFILE%\\.local\\bin\\ori.exe\"",
        ),
        _ => None,
    }
}

/// Native updaters for engines that ship no selfUpdate args in their spec.
fn native_update(id: &str) -> Option<&'static str> {
    match id {
        "hermes" => Some("hermes update"),
        "ori" => Some("ori update"),
        _ => None,
    }
}

/// Installers that write relative to the CWD (pinned so detection finds the binary).
fn run_in(id: &str) -> Option<&'static str> {
    match id {
        "baicode" => Some("%USERPROFILE%\\.baicode"),
        _ => None,
    }
}

pub fn expand_vars(dir: &str, env: &dyn Fn(&str) -> Option<String>) -> String {
    let re = regex::Regex::new(r"%([^%]+)%").unwrap();
    re.replace_all(dir, |caps: &regex::Captures| {
        env(caps.get(1).map(|m| m.as_str()).unwrap_or("")).unwrap_or_default()
    })
    .into_owned()
}

fn expand(dir: &str) -> String {
    expand_vars(dir, &|key| std::env::var(key).ok())
}

fn ps_quote(value: &str) -> String {
    value.replace('\'', "''")
}

fn install_command(spec: &EngineSpec) -> Option<String> {
    if let Some(special) = install_special(spec.id) {
        return Some(special.to_string());
    }
    if let Some(pkg) = spec.npm_package {
        return Some(format!("npm install -g {pkg}"));
    }
    if let Some(pkg) = spec.pip_package {
        return Some(format!("pip install -U {pkg}"));
    }
    None
}

pub fn action_str(action: EngineAction) -> &'static str {
    match action {
        EngineAction::Install => "install",
        EngineAction::Update => "update",
        EngineAction::Uninstall => "uninstall",
    }
}

fn command_for(spec: &EngineSpec, action: EngineAction) -> Option<String> {
    match action {
        EngineAction::Install => install_command(spec),
        EngineAction::Update => {
            if let Some(self_update) = spec.self_update {
                let bin = spec.binaries.first().copied().unwrap_or(spec.id);
                let parts: Vec<&str> = self_update.to_vec();
                return Some(format!("{bin} {}", parts.join(" ")));
            }
            if let Some(native) = native_update(spec.id) {
                return Some(native.to_string());
            }
            if let Some(pkg) = spec.npm_package {
                return Some(format!("npm install -g {pkg}@latest"));
            }
            if let Some(pkg) = spec.pip_package {
                return Some(format!("pip install -U {pkg}"));
            }
            install_special(spec.id).map(|s| s.to_string())
        }
        EngineAction::Uninstall => {
            if let Some(pkg) = spec.npm_package {
                return Some(format!("npm uninstall -g {pkg}"));
            }
            if let Some(pkg) = spec.pip_package {
                return Some(format!("pip uninstall -y {pkg}"));
            }
            native_uninstall(spec.id).map(|s| s.to_string())
        }
    }
}

/// Build the exact script body for a tile action, or `None` when no safe script exists.
pub fn lifecycle_script(spec: &EngineSpec, action: EngineAction) -> Option<LifecycleScript> {
    let command = command_for(spec, action)?;
    let dirs = spec
        .extra_path_dirs
        .iter()
        .map(|d| expand(d))
        .filter(|d| !d.is_empty())
        .collect::<Vec<_>>()
        .join(";");
    let work_dir = run_in(spec.id).map(expand).unwrap_or_default();
    let act = action_str(action);
    let title = format!("pqTERM - {} - {act}", spec.id);
    let done = format!("[pqTERM] {act} {} - done. Close this window.", spec.id);

    // pip and the PowerShell installers need PowerShell; npm and batch
    // installers stay in cmd so PATH semantics match what users type by hand.
    let is_ps = command.starts_with("pip ")
        || command.starts_with("irm ")
        || command.starts_with("iwr ");
    if is_ps {
        let lines: Vec<String> = [
            format!("$Host.UI.RawUI.WindowTitle = '{}'", ps_quote(&title)),
            if work_dir.is_empty() {
                String::new()
            } else {
                format!(
                    "New-Item -ItemType Directory -Force -Path '{}' | Out-Null",
                    ps_quote(&work_dir)
                )
            },
            if work_dir.is_empty() {
                String::new()
            } else {
                format!("Set-Location '{}'", ps_quote(&work_dir))
            },
            if dirs.is_empty() {
                String::new()
            } else {
                format!("$env:Path = '{};' + $env:Path", ps_quote(&dirs))
            },
            command,
            "Write-Host ''".to_string(),
            format!("Write-Host '{}'", ps_quote(&done)),
        ]
        .into_iter()
        .filter(|l| !l.is_empty())
        .collect();
        // BOM keeps PowerShell 5.1 from reading the file as ANSI.
        return Some(LifecycleScript {
            kind: ScriptKind::Ps1,
            body: format!("\u{FEFF}{}\r\n", lines.join("\r\n")),
        });
    }

    let lines: Vec<String> = [
        "@echo off".to_string(),
        "chcp 65001 >nul".to_string(),
        format!("title {title}"),
        if work_dir.is_empty() {
            String::new()
        } else {
            format!("if not exist \"{work_dir}\" mkdir \"{work_dir}\"")
        },
        if work_dir.is_empty() {
            String::new()
        } else {
            format!("cd /d \"{work_dir}\"")
        },
        if dirs.is_empty() {
            String::new()
        } else {
            format!("set \"PATH={dirs};%PATH%\"")
        },
        command,
        "echo.".to_string(),
        format!("echo {done}"),
    ]
    .into_iter()
    .filter(|l| !l.is_empty())
    .collect();
    Some(LifecycleScript {
        kind: ScriptKind::Cmd,
        body: format!("{}\r\n", lines.join("\r\n")),
    })
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn utf16le(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() * 2);
    for unit in s.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

/// PowerShell arguments that re-run a generated script as Administrator (UAC).
/// Never spawn this detached: DETACHED_PROCESS makes PowerShell exit 0 without
/// running Start-Process.
pub fn elevate_args(kind: ScriptKind, file: &str) -> Vec<String> {
    let script = format!("\"{}\"", file.replace('\'', "''"));
    let inner: Vec<String> = match kind {
        ScriptKind::Cmd => vec!["/d".into(), "/k".into(), script],
        ScriptKind::Ps1 => vec![
            "-NoProfile".into(),
            "-NoExit".into(),
            "-ExecutionPolicy".into(),
            "Bypass".into(),
            "-File".into(),
            script,
        ],
    };
    let list = inner
        .iter()
        .map(|arg| format!("'{}'", arg.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(",");
    let file_path = match kind {
        ScriptKind::Cmd => "cmd.exe",
        ScriptKind::Ps1 => "powershell.exe",
    };
    let command = format!(
        "$ErrorActionPreference = 'Stop'; Start-Process -FilePath '{file_path}' -ArgumentList {list} -Verb RunAs"
    );
    vec![
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-EncodedCommand".into(),
        base64(&utf16le(&command)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engines::{spec_by_id, ENGINE_ORDER};

    fn spec(id: &str) -> &'static EngineSpec {
        spec_by_id(id).unwrap()
    }

    #[test]
    fn scripts_match_official_commands() {
        // pi / qoder / baicode / cursor / antigravity / ori use their verified scripts
        let pi = lifecycle_script(spec("pi"), EngineAction::Install).unwrap();
        assert_eq!(pi.kind, ScriptKind::Ps1);
        assert!(pi.body.contains("irm https://pi.dev/install.ps1 | iex"));
        assert!(pi.body.contains("pqTERM - pi - install"));

        let qoder = lifecycle_script(spec("qoder"), EngineAction::Install).unwrap();
        assert!(qoder.body.contains("https://qoder-ide.oss-accelerate.aliyuncs.com/qodercli/install.ps1"));

        let baicode = lifecycle_script(spec("baicode"), EngineAction::Install).unwrap();
        assert_eq!(baicode.kind, ScriptKind::Ps1);
        assert!(baicode.body.contains("https://raw.githubusercontent.com/BAI-labs/BAI-tools/main/scripts/baicode_install.ps1"));
        assert!(baicode.body.contains("Set-Location '"));
        assert!(baicode.body.contains("\\.baicode'"));
        assert!(baicode.body.contains("New-Item -ItemType Directory -Force"));

        let cursor = lifecycle_script(spec("cursor"), EngineAction::Install).unwrap();
        assert!(cursor.body.contains("https://cursor.com/install?win32=true"));

        let antigravity = lifecycle_script(spec("antigravity"), EngineAction::Install).unwrap();
        assert_eq!(antigravity.kind, ScriptKind::Cmd);
        assert!(antigravity.body.starts_with("@echo off\r\nchcp 65001 >nul\r\n"));
        assert!(antigravity.body.contains("curl -fsSL https://antigravity.google/cli/install.cmd"));

        let ori = lifecycle_script(spec("ori"), EngineAction::Install).unwrap();
        assert!(ori.body.contains("https://openrouter.ai/labs/ori/install.ps1"));
    }

    #[test]
    fn update_and_uninstall_commands() {
        let grok = lifecycle_script(spec("grok"), EngineAction::Update).unwrap();
        assert_eq!(grok.kind, ScriptKind::Cmd);
        assert!(grok.body.contains("grok update"));

        let codex = lifecycle_script(spec("codex"), EngineAction::Update).unwrap();
        assert!(codex.body.contains("npm install -g @openai/codex@latest"));
        let codex_un = lifecycle_script(spec("codex"), EngineAction::Uninstall).unwrap();
        assert!(codex_un.body.contains("npm uninstall -g @openai/codex"));

        let aider = lifecycle_script(spec("aider"), EngineAction::Install).unwrap();
        assert_eq!(aider.kind, ScriptKind::Ps1);
        assert!(aider.body.contains("pip install -U aider-chat"));
        let aider_un = lifecycle_script(spec("aider"), EngineAction::Uninstall).unwrap();
        assert!(aider_un.body.contains("pip uninstall -y aider-chat"));

        let hermes = lifecycle_script(spec("hermes"), EngineAction::Update).unwrap();
        assert!(hermes.body.contains("hermes update"));
        let ori_up = lifecycle_script(spec("ori"), EngineAction::Update).unwrap();
        assert!(ori_up.body.contains("ori update"));
        let ori_un = lifecycle_script(spec("ori"), EngineAction::Uninstall).unwrap();
        assert!(ori_un.body.contains("ori.exe"));

        // raw shells have no scripts at all
        for id in ["shell", "cmd"] {
            for action in [EngineAction::Install, EngineAction::Update, EngineAction::Uninstall] {
                assert!(lifecycle_script(spec(id), action).is_none(), "{id} {action:?}");
            }
        }
        // every AI engine has at least an update script
        for id in ENGINE_ORDER {
            if id.is_raw_shell() {
                continue;
            }
            let s = spec(id.as_str());
            assert!(
                lifecycle_script(s, EngineAction::Update).is_some(),
                "missing update script for {}",
                id.as_str()
            );
        }
    }

    #[test]
    fn expand_and_quote_helpers() {
        let out = expand_vars("%USERPROFILE%\\.x\\%MISSING%", &|k| {
            (k == "USERPROFILE").then(|| "C:\\Users\\Jan".to_string())
        });
        assert_eq!(out, "C:\\Users\\Jan\\.x\\");
        assert_eq!(ps_quote("a'b"), "a''b");
    }

    fn b64_decode(s: &str) -> Vec<u8> {
        let table = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = Vec::new();
        let mut buf = 0u32;
        let mut bits = 0u32;
        for c in s.chars() {
            if c == '=' {
                break;
            }
            let v = table.find(c).unwrap() as u32;
            buf = (buf << 6) | v;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((buf >> bits) as u8);
            }
        }
        out
    }

    fn decode_u16(s: &str) -> String {
        let b = b64_decode(s);
        let units: Vec<u16> = b
            .chunks(2)
            .filter(|c| c.len() == 2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    }

    #[test]
    fn elevate_args_encoded_command_matches_ts() {
        let a = elevate_args(ScriptKind::Cmd, "C:\\Temp\\x'1.cmd");
        assert_eq!(&a[0..3], &["-NoProfile", "-NonInteractive", "-EncodedCommand"]);
        let decoded = decode_u16(&a[3]);
        assert_eq!(
            decoded,
            "$ErrorActionPreference = 'Stop'; Start-Process -FilePath 'cmd.exe' -ArgumentList '/d','/k','\"C:\\Temp\\x''''1.cmd\"' -Verb RunAs"
        );
        assert!(!decoded.contains("DETACHED"));

        let p = elevate_args(ScriptKind::Ps1, "C:\\Temp\\x.ps1");
        let decoded = decode_u16(&p[3]);
        assert!(decoded.contains(
            "Start-Process -FilePath 'powershell.exe' -ArgumentList '-NoProfile','-NoExit','-ExecutionPolicy','Bypass','-File','\"C:\\Temp\\x.ps1\"' -Verb RunAs"
        ));
    }
}
