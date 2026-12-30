//! OSC scanning — faithful port of Electron `src/main/osc-title.ts` and
//! `src/main/osc-notify.ts`.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// Notification extracted from a completed sequence (OSC 9 / 99 / 777).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OscNotice {
    pub title: String,
    pub body: String,
}

/// The CLI's own brand identity. Its OSC title often starts with a mark + separator.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CliIdentity {
    pub id: Option<String>,
    pub name: Option<String>,
    pub mark: Option<String>,
}

impl CliIdentity {
    pub fn from_parts(id: &str, name: &str, mark: Option<&str>) -> Self {
        CliIdentity {
            id: non_empty(id),
            name: non_empty(name),
            mark: mark.and_then(|m| non_empty(m)),
        }
    }
}

fn non_empty(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

fn title_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\x1b\](?:0|1|2);((?:\x1b\[[0-9;?]*[ -/]*[@-~]|[^\x07\x1b])*)(?:\x07|\x1b\\)")
            .unwrap()
    })
}

/// Scan accumulated output for the last complete OSC title. Returns the title and the tail to keep.
pub fn scan_osc_title(acc: &str) -> (String, String) {
    let mut title = String::new();
    let mut cursor = 0usize;
    for cap in title_re().captures_iter(acc) {
        if let Some(m) = cap.get(1) {
            title = m.as_str().to_string();
        }
        if let Some(m) = cap.get(0) {
            cursor = m.end();
        }
    }
    let rest = &acc[cursor..];
    let mut keep = String::new();
    if !rest.is_empty() {
        if let Some(idx) = rest.rfind("\x1b]") {
            let after = &rest[idx + 2..];
            if !after.contains('\x07') && !after.contains("\x1b\\") {
                let candidate = &rest[idx..];
                if candidate.chars().count() <= 1024 {
                    keep = candidate.to_string();
                }
            }
        }
    }
    (title, keep)
}

/// Strip any ANSI SGR inside the OSC payload and normalize whitespace.
pub fn clean_osc_title(raw: &str) -> String {
    static SGR: OnceLock<Regex> = OnceLock::new();
    static WS: OnceLock<Regex> = OnceLock::new();
    static ELLIPSIS: OnceLock<Regex> = OnceLock::new();
    let sgr = SGR.get_or_init(|| Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]").unwrap());
    let ws = WS.get_or_init(|| Regex::new(r"\s+").unwrap());
    let ell = ELLIPSIS.get_or_init(|| Regex::new(r"(?:\.{3}|…)+\s*$").unwrap());
    let no_sgr = sgr.replace_all(raw, "");
    let collapsed = ws.replace_all(&no_sgr, " ");
    let trimmed = collapsed.trim();
    let no_ell = ell.replace(trimmed, "");
    let s = no_ell.trim();
    if s.chars().count() > 120 {
        s.chars().take(120).collect()
    } else {
        s.to_string()
    }
}

const BRAND_GLYPHS: &[&str] = &["π"];

fn brand_tokens(cli: &CliIdentity) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    for candidate in [cli.id.as_deref(), cli.name.as_deref(), cli.mark.as_deref()]
        .into_iter()
        .flatten()
        .chain(BRAND_GLYPHS.iter().copied())
    {
        let t = candidate.trim();
        if !t.is_empty() && !tokens.iter().any(|x| x == t) {
            tokens.push(t.to_string());
        }
    }
    tokens
}

/// True when the CLI sent only its own brand (e.g. "π", "Omp") with no session title.
pub fn is_cli_brand_only(raw: &str, cli: &CliIdentity) -> bool {
    let t = raw.trim();
    if t.is_empty() {
        return true;
    }
    let stripped = strip_cli_prefix(t, cli);
    let stripped = stripped.trim();
    if stripped.is_empty() {
        return true;
    }
    let tokens: Vec<String> = brand_tokens(cli)
        .iter()
        .map(|x| x.to_lowercase())
        .collect();
    tokens.iter().any(|x| x == &stripped.to_lowercase())
}

/// Strip a leading CLI brand token (id/name/mark, e.g. "Omp", "omp", "π") plus a
/// separator (` > `, `: `, ` – `, ` | `) from a session title.
pub fn strip_cli_prefix(raw: &str, cli: &CliIdentity) -> String {
    let mut t = raw.trim().to_string();
    if t.is_empty() {
        return t;
    }
    let mut tokens = brand_tokens(cli);
    if tokens.is_empty() {
        return t;
    }
    tokens.sort_by(|a, b| b.chars().count().cmp(&a.chars().count()));
    let alts = tokens
        .iter()
        .map(|x| regex::escape(x))
        .collect::<Vec<_>>()
        .join("|");
    let re = match regex::RegexBuilder::new(&format!("^(?:{})", alts))
        .case_insensitive(true)
        .build()
    {
        Ok(r) => r,
        Err(_) => return t,
    };
    static DASH_SEP: OnceLock<Regex> = OnceLock::new();
    let dash_sep = DASH_SEP.get_or_init(|| Regex::new(r"^[–—−-]+\s").unwrap());
    loop {
        t = t.trim().to_string();
        if t.is_empty() {
            return t;
        }
        let Some(m) = re.find(&t) else {
            return t;
        };
        if m.end() == 0 {
            return t;
        }
        let matched = m.as_str().to_string();
        let after_full = t[m.end()..].trim_start().to_string();
        if after_full.is_empty() {
            return t;
        }
        let is_glyph = matched
            .chars()
            .all(|c| !(c.is_ascii_alphanumeric() || c == '_'))
            || matched.contains('π');
        let star_sep = after_full.starts_with(['>', ':', '|']);
        let dash_match = dash_sep.find(&after_full).map(|dm| dm.end()).unwrap_or(0);
        if is_glyph || star_sep || dash_match > 0 {
            let mut next = after_full;
            if next.starts_with(['>', ':', '|']) {
                next = next[1..].to_string();
            }
            if let Some(dm) = dash_sep.find(&next) {
                next = next[dm.end()..].to_string();
            }
            t = next.trim_start().to_string();
            continue;
        }
        return t;
    }
}

const WARP_SENTINEL: &str = "warp://cli-agent";

fn warp_notice(body: &str) -> Option<OscNotice> {
    let raw = body.trim();
    if !raw.starts_with('{') {
        return None;
    }
    let event: serde_json::Value = serde_json::from_str(raw).ok()?;
    let text = |key: &str| -> String {
        event
            .get(key)
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    };
    let agent_raw = event
        .get("agent")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let agent = if agent_raw.is_empty() {
        "CLI".to_string()
    } else {
        agent_raw
    };
    let name = text("event");
    let body2 = match name.as_str() {
        "question_asked" => {
            let s = text("summary");
            if s.is_empty() {
                "Czeka na Twoją odpowiedź".to_string()
            } else {
                s
            }
        }
        "permission_request" => {
            let s = text("summary");
            if s.is_empty() {
                let tool = text("tool_name");
                format!(
                    "Prośba o zgodę na {}",
                    if tool.is_empty() { "operację" } else { &tool }
                )
            } else {
                s
            }
        }
        "stop_failure" => {
            let r = text("response");
            let e = text("error_type");
            let detail = if !r.is_empty() {
                r
            } else if !e.is_empty() {
                e
            } else {
                "błąd".to_string()
            };
            format!("Przerwane: {detail}")
        }
        "stop" => {
            let s = text("response");
            if s.is_empty() {
                "Odpowiedź gotowa".to_string()
            } else {
                s
            }
        }
        _ => return None,
    };
    let body2: String = body2.chars().take(240).collect();
    Some(OscNotice {
        title: agent,
        body: body2,
    })
}

/// kitty: `\x1b]99;key=value:key=value;body` — metadata first, message last.
fn kitty_notice(raw: &str) -> OscNotice {
    let parts: Vec<&str> = raw.split(';').collect();
    let body = if parts.len() > 1 {
        parts[1..].join(";")
    } else {
        raw.to_string()
    };
    let meta = parts.first().copied().unwrap_or("");
    static TITLE_RE: OnceLock<Regex> = OnceLock::new();
    let title_re = TITLE_RE.get_or_init(|| Regex::new(r"title=([^:;]+)").unwrap());
    let title = title_re
        .captures(meta)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
        .unwrap_or_default();
    let body = if body.is_empty() {
        raw.to_string()
    } else {
        body
    };
    OscNotice { title, body }
}

fn notice_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"\x1b\]9;([^\x07\x1b]*)(?:\x07|\x1b\\)|\x1b\]99;([^\x07\x1b]*)(?:\x07|\x1b\\)|\x1b\]777;notify;([^\x07\x1b]*?);([^\x07\x1b]*)(?:\x07|\x1b\\)",
        )
        .unwrap()
    })
}

/// Scan accumulated output for complete notification sequences. Returns every
/// notice found and the tail to keep for the next chunk.
pub fn scan_osc_notices(acc: &str) -> (Vec<OscNotice>, String) {
    let mut notices: Vec<OscNotice> = Vec::new();
    let mut cursor = 0usize;
    for cap in notice_re().captures_iter(acc) {
        let whole = cap.get(0).map(|m| m.as_str()).unwrap_or("");
        if whole.starts_with("\x1b]9;") {
            notices.push(OscNotice {
                title: String::new(),
                body: cap.get(1).map(|m| m.as_str().to_string()).unwrap_or_default(),
            });
        } else if whole.starts_with("\x1b]99;") {
            notices.push(kitty_notice(
                cap.get(2).map(|m| m.as_str()).unwrap_or(""),
            ));
        } else {
            let title = cap.get(3).map(|m| m.as_str().to_string()).unwrap_or_default();
            let body = cap.get(4).map(|m| m.as_str().to_string()).unwrap_or_default();
            let notice = if title == WARP_SENTINEL {
                warp_notice(&body).unwrap_or(OscNotice { title, body })
            } else {
                OscNotice { title, body }
            };
            notices.push(notice);
        }
        if let Some(m) = cap.get(0) {
            cursor = m.end();
        }
    }
    let rest = &acc[cursor..];
    let mut keep = String::new();
    if !rest.is_empty() {
        if let Some(idx) = rest.rfind("\x1b]") {
            let after = &rest[idx + 2..];
            if !after.contains('\x07') && !after.contains("\x1b\\") {
                let candidate = &rest[idx..];
                if candidate.chars().count() <= 2048 {
                    keep = candidate.to_string();
                }
            }
        }
    }
    (notices, keep)
}

/// Clean control characters out of CLI-provided text before it hits a toast.
pub fn clean_notice_text(s: &str) -> String {
    static CTRL: OnceLock<Regex> = OnceLock::new();
    static WS: OnceLock<Regex> = OnceLock::new();
    let ctrl = CTRL.get_or_init(|| Regex::new(r"[\x00-\x1f\x7f]").unwrap());
    let ws = WS.get_or_init(|| Regex::new(r"\s+").unwrap());
    let no_ctrl = ctrl.replace_all(s, " ");
    let collapsed = ws.replace_all(&no_ctrl, " ");
    collapsed.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_title_picks_last_complete_title() {
        let (title, keep) = scan_osc_title("\x1b]0;opencode: fix the grid\x07");
        assert_eq!(title, "opencode: fix the grid");
        assert_eq!(keep, "");
    }

    #[test]
    fn scan_title_supports_bel_st_and_pc_0_1_2() {
        assert_eq!(scan_osc_title("\x1b]0;a\x07").0, "a");
        assert_eq!(scan_osc_title("\x1b]1;b\x1b\\").0, "b");
        assert_eq!(scan_osc_title("\x1b]2;c\x1b\\").0, "c");
    }

    #[test]
    fn scan_title_keeps_styled_segments() {
        let (title, keep) = scan_osc_title("\x1b]0;π Dodawanie cmd.exe do SPAWN ENGINE jak \x1b[2mpowershell\x1b[0m\x07");
        assert_eq!(title, "π Dodawanie cmd.exe do SPAWN ENGINE jak \x1b[2mpowershell\x1b[0m");
        assert_eq!(keep, "");
        assert_eq!(
            clean_osc_title(&title),
            "π Dodawanie cmd.exe do SPAWN ENGINE jak powershell"
        );
    }

    #[test]
    fn scan_title_keeps_most_recent_only() {
        let (title, keep) = scan_osc_title("prefix \x1b]0;one\x07 middle \x1b]0;two\x07 suffix");
        assert_eq!(title, "two");
        assert_eq!(keep, "");
    }

    #[test]
    fn scan_title_carries_split_tail() {
        let (t1, keep1) = scan_osc_title("hello \x1b]0;omp: retry");
        assert_eq!(t1, "");
        assert_eq!(keep1, "\x1b]0;omp: retry");
        let (t2, keep2) = scan_osc_title(&format!("{keep1} #42\x07 tail"));
        assert_eq!(t2, "omp: retry #42");
        assert_eq!(keep2, "");
    }

    #[test]
    fn scan_title_ignores_plain_output_and_drops_long_garbage() {
        let (title, keep) = scan_osc_title("\x1b]0;done\x07plain text");
        assert_eq!(title, "done");
        assert_eq!(keep, "");
        let (title, keep) = scan_osc_title("just some output\nlines 123");
        assert_eq!(title, "");
        assert_eq!(keep, "");
        let long = format!("\x1b]0;{}", "x".repeat(2000));
        let (title, keep) = scan_osc_title(&long);
        assert_eq!(title, "");
        assert_eq!(keep, "");
    }

    #[test]
    fn clean_title_strips_sgr_ws_ellipsis_clips() {
        assert_eq!(clean_osc_title("a\x1b[31;1mb\x1b[0mc"), "abc");
        assert_eq!(clean_osc_title("  omp:   error   "), "omp: error");
        let long = "t".repeat(150);
        assert_eq!(clean_osc_title(&long), "t".repeat(120));
        assert_eq!(
            clean_osc_title("Dodanie freebuff i Kimi Code do Spawn…"),
            "Dodanie freebuff i Kimi Code do Spawn"
        );
        assert_eq!(clean_osc_title("nie skracam… w środku"), "nie skracam… w środku");
    }

    fn omp() -> CliIdentity {
        CliIdentity::from_parts("omp", "Omp", Some("Om"))
    }
    fn opencode() -> CliIdentity {
        CliIdentity::from_parts("opencode", "OpenCode", Some("Oc"))
    }

    #[test]
    fn strip_prefix_removes_brand_tokens() {
        assert_eq!(
            strip_cli_prefix("π > Brak cmd.exe w wyborze CLI", &omp()),
            "Brak cmd.exe w wyborze CLI"
        );
        assert_eq!(strip_cli_prefix("Omp: fixing the grid", &omp()), "fixing the grid");
        assert_eq!(strip_cli_prefix("omp | retry", &omp()), "retry");
        assert_eq!(strip_cli_prefix("Om – resize panes", &omp()), "resize panes");
        assert_eq!(strip_cli_prefix("OpenCode > schema", &opencode()), "schema");
        assert_eq!(strip_cli_prefix("OMP: fix me", &omp()), "fix me");
        assert_eq!(strip_cli_prefix("opencode: prompt", &opencode()), "prompt");
        assert_eq!(strip_cli_prefix("π session title", &omp()), "session title");
    }

    #[test]
    fn strip_prefix_keeps_word_titles_and_unrelated() {
        assert_eq!(strip_cli_prefix("Omp is a nice CLI", &omp()), "Omp is a nice CLI");
        assert_eq!(strip_cli_prefix("omp server", &omp()), "omp server");
        assert_eq!(strip_cli_prefix("fix the grid", &omp()), "fix the grid");
        assert_eq!(strip_cli_prefix("", &omp()), "");
        assert_eq!(strip_cli_prefix("   ", &omp()), "");
    }

    #[test]
    fn brand_only_detection() {
        assert!(is_cli_brand_only("π", &omp()));
        assert!(is_cli_brand_only("Omp:", &omp()));
        assert!(is_cli_brand_only("omp", &omp()));
        assert!(is_cli_brand_only("", &omp()));
        assert!(!is_cli_brand_only("π > Brak cmd.exe", &omp()));
        assert!(!is_cli_brand_only("Omp: fixing the grid", &omp()));
    }

    #[test]
    fn notices_osc9_bel_st() {
        let (a, _) = scan_osc_notices("\x1b]9;Task complete\x07");
        assert_eq!(a, vec![OscNotice { title: "".into(), body: "Task complete".into() }]);
        let (b, _) = scan_osc_notices("\x1b]9;Needs input\x1b\\");
        assert_eq!(b, vec![OscNotice { title: "".into(), body: "Needs input".into() }]);
    }

    #[test]
    fn notices_osc777_and_kitty99() {
        let (a, _) = scan_osc_notices("\x1b]777;notify;freebuff;Waiting for your review\x07");
        assert_eq!(
            a,
            vec![OscNotice { title: "freebuff".into(), body: "Waiting for your review".into() }]
        );
        let (a, _) = scan_osc_notices("\x1b]99;title=claude:task=1;Task complete\x07");
        assert_eq!(a, vec![OscNotice { title: "claude".into(), body: "Task complete".into() }]);
        let (b, _) = scan_osc_notices("\x1b]99;Needs input\x1b\\");
        assert_eq!(b, vec![OscNotice { title: "".into(), body: "Needs input".into() }]);
    }

    fn warp(event: serde_json::Value) -> String {
        format!("\x1b]777;notify;warp://cli-agent;{event}\x07")
    }

    #[test]
    fn notices_warp_events() {
        let (asked, _) = scan_osc_notices(&warp(serde_json::json!({
            "event": "question_asked", "summary": "Waiting for your answer", "agent": "omp"
        })));
        assert_eq!(
            asked,
            vec![OscNotice { title: "omp".into(), body: "Waiting for your answer".into() }]
        );
        let (perm, _) = scan_osc_notices(&warp(serde_json::json!({
            "event": "permission_request", "tool_name": "Bash", "agent": "omp"
        })));
        assert_eq!(
            perm,
            vec![OscNotice { title: "omp".into(), body: "Prośba o zgodę na Bash".into() }]
        );
        let (stop, _) = scan_osc_notices(&warp(serde_json::json!({
            "event": "stop", "response": "Done — 3 files changed", "agent": "hermes"
        })));
        assert_eq!(
            stop,
            vec![OscNotice { title: "hermes".into(), body: "Done — 3 files changed".into() }]
        );
        let (fail, _) = scan_osc_notices(&warp(serde_json::json!({
            "event": "stop_failure", "error_type": "aborted", "agent": "omp"
        })));
        assert_eq!(
            fail,
            vec![OscNotice { title: "omp".into(), body: "Przerwane: aborted".into() }]
        );
    }

    #[test]
    fn warp_unknown_or_broken_json_falls_back() {
        let (a, _) = scan_osc_notices("\x1b]777;notify;warp://cli-agent;{\"event\":\"session_start\"}\x07");
        assert_eq!(
            a,
            vec![OscNotice {
                title: "warp://cli-agent".into(),
                body: "{\"event\":\"session_start\"}".into()
            }]
        );
        let (b, _) = scan_osc_notices("\x1b]777;notify;warp://cli-agent;{not json\x07");
        assert_eq!(
            b,
            vec![OscNotice { title: "warp://cli-agent".into(), body: "{not json".into() }]
        );
    }

    #[test]
    fn notices_skip_titles_split_and_multiple() {
        let (a, _) = scan_osc_notices("\x1b]0;opencode: fix the grid\x07\x1b]2;freebuff: main*\x07");
        assert!(a.is_empty());
        let (_, keep1) = scan_osc_notices("hello \x1b]9;Task half");
        assert!(keep1.starts_with("\x1b]9;"));
        let (a, _) = scan_osc_notices(&format!("{keep1} done\x07next output"));
        assert_eq!(a, vec![OscNotice { title: "".into(), body: "Task half done".into() }]);
        let (a, _) = scan_osc_notices("\x1b]9;one\x07text\x1b]777;notify;t;two\x07");
        assert_eq!(
            a,
            vec![
                OscNotice { title: "".into(), body: "one".into() },
                OscNotice { title: "t".into(), body: "two".into() }
            ]
        );
        let long = format!("\x1b]9;{}", "x".repeat(4096));
        let (_, keep) = scan_osc_notices(&long);
        assert_eq!(keep, "");
    }

    #[test]
    fn clean_notice_strips_controls_collapses_ws() {
        assert_eq!(clean_notice_text("done\x07 with \x1b[32mcolor"), "done with [32mcolor");
        assert_eq!(clean_notice_text("  a\r\n\nb  "), "a b");
    }
}
