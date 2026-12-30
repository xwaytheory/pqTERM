//! Global CLI updater + elevated lifecycle scripts (`src/main/sync.ts` /
//! `runLifecycle` twin). Pure planning lives in `pq_core::cli_updater`.

use crate::cmd::Pq;
use crate::engines::spec_by_id;
use crate::env::home_dir;
use crate::shared::{millis, ProviderInfo, SyncEvent};
use pq_core::cli_updater::{
    is_newer, parse_semver, update_plan_for, CliUpdateItem, CliUpdatePlan, CliUpdateSnapshot,
    CliUpdateStatus,
};
use pq_core::engines::{is_raw_shell, EngineId, EngineSpec, ENGINE_ORDER};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager as _};

const RUN_TIMEOUT_MS: u64 = 180_000;
const VERSION_TIMEOUT_MS: u64 = 5_000;
const NPM_VIEW_TIMEOUT_MS: u64 = 8_000;

#[derive(Debug, Clone)]
pub struct CliUpdateManager {
    pub app: AppHandle,
    pub snapshot: Arc<Mutex<CliUpdateSnapshot>>,
    pub last_sync: Arc<Mutex<SyncEvent>>,
    pub busy: Arc<AtomicBool>,
}

impl CliUpdateManager {
    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            snapshot: Arc::new(Mutex::new(CliUpdateSnapshot::default())),
            last_sync: Arc::new(Mutex::new(SyncEvent::default())),
            busy: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn snapshot(&self) -> CliUpdateSnapshot {
        self.snapshot.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn last_sync(&self) -> SyncEvent {
        self.last_sync.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn emit_snapshot(&self, snap: &CliUpdateSnapshot) {
        if let Err(e) = self.app.emit("cli:update", snap) {
            eprintln!("pq: emit cli:update failed: {e}");
        }
    }

    fn emit_sync(&self, ev: &SyncEvent) {
        *self.last_sync.lock().unwrap_or_else(|e| e.into_inner()) = ev.clone();
        if let Err(e) = self.app.emit("sync:event", ev) {
            eprintln!("pq: emit sync:event failed: {e}");
        }
    }

    fn publish(&self, snap: CliUpdateSnapshot, line: String) {
        *self.snapshot.lock().unwrap_or_else(|e| e.into_inner()) = snap.clone();
        self.emit_snapshot(&snap);
        let ev = SyncEvent {
            running: snap.running,
            current: snap.current.clone(),
            line,
            done: snap.done,
            total: snap.total,
        };
        self.emit_sync(&ev);
    }
}

// ---------------------------------------------------------------- process helpers

#[derive(Debug, Clone)]
pub struct RunOutput {
    pub ok: bool,
    pub text: String,
}

fn q(s: &str) -> String {
    if s.contains(' ') || s.contains('"') {
        format!("\"{}\"", s.replace('"', "\\\""))
    } else {
        s.to_string()
    }
}

/// Combined stdout+stderr, ANSI stripped, last non-empty line (capped 300 chars).
pub fn last_line(text: &str) -> String {
    let clean = pq_core::strip_ansi_basic(text);
    let lines: Vec<&str> = clean
        .split('\n')
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();
    let last = lines.last().copied().unwrap_or("");
    if last.chars().count() > 300 {
        last.chars().take(300).collect()
    } else {
        last.to_string()
    }
}

/// Run a process hidden with a hard timeout. `.cmd`/`.bat` files go through
/// `cmd.exe /d /s /c` so npm/batch shims work without a console window.
pub fn run_proc(
    file: &str,
    args: &[&str],
    timeout_ms: u64,
    envs: &[(&str, &str)],
    cwd: Option<&Path>,
) -> RunOutput {
    use std::io::Read as _;
    let lower = file.to_lowercase();
    let (exec, exec_args): (String, Vec<String>) = if lower.ends_with(".cmd")
        || lower.ends_with(".bat")
    {
        let comspec = std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into());
        let mut parts = vec![q(file)];
        parts.extend(args.iter().map(|a| q(a)));
        (
            comspec,
            vec!["/d".into(), "/s".into(), "/c".into(), parts.join(" ")],
        )
    } else {
        (file.to_string(), args.iter().map(|a| a.to_string()).collect())
    };
    let mut cmd = Command::new(&exec);
    cmd.args(&exec_args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    } else {
        cmd.current_dir(home_dir());
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return RunOutput {
                ok: false,
                text: format!("{file}: {e}"),
            }
        }
    };
    let out_pipe = child.stdout.take();
    let err_pipe = child.stderr.take();
    let out_thread = std::thread::spawn(move || -> Vec<u8> {
        let mut buf = Vec::new();
        if let Some(mut s) = out_pipe {
            let _ = s.take(4_000_000).read_to_end(&mut buf);
        }
        buf
    });
    let err_thread = std::thread::spawn(move || -> Vec<u8> {
        let mut buf = Vec::new();
        if let Some(mut s) = err_pipe {
            let _ = s.take(4_000_000).read_to_end(&mut buf);
        }
        buf
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
    let mut status = None;
    loop {
        match child.try_wait() {
            Ok(Some(s)) => {
                status = Some(s);
                break;
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(30));
            }
            Err(_) => break,
        }
    }
    let out = String::from_utf8_lossy(&out_thread.join().unwrap_or_default()).into_owned();
    let err = String::from_utf8_lossy(&err_thread.join().unwrap_or_default()).into_owned();
    let text = format!("{out}\n{err}").trim().to_string();
    let ok = status.map(|s| s.success()).unwrap_or(false);
    RunOutput { ok, text }
}

/// Find an executable in `PATH` (`npm`, `uv`, `pipx`, `pip`).
pub fn find_in_path(name: &str) -> Option<String> {
    let path_env = std::env::var("PATH")
        .or_else(|_| std::env::var("Path"))
        .unwrap_or_default();
    let has_ext = name.ends_with(".exe") || name.ends_with(".cmd") || name.ends_with(".bat");
    let exts: &[&str] = if has_ext {
        &[""]
    } else {
        &[".exe", ".cmd", ".bat"]
    };
    for dir in path_env.split(';') {
        let dir = dir.trim();
        if dir.is_empty() {
            continue;
        }
        for ext in exts {
            let full = PathBuf::from(dir).join(format!("{name}{ext}"));
            if std::fs::metadata(&full).map(|m| m.is_file()).unwrap_or(false) {
                return Some(full.to_string_lossy().to_string());
            }
        }
    }
    None
}

fn read_version(provider: &ProviderInfo, spec: &EngineSpec) -> Option<String> {
    let target = provider
        .resolved_path
        .clone()
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| spec.binaries.first().copied().unwrap_or(spec.id).to_string());
    let out = run_proc(&target, &["--version"], VERSION_TIMEOUT_MS, &[("NO_COLOR", "1")], None);
    if !out.ok && out.text.trim().is_empty() {
        return None;
    }
    parse_semver(&out.text)
}

fn npm_latest(pkg: &str) -> Option<String> {
    let npm = find_in_path("npm")?;
    let out = run_proc(
        &npm,
        &["view", pkg, "version"],
        NPM_VIEW_TIMEOUT_MS,
        &[
            ("npm_config_update_notifier", "false"),
            ("npm_config_fund", "false"),
            ("npm_config_audit", "false"),
        ],
        None,
    );
    if !out.ok {
        return None;
    }
    parse_semver(&out.text)
}

fn is_installed(p: &ProviderInfo) -> bool {
    p.installed || p.resolved_path.is_some()
}

// ---------------------------------------------------------------- check

/// Check all installed AI CLIs in parallel (`--version` 5 s, optional npm view 8 s).
pub fn check_all(providers: &[ProviderInfo]) -> CliUpdateSnapshot {
    let providers_by_id: HashMap<&str, &ProviderInfo> =
        providers.iter().map(|p| (p.id.as_str(), p)).collect();
    let targets: Vec<(EngineId, ProviderInfo)> = ENGINE_ORDER
        .iter()
        .copied()
        .filter(|id| !id.is_raw_shell())
        .filter_map(|id| {
            let spec = spec_by_id(id);
            if update_plan_for(spec) == CliUpdatePlan::None {
                return None;
            }
            let p = providers_by_id.get(id.as_str())?;
            if !is_installed(p) {
                return None;
            }
            Some((id, (*p).clone()))
        })
        .collect();

    let results: Vec<CliUpdateItem> = std::thread::scope(|scope| {
        let handles: Vec<_> = targets
            .iter()
            .map(|(id, provider)| {
                let id = *id;
                let provider = provider.clone();
                scope.spawn(move || -> CliUpdateItem {
                    let spec = spec_by_id(id);
                    let plan = update_plan_for(spec);
                    let mut item = CliUpdateItem::new(spec);
                    item.status = CliUpdateStatus::Checking;
                    let current = read_version(&provider, spec);
                    item.from_version = current.clone();
                    let latest = match &plan {
                        CliUpdatePlan::NpmGlobal { package } => npm_latest(package),
                        _ => None,
                    };
                    item.latest_version = latest.clone();
                    match &plan {
                        CliUpdatePlan::Manual { command, .. } => {
                            item.status = CliUpdateStatus::SkippedManual;
                            item.command = Some(command.clone());
                            item.reason = Some("aktualizacja ręczna — użyj komendy lub UAC".into());
                        }
                        _ => {
                            if let (Some(cur), Some(lat)) = (&current, &latest) {
                                if is_newer(cur, lat) {
                                    item.status = CliUpdateStatus::Pending;
                                    item.reason = Some("dostępna aktualizacja".into());
                                } else {
                                    item.status = CliUpdateStatus::UpToDate;
                                }
                            } else if current.is_some() || latest.is_some() {
                                item.status = CliUpdateStatus::UpToDate;
                            } else {
                                item.status = CliUpdateStatus::Failed;
                                item.reason = Some("nie udało się odczytać wersji".into());
                            }
                        }
                    }
                    item
                })
            })
            .collect();
        handles
            .into_iter()
            .filter_map(|h| h.join().ok())
            .collect()
    });
    let total = results.len() as u32;
    CliUpdateSnapshot {
        running: false,
        current: None,
        done: total,
        total,
        items: results,
    }
}

// ---------------------------------------------------------------- execute

struct ExecOutcome {
    ok: bool,
    text: String,
    command: String,
}

fn execute_plan(spec: &EngineSpec, plan: &CliUpdatePlan, resolved: Option<&str>) -> ExecOutcome {
    match plan {
        CliUpdatePlan::SelfUpdate { argv } => {
            let target = resolved
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| spec.binaries.first().copied().unwrap_or(spec.id).to_string());
            let args: Vec<&str> = argv.iter().map(|s| s.as_str()).collect();
            let command = format!("{target} {}", argv.join(" "));
            let out = run_proc(&target, &args, RUN_TIMEOUT_MS, &[], None);
            ExecOutcome {
                ok: out.ok,
                text: out.text,
                command,
            }
        }
        CliUpdatePlan::NpmGlobal { package } => {
            let command = format!("npm install -g {package}@latest");
            let Some(npm) = find_in_path("npm") else {
                return ExecOutcome {
                    ok: false,
                    text: "nie znaleziono npm w PATH".into(),
                    command,
                };
            };
            let pkg_latest = format!("{package}@latest");
            let out = run_proc(
                &npm,
                &["install", "-g", &pkg_latest],
                RUN_TIMEOUT_MS,
                &[
                    ("npm_config_update_notifier", "false"),
                    ("npm_config_fund", "false"),
                    ("npm_config_audit", "false"),
                ],
                None,
            );
            ExecOutcome {
                ok: out.ok,
                text: out.text,
                command,
            }
        }
        CliUpdatePlan::PipTool { package } => {
            // Detection order: uv tool upgrade -> pipx upgrade -> pip install --upgrade.
            let mut attempts: Vec<String> = Vec::new();
            if let Some(uv) = find_in_path("uv") {
                let cmd = format!("uv tool upgrade {package}");
                let out = run_proc(&uv, &["tool", "upgrade", package], RUN_TIMEOUT_MS, &[], None);
                if out.ok {
                    return ExecOutcome {
                        ok: true,
                        text: out.text,
                        command: cmd,
                    };
                }
                attempts.push(format!("{cmd}: {}", last_line(&out.text)));
            }
            if let Some(pipx) = find_in_path("pipx") {
                let cmd = format!("pipx upgrade {package}");
                let out = run_proc(&pipx, &["upgrade", package], RUN_TIMEOUT_MS, &[], None);
                if out.ok {
                    return ExecOutcome {
                        ok: true,
                        text: out.text,
                        command: cmd,
                    };
                }
                attempts.push(format!("{cmd}: {}", last_line(&out.text)));
            }
            if let Some(python) = find_in_path("python") {
                let cmd = format!("python -m pip install --upgrade {package}");
                let out = run_proc(
                    &python,
                    &["-m", "pip", "install", "--upgrade", package],
                    RUN_TIMEOUT_MS,
                    &[],
                    None,
                );
                if out.ok {
                    return ExecOutcome {
                        ok: true,
                        text: out.text,
                        command: cmd,
                    };
                }
                attempts.push(format!("{cmd}: {}", last_line(&out.text)));
            }
            if let Some(pip) = find_in_path("pip") {
                let cmd = format!("pip install --upgrade {package}");
                let out = run_proc(
                    &pip,
                    &["install", "--upgrade", package],
                    RUN_TIMEOUT_MS,
                    &[],
                    None,
                );
                if out.ok {
                    return ExecOutcome {
                        ok: true,
                        text: out.text,
                        command: cmd,
                    };
                }
                attempts.push(format!("{cmd}: {}", last_line(&out.text)));
            }
            let text = if attempts.is_empty() {
                "nie znaleziono uv, pipx, python ani pip w PATH".to_string()
            } else {
                attempts.join(" | ")
            };
            ExecOutcome {
                ok: false,
                text,
                command: format!("pip install --upgrade {package}"),
            }
        }
        CliUpdatePlan::Manual { command, .. } => ExecOutcome {
            ok: false,
            text: "aktualizacja ręczna".into(),
            command: command.clone(),
        },
        CliUpdatePlan::None => ExecOutcome {
            ok: false,
            text: "brak planu aktualizacji".into(),
            command: String::new(),
        },
    }
}

fn status_line(id: &str, status: CliUpdateStatus) -> String {
    let tag = match status {
        CliUpdateStatus::Pending => "pending",
        CliUpdateStatus::Checking => "checking",
        CliUpdateStatus::Running => "update",
        CliUpdateStatus::Updated => "updated",
        CliUpdateStatus::UpToDate => "up-to-date",
        CliUpdateStatus::SkippedManual => "manual",
        CliUpdateStatus::LockedRunning => "locked (running)",
        CliUpdateStatus::Failed => "failed",
    };
    format!("pq · {id} · {tag}")
}

fn live_panes_for(app: &AppHandle, engine: EngineId) -> Vec<(String, String, u16, u16)> {
    let Some(pq) = app.try_state::<Pq>() else {
        return Vec::new();
    };
    let snap = pq.state.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut out = Vec::new();
    for ws in &snap.workspaces {
        for (i, p) in ws.panes.iter().enumerate() {
            if p.engine != Some(engine) || !pq.pty.is_alive(&p.id) {
                continue;
            }
            let (c, r) = pq
                .pty
                .describe(&p.id)
                .map(|d| (d.cols, d.rows))
                .unwrap_or((80, 24));
            out.push((
                p.id.clone(),
                format!("{} (slot {})", ws.title, i + 1),
                c,
                r,
            ));
        }
    }
    out
}

fn resume_panes(app: &AppHandle, panes: &[(String, u16, u16)]) {
    for (pane_id, cols, rows) in panes {
        let Some(pq) = app.try_state::<Pq>() else {
            return;
        };
        let ok = crate::hub::resume_pane_after_update(&pq, pane_id, *cols, *rows);
        if ok {
            eprintln!("pq: resumed pane {pane_id} after update");
        }
    }
}

struct SharedUpdate {
    items: Vec<CliUpdateItem>,
    done: u32,
    total: u32,
}

fn snapshot_from(shared: &Mutex<SharedUpdate>) -> CliUpdateSnapshot {
    let g = shared.lock().unwrap_or_else(|e| e.into_inner());
    let running_ids: Vec<String> = g
        .items
        .iter()
        .filter(|it| {
            matches!(
                it.status,
                CliUpdateStatus::Checking | CliUpdateStatus::Running
            )
        })
        .map(|it| it.id.clone())
        .collect();
    CliUpdateSnapshot {
        running: true,
        current: if running_ids.is_empty() {
            None
        } else {
            Some(running_ids.join(", "))
        },
        done: g.done,
        total: g.total,
        items: g.items.clone(),
    }
}

fn patch_item<F: FnOnce(&mut CliUpdateItem)>(shared: &Mutex<SharedUpdate>, idx: usize, f: F) {
    let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut g.items[idx]);
}

fn finish_item(shared: &Mutex<SharedUpdate>, idx: usize, status: CliUpdateStatus, started: i64) {
    let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
    g.items[idx].status = status;
    g.items[idx].elapsed_ms = Some((millis() - started).max(0) as u64);
    g.done += 1;
}

/// One target end-to-end. Runs on its own worker thread; only `NpmGlobal`
/// execution takes the shared npm mutex so npm's cache cannot be corrupted.
#[allow(clippy::too_many_arguments)]
fn update_one(
    app: &AppHandle,
    mgr: &CliUpdateManager,
    shared: &Mutex<SharedUpdate>,
    npm_lock: &Mutex<()>,
    stopped: &Mutex<Vec<(String, u16, u16)>>,
    idx: usize,
    id: EngineId,
    provider: ProviderInfo,
    stop_running: bool,
) {
    let spec = spec_by_id(id);
    let plan = update_plan_for(spec);
    let started = millis();
    patch_item(shared, idx, |it| {
        it.status = CliUpdateStatus::Checking;
        it.latest_version = None;
        it.started_at = Some(started);
    });
    mgr.publish(
        snapshot_from(shared),
        format!("pq · {} · check", id.as_str()),
    );

    // Manual installers are never executed silently — report and move on.
    if let CliUpdatePlan::Manual { command, .. } = &plan {
        patch_item(shared, idx, |it| {
            it.command = Some(command.clone());
            it.reason = Some(
                "aktualizacja ręczna — skopiuj komendę lub uruchom w oknie (UAC)".into(),
            );
        });
        finish_item(shared, idx, CliUpdateStatus::SkippedManual, started);
        mgr.publish(
            snapshot_from(shared),
            status_line(id.as_str(), CliUpdateStatus::SkippedManual),
        );
        return;
    }

    // Locked `.exe` protection: a running CLI holds its binary on Windows.
    let live = live_panes_for(app, id);
    if !live.is_empty() {
        if !stop_running {
            let labels: Vec<&str> = live.iter().map(|(_, l, _, _)| l.as_str()).collect();
            patch_item(shared, idx, |it| {
                it.reason = Some(format!("działa w oknach: {}", labels.join(", ")));
            });
            finish_item(shared, idx, CliUpdateStatus::LockedRunning, started);
            mgr.publish(
                snapshot_from(shared),
                status_line(id.as_str(), CliUpdateStatus::LockedRunning),
            );
            return;
        }
        for (pane_id, _, cols, rows) in &live {
            if let Some(pq) = app.try_state::<Pq>() {
                crate::hub::finalize_pane_for_stop(&pq, pane_id);
                pq.pty.kill_pane(pane_id);
            }
            stopped
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((pane_id.clone(), *cols, *rows));
        }
    }

    let from_version = read_version(&provider, spec);
    patch_item(shared, idx, |it| {
        it.from_version = from_version.clone();
        it.status = CliUpdateStatus::Running;
    });
    mgr.publish(
        snapshot_from(shared),
        format!("pq · {} · update", id.as_str()),
    );

    let resolved = provider.resolved_path.clone();
    let outcome = if matches!(plan, CliUpdatePlan::NpmGlobal { .. }) {
        let _npm_guard = npm_lock.lock().unwrap_or_else(|e| e.into_inner());
        execute_plan(spec, &plan, resolved.as_deref())
    } else {
        execute_plan(spec, &plan, resolved.as_deref())
    };
    let tail = last_line(&outcome.text);
    let to_version = read_version(&provider, spec);

    let mut final_status = CliUpdateStatus::Failed;
    let mut reason = if tail.is_empty() {
        "aktualizacja nie powiodła się".to_string()
    } else {
        tail.clone()
    };
    if outcome.ok {
        let changed = match (&from_version, &to_version) {
            (Some(a), Some(b)) => a != b,
            (None, Some(_)) => true,
            _ => false,
        };
        if changed {
            final_status = CliUpdateStatus::Updated;
            reason = format!(
                "zaktualizowano {} → {}",
                from_version.as_deref().unwrap_or("?"),
                to_version.as_deref().unwrap_or("?")
            );
        } else {
            final_status = CliUpdateStatus::UpToDate;
            reason = "aktualne".to_string();
        }
    }
    patch_item(shared, idx, |it| {
        it.command = if outcome.command.is_empty() {
            None
        } else {
            Some(outcome.command.clone())
        };
        it.log_tail = if tail.is_empty() { None } else { Some(tail.clone()) };
        it.to_version = to_version.clone();
        it.reason = Some(reason);
    });
    finish_item(shared, idx, final_status, started);
    mgr.publish(snapshot_from(shared), status_line(id.as_str(), final_status));
}

/// Parallel update job: up to 6 independent workers; npm tasks are serialized.
fn run_update_job(
    app: AppHandle,
    mgr: CliUpdateManager,
    targets: Vec<EngineId>,
    stop_running: bool,
) {
    let providers: Vec<ProviderInfo> = match app.try_state::<Pq>() {
        Some(pq) => pq
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .providers
            .clone(),
        None => Vec::new(),
    };
    let by_id: HashMap<String, ProviderInfo> =
        providers.into_iter().map(|p| (p.id.clone(), p)).collect();
    let items: Vec<CliUpdateItem> = targets
        .iter()
        .map(|id| CliUpdateItem::new(spec_by_id(*id)))
        .collect();
    let total = items.len() as u32;
    let shared = Mutex::new(SharedUpdate { items, done: 0, total });
    let npm_lock = Mutex::new(());
    let stopped: Mutex<Vec<(String, u16, u16)>> = Mutex::new(Vec::new());
    let queue: Mutex<VecDeque<usize>> = Mutex::new((0..targets.len()).collect());
    let workers = targets.len().clamp(1, 6);

    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let next = {
                    let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
                    q.pop_front()
                };
                let Some(idx) = next else {
                    break;
                };
                let id = targets[idx];
                let provider = by_id
                    .get(id.as_str())
                    .cloned()
                    .unwrap_or_else(|| pq_core::engines::default_provider(spec_by_id(id)));
                update_one(
                    &app, &mgr, &shared, &npm_lock, &stopped, idx, id, provider, stop_running,
                );
            });
        }
    });

    // bring stopped panes back in the same thread_id / session workspace
    let stopped_list = stopped.lock().unwrap_or_else(|e| e.into_inner()).clone();
    resume_panes(&app, &stopped_list);

    let (final_items, done) = {
        let g = shared.lock().unwrap_or_else(|e| e.into_inner());
        (g.items.clone(), g.done)
    };
    let final_snap = CliUpdateSnapshot {
        running: false,
        current: None,
        done,
        total,
        items: final_items,
    };
    *mgr.snapshot.lock().unwrap_or_else(|e| e.into_inner()) = final_snap.clone();
    mgr.emit_snapshot(&final_snap);
    let ev = SyncEvent {
        running: false,
        current: None,
        line: format!("pq · update done {done}/{total}"),
        done,
        total,
    };
    mgr.emit_sync(&ev);
    mgr.busy.store(false, Ordering::SeqCst);
}

/// Start `Update all` in the background; returns the initial snapshot at once.
pub fn start_update(
    app: &AppHandle,
    mgr: &CliUpdateManager,
    ids: Option<Vec<EngineId>>,
    stop_running: bool,
) -> Result<CliUpdateSnapshot, String> {
    if mgr.busy.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).is_err() {
        return Err("aktualizacja już trwa".to_string());
    }
    let providers: Vec<ProviderInfo> = match app.try_state::<Pq>() {
        Some(pq) => pq
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .providers
            .clone(),
        None => Vec::new(),
    };
    let by_id: HashMap<&str, &ProviderInfo> =
        providers.iter().map(|p| (p.id.as_str(), p)).collect();
    let requested: Option<Vec<EngineId>> = ids;
    let targets: Vec<EngineId> = ENGINE_ORDER
        .iter()
        .copied()
        .filter(|id| !is_raw_shell(id.as_str()))
        .filter(|id| {
            let spec = spec_by_id(*id);
            if update_plan_for(spec) == CliUpdatePlan::None {
                return false;
            }
            match &requested {
                Some(list) => list.contains(id),
                None => by_id
                    .get(id.as_str())
                    .map(|p| is_installed(p))
                    .unwrap_or(false),
            }
        })
        .collect();
    let items: Vec<CliUpdateItem> = targets
        .iter()
        .map(|id| CliUpdateItem::new(spec_by_id(*id)))
        .collect();
    let total = items.len() as u32;
    let initial = CliUpdateSnapshot {
        running: true,
        current: None,
        done: 0,
        total,
        items,
    };
    *mgr.snapshot.lock().unwrap_or_else(|e| e.into_inner()) = initial.clone();
    mgr.emit_snapshot(&initial);
    let ev = SyncEvent {
        running: true,
        current: None,
        line: "pq · update CLIs…".into(),
        done: 0,
        total,
    };
    *mgr.last_sync.lock().unwrap_or_else(|e| e.into_inner()) = ev.clone();
    if let Err(e) = app.emit("sync:event", &ev) {
        eprintln!("pq: emit sync:event failed: {e}");
    }
    let app_task = app.clone();
    let mgr_task = mgr.clone();
    tauri::async_runtime::spawn_blocking(move || {
        run_update_job(app_task, mgr_task, targets, stop_running);
    });
    Ok(initial)
}

// ---------------------------------------------------------------- lifecycle scripts

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct LifecycleOutcome {
    pub ok: bool,
    pub message: String,
}

fn parse_action(action: &str) -> Option<pq_core::store::EngineAction> {
    match action {
        "install" => Some(pq_core::store::EngineAction::Install),
        "update" => Some(pq_core::store::EngineAction::Update),
        "uninstall" => Some(pq_core::store::EngineAction::Uninstall),
        _ => None,
    }
}

/// Blocking part of `engines_lifecycle`: write the unique temp script and launch
/// the elevated cmd/PowerShell window through `powershell.exe` (never detached).
pub fn run_lifecycle(id: &str, action: &str) -> LifecycleOutcome {
    let Some(action_enum) = parse_action(action) else {
        return LifecycleOutcome {
            ok: false,
            message: "nieznana akcja".to_string(),
        };
    };
    let Some(engine) = EngineId::parse(id).or_else(|| crate::engines::parse_engine(id)) else {
        return LifecycleOutcome {
            ok: false,
            message: "nieznana akcja".to_string(),
        };
    };
    let spec = spec_by_id(engine);
    let act = pq_core::install_scripts::action_str(action_enum);
    let Some(script) = pq_core::install_scripts::lifecycle_script(spec, action_enum) else {
        return LifecycleOutcome {
            ok: false,
            message: format!(
                "{}: brak skryptu {} — użyj oficjalnego instalatora. {}",
                spec.name, act, spec.hint
            ),
        };
    };
    let dir = std::env::temp_dir().join("pq-lifecycle");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return LifecycleOutcome {
            ok: false,
            message: format!("{}: nie udało się zapisać skryptu — {e}", spec.name),
        };
    }
    let file = dir.join(format!(
        "{}-{}-{}.{}",
        spec.id,
        act,
        crate::shared::millis(),
        script.kind.ext()
    ));
    if let Err(e) = std::fs::write(&file, script.body.as_bytes()) {
        return LifecycleOutcome {
            ok: false,
            message: format!("{}: nie udało się zapisać skryptu — {e}", spec.name),
        };
    }
    let args = pq_core::install_scripts::elevate_args(script.kind, &file.to_string_lossy());
    let mut cmd = Command::new("powershell.exe");
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .current_dir(home_dir());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return LifecycleOutcome {
                ok: false,
                message: format!("{}: nie udało się podnieść uprawnień — {e}", spec.name),
            }
        }
    };
    let mut stderr = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        use std::io::Read as _;
        let mut buf = [0u8; 1024];
        loop {
            match pipe.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if stderr.len() < 4000 {
                        stderr.push_str(&String::from_utf8_lossy(&buf[..n]));
                    }
                }
            }
        }
    }
    let code = child.wait().ok().and_then(|s| s.code());
    if code == Some(0) {
        return LifecycleOutcome {
            ok: true,
            message: format!(
                "{}: {} jako Administrator w osobnym oknie — po zakończeniu kliknij kafelek, aby odświeżyć stan.",
                spec.name, act
            ),
        };
    }
    let tail = stderr
        .trim()
        .split(['\r', '\n'])
        .filter(|l| !l.trim().is_empty())
        .last()
        .unwrap_or("")
        .trim()
        .to_string();
    LifecycleOutcome {
        ok: false,
        message: format!(
            "{}: {} nie wystartowało (UAC anulowany?){}",
            spec.name,
            act,
            if tail.is_empty() {
                String::new()
            } else {
                format!(" — {tail}")
            }
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_line_strips_ansi_and_keeps_last_nonempty() {
        assert_eq!(last_line("\x1b[32mok\x1b[0m\n\n  gotowe  \n"), "gotowe");
        assert_eq!(last_line(""), "");
        let long = "x".repeat(500);
        assert_eq!(last_line(&long).chars().count(), 300);
    }

    #[test]
    fn q_quotes_like_ts() {
        assert_eq!(q("plain"), "plain");
        assert_eq!(q("a b"), "\"a b\"");
        assert_eq!(q("a\"b"), "\"a\\\"b\"");
    }

    #[test]
    fn unknown_lifecycle_action_is_reported() {
        let r = run_lifecycle("grok", "bogus");
        assert_eq!(
            r,
            LifecycleOutcome {
                ok: false,
                message: "nieznana akcja".to_string()
            }
        );
    }
}
