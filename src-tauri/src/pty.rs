use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use portable_pty::PtySize;
use pq_core::osc::{
    clean_notice_text, clean_osc_title, scan_osc_notices, scan_osc_title, OscNotice,
};
use pq_core::store::AppSnapshot;
use pq_core::term_sync::{trim_tail_safe, TermSync};
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tauri::async_runtime::JoinHandle as TauriJoin;

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TermDataPayload {
    pub pane_id: String,
    pub data: String,
    pub seq: u32,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TermExitPayload {
    pub pane_id: String,
    pub code: Option<i32>,
}

pub struct PtySize2d {
    pub cols: u16,
    pub rows: u16,
    pub cols_px: u16,
    pub rows_px: u16,
}

/// Hooks mirroring Electron `PtyManager` callbacks (`onStart`/`onInput`/`onOutput`/`onExit`/`onTitle`/`onNotice`).
pub trait PtyHooks: Send + Sync {
    fn on_start(&self, pane_id: &str, engine: &str);
    fn on_input(&self, pane_id: &str, data: &str);
    fn on_output(&self, pane_id: &str, data: &str);
    fn on_exit(&self, pane_id: &str, code: i32, intentional: bool);
    fn on_notice(&self, pane_id: &str, notice: &OscNotice);
    fn on_title(&self, pane_id: &str, title: &str);
}

struct Session {
    master: Box<dyn portable_pty::MasterPty + Send>,
    child_writer: Box<dyn Write + Send>,
    seq: u32,
    /// Raw PTY output bytes (decoded as UTF-8 only when read, so a multi-byte
    /// character split between two ConPTY reads is never corrupted).
    maxbuf: Vec<u8>,
    handle: Option<TauriJoin<()>>,
    engine: String,
    workspace_id: String,
    cols: u16,
    rows: u16,
    /// per-pane partial OSC sequence carried between data chunks
    osc_tail: String,
    /// per-pane partial OSC 9/99/777 notification sequence carried between chunks
    notice_tail: String,
    pid: Option<u32>,
    /// unique per spawn — a superseded process must not remove the new session
    instance: u64,
    /// explicit direct-child kill handle (`child.kill()` from the async waiter)
    killer: Option<Box<dyn portable_pty::ChildKiller + Send + Sync>>,
}

const MAX_BUF: usize = 512 * 1024;
static NEXT_INSTANCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Fill missing terminal identity vars (Electron sets these in pty-manager.ts).
pub fn apply_term_env_defaults(env: &mut HashMap<String, String>) {
    for (k, v) in [
        ("TERM", "xterm-256color"),
        ("COLORTERM", "truecolor"),
        ("TERM_PROGRAM", "pqTERM"),
    ] {
        env.entry(k.to_string()).or_insert_with(|| v.to_string());
    }
}

/// Process one raw PTY read chunk: OSC title/notice scan, hooks, then the
/// TermSync frame buffer/coalescer. `false` means the session was replaced.
fn ingest_raw_chunk(
    sessions: &Arc<Mutex<HashMap<String, Session>>>,
    hooks: &Arc<Mutex<Option<Arc<dyn PtyHooks>>>>,
    pane: &str,
    instance: u64,
    chunk: &[u8],
    ts: &mut TermSync,
    now_ms: u64,
) -> bool {
    let text = String::from_utf8_lossy(chunk).to_string();
    let scanned: Option<(Vec<String>, Vec<OscNotice>)> = {
        let mut s = sessions.lock().unwrap_or_else(|e| e.into_inner());
        if !s.get(pane).is_some_and(|sess| sess.instance == instance) {
            return false;
        }
        match s.get_mut(pane) {
            Some(sess) => {
                let mut titles: Vec<String> = Vec::new();
                let acc = format!("{}{}", sess.osc_tail, text);
                let (title, keep) = scan_osc_title(&acc);
                sess.osc_tail = keep;
                if !title.is_empty() {
                    let clean = clean_osc_title(&title);
                    if !clean.is_empty() {
                        titles.push(clean);
                    }
                }
                let mut notices: Vec<OscNotice> = Vec::new();
                let nacc = format!("{}{}", sess.notice_tail, text);
                let (raw_notices, nkeep) = scan_osc_notices(&nacc);
                sess.notice_tail = nkeep;
                for n in raw_notices {
                    let body = clean_notice_text(&n.body);
                    if !body.is_empty() {
                        notices.push(OscNotice {
                            title: clean_notice_text(&n.title),
                            body,
                        });
                    }
                }
                Some((titles, notices))
            }
            None => Some((Vec::new(), Vec::new())),
        }
    };
    let Some((titles, notices)) = scanned else {
        return false;
    };
    if let Some(h) = hooks.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        for t in &titles {
            h.on_title(pane, t);
        }
        for n in &notices {
            h.on_notice(pane, n);
        }
        h.on_output(pane, &text);
    }
    ts.push(chunk, now_ms);
    true
}

/// Snapshot of a live pane session (used by `term_spawn` replay / `term_buffer`).
pub struct PtySessionInfo {
    pub engine: String,
    pub workspace_id: String,
    pub data: String,
    pub seq: u32,
    pub cols: u16,
    pub rows: u16,
}

/// Never kill PID 0 or our own process.
pub(crate) fn should_kill_pid(pid: u32) -> bool {
    pid != 0 && pid != std::process::id()
}

/// `taskkill` arguments for a whole Windows process tree.
pub(crate) fn taskkill_args(pid: u32) -> Vec<String> {
    vec!["/T".into(), "/F".into(), "/PID".into(), pid.to_string()]
}

/// Best-effort Windows process-tree kill: bounded wait (3 s), hidden window,
/// null stdio. Call it without holding the sessions lock.
pub(crate) fn kill_process_tree(pid: u32) {
    if !should_kill_pid(pid) {
        return;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        let mut cmd = Command::new("taskkill");
        cmd.args(taskkill_args(pid));
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd.creation_flags(0x08000000);
        let Ok(mut child) = cmd.spawn() else {
            return;
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
    }
}

pub struct PtyManager {
    app: AppHandle,
    sessions: Arc<Mutex<HashMap<String, Session>>>,
    active_panes: Arc<Mutex<HashSet<String>>>,
    hooks: Arc<Mutex<Option<Arc<dyn PtyHooks>>>>,
}

impl PtyManager {
    pub fn new(app: AppHandle) -> Self {
        PtyManager {
            app,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            active_panes: Arc::new(Mutex::new(HashSet::new())),
            hooks: Arc::new(Mutex::new(None)),
        }
    }

    pub fn set_hooks(&self, hooks: Arc<dyn PtyHooks>) {
        *self.hooks.lock().unwrap() = Some(hooks);
    }

    fn hooks(&self) -> Option<Arc<dyn PtyHooks>> {
        self.hooks.lock().unwrap().clone()
    }

    pub fn set_active_panes(&self, pane_ids: Vec<String>) {
        let mut a = self.active_panes.lock().unwrap();
        a.clear();
        a.extend(pane_ids);
    }

    pub fn set_all_active(&self) {
        let ids: Vec<String> = {
            let s = self.sessions.lock().unwrap();
            s.keys().cloned().collect()
        };
        self.set_active_panes(ids);
    }

    pub fn list_pane_ids(&self) -> Vec<String> {
        self.sessions.lock().unwrap().keys().cloned().collect()
    }

    pub fn spawn(
        &self,
        pane_id: &str,
        spawn_file: &str,
        args: &[String],
        cwd: &str,
        env: HashMap<String, String>,
        size: PtySize2d,
        engine: &str,
        workspace_id: &str,
        seed: &str,
    ) -> bool {
        let svc = self.app.clone();
        let pane_id = pane_id.to_string();
        let spawn_file = spawn_file.to_string();
        let args: Vec<String> = args.to_vec();
        let cwd = cwd.to_string();

        let ptsize = PtySize {
            rows: size.rows,
            cols: size.cols,
            pixel_width: size.cols_px,
            pixel_height: size.rows_px,
        };

        let pty_sys = portable_pty::native_pty_system();
        let pair = match pty_sys.openpty(ptsize) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("[pq] openpty failed: {e}");
                let _ = svc.emit("term:exit", TermExitPayload { pane_id, code: None });
                return false;
            }
        };

        let mut env = env;
        apply_term_env_defaults(&mut env);
        let mut cmd = portable_pty::CommandBuilder::new(&spawn_file);
        cmd.args(args.iter().map(|s| s.as_str()));
        cmd.cwd(&cwd);
        for (k, v) in env {
            cmd.env(k, v);
        }

        let mut child = match pair.slave.spawn_command(cmd) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("[pq] spawn failed for {spawn_file}: {e}");
                let _ = svc.emit("term:exit", TermExitPayload { pane_id: pane_id.clone(), code: None });
                return false;
            }
        };
        let child_pid = child.process_id();
        let killer = child.clone_killer();
        let instance = NEXT_INSTANCE.fetch_add(1, std::sync::atomic::Ordering::SeqCst);

        let writer = match pair.master.take_writer() {
            Ok(w) => w,
            Err(e) => {
                eprintln!("[pq] take_writer failed: {e}");
                let _ = svc.emit("term:exit", TermExitPayload { pane_id: pane_id.clone(), code: None });
                return false;
            }
        };
        // reader must be cloned before master is moved into the session map
        let reader = match pair.master.try_clone_reader() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[pq] clone reader failed: {e}");
                let _ = svc.emit("term:exit", TermExitPayload { pane_id: pane_id.clone(), code: None });
                return false;
            }
        };
        let master = pair.master;

        let mut maxbuf = seed.as_bytes().to_vec();
        trim_tail_safe(&mut maxbuf, MAX_BUF);

        self.sessions.lock().unwrap().insert(
            pane_id.clone(),
            Session {
                master,
                child_writer: writer,
                seq: 0,
                maxbuf,
                handle: None,
                engine: engine.to_string(),
                workspace_id: workspace_id.to_string(),
                cols: size.cols,
                rows: size.rows,
                osc_tail: String::new(),
                notice_tail: String::new(),
                pid: child_pid,
                instance,
                killer: Some(killer),
            },
        );
        if let Some(h) = self.hooks() {
            h.on_start(&pane_id, engine);
        }
        let sessions = self.sessions.clone();
        let _active = self.active_panes.clone();
        let app = svc.clone();
        let hooks = self.hooks.clone();
        let pane_owner = pane_id.clone();
        let stop_reader = Arc::new(AtomicBool::new(false));
        let stop_thread = stop_reader.clone();
        // Reader thread: blocking reads stay off the async runtime; all bytes go
        // through one ordered channel so seq and DEC 2026 frames never interleave.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        let _reader_thread = std::thread::spawn(move || {
            let mut reader = reader;
            let mut buf = [0u8; 8192];
            loop {
                if stop_thread.load(Ordering::Relaxed) {
                    break;
                }
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
            drop(reader);
        });
        let handle = tauri::async_runtime::spawn(Box::pin(async move {
            let started = std::time::Instant::now();
            let now_ms = || started.elapsed().as_millis() as u64;
            let mut ts = TermSync::new();
            let mut closed = false;
            let mut replaced = false;

            let emit_packet = |bytes: &[u8]| -> bool {
                let seq = {
                    let mut s = sessions.lock().unwrap_or_else(|e| e.into_inner());
                    if !s
                        .get(&pane_owner)
                        .is_some_and(|sess| sess.instance == instance)
                    {
                        return false;
                    }
                    match s.get_mut(&pane_owner) {
                        Some(sess) => {
                            sess.seq = sess.seq.wrapping_add(1);
                            sess.maxbuf.extend_from_slice(bytes);
                            trim_tail_safe(&mut sess.maxbuf, MAX_BUF);
                            sess.seq
                        }
                        None => return false,
                    }
                };
                let data = B64.encode(bytes);
                let _ = app.emit(
                    "term:data",
                    TermDataPayload {
                        pane_id: pane_owner.clone(),
                        data,
                        seq,
                    },
                );
                true
            };

            while !closed {
                let now = now_ms();
                if let Some(deadline) = ts.next_deadline_ms(now) {
                    let wait = deadline.saturating_sub(now);
                    match tokio::time::timeout(
                        std::time::Duration::from_millis(wait),
                        rx.recv(),
                    )
                    .await
                    {
                        Ok(Some(chunk)) => {
                            if !ingest_raw_chunk(
                                &sessions,
                                &hooks,
                                &pane_owner,
                                instance,
                                &chunk,
                                &mut ts,
                                now_ms(),
                            ) {
                                replaced = true;
                                break;
                            }
                        }
                        Ok(None) => closed = true,
                        Err(_) => {}
                    }
                } else {
                    match rx.recv().await {
                        Some(chunk) => {
                            if !ingest_raw_chunk(
                                &sessions,
                                &hooks,
                                &pane_owner,
                                instance,
                                &chunk,
                                &mut ts,
                                now_ms(),
                            ) {
                                replaced = true;
                                break;
                            }
                        }
                        None => closed = true,
                    }
                }
                while let Some(packet) = ts.take_ready(now_ms(), false) {
                    if !emit_packet(&packet) {
                        replaced = true;
                        closed = true;
                        break;
                    }
                }
            }
            // Flush any frame / coalesced / partial-marker bytes BEFORE term:exit.
            if !replaced {
                if let Some(packet) = ts.flush_all(now_ms()) {
                    let _ = emit_packet(&packet);
                }
            }
            stop_reader.store(true, Ordering::Relaxed);
            // wait for child
            let code = child.wait().ok().map(|s| s.exit_code() as i32);
            // Only the session that still owns the slot may remove it and report
            // exit — a replaced process must not kill the freshly spawned one.
            let was_current = {
                let mut s = sessions.lock().unwrap();
                if s.get(&pane_owner).is_some_and(|sess| sess.instance == instance) {
                    s.remove(&pane_owner);
                    true
                } else {
                    false
                }
            };
            if was_current {
                if let Some(h) = hooks.lock().unwrap().clone() {
                    h.on_exit(&pane_owner, code.unwrap_or(0), false);
                }
                let _ = app.emit("term:exit", TermExitPayload { pane_id: pane_owner, code });
            }
        }));

        {
            let mut s = self.sessions.lock().unwrap();
            if let Some(sess) = s.get_mut(&pane_id) {
                sess.handle = Some(handle);
            }
        }
        true
    }

    pub fn resize(&self, pane_id: &str, size: PtySize2d) {
        let ptsize = PtySize {
            rows: size.rows,
            cols: size.cols,
            pixel_width: size.cols_px,
            pixel_height: size.rows_px,
        };
        let mut s = self.sessions.lock().unwrap();
        if let Some(sess) = s.get_mut(pane_id) {
            // ConPTY repaints the whole screen after a resize — skip no-op resizes.
            if sess.cols == size.cols && sess.rows == size.rows {
                return;
            }
            let _ = sess.master.resize(ptsize);
            sess.cols = size.cols;
            sess.rows = size.rows;
        }
    }

    /// Terminal input is plain UTF-8 text (the renderer sends xterm.js `onData` strings).
    pub fn write(&self, pane_id: &str, data: &str) -> bool {
        let ok = {
            let mut s = self.sessions.lock().unwrap();
            match s.get_mut(pane_id) {
                Some(sess) => {
                    if sess.child_writer.write_all(data.as_bytes()).is_ok() {
                        let _ = sess.child_writer.flush();
                        true
                    } else {
                        false
                    }
                }
                None => false,
            }
        };
        if ok && !data.is_empty() {
            if let Some(h) = self.hooks() {
                h.on_input(pane_id, data);
            }
        }
        ok
    }

    pub fn kill_pane(&self, pane_id: &str) {
        if let Some(h) = self.hooks() {
            h.on_exit(pane_id, 0, true);
        }
        // Take the session out under a short lock; the map lock is never held
        // while taskkill runs.
        let session = {
            let mut s = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            s.remove(pane_id)
        };
        let Some(session) = session else {
            return;
        };
        let Session {
            master,
            mut child_writer,
            handle,
            pid,
            killer,
            ..
        } = session;
        let _ = child_writer.write_all(&[3u8, 28u8]); // Ctrl+C then Ctrl+\
        let _ = child_writer.flush();
        drop(child_writer);
        if let Some(pid) = pid {
            kill_process_tree(pid);
        }
        if let Some(mut k) = killer {
            let _ = k.kill();
        }
        // Drop the PTY master and the detached task handle so the reader/watcher
        // cannot hang; the async task still waits on the child and exits.
        drop(master);
        if let Some(h) = handle {
            drop(h);
        }
    }

    pub fn kill_all(&self) {
        let ids: Vec<String> = self
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect();
        for id in ids {
            self.kill_pane(&id);
        }
    }

    pub fn is_alive(&self, pane_id: &str) -> bool {
        self.sessions.lock().unwrap().contains_key(pane_id)
    }

    /// OS pid of the live CLI process (used by CodeBuddy handle capture).
    pub fn pid_of(&self, pane_id: &str) -> Option<u32> {
        self.sessions.lock().unwrap().get(pane_id).and_then(|s| s.pid)
    }

    /// collect everything read by a pane since boot (used by resume/voice context)
    pub fn maxbuf(&self, pane_id: &str) -> Option<String> {
        let s = self.sessions.lock().unwrap();
        s.get(pane_id)
            .map(|sess| String::from_utf8_lossy(&sess.maxbuf).to_string())
    }

    /// Remember which engine/workspace owns this pane (term_spawn replay identity).
    pub fn set_meta(&self, pane_id: &str, engine: &str, workspace_id: &str) {
        let mut s = self.sessions.lock().unwrap();
        if let Some(sess) = s.get_mut(pane_id) {
            sess.engine = engine.to_string();
            sess.workspace_id = workspace_id.to_string();
        }
    }

    /// Live session snapshot: raw bytes are decoded as UTF-8 only here.
    pub fn describe(&self, pane_id: &str) -> Option<PtySessionInfo> {
        let s = self.sessions.lock().unwrap();
        s.get(pane_id).map(|sess| PtySessionInfo {
            engine: sess.engine.clone(),
            workspace_id: sess.workspace_id.clone(),
            data: String::from_utf8_lossy(&sess.maxbuf).to_string(),
            seq: sess.seq,
            cols: sess.cols,
            rows: sess.rows,
        })
    }
}

// ------------------------------------------------------------ scrollback persistence

/// Only simple ids (pane/workspace) may become path segments — blocks `..`/slashes.
pub fn valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn sessions_root() -> PathBuf {
    pq_core::env::user_data_dir().join("sessions")
}

pub fn session_log_path(workspace_id: &str, pane_id: &str) -> Option<PathBuf> {
    if !valid_session_id(workspace_id) || !valid_session_id(pane_id) {
        return None;
    }
    Some(
        sessions_root()
            .join(workspace_id)
            .join(format!("{pane_id}.log")),
    )
}

pub fn load_session_log(workspace_id: &str, pane_id: &str) -> String {
    match session_log_path(workspace_id, pane_id) {
        Some(path) => fs::read_to_string(&path).unwrap_or_default(),
        None => String::new(),
    }
}

/// Persist buffers of live panes with an engine and remove orphaned `.log` files.
pub fn persist_sessions(snap: &AppSnapshot, pty: &PtyManager) {
    let root = sessions_root();
    let mut keep: HashSet<PathBuf> = HashSet::new();
    for ws in &snap.workspaces {
        for pane in &ws.panes {
            if pane.engine.is_none() {
                continue;
            }
            let Some(path) = session_log_path(&ws.id, &pane.id) else {
                continue;
            };
            let Some(info) = pty.describe(&pane.id) else {
                continue;
            };
            if info.data.is_empty() {
                continue;
            }
            if let Some(parent) = path.parent() {
                if let Err(e) = fs::create_dir_all(parent) {
                    eprintln!("pq: session dir failed: {e}");
                    continue;
                }
            }
            if let Err(e) = fs::write(&path, info.data.as_bytes()) {
                eprintln!("pq: session save failed: {e}");
            } else {
                keep.insert(path);
            }
        }
    }
    let Ok(dirs) = fs::read_dir(&root) else {
        return;
    };
    for entry in dirs.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if let Ok(files) = fs::read_dir(&p) {
                for f in files.flatten() {
                    let fp = f.path();
                    if fp.is_file() && !keep.contains(&fp) {
                        let _ = fs::remove_file(&fp);
                    }
                }
            }
            if fs::read_dir(&p).map(|mut it| it.next().is_none()).unwrap_or(false) {
                let _ = fs::remove_dir(&p);
            }
        } else if p.is_file() && !keep.contains(&p) {
            let _ = fs::remove_file(&p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn term_env_defaults_fill_missing_but_keep_existing() {
        let mut env = HashMap::new();
        apply_term_env_defaults(&mut env);
        assert_eq!(env.get("TERM").map(String::as_str), Some("xterm-256color"));
        assert_eq!(env.get("COLORTERM").map(String::as_str), Some("truecolor"));
        assert_eq!(env.get("TERM_PROGRAM").map(String::as_str), Some("pqTERM"));

        let mut custom = HashMap::new();
        custom.insert("TERM_PROGRAM".to_string(), "custom".to_string());
        apply_term_env_defaults(&mut custom);
        assert_eq!(custom.get("TERM_PROGRAM").map(String::as_str), Some("custom"));
        assert_eq!(custom.get("TERM").map(String::as_str), Some("xterm-256color"));
    }

    #[test]
    fn should_kill_pid_guards_zero_and_self() {
        assert!(!should_kill_pid(0));
        assert!(!should_kill_pid(std::process::id()));
        assert!(should_kill_pid(1));
        let other = if std::process::id() == u32::MAX {
            2
        } else {
            std::process::id() + 1
        };
        assert!(should_kill_pid(other));
    }

    #[test]
    fn taskkill_args_use_tree_and_force() {
        assert_eq!(taskkill_args(4242), vec!["/T", "/F", "/PID", "4242"]);
    }
}
