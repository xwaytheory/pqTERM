//! Shared library for pq Rust migration (Phase 1-2).
//!
//! STT **intent** (desktop Rust / pq-voice): OpenAI Whisper Large v3 for Polish.
//! Model id: `openai/whisper-large-v3` (HF); local GGML: `ggml-large-v3.bin`.
//! This is a product **intent**, not a runtime lock — Electron production still uses
//! `Xenova/whisper-tiny` in `src/renderer/src/lib/voiceCommander.ts` via
//! `@huggingface/transformers`. Large v3 applies when the voice path is ported.
//! Android phone: system SpeechRecognizer only (see docs/ANDROID-STT.md).

pub mod activity;
pub mod auth;
pub mod board;
pub mod brain;
pub mod browser;
pub mod cli_updater;
pub mod engines;
pub mod env;
pub mod install_scripts;
pub mod modes;
pub mod grid;
pub mod ipc;
pub mod osc;
pub mod pane_title;
pub mod providers;
pub mod resolve_launch;
pub mod quota;
pub mod remote;
pub mod resume;
pub mod session_adapters;
pub mod sessions;
pub mod store;
pub mod stt;
pub mod term_sync;
pub mod trust;
pub mod sync;
pub mod updater;
pub mod usage;
pub mod version;
pub mod ws_coalesce;

pub use activity::{
    is_question, strip_controls, visible_lines, PaneActivity, PaneActivityKind,
    PaneActivityTracker,
};
pub use osc::{
    clean_notice_text, clean_osc_title, is_cli_brand_only, scan_osc_notices, scan_osc_title,
    strip_cli_prefix, CliIdentity, OscNotice,
};
pub use pane_title::{adopt_auto_title, looks_like_path_title};
pub use auth::{
    build_authorize_url, is_chooser_url, pkce_challenge_from_seeds, session_from_identity,
    sign_in_with_google_stub, AuthError, AuthIdentity, GoogleUserInfo, OAuthAuthorizeParams,
    OAuthTokenExchange, PkceChallenge, ACCOUNT_CHOOSER_URL, GOOGLE_AUTH_URL, GOOGLE_TOKEN_URL,
    GOOGLE_USERINFO_URL, OAUTH_CALLBACK_PATH, OAUTH_LOOPBACK_HOST, OAUTH_SCOPES,
};
pub use board::{
    board_md_path, board_path, compute_overlap_notes, empty_board, load_board, save_board,
    strip_ansi_basic, BoardHubStub, BoardNote, BoardPane, BoardRelation, BoardSnapshot,
    BOARD_MD_REL, BOARD_REL_PATH, FILE_STALE_MS,
};
pub use brain::{
    check_brain_action, clamp_max_rounds, detect_brain_site, format_brain_report,
    normalize_error_sig, parse_brain_directive, submit_chord, worker_contract, worker_reminder,
    BrainDirective, BrainLoopState, BrainSite, LoopDecision, BRAIN_DEFAULT_MAX_ROUNDS,
    BRAIN_MAX_REPEATED_ERRORS, BRAIN_MAX_ROUNDS_LIMIT, PQ_ORCHESTRATOR_ENV,
};
pub use browser::{
    check_browser_action, format_ax_snapshot, is_allowed_browser_url, parse_key_chord,
    pq_hint_for_pane, pq_hint_for_pane_ext, AccessDecision, AxNode, BrowserAction, BrowserLock,
    KeyChord, AX_MAX_NODES, AX_SNAPSHOT_MAX,
};
pub use cli_updater::{
    engine_id_for_item, is_manual, is_newer, parse_semver, update_plan_for, updatable_engines,
    CliUpdateItem, CliUpdatePlan, CliUpdateSnapshot, CliUpdateStatus,
};
pub use install_scripts::{
    action_str, elevate_args, expand_vars, install_special, lifecycle_script, ScriptKind,
    LifecycleScript,
};
pub use modes::{
    allow_mode_change, bracketed_paste, build_prompt, effective_browser_access,
    effective_plan_dir, mode_env_pairs, mode_env_value, mode_prompt, render_plan_prompt,
    ModeShortcut, BUILD_PROMPT, PLAN_PROMPT_TEMPLATE, PQ_AGENT_MODE_ENV,
};
pub use engines::{
    default_provider, is_raw_shell, lifecycle_actions, merge_providers, spec_by_id, EngineId,
    EngineSpec, ModelFlag, UpdateStrategy, ENGINE_ORDER, ENGINE_SPECS,
};
pub use env::{
    appdata_roaming, prod_user_data_dir, product_name, product_name_for, profile_dir_name,
    profile_dir_name_for, running_dev, running_dev_for, user_data_dir, user_data_dir_for,
};
pub use grid::{
    apply_areas_to_panes, area, default_areas, orient_for, reorder_by_ids, resize_panes,
    resolve_areas, snap_areas, split_from_cells, split_rect, zone_rect, Orient, ResizeEdge, FULL,
    GRID_GAP, MIN_PANE_H, MIN_PANE_W, RESIZE_EDGES,
};
pub use providers::{
    apply_email_match, auth_candidate_paths, emails_in, empty_probes, load_auth_texts_from_paths,
    merge_provider_probes, probe_auth_candidates, probe_from_auth_map, probe_from_auth_paths,
    probe_from_auth_texts, text_looks_authed, AuthFileReader, FsAuthReader, ProviderIoError,
    ProviderProbe,
};
pub use resolve_launch::{
    build_pty_env, is_sanitize_drop_key, known_launch, known_launch_candidates, merge_path_prepend,
    npm_dir, pty_path_extras, quote_arg, resolve_launch, sanitize_env_keys, yolo_env, FsExists,
    LaunchPlan, PathExists, PtyEnvOpts,
};
pub use ipc::{
    ack_for_hello, decode_line, encode_line, expect_ack, expect_hello, handshake_as_connector,
    handshake_as_listener, local_tcp_ipc_demo, make_ack, make_hello, named_pipe_loopback_demo,
    stub_loopback_demo, tcp_loopback_demo, voice_exe_candidates, Ack, Cancel, DuplexEndpoint, Hello,
    IpcError, IpcMessage, IpcSink, LocalTcpTransport, LocalWsTransport, MemoryChannelStub,
    NamedPipeTransport, StartListen, Status, StubVoiceServer, StubWorkClient, Transcript, Transport,
    VoiceHostSpawnPlan, VoiceIpcFlow, VoiceState, named_pipe_path, named_pipe_path_checked,
    sanitize_pipe_session_id, DEFAULT_TCP_ADDR, PIPE_CONNECT_ATTEMPTS_DEFAULT, PIPE_CONNECT_RETRY_MS,
    PIPE_NAME_PREFIX, PIPE_SECURITY_SDDL, PIPE_SESSION_ID_MAX, PROTOCOL_VERSION, VOICE_EXE_NAME,
};
pub use remote::{
    mime_for_ext, PairRateLimit, RemoteCommand, RemoteHubStub, RemoteInfo, RemotePersist,
    RemoteWsEvent, TunnelState, CLOUDFLARED_WINDOWS_AMD64_URL, DEFAULT_REMOTE_PORT,
};
pub use quota::{detect_quota_limit, QuotaKind, QuotaSignal};
pub use resume::{
    resume_flag, sessions_from_fixture, sessions_from_json, sessions_from_ndjson, sessions_from_path,
    sort_sessions_newest_first, write_sessions_to, ResumeCache, ResumeIoError, ResumeSlot, SessionRef,
};
pub use session_adapters::{
    codebuddy_project_slug, codebuddy_transcript, find_by_handle, fresh_session_id, grok_session_dir,
    omp_project_slug, omp_transcript, opencode_transcript, parse_grok_default_model,
    parse_omp_default_model, parse_opencode_models, plan_carry_codebuddy, plan_carry_grok,
    plan_carry_omp, plan_carry_opencode, read_transcript, render_codebuddy_session,
    render_grok_session, render_omp_session, render_opencode_session, AdapterStatus, CarryFile,
    CarryPlan, GrokSession, NativeSessionInput, OmpModel, OpencodeImportInput, OpencodeModel,
    Transcript as SessionTranscript, TranscriptEvent, TranscriptRequest,
    MAX_TRANSCRIPT_BYTES,
};
pub use sessions::{
    clean_pty_chunk, fts_query, plan_path_for, Brief, Event, EventRole, NewEvent, PlanRecord,
    Segment, SegmentSource, SessionStore, Thread, SCHEMA_VERSION,
};
pub use store::{
    default_max_rounds, empty_snapshot, exists_state, exists_state_at, load_state, load_state_from,
    sanitize_ui, save_state, save_state_to, state_path, state_path_in, touch_workspace, AccentId,
    AgentMode,
    AppSnapshot, Area, AuthProvider, BrowserAccess, CursorStyleId, EngineAction, FontId,
    GoogleOAuthConfig, ModelChoice, NotificationSettings, PaneState, ProviderInfo, StoreError,
    UiSettings, UserSession, Workspace, LAYOUTS, MAX_PANES, UI_FONT_MAX, UI_FONT_MIN,
    UI_SCROLLBACK_MAX, UI_ZOOM_MAX, UI_ZOOM_MIN,
};
pub use trust::{
    claude_already_trusted, claude_project_key, claude_trust_patch, codex_already_trusted,
    codex_trust_block, gemini_already_trusted, gemini_trust_key, grok_already_trusted,
    grok_trust_block, path_key, plan_trust_actions, trust_config_paths, trust_folder_set,
    unique_folders, TrustAction,
};
pub use sync::{order_sync_jobs, skip_sync_engine, sync_line, EngineSyncStub, SyncEvent};
pub use term_sync::{
    trim_tail_safe, TermSync, COALESCE_MAX_BYTES, COALESCE_WINDOW_MS, SYNC_MAX_BYTES,
    SYNC_TIMEOUT_MS,
};
pub use updater::{
    compare_semver, fetch_github_fixture, fetch_manifest, manifest_from_github_release,
    offer_from_manifest, CheckOnLaunchPlan, FileManifestFetch, GitHubReleaseAsset,
    GitHubReleaseFixture, ManifestFetch, MockManifestFetch, OfferUpdate, UpdateAsset,
    UpdateManifest, UpdaterError, STUB_REMOTE_LATEST,
};
pub use usage::{
    normalize_used_pct, offline_usage, window_label_hint, EngineUsage, UsageHubStub, UsageMap,
    UsageWindow,
};
pub use version::{PQ_CORE_VERSION, WORKSPACE_VERSION};
pub use ws_coalesce::{CoalesceOpts, CoalesceSink, TermCoalescer};
