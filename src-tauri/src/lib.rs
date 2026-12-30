#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// Port scaffolding (spike): the Rust surface — wire types in `shared`, `board`,
// `remote`, `sync`, `usage`, provider helpers — lands ahead of the webview→Tauri
// bridge, so a chunk of it has no caller yet. Warnings for that are off ON PURPOSE;
// remove this allow once the renderer talks to Tauri and every item has a caller.
// See docs/workbench.md (status @ 2026-09-15).
#![allow(dead_code)]

mod agent_bridge;
mod auth;
mod board;
mod browser_cdp;
mod browser_hub;
mod browser_webview;
mod bridge;
mod cli_update;
mod cmd;
mod engines;
mod env;
mod handle_capture;
mod hub;
mod providers;
mod pty;
mod remote;
mod resolve;
mod resume;
pub mod shared;
mod store;
mod sync;
mod trust;
mod update;
mod usage;

use cmd::Pq;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use pq_core::activity::PaneActivityTracker;
use pq_core::osc::CliIdentity;
use tauri::{AppHandle, Emitter, Manager};

/// Runtime hooks for the PTY layer: OSC titles (coalesced ~400 ms) and the
/// shared pane-activity tracker (`activity:changed` events).
struct AppHooks {
    app: AppHandle,
    state: Arc<Mutex<crate::shared::AppSnapshot>>,
    activity: Arc<Mutex<PaneActivityTracker>>,
    focused_pane: Arc<Mutex<Option<String>>>,
    title_pending: Arc<Mutex<HashSet<String>>>,
}

impl AppHooks {
    fn ack_if_focused(&self, pane_id: &str) {
        let focused = self.focused_pane.lock().unwrap().clone();
        if focused.as_deref() == Some(pane_id) {
            self.activity.lock().unwrap().acknowledge(pane_id);
        }
    }
}

impl pty::PtyHooks for AppHooks {
    fn on_start(&self, pane_id: &str, engine: &str) {
        let agent = crate::engines::EngineId::parse(engine)
            .map(|e| !e.is_raw_shell())
            .unwrap_or(true);
        self.activity.lock().unwrap().start(pane_id, agent);
    }

    fn on_input(&self, pane_id: &str, data: &str) {
        self.activity.lock().unwrap().input(pane_id);
        if let Some(st) = self.app.try_state::<Pq>() {
            crate::hub::record_input(&st, pane_id, data);
        }
    }

    fn on_output(&self, pane_id: &str, data: &str) {
        self.activity.lock().unwrap().output(pane_id, data);
        self.ack_if_focused(pane_id);
        if let Some(st) = self.app.try_state::<Pq>() {
            st.remote.push_term(pane_id, data);
            crate::hub::record_output(&st, pane_id, data);
        }
    }

    fn on_exit(&self, pane_id: &str, code: i32, intentional: bool) {
        self.activity
            .lock()
            .unwrap()
            .exit(pane_id, code, intentional);
        if let Some(st) = self.app.try_state::<Pq>() {
            st.remote.push_exit(pane_id, code);
            crate::hub::record_exit(&st, pane_id, code, intentional);
        }
    }

    fn on_notice(&self, pane_id: &str, notice: &pq_core::osc::OscNotice) {
        self.activity
            .lock()
            .unwrap()
            .notice(pane_id, &notice.title, &notice.body);
        self.ack_if_focused(pane_id);
    }

    fn on_title(&self, pane_id: &str, title: &str) {
        let mut changed = false;
        {
            let mut g = self.state.lock().unwrap();
            for ws in g.workspaces.iter_mut() {
                if !ws.panes.iter().any(|p| p.id == pane_id) {
                    continue;
                }
                let mut ws_changed = false;
                for p in ws.panes.iter_mut() {
                    if p.id != pane_id {
                        continue;
                    }
                    let Some(engine) = p.engine else {
                        continue;
                    };
                    let spec = crate::engines::spec_by_id(engine);
                    let cli = CliIdentity::from_parts(spec.id, spec.name, spec.mark);
                    if let Some(next) = pq_core::pane_title::adopt_auto_title(p, title, &cli, spec.name) {
                        *p = next;
                        ws_changed = true;
                    }
                }
                if ws_changed {
                    pq_core::store::touch_workspace(ws);
                    changed = true;
                }
            }
        }
        if !changed {
            return;
        }
        let schedule = {
            let mut p = self.title_pending.lock().unwrap();
            let was_empty = p.is_empty();
            p.insert(pane_id.to_string());
            was_empty
        };
        if schedule {
            let app = self.app.clone();
            let state = self.state.clone();
            let pending = self.title_pending.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(400));
                let any = {
                    let mut p = pending.lock().unwrap();
                    let any = !p.is_empty();
                    p.clear();
                    any
                };
                if !any {
                    return;
                }
                let snap = state.lock().unwrap().clone();
                if let Err(e) = store::save_state(&snap) {
                    eprintln!("pq: state save failed: {e}");
                    return;
                }
                if let Err(e) = app.emit("state:changed", &snap) {
                    eprintln!("pq: emit state:changed failed: {e}");
                }
            });
        }
    }
}

#[tauri::command]
fn ping() -> bool {
    true
}

fn boot(app: AppHandle) {
    // second task needs its own handle — `app` is moved into the first spawn below
    let updater_app = app.clone();
    let ticker_app = app.clone();

    tauri::async_runtime::spawn(async move {
        let snapshot = store::load_state();
        let email = snapshot.user.as_ref().map(|u| u.email.clone());

        let providers = providers::scan_providers(email.as_deref(), &snapshot.providers);
        {
            let state = app.state::<Pq>();
            let mut g = state.state.lock().unwrap();
            g.providers = providers.clone();
            if let Err(e) = store::save_state(&g.clone()) {
                eprintln!("pq: state save failed: {e}");
            }
        }

        let ws: Vec<crate::shared::Workspace> = {
            let state = app.state::<Pq>();
            let all = state.state.lock().unwrap().workspaces.clone();
            all
        };
        resume::prime_resume(&ws, &providers).await;

        let _ = app.emit(
            "providers:changed",
            serde_json::to_string(&providers).unwrap_or_default(),
        );
        let _ = app.emit("boot:done", true);
    });

    // check GitHub for a new release shortly after launch
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        update::check_on_boot(updater_app).await;
    });

    // 1 s activity ticker (quiet/waiting escalation, BEL confirmation, screen guess)
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(1));
        loop {
            interval.tick().await;
            if let Some(st) = ticker_app.try_state::<Pq>() {
                st.activity.lock().unwrap().tick();
            }
        }
    });
}

/// main entry; binary just calls this
pub fn run() {
    let initial = store::load_state();
    let app = tauri::Builder::default()
        // MUST be the first plugin: a second launch has to bail out before any
        // other init (two instances = two servers on :4747 + split /pair token)
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            // second launch → surface the window that already runs
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            ping,
            cmd::app_version,
            cmd::app_info,
            cmd::window_minimize,
            cmd::window_maximize_toggle,
            cmd::window_is_maximized,
            cmd::window_close,
            cmd::window_set_title,
            cmd::state_load,
            cmd::state_save,
            cmd::state_exists,
            cmd::app_toggle_sidebar,
            cmd::notifications_set,
            cmd::ui_set,
            cmd::auth_local,
            cmd::auth_sign_out,
            cmd::providers_scan,
            cmd::providers_get,
            cmd::providers_activate,
            cmd::providers_set_enabled,
            cmd::providers_set_model,
            cmd::providers_auth_config,
            cmd::providers_set_auth_config,
            cmd::providers_list_accounts,
            cmd::providers_authorize,
            cmd::pty_spawn,
            cmd::pty_write,
            cmd::pty_resize,
            cmd::pty_kill,
            cmd::pty_kill_all,
            cmd::pty_maxbuf,
            cmd::term_spawn,
            cmd::term_buffer,
            cmd::workspace_spawn,
            cmd::workspace_resume,
            cmd::workspace_create,
            cmd::workspace_update,
            cmd::workspace_remove,
            cmd::workspace_reorder,
            cmd::workspace_select,
            cmd::workspace_pick_folder,
            cmd::workspace_open_folder,
            cmd::workspace_set_layout,
            cmd::workspace_set_pane,
            cmd::workspace_swap_panes,
            cmd::workspace_resize_pane,
            cmd::workspace_snap_pane,
            cmd::workspace_add_pane,
            cmd::workspace_remove_pane,
            cmd::board_set_active,
            cmd::usage_update_panes,
            cmd::usage_reset,
            cmd::usage_tick,
            cmd::remote_info,
            cmd::remote_start,
            cmd::remote_tunnel_start,
            cmd::remote_tunnel_stop,
            cmd::remote_ensure_binary,
            cmd::remote_relay_emit,
            cmd::sync_register_session,
            cmd::sync_subscribe,
            cmd::sync_unsubscribe,
            cmd::sync_file_event,
            cmd::sync_route,
            cmd::sync_emit,
            cmd::bridge_run_voice_command,
            cmd::bridge_whisper,
            cmd::shell_open_external,
            cmd::shell_open_path,
            cmd::update_check,
            cmd::update_ignore,
            cmd::update_clear_ignored,
            cmd::activity_get,
            cmd::activity_focus,
            cmd::panes_fill,
            cmd::zoom_step,
            cmd::zoom_reset,
            cmd::term_clipboard_read,
            cmd::term_clipboard_read_image,
            cmd::term_clipboard_write,
            cmd::remote_stop,
            cmd::remote_regen_pin,
            cmd::auth_google,
            cmd::board_get,
            cmd::usage_get,
            cmd::panes_switch_engine,
            cmd::session_list_threads,
            cmd::session_new_thread,
            cmd::session_select_thread,
            cmd::session_memory_search,
            cmd::session_memory_window,
            cmd::session_brief_get,
            cmd::session_brief_update,
            cmd::engines_lifecycle,
            cmd::cli_update_check,
            cmd::cli_update_all,
            cmd::cli_update_retry,
            cmd::sync_start,
            cmd::sync_last,
            cmd::pane_set_mode,
            cmd::pane_send_prompt,
            cmd::pane_repaste_brief,
            cmd::pane_get_mode_prompts,
            cmd::browser_status,
            cmd::browser_detect_external,
            cmd::browser_launch_external,
            cmd::browser_connect_cdp,
            cmd::browser_disconnect,
            cmd::browser_set_access,
            cmd::browser_emergency_stop,
            cmd::browser_unlock,
            cmd::browser_resolve_approval,
            cmd::browser_open_embedded,
            cmd::browser_set_bounds,
            cmd::browser_set_visible,
            cmd::browser_nav,
            cmd::browser_close_embedded,
        ])
        .setup(move |app| {
            let app_handle = app.handle().clone();

            let agent_bridge = Arc::new(agent_bridge::AgentBridge::new(app_handle.clone()));
            let browser = Arc::new(browser_hub::BrowserHub::new(app_handle.clone()));
            let remote = remote::RemoteManager::new(app_handle.clone());
            let relay = remote.relay.clone();
            remote::reg::set(relay.clone());

            let usage = usage::UsageManager::new(app_handle.clone());
            let sync = sync::SyncManager::new(app_handle.clone());
            sync.register_ws(relay);

            let auth = auth::AuthManager::new(app_handle.clone(), initial.google.clone());
            let bridge = bridge::BridgeManager::new(app_handle.clone());
            let board = board::BoardManager::new();

            let state = Arc::new(Mutex::new(initial));
            let focused_pane: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
            let activity_app = app_handle.clone();
            let activity = Arc::new(Mutex::new(PaneActivityTracker::with_system_clock(
                Box::new(move |pane_id, act| {
                    if let Err(e) = activity_app.emit(
                        "activity:changed",
                        serde_json::json!({ "paneId": pane_id, "activity": act }),
                    ) {
                        eprintln!("pq: emit activity:changed failed: {e}");
                    }
                }),
                Box::new(|_pane_id, _kind| {}),
            )));
            let pty = pty::PtyManager::new(app_handle.clone());
            let hooks: Arc<dyn pty::PtyHooks> = Arc::new(AppHooks {
                app: app_handle.clone(),
                state: state.clone(),
                activity: activity.clone(),
                focused_pane: focused_pane.clone(),
                title_pending: Arc::new(Mutex::new(HashSet::new())),
            });
            pty.set_hooks(hooks);

            if let Some(w) = app_handle.get_webview_window("main") {
                let zoom = state.lock().unwrap().ui.zoom;
                let _ = w.set_zoom(zoom);
            }

            let cli_update = crate::cli_update::CliUpdateManager::new(app_handle.clone());
            let sessions_path = pq_core::env::user_data_dir().join("sessions.sqlite");
            let sessions = match pq_core::sessions::SessionStore::open(&sessions_path) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!(
                        "pq: sessions.sqlite open failed at {}: {e}; falling back to in-memory store",
                        sessions_path.display()
                    );
                    pq_core::sessions::SessionStore::open_in_memory().unwrap_or_else(|e2| {
                        panic!("pq: cannot open session store: {e2}")
                    })
                }
            };

            app_handle.manage(Pq {
                app: app_handle.clone(),
                pty,
                usage,
                sync,
                board,
                auth,
                bridge,
                remote,
                state,
                activity,
                focused_pane,
                sessions: Mutex::new(sessions),
                switching_panes: Mutex::new(HashSet::new()),
                last_input_at: Mutex::new(std::collections::HashMap::new()),
                last_quota_at: Mutex::new(std::collections::HashMap::new()),
                pending_pty: Mutex::new(std::collections::HashMap::new()),
                active_segments: Mutex::new(std::collections::HashMap::new()),
                user_lines: Mutex::new(std::collections::HashMap::new()),
                cli_update,
                agent_bridge,
                browser,
            });

            boot(app_handle.clone());
            Ok(())
        })
        .on_window_event(|_window, event| match event {
            tauri::WindowEvent::CloseRequested { .. } => crate::cmd::close_log("WindowEvent: CloseRequested"),
            tauri::WindowEvent::Destroyed => crate::cmd::close_log("WindowEvent: Destroyed"),
            _ => {}
        })
        .build(tauri::generate_context!())
        .expect("error while building pq tauri application");

    app.run(|app, event| match event {
        tauri::RunEvent::ExitRequested { .. } => {
            crate::cmd::close_log("RunEvent: ExitRequested start");
            if let Some(st) = app.try_state::<Pq>() {
                let snap = st.state.lock().unwrap().clone();
                crate::cmd::close_log("ExitRequested: state cloned");
                pty::persist_sessions(&snap, &st.pty);
                crate::cmd::close_log("ExitRequested: persist done");
                st.pty.kill_all();
                crate::cmd::close_log("ExitRequested: kill done");
            }
        }
        tauri::RunEvent::Exit => crate::cmd::close_log("RunEvent: Exit"),
        _ => {}
    });
}