//! Read-only CodeBuddy handle capture — port of Electron `handle-capture.ts`.
//! The registry publishes `interactive-<pid>`; the pid-keyed trace header carries
//! the real session uuid, and a stored handle is only used if its transcript has content.

use serde_json::Value;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct CodebuddyEntry {
    pub pid: Option<u32>,
    pub session_id: Option<String>,
    pub cwd: Option<String>,
    pub started_at: Option<i64>,
}

fn norm(p: &str) -> String {
    let s = p.replace('\\', "/");
    s.trim_end_matches('/').to_lowercase()
}

pub fn pick_codebuddy_session(
    entries: &[CodebuddyEntry],
    pid: u32,
    cwd: &str,
    since: i64,
) -> Option<String> {
    if let Some(own) = entries.iter().find(|e| {
        e.pid == Some(pid)
            && e.session_id.as_deref().is_some_and(|s| !s.is_empty())
    }) {
        return own.session_id.clone();
    }
    let want = norm(cwd);
    let mut by_cwd: Vec<&CodebuddyEntry> = entries
        .iter()
        .filter(|e| {
            e.session_id.as_deref().is_some_and(|s| !s.is_empty())
                && e.cwd.as_deref().is_some_and(|c| norm(c) == want)
                && e.started_at.is_some_and(|t| t >= since)
        })
        .collect();
    by_cwd.sort_by(|a, b| b.started_at.unwrap_or(0).cmp(&a.started_at.unwrap_or(0)));
    by_cwd.first().and_then(|e| e.session_id.clone())
}

fn first_line(file: &Path) -> String {
    let mut f = match fs::File::open(file) {
        Ok(f) => f,
        Err(_) => return String::new(),
    };
    let mut buf = vec![0u8; 8192];
    let n = f.read(&mut buf).unwrap_or(0);
    String::from_utf8_lossy(&buf[..n])
        .split('\n')
        .next()
        .unwrap_or("")
        .to_string()
}

pub fn codebuddy_trace_handle(pid: u32, home: &Path) -> Option<String> {
    let dir = home.join(".codebuddy").join("traces").join(pid.to_string());
    let files = fs::read_dir(&dir).ok()?;
    let mut fallback: Option<String> = None;
    for f in files.flatten() {
        let path = f.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let head: Value = match serde_json::from_str(&first_line(&path)) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let agent = head.get("trace").and_then(|t| t.get("agent"));
        let Some(sid) = agent
            .and_then(|a| a.get("sessionId"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let kind = agent
            .and_then(|a| a.get("kind"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if kind == "main" {
            return Some(sid.to_string());
        }
        if fallback.is_none() {
            fallback = Some(sid.to_string());
        }
    }
    fallback
}

fn transcript_exists(handle: &str, home: &Path) -> bool {
    let root = home.join(".codebuddy").join("projects");
    let Ok(dirs) = fs::read_dir(&root) else {
        return false;
    };
    for d in dirs.flatten() {
        if !d.path().is_dir() {
            continue;
        }
        let file = d.path().join(format!("{handle}.jsonl"));
        if fs::metadata(&file).map(|m| m.len() > 0).unwrap_or(false) {
            return true;
        }
    }
    false
}

fn read_entry(file: &Path) -> Option<CodebuddyEntry> {
    let raw = fs::read_to_string(file).ok()?;
    let v: Value = serde_json::from_str(&raw).ok()?;
    let obj = v.as_object()?;
    let str_field = |k: &str| obj.get(k).and_then(|x| x.as_str()).map(|s| s.to_string());
    Some(CodebuddyEntry {
        pid: obj.get("pid").and_then(|x| x.as_u64()).map(|n| n as u32),
        session_id: str_field("sessionId"),
        cwd: str_field("cwd"),
        started_at: obj
            .get("startedAt")
            .and_then(|x| x.as_i64())
            .or_else(|| obj.get("startedAt").and_then(|x| x.as_f64()).map(|f| f as i64)),
    })
}

/// Read-only. Returns `None` until CodeBuddy publishes a usable session.
pub fn capture_codebuddy_handle(pid: u32, cwd: &str, since: i64, home: &Path) -> Option<String> {
    if let Some(traced) = codebuddy_trace_handle(pid, home) {
        return Some(traced);
    }
    let dir: PathBuf = home.join(".codebuddy").join("sessions");
    let own_file = dir.join(format!("{pid}.json"));
    if let Some(own) = read_entry(&own_file) {
        if own
            .session_id
            .as_deref()
            .is_some_and(|h| transcript_exists(h, home))
        {
            return pick_codebuddy_session(&[own], pid, cwd, since);
        }
    }
    let entries: Vec<CodebuddyEntry> = fs::read_dir(&dir)
        .ok()?
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            name.ends_with(".json") && name[..name.len() - 5].chars().all(|c| c.is_ascii_digit())
        })
        .filter_map(|e| read_entry(&e.path()))
        .filter(|e| {
            e.session_id
                .as_deref()
                .is_some_and(|h| transcript_exists(h, home))
        })
        .collect();
    pick_codebuddy_session(&entries, pid, cwd, since)
}

// keep Seek import used on all platforms (first_line can be extended to skip)
#[allow(dead_code)]
fn _seek_from_start(f: &mut fs::File) {
    let _ = f.seek(SeekFrom::Start(0));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_own_pid_then_newest_same_cwd_after_since() {
        let entries = vec![
            CodebuddyEntry { pid: Some(2), session_id: Some("other".into()), cwd: Some("C:\\Repo".into()), started_at: Some(100) },
            CodebuddyEntry { pid: Some(3), session_id: Some("newer".into()), cwd: Some("C:/repo/".into()), started_at: Some(200) },
            CodebuddyEntry { pid: Some(4), session_id: Some("too-old".into()), cwd: Some("C:/repo".into()), started_at: Some(50) },
        ];
        assert_eq!(pick_codebuddy_session(&entries, 9, "C:\\repo", 100).as_deref(), Some("newer"));
        assert_eq!(pick_codebuddy_session(&entries, 2, "C:\\repo", 100).as_deref(), Some("other"));
        assert_eq!(pick_codebuddy_session(&entries, 9, "C:\\repo", 500), None);
    }

    #[test]
    fn trace_header_prefers_main_agent() {
        let home = std::env::temp_dir().join(format!(
            "pq-cb-capture-{}",
            uuid::Uuid::new_v4()
        ));
        let dir = home.join(".codebuddy").join("traces").join("77");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.jsonl"), "{\"trace\":{\"agent\":{\"kind\":\"sub\",\"sessionId\":\"sub-1\"}}}\n").unwrap();
        fs::write(dir.join("b.jsonl"), "{\"trace\":{\"agent\":{\"kind\":\"main\",\"sessionId\":\"main-1\"}}}\n").unwrap();
        assert_eq!(codebuddy_trace_handle(77, &home).as_deref(), Some("main-1"));
        let _ = fs::remove_dir_all(&home);
    }
}
